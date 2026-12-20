//! Action-step recorder and replayer for device commands.
//!
//! When recording is enabled (`box-adb record start`, or `BOX_ADB_RECORD=1`),
//! every executed `box-adb device` command is appended to a JSONL file as one
//! object per line: argv, duration, result, and (for pointer actions) the UI
//! element that was under the finger. `box-adb replay` later re-runs those
//! steps, optionally re-resolving recorded tap targets by UI identity instead
//! of raw coordinates.
//!
//! Recording is opt-in and costs one small file append per command.

use std::cell::RefCell;
use std::env;
use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use box_ui_tree::{Rect, UiNode};
use serde_json::{Value, json};

/// Environment override: `0`/`off` disables, `1`/`on` enables the default file,
/// any other value is treated as a recording path.
pub const RECORD_ENV: &str = "BOX_ADB_RECORD";
/// State file written by `box-adb record start|stop`.
pub const STATE_FILE: &str = "record.conf";
/// Default recording file next to the device alias config.
pub const DEFAULT_FILE: &str = "actions.jsonl";
const MAX_ERR_CHARS: usize = 400;

pub fn state_dir() -> PathBuf {
    box_adb::default_alias_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_record_path() -> PathBuf {
    state_dir().join(DEFAULT_FILE)
}

pub fn state_path() -> PathBuf {
    state_dir().join(STATE_FILE)
}

fn resolve_setting(env_value: Option<&str>, state_file: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = env_value {
        return match raw.trim() {
            "" | "0" | "off" | "false" | "no" => None,
            "1" | "on" | "true" | "yes" => Some(default_record_path()),
            other => Some(PathBuf::from(other)),
        };
    }
    let raw = state_file?.trim();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// The active recording file, if recording is enabled by env var or state file.
pub fn record_path() -> Option<PathBuf> {
    let env_value = env::var(RECORD_ENV).ok();
    let state_file = fs::read_to_string(state_path()).ok();
    resolve_setting(env_value.as_deref(), state_file.as_deref())
}

pub fn start(file: Option<&Path>) -> Result<String, String> {
    let path = file.map(Path::to_path_buf).unwrap_or_else(default_record_path);
    if path.as_os_str().is_empty() {
        return Err("empty recording path".to_owned());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    fs::create_dir_all(state_dir()).map_err(|e| format!("create {}: {e}", state_dir().display()))?;
    fs::write(state_path(), format!("{}\n", path.display()))
        .map_err(|e| format!("write {}: {e}", state_path().display()))?;
    Ok(format!("Recording device actions -> {}", path.display()))
}

pub fn stop() -> Result<String, String> {
    match fs::remove_file(state_path()) {
        Ok(()) => Ok("Stopped recording".to_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("Recording was not running".to_owned()),
        Err(e) => Err(format!("stop recording: {e}")),
    }
}

fn file_stats(path: &Path) -> (usize, u64) {
    let Ok(data) = fs::read(path) else {
        return (0, 0);
    };
    (data.iter().filter(|byte| **byte == b'\n').count(), data.len() as u64)
}

pub fn status() -> Result<String, String> {
    match record_path() {
        Some(path) => {
            let (steps, bytes) = file_stats(&path);
            let source = if env::var(RECORD_ENV).is_ok() {
                format!("env {RECORD_ENV}")
            } else {
                "state file".to_owned()
            };
            Ok(format!(
                "recording: on ({source})\nfile: {}\nsteps: {steps}\nbytes: {bytes}",
                path.display()
            ))
        }
        None => Ok("recording: off".to_owned()),
    }
}

pub fn clear(file: Option<&Path>) -> Result<String, String> {
    let path = file
        .map(Path::to_path_buf)
        .or_else(record_path)
        .unwrap_or_else(default_record_path);
    match fs::remove_file(&path) {
        Ok(()) => Ok(format!("Removed {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(format!("Nothing to remove at {}", path.display()))
        }
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}

/// A UI element that was under a pointer action when it was recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiTarget {
    pub id: String,
    pub text: String,
    pub desc: String,
    pub bounds: [i32; 4],
}

impl UiTarget {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "text": self.text,
            "desc": self.desc,
            "bounds": self.bounds,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let bounds = value.get("bounds")?.as_array()?;
        if bounds.len() != 4 {
            return None;
        }
        let mut parsed = [0i32; 4];
        for (slot, raw) in parsed.iter_mut().zip(bounds) {
            *slot = raw.as_i64()?.try_into().ok()?;
        }
        Some(Self {
            id: value.get("id").and_then(Value::as_str).unwrap_or_default().to_owned(),
            text: value.get("text").and_then(Value::as_str).unwrap_or_default().to_owned(),
            desc: value.get("desc").and_then(Value::as_str).unwrap_or_default().to_owned(),
            bounds: parsed,
        })
    }

    /// Short human label used by `box-adb record show`.
    pub fn label(&self) -> String {
        if !self.id.is_empty() {
            return format!("id={}", self.id);
        }
        if !self.desc.is_empty() {
            return format!("desc={:?}", self.desc);
        }
        if !self.text.is_empty() {
            return format!("text={:?}", self.text);
        }
        "-".to_owned()
    }
}

struct Active {
    path: PathBuf,
    target: Option<UiTarget>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
}

pub fn is_active() -> bool {
    ACTIVE.with(|slot| slot.borrow().is_some())
}

/// Attach the UI element under the pointer to the step being recorded.
pub fn note_target(target: UiTarget) {
    ACTIVE.with(|slot| {
        if let Some(active) = slot.borrow_mut().as_mut() {
            active.target = Some(target);
        }
    });
}

/// Run `f` while recording one action step (if recording is enabled).
pub fn with_recording<T, E: Display>(
    argv: &[String],
    f: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    // Nested calls (replay inside a recorded command) belong to the outer step.
    if is_active() {
        return f();
    }
    let Some(path) = record_path() else {
        return f();
    };
    ACTIVE.with(|slot| {
        *slot.borrow_mut() = Some(Active {
            path,
            target: None,
        })
    });
    let started = Instant::now();
    let result = f();
    let active = ACTIVE.with(|slot| slot.borrow_mut().take());
    if let Some(mut active) = active {
        active.append(
            argv,
            started.elapsed(),
            result.as_ref().map(|_| ()).map_err(ToString::to_string),
        );
    }
    result
}

/// Temporarily disable recording for the duration of `f`.
pub fn without_recording<T>(f: impl FnOnce() -> T) -> T {
    let saved = ACTIVE.with(|slot| slot.borrow_mut().take());
    let out = f();
    ACTIVE.with(|slot| *slot.borrow_mut() = saved);
    out
}

impl Active {
    fn append(&mut self, argv: &[String], elapsed: Duration, status: Result<(), String>) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let mut object = json!({
            "v": 1,
            "ts": ts,
            "ms": round2(elapsed.as_secs_f64() * 1000.0),
            "argv": argv,
        });
        if let Some(target) = self.target.take() {
            object["target"] = target.to_json();
        }
        match status {
            Ok(()) => object["ok"] = Value::Bool(true),
            Err(err) => {
                object["ok"] = Value::Bool(false);
                object["err"] = Value::String(truncate_chars(&err, MAX_ERR_CHARS));
            }
        }
        let mut line = object.to_string().into_bytes();
        line.push(b'\n');
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.path) {
            // One write per line keeps concurrent daemon workers from interleaving.
            let _ = file.write_all(&line);
        }
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    text.chars().take(max).collect()
}

/// One recorded action step, as replayed from the JSONL file.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionStep {
    pub argv: Vec<String>,
    pub target: Option<UiTarget>,
    pub ok: Option<bool>,
    pub ms: f64,
}

impl ActionStep {
    pub fn parse(line: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(line).map_err(|e| format!("invalid action line: {e}"))?;
        let argv: Vec<String> = value
            .get("argv")
            .and_then(Value::as_array)
            .ok_or_else(|| "action line has no argv".to_owned())?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if argv.is_empty() {
            return Err("action line has empty argv".to_owned());
        }
        Ok(Self {
            argv,
            target: value.get("target").and_then(UiTarget::from_json),
            ok: value.get("ok").and_then(Value::as_bool),
            ms: value.get("ms").and_then(Value::as_f64).unwrap_or(0.0),
        })
    }
}

pub fn load_steps(path: &Path) -> Result<Vec<ActionStep>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut steps = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        steps.push(
            ActionStep::parse(line)
                .map_err(|e| format!("{}:{}: {e}", path.display(), index + 1))?,
        );
    }
    Ok(steps)
}

/// Smallest (then clickable) UI node containing a point.
pub fn target_at(nodes: &[UiNode], x: i32, y: i32) -> Option<UiTarget> {
    let mut best: Option<(&UiNode, Rect, (i64, u8))> = None;
    for node in nodes {
        let Some(bounds) = node.bounds else {
            continue;
        };
        if x < bounds.left || x > bounds.right || y < bounds.top || y > bounds.bottom {
            continue;
        }
        let area = i64::from((bounds.right - bounds.left).max(0))
            * i64::from((bounds.bottom - bounds.top).max(0));
        let rank = (area, if node.clickable { 0 } else { 1 });
        if best.as_ref().is_none_or(|(_, _, best_rank)| rank < *best_rank) {
            best = Some((node, bounds, rank));
        }
    }
    best.map(|(node, bounds, _)| UiTarget {
        id: node.resource_id.clone(),
        text: node.text.clone(),
        desc: node.content_desc.clone(),
        bounds: [bounds.left, bounds.top, bounds.right, bounds.bottom],
    })
}

/// Find a recorded target again in a fresh UI tree, preferring id, then
/// content description, then text. Returns the element center.
pub fn find_target(nodes: &[UiNode], target: &UiTarget) -> Option<(i32, i32)> {
    let matchers: [fn(&UiNode, &UiTarget) -> bool; 3] = [
        |node, target| !target.id.is_empty() && node.resource_id == target.id,
        |node, target| !target.desc.is_empty() && node.content_desc == target.desc,
        |node, target| !target.text.is_empty() && node.text == target.text,
    ];
    for matches in matchers {
        if let Some(bounds) = nodes
            .iter()
            .find(|node| node.bounds.is_some() && matches(node, target))
            .and_then(|node| node.bounds)
        {
            return Some(bounds.center());
        }
    }
    None
}

/// Replace the coordinates of a recorded `tap`/`long-press` step.
pub fn rewrite_pointer(argv: &mut [String], x: i32, y: i32) -> bool {
    let Some(index) = argv
        .iter()
        .position(|arg| matches!(arg.as_str(), "tap" | "long-press"))
    else {
        return false;
    };
    if argv.len() <= index + 2 {
        return false;
    }
    argv[index + 1] = x.to_string();
    argv[index + 2] = y.to_string();
    true
}

/// Leading `-s <target>` / `--serial=<target>` value of a recorded step.
pub fn explicit_target(argv: &[String]) -> Option<String> {
    let mut index = 0;
    while index < argv.len() {
        let arg = argv[index].as_str();
        match arg {
            "-s" | "--serial" => return argv.get(index + 1).cloned(),
            _ if arg.starts_with("--serial=") => return Some(arg["--serial=".len()..].to_owned()),
            _ if arg.starts_with("-s") && arg.len() > 2 => return Some(arg[2..].to_owned()),
            _ if arg.starts_with('-') => index += 1,
            _ => break,
        }
    }
    None
}

#[derive(Clone, Debug)]
pub struct ReplayOptions {
    /// Re-resolve recorded pointer targets by UI identity (default).
    pub semantic: bool,
    pub dry_run: bool,
    /// Continue after a failing step instead of stopping.
    pub keep_going: bool,
    /// 1-based first step.
    pub from: usize,
    /// 1-based last step, inclusive.
    pub to: Option<usize>,
    pub delay_ms: u64,
    pub quiet: bool,
    pub json: bool,
}

impl Default for ReplayOptions {
    fn default() -> Self {
        Self {
            semantic: true,
            dry_run: false,
            keep_going: false,
            from: 1,
            to: None,
            delay_ms: 0,
            quiet: false,
            json: false,
        }
    }
}

pub fn parse_replay_options(args: &[String]) -> Result<(Option<PathBuf>, ReplayOptions), String> {
    let mut path = None;
    let mut options = ReplayOptions::default();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--semantic" => {
                options.semantic = true;
                index += 1;
            }
            "--exact" => {
                options.semantic = false;
                index += 1;
            }
            "--dry-run" => {
                options.dry_run = true;
                index += 1;
            }
            "--keep-going" => {
                options.keep_going = true;
                index += 1;
            }
            "--quiet" | "-q" => {
                options.quiet = true;
                index += 1;
            }
            "--json" => {
                options.json = true;
                index += 1;
            }
            "--from" => {
                options.from = parse_number(args.get(index + 1), "--from")?;
                index += 2;
            }
            "--to" => {
                options.to = Some(parse_number(args.get(index + 1), "--to")?);
                index += 2;
            }
            "--delay" => {
                options.delay_ms = parse_number(args.get(index + 1), "--delay")?;
                index += 2;
            }
            "--help" | "-h" => {
                return Err(
                    "Usage: box-adb replay [file] [--exact|--semantic] [--dry-run] [--keep-going] [--from N] [--to N] [--delay MS] [--quiet] [--json]"
                        .to_owned(),
                );
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown replay option {other}"));
            }
            other => {
                if path.is_some() {
                    return Err(format!("unexpected replay argument {other}"));
                }
                path = Some(PathBuf::from(other));
                index += 1;
            }
        }
    }
    if options.from == 0 {
        return Err("--from is 1-based".to_owned());
    }
    if let Some(to) = options.to
        && to < options.from
    {
        return Err(format!("--to ({to}) is before --from ({})", options.from));
    }
    Ok((path, options))
}

fn parse_number<T>(value: Option<&String>, flag: &str) -> Result<T, String>
where
    T: std::str::FromStr,
{
    value
        .ok_or_else(|| format!("{flag} needs a value"))?
        .parse()
        .map_err(|_| format!("invalid value for {flag}"))
}

#[derive(Debug, Default)]
pub struct ReplaySummary {
    pub total: usize,
    pub executed: usize,
    pub ok: usize,
    pub failed: usize,
    pub skipped: usize,
    pub semantic_hits: usize,
    pub semantic_fallbacks: usize,
    pub elapsed_ms: f64,
}

impl ReplaySummary {
    pub fn human(&self) -> String {
        format!(
            "replay: {}/{} ok, {} failed, {} skipped, {} semantic hit(s), {} coordinate fallback(s), {:.0} ms",
            self.ok,
            self.executed,
            self.failed,
            self.skipped,
            self.semantic_hits,
            self.semantic_fallbacks,
            self.elapsed_ms
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "total": self.total,
            "executed": self.executed,
            "ok": self.ok,
            "failed": self.failed,
            "skipped": self.skipped,
            "semantic_hits": self.semantic_hits,
            "semantic_fallbacks": self.semantic_fallbacks,
            "elapsed_ms": round2(self.elapsed_ms),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use box_ui_tree::Rect;

    fn node(id: &str, text: &str, desc: &str, clickable: bool, bounds: [i32; 4]) -> UiNode {
        UiNode {
            resource_id: id.to_owned(),
            text: text.to_owned(),
            content_desc: desc.to_owned(),
            class_name: String::new(),
            clickable,
            enabled: true,
            bounds: Some(Rect {
                left: bounds[0],
                top: bounds[1],
                right: bounds[2],
                bottom: bounds[3],
            }),
        }
    }

    #[test]
    fn resolve_setting_prefers_env_and_supports_off() {
        assert_eq!(resolve_setting(None, None), None);
        assert_eq!(resolve_setting(Some("0"), Some("/tmp/x.jsonl")), None);
        assert_eq!(
            resolve_setting(None, Some("/tmp/x.jsonl\n")),
            Some(PathBuf::from("/tmp/x.jsonl"))
        );
        assert_eq!(
            resolve_setting(Some("/tmp/custom.jsonl"), Some("/tmp/x.jsonl")),
            Some(PathBuf::from("/tmp/custom.jsonl"))
        );
        assert_eq!(resolve_setting(Some("1"), None), Some(default_record_path()));
    }

    #[test]
    fn action_step_roundtrip_keeps_unicode_and_target() {
        let target = UiTarget {
            id: "new_thread_screen_composer".to_owned(),
            text: "Vẫn hơi choáng 😅\n\nĐọc cây UI".to_owned(),
            desc: String::new(),
            bounds: [0, 300, 1080, 520],
        };
        let object = json!({
            "v": 1,
            "ts": 1_700_000_000_000u64,
            "ms": 3.82,
            "argv": ["-s", "pixel5", "tap", "540", "433"],
            "ok": true,
            "target": target.to_json(),
        });
        let step = ActionStep::parse(&object.to_string()).unwrap();
        assert_eq!(step.argv, vec!["-s", "pixel5", "tap", "540", "433"]);
        assert_eq!(step.target, Some(target));
        assert_eq!(step.ok, Some(true));
        assert_eq!(step.ms, 3.82);
    }

    #[test]
    fn action_step_rejects_missing_argv() {
        assert!(ActionStep::parse("{\"ms\":1}").is_err());
        assert!(ActionStep::parse("not json").is_err());
    }

    #[test]
    fn target_at_picks_smallest_then_clickable_node() {
        let nodes = vec![
            node("root", "", "", false, [0, 0, 1080, 2340]),
            node("card", "Card", "", false, [100, 100, 900, 500]),
            node("button", "Post", "Post button", true, [800, 400, 900, 500]),
        ];
        let target = target_at(&nodes, 850, 450).unwrap();
        assert_eq!(target.id, "button");
        assert_eq!(target.bounds, [800, 400, 900, 500]);
        assert!(target_at(&nodes, 2000, 2000).is_none());
    }

    #[test]
    fn find_target_prefers_id_then_desc_then_text() {
        let target = UiTarget {
            id: "composer".to_owned(),
            text: "What's new?".to_owned(),
            desc: "compose".to_owned(),
            bounds: [0, 0, 1, 1],
        };
        let by_id = vec![node("composer", "", "", true, [10, 20, 110, 220])];
        assert_eq!(find_target(&by_id, &target), Some((60, 120)));

        let by_desc = vec![node("renamed", "", "compose", true, [0, 0, 10, 10])];
        assert_eq!(find_target(&by_desc, &target), Some((5, 5)));

        let by_text = vec![node("renamed", "What's new?", "", true, [0, 0, 20, 20])];
        assert_eq!(find_target(&by_text, &target), Some((10, 10)));

        assert_eq!(find_target(&[], &target), None);
    }

    #[test]
    fn rewrite_pointer_replaces_tap_and_long_press() {
        let mut tap = vec!["-s".to_owned(), "pixel5".to_owned(), "tap".to_owned(), "1".to_owned(), "2".to_owned()];
        assert!(rewrite_pointer(&mut tap, 30, 40));
        assert_eq!(&tap[3..], ["30", "40"]);

        let mut press = vec!["long-press".to_owned(), "1".to_owned(), "2".to_owned(), "600".to_owned()];
        assert!(rewrite_pointer(&mut press, 7, 8));
        assert_eq!(&press[1..3], ["7", "8"]);
        assert_eq!(press[3], "600");

        let mut other = vec!["dump-ui".to_owned()];
        assert!(!rewrite_pointer(&mut other, 1, 1));
    }

    #[test]
    fn explicit_target_handles_all_global_flag_forms() {
        let owned = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(explicit_target(&owned("-s pixel5 tap 1 2")).as_deref(), Some("pixel5"));
        assert_eq!(explicit_target(&owned("--serial zfold3 tap 1 2")).as_deref(), Some("zfold3"));
        assert_eq!(explicit_target(&owned("--serial=pixel5 tap 1 2")).as_deref(), Some("pixel5"));
        assert_eq!(explicit_target(&owned("-s08101FDD4000BP tap 1 2")).as_deref(), Some("08101FDD4000BP"));
        assert_eq!(explicit_target(&owned("tap 1 2")), None);
    }

    #[test]
    fn parse_replay_options_mixes_path_and_flags() {
        let args: Vec<String> = "run.jsonl --exact --dry-run --from 2 --to 5 --delay 100 --json"
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let (path, options) = parse_replay_options(&args).unwrap();
        assert_eq!(path, Some(PathBuf::from("run.jsonl")));
        assert!(!options.semantic);
        assert!(options.dry_run);
        assert!(options.json);
        assert_eq!(options.from, 2);
        assert_eq!(options.to, Some(5));
        assert_eq!(options.delay_ms, 100);

        assert!(parse_replay_options(&["--from".to_owned(), "0".to_owned()]).is_err());
        assert!(parse_replay_options(&["--wat".to_owned()]).is_err());
    }

    #[test]
    fn load_steps_skips_blank_lines_and_reports_line_numbers() {
        let mut path = env::temp_dir();
        path.push(format!("box_record_test_{}.jsonl", std::process::id()));
        fs::write(
            &path,
            "{\"argv\":[\"status\"]}\n\n{\"argv\":[\"-s\",\"pixel5\",\"tap\",\"1\",\"2\"],\"ms\":1.2}\n",
        )
        .unwrap();
        let steps = load_steps(&path).unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].argv[2], "tap");

        fs::write(&path, "{\"argv\":[\"ok\"]}\nnot-json\n").unwrap();
        let err = load_steps(&path).unwrap_err();
        assert!(err.contains(":2:"), "expected line number in error, got {err}");
        let _ = fs::remove_file(&path);
    }
}
