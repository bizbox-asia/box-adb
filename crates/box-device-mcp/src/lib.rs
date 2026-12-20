//! MCP (Model Context Protocol) stdio JSON-RPC 2.0 server for `box-*` devices.
//! Uses `box-device-client` fast socket (`UiAutomation` ~6ms, `GetFrame`, `InjectTouchFast`)
//! with automatic fallback to `box-adb` when the on-device agent is unavailable.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use box_adb::{
    AdbClient, DEFAULT_ADB_ADDR, ForwardLease, default_alias_path, load_aliases_checked, resolve_target,
};
use box_device_client::RemoteClient;
use box_device_proto::{ControlMsg, FrameFormat};
use box_ui_tree::{By, Rect, UiNode, dump_ui_via_adb, find_first};
use serde_json::{Value, json};

mod operations;

struct CachedSession {
    port: u16,
    owned_forward: bool,
    client: RemoteClient,
    _lease: Option<ForwardLease>,
}

#[derive(Default)]
pub struct RemoteSessionPool {
    sessions: BTreeMap<String, CachedSession>,
}

static REMOTE_POOL: Mutex<Option<RemoteSessionPool>> = Mutex::new(None);

fn pick_serial(client: &AdbClient, explicit: Option<&str>) -> Result<String, String> {
    let devices = client.list_devices().map_err(|e| e.to_string())?;
    let aliases = load_aliases_checked(&default_alias_path()).map_err(|e| e.to_string())?;
    resolve_target(&devices, &aliases, explicit).map_err(|e| e.to_string())
}

/// Parse JSON array produced by `Server.getUiTreeJson()` / `findUiNodeJson()`.
pub fn parse_agent_ui_json(raw: &str) -> Result<Vec<UiNode>, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let arr = val.as_array().ok_or("expected JSON array")?;
    let mut nodes = Vec::with_capacity(arr.len());
    for item in arr {
        let b = item.get("bounds").and_then(Value::as_array);
        let bounds = b.and_then(|coords| {
            if coords.len() == 4 {
                Some(Rect {
                    left: coords[0].as_i64()? as i32,
                    top: coords[1].as_i64()? as i32,
                    right: coords[2].as_i64()? as i32,
                    bottom: coords[3].as_i64()? as i32,
                })
            } else {
                None
            }
        });
        nodes.push(UiNode {
            resource_id: item.get("id").and_then(Value::as_str).unwrap_or("").to_owned(),
            text: item.get("text").and_then(Value::as_str).unwrap_or("").to_owned(),
            content_desc: item.get("desc").and_then(Value::as_str).unwrap_or("").to_owned(),
            class_name: String::new(),
            clickable: item.get("clickable").and_then(Value::as_bool).unwrap_or(false),
            enabled: true,
            bounds,
        });
    }
    Ok(nodes)
}

fn user_home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .or_else(|| if cfg!(windows) { std::env::var_os("USERPROFILE") } else { None })
        .unwrap_or_else(|| ".".into())
        .into()
}

fn find_agent_artifact(rel_target: &str, file_name: &str) -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("android").join(file_name));
        candidates.push(dir.join("../../android").join(file_name));
    }
    candidates.push(user_home_dir().join(".config/box-remote").join(file_name));
    candidates.push(Path::new(rel_target).to_path_buf());
    candidates.push(Path::new("../..").join(rel_target));
    candidates.into_iter().find(|p| p.exists())
}

fn push_if_needed(adb: &AdbClient, serial: &str, local: &Path, remote: &str, mode: u32) -> Result<(), String> {
    let data = fs::read(local).map_err(|e| format!("read {}: {e}", local.display()))?;
    if let Ok(Some((_m, size, _mt))) = adb.sync_stat(serial, remote)
        && size as usize == data.len()
    {
        return Ok(());
    }
    adb.sync_send(serial, remote, mode, 1_700_000_000, &data)
        .map_err(|e| format!("sync_send {remote}: {e}"))
}

fn allocate_forward_port(forwards: &[box_adb::ForwardEntry]) -> Result<u16, String> {
    let used_27183 = forwards.iter().any(|f| f.local == "tcp:27183");
    if !used_27183 {
        return Ok(27183);
    }
    let sock = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = sock.local_addr().map_err(|e| e.to_string())?.port();
    Ok(port)
}

impl RemoteSessionPool {
    fn ensure_connected(&mut self, adb_addr: &str, serial_opt: Option<&str>) -> Result<String, String> {
        let adb = AdbClient::new(adb_addr).map_err(|e| e.to_string())?;
        let devices = adb.list_devices().map_err(|e| e.to_string())?;
        let aliases = load_aliases_checked(&default_alias_path()).map_err(|e| e.to_string())?;
        let serial = resolve_target(&devices, &aliases, serial_opt).map_err(|e| e.to_string())?;

        if let Some(agent) = box_device_client::agent::embedded() {
            let (client, lease) = agent.connect_control(&adb, &serial)?;
            self.sessions.insert(serial.clone(), CachedSession {
                port: lease.port,
                owned_forward: false,
                client,
                _lease: Some(lease),
            });
            return Ok(serial);
        }

        let forwards = adb.list_forwards().unwrap_or_default();
        if let Some(existing) = forwards
            .iter()
            .find(|f| f.serial == serial && f.remote == "localabstract:pixel5_remote_ctrl")
            && let Some(port_str) = existing.local.strip_prefix("tcp:")
            && let Ok(port) = port_str.parse::<u16>()
            && let Ok(mut c) = RemoteClient::connect(("127.0.0.1", port))
            && c.ping(1).is_ok()
        {
            self.sessions.insert(
                serial.clone(),
                CachedSession {
                    port,
                    owned_forward: false,
                    client: c,
                    _lease: None,
                },
            );
            return Ok(serial);
        }

        let port = allocate_forward_port(&forwards)?;
        let local_spec = format!("tcp:{port}");
        adb.forward(&serial, &local_spec, "localabstract:pixel5_remote_ctrl")
            .map_err(|e| e.to_string())?;

        if let Ok(mut c) = RemoteClient::connect(("127.0.0.1", port))
            && c.ping(1).is_ok()
        {
            self.sessions.insert(
                serial.clone(),
                CachedSession {
                    port,
                    owned_forward: true,
                    client: c,
                    _lease: None,
                },
            );
            return Ok(serial);
        }

        let dex_path = find_agent_artifact("target/android-shim/classes.dex", "classes.dex")
            .ok_or("classes.dex not found")?;
        let so_path = find_agent_artifact(
            "target/aarch64-linux-android/release/libbox_device_agent.so",
            "libbox_device_agent.so",
        )
        .ok_or("libbox_device_agent.so not found")?;

        push_if_needed(&adb, &serial, &dex_path, "/data/local/tmp/classes.dex", 0o644)?;
        push_if_needed(&adb, &serial, &so_path, "/data/local/tmp/libbox_device_agent.so", 0o755)?;

        let server_running = adb
            .shell(&serial, "pgrep -f '[c]om.bizbox.boxagent.Server' || true")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if !server_running {
            let adb_bg = adb.clone();
            let serial_bg = serial.clone();
            thread::spawn(move || {
                let _ = adb_bg.shell_long_lived(
                    &serial_bg,
                    "CLASSPATH=/data/local/tmp/classes.dex app_process / com.bizbox.boxagent.Server /data/local/tmp/libbox_device_agent.so pixel5_remote_ctrl '' '' 1280",
                );
            });
        }

        for _ in 0..35 {
            if let Ok(mut c) = RemoteClient::connect(("127.0.0.1", port))
                && c.ping(1).is_ok()
            {
                self.sessions.insert(
                    serial.clone(),
                    CachedSession {
                        port,
                        owned_forward: true,
                        client: c,
                        _lease: None,
                    },
                );
                return Ok(serial);
            }
            thread::sleep(Duration::from_millis(120));
        }
        let _ = adb.kill_forward(&serial, &local_spec);
        Err(format!("timed out starting box-device-agent on {serial}"))
    }

    pub fn with_remote<T>(
        &mut self,
        adb_addr: &str,
        serial_opt: Option<&str>,
        f: impl Fn(&mut RemoteClient) -> Result<T, String>,
    ) -> Result<(String, T), String> {
        let candidate_key: Option<String> = match serial_opt {
            Some(s) if self.sessions.contains_key(s) => Some(s.to_owned()),
            Some(alias) => load_aliases_checked(&default_alias_path())
                .ok()
                .and_then(|map| map.get(alias).cloned())
                .filter(|resolved| self.sessions.contains_key(resolved)),
            None if self.sessions.len() == 1 => self.sessions.keys().next().cloned(),
            None => None,
        };
        if let Some(s) = candidate_key
            && let Some(sess) = self.sessions.get_mut(&s)
        {
            match f(&mut sess.client) {
                Ok(v) => return Ok((s, v)),
                Err(_) => {
                    if let Some(old) = self.sessions.remove(&s)
                        && old.owned_forward
                        && let Ok(adb) = AdbClient::new(adb_addr)
                    {
                        let _ = adb.kill_forward(&s, &format!("tcp:{}", old.port));
                    }
                }
            }
        }
        let serial = self.ensure_connected(adb_addr, serial_opt)?;
        let sess = self
            .sessions
            .get_mut(&serial)
            .ok_or_else(|| format!("missing cached session for {serial}"))?;
        let val = f(&mut sess.client)?;
        Ok((serial, val))
    }
}

fn with_cached_remote<T>(
    serial_opt: Option<&str>,
    f: impl Fn(&mut RemoteClient) -> Result<T, String>,
) -> Result<T, String> {
    with_cached_remote_with_serial(serial_opt, f).map(|(_, v)| v)
}

fn with_cached_remote_with_serial<T>(
    serial_opt: Option<&str>,
    f: impl Fn(&mut RemoteClient) -> Result<T, String>,
) -> Result<(String, T), String> {
    if std::env::var_os("BOX_REMOTE_ADB_ONLY").is_some() {
        return Err("ADB-only session".into());
    }
    let mut guard = REMOTE_POOL.lock().map_err(|_| "lock poisoned".to_owned())?;
    let pool = guard.get_or_insert_with(RemoteSessionPool::default);
    pool.with_remote(DEFAULT_ADB_ADDR, serial_opt, f)
}

/// Fall back only if an agent was unavailable before the operation started.
fn with_agent_action<T>(
    serial: &str,
    f: impl FnOnce(&mut RemoteClient) -> Result<T, box_device_client::RemoteError>,
) -> Result<Option<T>, String> {
    if std::env::var_os("BOX_REMOTE_ADB_ONLY").is_some() {
        return Ok(None);
    }
    let mut guard = REMOTE_POOL.lock().map_err(|_| "lock poisoned")?;
    let pool = guard.get_or_insert_with(RemoteSessionPool::default);
    if let Some(session) = pool.sessions.get_mut(serial)
        && session.client.ping(1).is_ok()
    {
        return f(&mut session.client).map(Some).map_err(|e| format!("{e:?}"));
    }
    if let Some(old) = pool.sessions.remove(serial)
        && old.owned_forward
        && let Ok(adb) = AdbClient::connect_default()
    {
        let _ = adb.kill_forward(serial, &format!("tcp:{}", old.port));
    }
    if pool.ensure_connected(DEFAULT_ADB_ADDR, Some(serial)).is_err() {
        return Ok(None);
    }
    let session = pool.sessions.get_mut(serial).ok_or("missing agent session")?;
    f(&mut session.client).map(Some).map_err(|e| format!("{e:?}"))
}

const KEYCODE_A: i32 = 29;
const KEYCODE_DEL: i32 = 67;
const META_CTRL_ON: i32 = 0x1000;

/// Send UTF-8 text via `SetClipboard` (bypassing IME/Gboard Telex), optionally clearing the focused field first.
pub fn send_text_via_remote(
    r: &mut RemoteClient,
    text: &str,
    paste: bool,
    clear_first: bool,
) -> Result<(), String> {
    send_text_action(r, text, paste, clear_first).map_err(|e| format!("{e:?}"))
}

fn send_text_action(
    r: &mut RemoteClient, text: &str, paste: bool, clear_first: bool,
) -> Result<(), box_device_client::RemoteError> {
    if clear_first {
        r.send_pipelined(&ControlMsg::InjectKeyMeta {
            keycode: KEYCODE_A,
            metastate: META_CTRL_ON,
        })?;
        r.send_pipelined(&ControlMsg::InjectKeyFast { keycode: KEYCODE_DEL })?;
        r.flush()?;
    }
    r.set_clipboard(text, paste)
}

fn parse_key_metastate(args: &Value) -> Result<i32, String> {
    let mut meta = match args.get("metastate") {
        None => 0,
        Some(value) => value.as_i64().and_then(|n| i32::try_from(n).ok())
            .filter(|n| *n >= 0).ok_or("invalid metastate")?,
    };
    if let Some(arr) = args.get("modifiers").and_then(Value::as_array) {
        for m in arr {
            let s = m.as_str().ok_or("modifier must be string")?;
            meta |= match s.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => META_CTRL_ON,
                "shift" => 0x0001,
                "alt" => 0x0002,
                "meta" | "super" => 0x10000,
                other => return Err(format!("unsupported modifier: {other}")),
            };
        }
    }
    Ok(meta)
}

fn adb_key_command(key: i32, meta: i32) -> Result<String, String> {
    if meta == 0 {
        return Ok(format!("input keyevent {key}"));
    }
    let groups = [(0x7000, 0x2000, 0x4000, 113, 114), (0x00c1, 0x0040, 0x0080, 59, 60),
        (0x0032, 0x0010, 0x0020, 57, 58), (0x70000, 0x20000, 0x40000, 117, 118)];
    let mut command = "input keycombination".to_owned();
    let mut remaining = meta;
    for (mask, left, right, left_key, right_key) in groups {
        if meta & mask == 0 {
            continue;
        }
        if meta & left != 0 || meta & right == 0 {
            command.push_str(&format!(" {left_key}"));
        }
        if meta & right != 0 {
            command.push_str(&format!(" {right_key}"));
        }
        remaining &= !mask;
    }
    if remaining != 0 {
        return Err("ADB fallback does not support the requested metastate".into());
    }
    command.push_str(&format!(" {key}"));
    Ok(command)
}

fn integer_arg(args: &Value, key: &str) -> Result<i32, String> {
    args.get(key).and_then(Value::as_i64).and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| format!("missing or invalid {key}"))
}

fn gesture_duration(args: &Value, default: u64) -> Result<u64, String> {
    match args.get("duration_ms") {
        None => Ok(default),
        Some(value) => value.as_u64().filter(|n| (1..=10_000).contains(n))
            .ok_or_else(|| "duration_ms must be between 1 and 10000".to_owned()),
    }
}

fn screen_size(adb: &AdbClient, serial: &str) -> Result<(i32, i32), String> {
    let size = operations::checked_shell(adb, serial, "wm size")?;
    let (mut w, mut h) = size.lines().rev().find_map(|line| {
        let (w, h) = line.split_once("size: ")?.1.split_once('x')?;
        Some((w.trim().parse::<i32>().ok()?, h.trim().parse::<i32>().ok()?))
    }).filter(|&(w, h)| (1..=u16::MAX as i32).contains(&w) && (1..=u16::MAX as i32).contains(&h))
        .ok_or("Android screen dimensions unavailable")?;
    let input = operations::checked_shell(adb, serial, "dumpsys input")?;
    let rotation = input.lines().find_map(|line| {
        line.trim().strip_prefix("SurfaceOrientation:")?.trim().parse::<u8>().ok()
    }).or_else(|| {
        input.lines().filter(|line| line.contains("displayId=0,")).find_map(|line| {
            line.split_once("orientation=")?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
        })
    });
    if matches!(rotation, Some(1 | 3)) {
        std::mem::swap(&mut w, &mut h);
    }
    Ok((w, h))
}

fn run_gesture(adb: &AdbClient, serial: &str, from: (i32, i32), to: (i32, i32), ms: u64)
    -> Result<&'static str, String>
{
    if [from.0, from.1, to.0, to.1].into_iter().any(|x| x < 0) {
        return Err("gesture coordinates must be nonnegative".into());
    }
    if with_agent_action(serial, |remote| remote.timed_swipe(from, to, Duration::from_millis(ms)))?.is_some() {
        Ok("fast_socket")
    } else {
        operations::checked_shell(adb, serial, &format!("input swipe {} {} {} {} {ms}", from.0, from.1, to.0, to.1))?;
        Ok("adb")
    }
}

fn general_shell_disabled() -> bool {
    std::env::var_os("BOX_REMOTE_READ_ONLY_SHELL").is_some()
}

fn snapshot_nodes(nodes: Vec<box_device_proto::UiNodeBin>) -> Vec<Value> {
    nodes
        .into_iter()
        .filter(|node| node.clickable || !node.text.is_empty() || !node.desc.is_empty())
        .map(|node| {
            let [left, top, right, bottom] = node.bounds;
            json!({
                "id": node.id, "text": node.text, "desc": node.desc, "clickable": node.clickable,
                "center": Rect { left, top, right, bottom }.center(),
            })
        })
        .collect()
}

fn validate_no_shell_meta(s: &str, field: &str) -> Result<(), String> {
    if s.chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '>' | '<' | '$' | '`' | '\n' | '\r' | '\0'))
    {
        return Err(format!("unsafe shell characters in '{field}'"));
    }
    Ok(())
}

fn validate_intent_data(s: &str) -> Result<(), String> {
    if s.chars()
        .any(|c| matches!(c, ';' | '|' | '>' | '<' | '`' | '\n' | '\r' | '\0'))
    {
        return Err("unsafe shell characters in 'data'".to_owned());
    }
    Ok(())
}

fn validate_component_name(comp: &str) -> Result<(), String> {
    let Some((pkg, cls)) = comp.split_once('/') else {
        return Err(format!("invalid component '{comp}'; expected <package>/<class>"));
    };
    validate_package_name(pkg)?;
    let valid_cls = !cls.is_empty()
        && !cls.contains("..")
        && cls
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'$'));
    if !valid_cls {
        return Err(format!("invalid component class in '{comp}'"));
    }
    Ok(())
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn build_intent_cmd(args: &Value) -> Result<String, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("android.intent.action.VIEW");
    if !matches!(
        action,
        "android.intent.action.VIEW" | "android.intent.action.MAIN" | "android.intent.action.SEND"
    ) {
        return Err(format!("disallowed intent action: {action}"));
    }
    let mut cmd = format!("am start -W -a {}", sh_quote(action));
    if let Some(data) = args.get("data").and_then(Value::as_str) {
        validate_intent_data(data)?;
        cmd.push_str(&format!(" -d {}", sh_quote(data)));
    }
    if let Some(comp) = args.get("component").and_then(Value::as_str) {
        validate_component_name(comp)?;
        cmd.push_str(&format!(" -n {}", sh_quote(comp)));
    }
    if let Some(extras) = args.get("extras") {
        for (key, value) in extras.as_object().ok_or("extras must be an object")? {
            validate_no_shell_meta(key, "extra name")?;
            if key.is_empty() {
                return Err("extra name cannot be empty".into());
            }
            let (flag, value) = match value {
                Value::Bool(value) => ("--ez", value.to_string()),
                Value::String(value) if !value.contains('\0') => ("--es", sh_quote(value)),
                Value::Number(value) => {
                    if let Some(n) = value.as_i64() {
                        (if i32::try_from(n).is_ok() { "--ei" } else { "--el" }, n.to_string())
                    } else {
                        let n = value.as_f64().ok_or("invalid numeric extra")? as f32;
                        if !n.is_finite() || !value.is_f64() {
                            return Err("numeric extra is out of range".into());
                        }
                        ("--ef", n.to_string())
                    }
                }
                _ => return Err("extras support strings, numbers and booleans".into()),
            };
            cmd.push_str(&format!(" {flag} {} {value}", sh_quote(key)));
        }
    }
    if let Some(pkg) = args.get("package").and_then(Value::as_str) {
        validate_package_name(pkg)?;
        cmd.push_str(&format!(" {}", sh_quote(pkg)));
    }
    Ok(cmd)
}

pub fn validate_readonly_shell(cmd: &str) -> Result<String, String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err("empty command".to_owned());
    }
    validate_no_shell_meta(trimmed, "cmd")?;
    let args = shlex::split(trimmed).ok_or("invalid shell arguments")?;
    let tokens: Vec<&str> = args.iter().map(String::as_str).collect();
    let allowed = match tokens.as_slice() {
        ["wm", "size" | "density"]
        | ["getprop"]
        | ["getprop", _]
        | ["uname", ..]
        | ["dumpsys", "account"]
        | ["dumpsys", "window"]
        | ["dumpsys", "window", "displays" | "windows" | "policy" | "tokens" | "animator" | "lastanr"]
        | ["pm", "list", "packages", ..]
        | ["settings", "get", "global" | "secure" | "system", _]
        | ["pidof", _] => true,
        ["pgrep", arg] => !arg.starts_with('-'),
        ["content", "query", "--uri", uri] => uri.starts_with("content://"),
        _ => false,
    };
    if !allowed || args.iter().any(|token| token.contains('\0')) {
        return Err("command not in read-only whitelist".into());
    }
    Ok(args.iter().map(|arg| {
        if !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b)) {
            arg.clone()
        } else {
            sh_quote(arg)
        }
    }).collect::<Vec<_>>().join(" "))
}

pub fn validate_package_name(pkg: &str) -> Result<&str, String> {
    if pkg.is_empty()
        || !pkg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
    {
        return Err(format!("invalid Android package name: {pkg}"));
    }
    Ok(pkg)
}

pub fn validate_push_remote_path(path: &str) -> Result<&str, String> {
    if !(path.starts_with("/sdcard/") || path.starts_with("/data/local/tmp/"))
        || path.contains("..")
    {
        return Err(format!(
            "remote_path must be under /sdcard/ or /data/local/tmp/: {path}"
        ));
    }
    Ok(path)
}

fn tool_definitions() -> Value {
    let mut tools = json!([
        {
            "name": "box_device_status",
            "description": "Get connected Android device status (serial, model, Android version, Wi-Fi IP).",
            "inputSchema": {
                "type": "object",
                "properties": { "serial": { "type": "string" } }
            }
        },
        {
            "name": "box_device_apps",
            "description": "List installed third-party packages on the Android device.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_device_launch",
            "description": "Launch an Android app by package name.",
            "inputSchema": {
                "type": "object",
                "required": ["package"],
                "properties": {
                    "package": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_ui_snapshot",
            "description": "Snapshot the active window, optionally refreshing the Android cache.",
            "inputSchema": {
                "type": "object",
                "properties": { "serial": { "type": "string" }, "refresh": { "type": "boolean", "default": false } }
            }
        },
        {
            "name": "box_ui_find",
            "description": "Early-exit search for a UI node on-device via UiAutomation (~7ms).",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_ui_tap",
            "description": "Tap a UI element by selector (id_suffix, text_contains, desc_contains) or explicit (x, y) via fast pipelined touch.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id_suffix": { "type": "string" },
                    "text_contains": { "type": "string" },
                    "desc_contains": { "type": "string" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_key",
            "description": "Send an Android keycode (4=Back, 3=Home, 66=Enter, 67=Del) with optional modifiers (ctrl, shift, alt, meta).",
            "inputSchema": {
                "type": "object",
                "required": ["keycode"],
                "properties": {
                    "keycode": { "type": "integer" },
                    "modifiers": { "type": "array", "items": { "type": "string", "enum": ["ctrl", "shift", "alt", "meta"] } },
                    "metastate": { "type": "integer" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_text",
            "description": "Type/paste UTF-8 text (Vietnamese, English, mixed, emoji) via clipboard without Gboard Telex distortion.",
            "inputSchema": {
                "type": "object",
                "required": ["text"],
                "properties": {
                    "text": { "type": "string" },
                    "paste": { "type": "boolean", "default": true },
                    "clear_first": { "type": "boolean", "default": false },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_swipe",
            "description": "Swipe by direction (up, down, left, right) or exact coordinates (from: {x,y}, to: {x,y}, duration_ms).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "from": { "type": "object", "required": ["x", "y"], "properties": { "x": { "type": "integer" }, "y": { "type": "integer" } } },
                    "to": { "type": "object", "required": ["x", "y"], "properties": { "x": { "type": "integer" }, "y": { "type": "integer" } } },
                    "duration_ms": { "type": "integer", "default": 300 },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_long_press",
            "description": "Long-press at exact (x, y) coordinates for duration_ms (default 600ms).",
            "inputSchema": {
                "type": "object",
                "required": ["x", "y"],
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "duration_ms": { "type": "integer", "default": 600 },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_screenshot",
            "description": "Capture an on-demand screenshot (GetFrame fast socket or screencap fallback) and write to save_path. max_size defaults to 0 (native 1:1 pixels); pass e.g. 720 for a smaller fast preview.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "save_path": { "type": "string" },
                    "max_size": { "type": "integer", "default": 0 },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_fs_list",
            "description": "List files and directories on the Android device via sync:LIST.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_fs_pull",
            "description": "Download a file from the Android device to local save_path via sync:RECV.",
            "inputSchema": {
                "type": "object",
                "required": ["remote_path", "save_path"],
                "properties": {
                    "remote_path": { "type": "string" },
                    "save_path": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_shell",
            "description": "Execute a shell command via persistent device-agent socket (in-RAM getprop + persistent sh).",
            "inputSchema": {
                "type": "object",
                "required": ["cmd"],
                "properties": {
                    "cmd": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_shell_ro",
            "description": "Execute a whitelisted read-only shell command (getprop, dumpsys account/window, pm list packages, wm size/density, settings get, content query).",
            "inputSchema": {
                "type": "object",
                "required": ["cmd"],
                "properties": {
                    "cmd": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_intent",
            "description": "Launch an Android VIEW/MAIN/SEND intent or deep link safely.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "default": "android.intent.action.VIEW" },
                    "data": { "type": "string" },
                    "extras": { "type": "object", "additionalProperties": { "type": ["string", "number", "boolean"] } },
                    "package": { "type": "string" },
                    "component": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_device_force_stop",
            "description": "Force-stop an Android app package (optionally clear app data).",
            "inputSchema": {
                "type": "object",
                "required": ["package"],
                "properties": {
                    "package": { "type": "string" },
                    "clear_data": { "type": "boolean", "default": false },
                    "confirm": { "type": "boolean", "default": false },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_screen",
            "description": "Control screen power/wake state (on, off, wake), stay_awake, and swipe-to-unlock.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "state": { "type": "string", "enum": ["on", "off", "wake"] },
                    "stay_awake": { "type": "boolean" },
                    "unlock": { "type": "boolean", "default": false },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_fs_push",
            "description": "Upload a local file to /sdcard/ or /data/local/tmp/ on the device via sync:SEND.",
            "inputSchema": {
                "type": "object",
                "required": ["local_path", "remote_path"],
                "properties": {
                    "local_path": { "type": "string" },
                    "remote_path": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_clipboard",
            "description": "Read (get=true) or write (set=...) the Android device clipboard via IClipboard.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "get": { "type": "boolean", "default": false },
                    "set": { "type": "string" },
                    "paste": { "type": "boolean", "default": false },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_device_list",
            "description": "List connected Android devices with serial, alias, model, state, and transport (usb/wifi).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "box_device_pair",
            "description": "Pair with an Android 11+ device over Wireless Debugging (host:pair).",
            "inputSchema": {
                "type": "object",
                "required": ["addr", "pairing_code"],
                "properties": {
                    "addr": { "type": "string" },
                    "pairing_code": { "type": "string" }
                }
            }
        },
        {
            "name": "box_device_connect",
            "description": "Connect to a networked ADB device over Wi-Fi (host:connect).",
            "inputSchema": {
                "type": "object",
                "required": ["addr"],
                "properties": { "addr": { "type": "string" } }
            }
        },
        {
            "name": "box_device_disconnect",
            "description": "Disconnect a networked ADB Wi-Fi device (host:disconnect).",
            "inputSchema": {
                "type": "object",
                "required": ["addr"],
                "properties": { "addr": { "type": "string" } }
            }
        },
        {
            "name": "box_app_install",
            "description": "Install or update an APK on the device (keeps app data by default).",
            "inputSchema": {
                "type": "object",
                "required": ["local_path"],
                "properties": {
                    "local_path": { "type": "string" },
                    "keep_data": { "type": "boolean", "default": true },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_app_uninstall",
            "description": "Uninstall an app package on the device (requires confirm=true).",
            "inputSchema": {
                "type": "object",
                "required": ["package"],
                "properties": {
                    "package": { "type": "string" },
                    "keep_data": { "type": "boolean", "default": false },
                    "confirm": { "type": "boolean", "default": false },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_logcat",
            "description": "Read bounded logcat lines from the device and cleanly close the stream.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": { "type": "string" },
                    "lines": { "type": "integer", "default": 50 },
                    "timeout_ms": { "type": "integer", "default": 400 },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_reverse_list",
            "description": "List active ADB reverse port mappings on the device.",
            "inputSchema": {
                "type": "object",
                "properties": { "serial": { "type": "string" } }
            }
        },
        {
            "name": "box_reverse_add",
            "description": "Create an ADB reverse port mapping from device remote spec to host local spec.",
            "inputSchema": {
                "type": "object",
                "required": ["remote", "local"],
                "properties": {
                    "remote": { "type": "string" },
                    "local": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        },
        {
            "name": "box_reverse_remove",
            "description": "Remove an ADB reverse port mapping on the device.",
            "inputSchema": {
                "type": "object",
                "required": ["remote"],
                "properties": {
                    "remote": { "type": "string" },
                    "serial": { "type": "string" }
                }
            }
        }
    ]);
    if general_shell_disabled() {
        tools
            .as_array_mut()
            .unwrap()
            .retain(|tool| tool["name"] != "box_shell" && tool["name"] != "box_reverse_add");
    }
    tools
}

fn call_tool(name: &str, args: &Value) -> Result<Value, String> {
    let serial_opt = args.get("serial").and_then(Value::as_str);

    match name {
        "box_device_status" => {
            let parse_wifi_ip = |wlan: &str| -> Option<String> {
                wlan.lines().find_map(|line| {
                    let after = line.trim().strip_prefix("inet ")?;
                    let cidr = after.split_whitespace().next()?;
                    Some(cidr.split('/').next()?.to_owned())
                })
            };
            match with_cached_remote_with_serial(serial_opt, |r| {
                let m = r.exec_shell("getprop ro.product.model").map_err(|e| format!("{e:?}"))?;
                let d = r.exec_shell("getprop ro.product.device").map_err(|e| format!("{e:?}"))?;
                let v = r.exec_shell("getprop ro.build.version.release").map_err(|e| format!("{e:?}"))?;
                let wlan = r.exec_shell("ip -f inet addr show wlan0").unwrap_or_default();
                Ok((m, d, v, wlan))
            }) {
                Ok((serial, (model, device, release, wlan))) => {
                    return Ok(json!({
                        "serial": serial,
                        "model": model.trim(),
                        "device": device.trim(),
                        "android_version": release.trim(),
                        "wifi_ip": parse_wifi_ip(&wlan),
                        "transport": "fast_socket",
                    }));
                }
                Err(e)
                    if e.contains("offline")
                        || e.contains("not found")
                        || e.contains("unauthorized")
                        || e.contains("multiple devices")
                        || e.contains("duplicate device alias") =>
                {
                    return Err(e);
                }
                Err(_) => {}
            }
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let model = client.shell(&serial, "getprop ro.product.model").map_err(|e| e.to_string())?;
            let device = client.shell(&serial, "getprop ro.product.device").map_err(|e| e.to_string())?;
            let release = client.shell(&serial, "getprop ro.build.version.release").map_err(|e| e.to_string())?;
            let wlan = client.shell(&serial, "ip -f inet addr show wlan0").unwrap_or_default();
            Ok(json!({
                "serial": serial,
                "model": model.trim(),
                "device": device.trim(),
                "android_version": release.trim(),
                "wifi_ip": parse_wifi_ip(&wlan),
                "transport": "adb",
            }))
        }
        "box_device_apps" => {
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let filter = args.get("filter").and_then(Value::as_str);
            let apps: Vec<String> = client
                .list_apps(&serial)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|p| filter.is_none_or(|f| p.contains(f)))
                .collect();
            Ok(json!({ "serial": serial, "packages": apps }))
        }
        "box_device_launch" => {
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let pkg = args.get("package").and_then(Value::as_str).ok_or("missing 'package'")?;
            validate_package_name(pkg)?;
            let serial = pick_serial(&client, serial_opt)?;
            let out = client.launch_app(&serial, pkg).map_err(|e| e.to_string())?;
            let trimmed = out.trim();
            if trimmed.contains("No activities found") || trimmed.contains("monkey aborted") {
                return Err(format!("failed to launch {pkg}: {trimmed}"));
            }
            Ok(json!({ "launched": pkg, "output": trimmed }))
        }
        "box_ui_snapshot" => {
            let refresh = args.get("refresh").and_then(Value::as_bool).unwrap_or(false);
            let snapshot = with_cached_remote(serial_opt, |r| r.get_ui_snapshot(refresh).map_err(|e| format!("{e:?}")));
            let (nodes, active_package, transport, refresh_applied) = match snapshot {
                Ok(snapshot) => (snapshot_nodes(snapshot.nodes), snapshot.active_package, "fast_socket", refresh),
                Err(_) => {
                    match with_cached_remote(serial_opt, |r| r.get_ui_tree_bin().map_err(|e| format!("{e:?}"))) {
                        Ok(nodes) => (snapshot_nodes(nodes), None, "legacy_socket", false),
                        Err(_) => {
                            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
                            let serial = pick_serial(&client, serial_opt)?;
                            let nodes = dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;
                            let nodes = nodes.into_iter().filter(|n| n.clickable || !n.text.is_empty() || !n.content_desc.is_empty())
                                .map(|n| json!({
                                    "id": n.resource_id, "text": n.text, "desc": n.content_desc, "clickable": n.clickable,
                                    "center": n.bounds.map(Rect::center),
                                })).collect();
                            (nodes, None, "adb", refresh)
                        }
                    }
                }
            };
            Ok(json!({ "nodes": nodes, "active_package": active_package, "transport": transport,
                "refresh_applied": refresh_applied }))
        }
        "box_ui_find" => {
            let query = args.get("query").and_then(Value::as_str).ok_or("missing 'query'")?;
            let nodes = with_cached_remote(serial_opt, |r| {
                let raw = r.find_ui_node(query).map_err(|e| format!("{e:?}"))?;
                parse_agent_ui_json(&raw)
            })?;
            let out: Vec<Value> = nodes
                .into_iter()
                .map(|n| json!({
                    "id": n.resource_id,
                    "text": n.text,
                    "desc": n.content_desc,
                    "clickable": n.clickable,
                    "center": n.bounds.map(|b| b.center()),
                }))
                .collect();
            Ok(json!({ "matches": out }))
        }
        "box_ui_tap" => {
            static TAP_SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let seed = TAP_SEED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (tx, ty) = if let (Some(x), Some(y)) = (
                args.get("x").and_then(Value::as_i64),
                args.get("y").and_then(Value::as_i64),
            ) {
                let x = i32::try_from(x).ok().filter(|&v| v >= 0).ok_or("invalid 'x' coordinate")?;
                let y = i32::try_from(y).ok().filter(|&v| v >= 0).ok_or("invalid 'y' coordinate")?;
                (x, y)
            } else {
                let (pred_query, pred) = if let Some(id) = args.get("id_suffix").and_then(Value::as_str) {
                    (id, By::IdSuffix(id))
                } else if let Some(t) = args.get("text_contains").and_then(Value::as_str) {
                    (t, By::TextContains(t))
                } else if let Some(d) = args.get("desc_contains").and_then(Value::as_str) {
                    (d, By::DescContains(d))
                } else {
                    return Err("provide (x,y) or one of id_suffix/text_contains/desc_contains".to_owned());
                };
                let fast_hit = with_cached_remote(serial_opt, |r| {
                    let raw = r.find_ui_node(pred_query).map_err(|e| format!("{e:?}"))?;
                    let nodes = parse_agent_ui_json(&raw)?;
                    if let Some(m) = find_first(&nodes, &pred)
                        && let Some(b) = m.bounds
                    {
                        return Ok(Some(b.jittered_point(seed)));
                    }
                    let all_raw = r.get_ui_tree().map_err(|e| format!("{e:?}"))?;
                    let all_nodes = parse_agent_ui_json(&all_raw)?;
                    Ok(find_first(&all_nodes, &pred).and_then(|n| n.bounds.map(|b| b.jittered_point(seed))))
                });
                match fast_hit {
                    Ok(Some(pt)) => pt,
                    Ok(None) => return Err("element not found".to_owned()),
                    Err(_) => {
                        let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
                        let serial = pick_serial(&client, serial_opt)?;
                        let nodes = dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;
                        let found = find_first(&nodes, &pred).ok_or("element not found")?;
                        found.bounds.ok_or("element has no bounds")?.jittered_point(1)
                    }
                }
            };
            if with_cached_remote(serial_opt, |r| r.tap_fast(tx, ty).map_err(|e| format!("{e:?}"))).is_err() {
                let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
                let serial = pick_serial(&client, serial_opt)?;
                client.shell(&serial, &format!("input tap {tx} {ty}")).map_err(|e| e.to_string())?;
            }
            Ok(json!({ "tapped": [tx, ty] }))
        }
        "box_key" => {
            let key = integer_arg(args, "keycode")?;
            if key < 0 { return Err("keycode must be nonnegative".into()); }
            let meta = parse_key_metastate(args)?;
            let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&adb, serial_opt)?;
            let transport = if with_agent_action(&serial, |remote| {
                if meta == 0 {
                    remote.inject_key(key)?;
                } else {
                    remote.send_pipelined(&ControlMsg::InjectKeyMeta { keycode: key, metastate: meta })?;
                    remote.flush()?;
                    remote.ping(0)?;
                }
                Ok(())
            })?.is_some() {
                "fast_socket"
            } else {
                operations::checked_shell(&adb, &serial, &adb_key_command(key, meta)?)?;
                "adb"
            };
            Ok(json!({ "keycode": key, "metastate": meta, "serial": serial, "transport": transport }))
        }
        "box_text" => {
            let text = args.get("text").and_then(Value::as_str).ok_or("missing 'text'")?;
            let paste = args.get("paste").and_then(Value::as_bool).unwrap_or(true);
            let clear_first = args.get("clear_first").and_then(Value::as_bool).unwrap_or(false);
            let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&adb, serial_opt)?;
            with_agent_action(&serial, |r| send_text_action(r, text, paste, clear_first))?
                .ok_or("Android agent unavailable for text input")?;
            Ok(json!({
                "chars": text.chars().count(),
                "paste": paste,
                "clear_first": clear_first,
                "transport": "fast_socket"
            }))
        }
        "box_swipe" => {
            let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&adb, serial_opt)?;
            let ms = gesture_duration(args, 300)?;
            let (from, to, label) = match (args.get("from"), args.get("to")) {
                (Some(from), Some(to)) => (
                    (integer_arg(from, "x")?, integer_arg(from, "y")?),
                    (integer_arg(to, "x")?, integer_arg(to, "y")?),
                    "coords",
                ),
                (None, None) => {
                    let dir = args.get("direction").and_then(Value::as_str).ok_or("missing direction or coordinates")?;
                    let (w, h) = screen_size(&adb, &serial)?;
                    let (from, to) = match dir {
                        "up" => ((w / 2, h * 3 / 4), (w / 2, h / 4)),
                        "down" => ((w / 2, h / 4), (w / 2, h * 3 / 4)),
                        "left" => ((w * 3 / 4, h / 2), (w / 4, h / 2)),
                        "right" => ((w / 4, h / 2), (w * 3 / 4, h / 2)),
                        _ => return Err("direction must be up|down|left|right".into()),
                    };
                    (from, to, dir)
                }
                _ => return Err("both from and to are required".into()),
            };
            let transport = run_gesture(&adb, &serial, from, to, ms)?;
            Ok(json!({ "swiped": label, "from": from, "to": to, "duration_ms": ms, "transport": transport }))
        }
        "box_long_press" => {
            let point = (integer_arg(args, "x")?, integer_arg(args, "y")?);
            let ms = gesture_duration(args, 600)?;
            let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&adb, serial_opt)?;
            let transport = run_gesture(&adb, &serial, point, point, ms)?;
            Ok(json!({ "long_pressed": point, "duration_ms": ms, "transport": transport }))
        }
        "box_screenshot" => {
            let default_path = std::env::temp_dir().join("box-screenshot.jpg");
            let path_buf = args
                .get("save_path")
                .and_then(Value::as_str)
                .map(std::path::PathBuf::from)
                .unwrap_or(default_path);
            let path = path_buf.as_path();
            let max_size = match args.get("max_size") {
                None => 0,
                Some(value) => value.as_u64().and_then(|n| u16::try_from(n).ok()).ok_or("invalid max_size")?,
            };
            let format = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
                FrameFormat::Png
            } else {
                FrameFormat::Jpeg
            };
            if let Ok((_, _, bytes)) = with_cached_remote(serial_opt, |r| {
                r.get_frame(max_size, format, 85).map_err(|e| format!("{e:?}"))
            }) {
                return operations::screenshot_output(bytes, path, max_size, "fast_socket");
            }
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let png = operations::capture_screencap(&client, &serial)?;
            operations::screenshot_output(png, path, max_size, "screencap")
        }
        "box_fs_list" => {
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let path = args.get("path").and_then(Value::as_str).ok_or("missing 'path'")?;
            let serial = pick_serial(&client, serial_opt)?;
            let entries: Vec<Value> = client
                .sync_list(&serial, path)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|e| e.name != "." && e.name != "..")
                .map(|e| json!({ "name": e.name, "size": e.size, "mode": e.mode }))
                .collect();
            Ok(json!({ "path": path, "entries": entries }))
        }
        "box_fs_pull" => {
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let remote = args.get("remote_path").and_then(Value::as_str).ok_or("missing 'remote_path'")?;
            let local = args.get("save_path").and_then(Value::as_str).ok_or("missing 'save_path'")?;
            let serial = pick_serial(&client, serial_opt)?;
            let bytes = client.sync_recv(&serial, remote).map_err(|e| e.to_string())?;
            fs::write(local, &bytes).map_err(|e| e.to_string())?;
            Ok(json!({ "remote_path": remote, "save_path": local, "bytes": bytes.len() }))
        }
        "box_shell" => {
            if general_shell_disabled() {
                return Err("box_shell is disabled for this MCP session; use box_shell_ro".into());
            }
            let cmd = args.get("cmd").and_then(Value::as_str).ok_or("missing 'cmd'")?;
            if let Ok(out) = with_cached_remote(serial_opt, |r| {
                r.exec_shell(cmd).map_err(|e| format!("{e:?}"))
            }) {
                return Ok(json!({ "output": out, "transport": "fast_socket" }));
            }
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let res = client.shell_v2(&serial, cmd).map_err(|e| format!("unknown_status: {e}"))?;
            Ok(json!({
                "output": res.stdout_lossy(),
                "stderr": res.stderr_lossy(),
                "exit_code": res.exit_code,
                "transport": "adb_v2"
            }))
        }
        "box_shell_ro" => {
            let raw = args.get("cmd").and_then(Value::as_str).ok_or("missing 'cmd'")?;
            let cmd = validate_readonly_shell(raw)?;
            if let Ok(out) = with_cached_remote(serial_opt, |r| {
                r.exec_shell(&cmd).map_err(|e| format!("{e:?}"))
            }) {
                return Ok(json!({ "output": out, "transport": "fast_socket" }));
            }
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let res = client.shell_v2(&serial, &cmd).map_err(|e| format!("unknown_status: {e}"))?;
            Ok(json!({
                "output": res.stdout_lossy(),
                "stderr": res.stderr_lossy(),
                "exit_code": res.exit_code,
                "transport": "adb_v2"
            }))
        }
        "box_intent" => {
            let cmd = build_intent_cmd(args)?;
            let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&adb, serial_opt)?;
            let output = operations::checked_shell(&adb, &serial, &cmd)?;
            if output.lines().any(|line| line.trim_start().starts_with("Error"))
                || !output.lines().any(|line| line.trim() == "Status: ok")
            {
                return Err(format!("Android did not confirm activity launch: {}", output.trim()));
            }
            Ok(json!({ "cmd": cmd, "output": output, "serial": serial, "transport": "adb" }))
        }
        "box_device_force_stop" => {
            let package = args.get("package").and_then(Value::as_str).ok_or("missing package")?;
            let clear = args.get("clear_data").and_then(Value::as_bool).unwrap_or(false);
            let confirm = args.get("confirm").and_then(Value::as_bool).unwrap_or(false);
            let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&adb, serial_opt)?;
            operations::stop_app(&adb, &serial, package, clear, confirm)
        }
        "box_screen" => {
            let state = args.get("state").and_then(Value::as_str);
            if state.is_some_and(|state| !matches!(state, "on" | "off" | "wake")) {
                return Err("state must be on, off or wake".into());
            }
            let stay_awake = args.get("stay_awake").and_then(Value::as_bool);
            let unlock = args.get("unlock").and_then(Value::as_bool).unwrap_or(false);
            let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&adb, serial_opt)?;
            let transport = if let Some(state) = state {
                if state == "wake" || std::env::var_os("BOX_REMOTE_ADB_ONLY").is_some() {
                    operations::change_screen(&adb, &serial, state)?;
                    "adb"
                } else if let Ok(display_id) = operations::physical_display_id(&adb, &serial) {
                    let enabled = state == "on";
                    let mode = if enabled { box_device_proto::DisplayPowerMode::On } else { box_device_proto::DisplayPowerMode::Off };
                    if with_agent_action(&serial, |remote| remote.set_display_power(mode))?.is_some() {
                        operations::verify_physical_power(&adb, &serial, display_id, enabled)?;
                        "fast_socket"
                    } else {
                        operations::change_screen(&adb, &serial, state)?;
                        "adb"
                    }
                } else {
                    operations::change_screen(&adb, &serial, state)?;
                    "adb"
                }
            } else { "adb" };
            if unlock {
                // The platform only dismisses a keyguard if policy permits.
                operations::checked_shell(&adb, &serial, "wm dismiss-keyguard")?;
            }
            if let Some(enabled) = stay_awake {
                operations::set_stay_awake(&adb, &serial, enabled)?;
            }
            Ok(json!({ "serial": serial, "state": state, "stay_awake": stay_awake, "transport": transport }))
        }
        "box_fs_push" => {
            let local = args.get("local_path").and_then(Value::as_str).ok_or("missing local_path")?;
            let remote = args.get("remote_path").and_then(Value::as_str).ok_or("missing remote_path")?;
            validate_push_remote_path(remote)?;
            let data = operations::read_upload(local)?;
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            client.sync_send(&serial, remote, 0o644, 1_700_000_000, &data).map_err(|e| e.to_string())?;
            let actual = client.sync_stat(&serial, remote).map_err(|e| e.to_string())?;
            if !actual.is_some_and(|(_, size, _)| size as usize == data.len()) {
                return Err("ADB did not confirm the uploaded file size".into());
            }
            Ok(json!({ "local_path": local, "remote_path": remote, "bytes": data.len(), "serial": serial }))
        }
        "box_clipboard" => {
            let want_get = args.get("get").and_then(Value::as_bool).unwrap_or(false);
            let set_text = args.get("set").and_then(Value::as_str);
            let paste = args.get("paste").and_then(Value::as_bool).unwrap_or(false);
            if let Some(txt) = set_text {
                let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
                let serial = pick_serial(&adb, serial_opt)?;
                with_agent_action(&serial, |r| r.set_clipboard(txt, paste))?
                    .ok_or("Android agent unavailable for clipboard write")?;
                if !want_get {
                    return Ok(json!({ "set": txt.chars().count(), "paste": paste, "transport": "fast_socket" }));
                }
            }
            if !want_get {
                return Err("provide 'set' or set 'get: true' to read clipboard".to_owned());
            }
            let text = with_cached_remote(serial_opt, |r| {
                r.get_clipboard().map_err(|e| format!("{e:?}"))
            })?;
            Ok(json!({ "text": text, "transport": "fast_socket" }))
        }
        "box_device_list" => {
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let aliases = load_aliases_checked(&default_alias_path()).map_err(|e| e.to_string())?;
            let devices: Vec<Value> = client
                .list_devices()
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|d| {
                    let alias = aliases
                        .iter()
                        .find(|(_, v)| *v == &d.serial)
                        .map(|(k, _)| k.as_str());
                    json!({
                        "serial": d.serial,
                        "alias": alias,
                        "model": d.model,
                        "device": d.device,
                        "state": format!("{:?}", d.state),
                        "transport": d.transport,
                        "transport_id": d.transport_id,
                    })
                })
                .collect();
            Ok(json!({ "devices": devices }))
        }
        "box_device_pair" => {
            let addr = args.get("addr").and_then(Value::as_str).ok_or("missing 'addr'")?;
            let code = args.get("pairing_code").and_then(Value::as_str).ok_or("missing 'pairing_code'")?;
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let out = client.pair(addr, code).map_err(|e| e.to_string())?;
            let trimmed = out.trim();
            if trimmed.starts_with("Failed") || trimmed.contains("error") {
                return Err(format!("pairing failed: {trimmed}"));
            }
            Ok(json!({ "addr": addr, "output": trimmed }))
        }
        "box_device_connect" => {
            let addr = args.get("addr").and_then(Value::as_str).ok_or("missing 'addr'")?;
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let out = client.connect_wireless(addr).map_err(|e| e.to_string())?;
            let trimmed = out.trim();
            if trimmed.starts_with("cannot connect") || trimmed.starts_with("failed") {
                return Err(format!("connect failed: {trimmed}"));
            }
            Ok(json!({ "addr": addr, "output": trimmed }))
        }
        "box_device_disconnect" => {
            let addr = args.get("addr").and_then(Value::as_str).ok_or("missing 'addr'")?;
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let out = client.disconnect_wireless(addr).map_err(|e| e.to_string())?;
            if let Ok(mut guard) = REMOTE_POOL.lock()
                && let Some(pool) = guard.as_mut()
                && let Some(old) = pool.sessions.remove(addr)
                && old.owned_forward
            {
                let _ = client.kill_forward(addr, &format!("tcp:{}", old.port));
            }
            Ok(json!({ "addr": addr, "output": out.trim() }))
        }
        "box_app_install" => {
            let local = args.get("local_path").and_then(Value::as_str).ok_or("missing 'local_path'")?;
            let keep_data = args.get("keep_data").and_then(Value::as_bool).unwrap_or(true);
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let res = client
                .install_apk(&serial, Path::new(local), keep_data)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "serial": serial,
                "local_path": local,
                "keep_data": keep_data,
                "output": res.stdout_lossy().trim(),
                "exit_code": res.exit_code,
            }))
        }
        "box_app_uninstall" => {
            let pkg = args.get("package").and_then(Value::as_str).ok_or("missing 'package'")?;
            validate_package_name(pkg)?;
            let keep_data = args.get("keep_data").and_then(Value::as_bool).unwrap_or(false);
            let confirm = args.get("confirm").and_then(Value::as_bool).unwrap_or(false);
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let res = client
                .uninstall_app(&serial, pkg, keep_data, confirm)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "serial": serial,
                "package": pkg,
                "output": res.stdout_lossy().trim(),
                "exit_code": res.exit_code,
            }))
        }
        "box_logcat" => {
            let filter = args.get("filter").and_then(Value::as_str);
            let max_lines = args.get("lines").and_then(Value::as_u64).unwrap_or(50).clamp(1, 500) as usize;
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let lines = client
                .recent_logcat(&serial, filter, max_lines)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "serial": serial, "lines": lines, "dropped": 0 }))
        }
        "box_reverse_list" => {
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            let revs: Vec<Value> = client
                .list_reverses(&serial)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|r| json!({ "remote": r.remote, "local": r.local }))
                .collect();
            Ok(json!({ "serial": serial, "reverses": revs }))
        }
        "box_reverse_add" => {
            if general_shell_disabled() {
                return Err("box_reverse_add is disabled when BOX_REMOTE_READ_ONLY_SHELL=1".to_owned());
            }
            let remote = args.get("remote").and_then(Value::as_str).ok_or("missing 'remote'")?;
            let local = args.get("local").and_then(Value::as_str).ok_or("missing 'local'")?;
            let valid_ep = |ep: &str| {
                !ep.is_empty()
                    && !ep
                        .bytes()
                        .any(|b| b == b';' || b == 0 || b.is_ascii_whitespace() || b.is_ascii_control())
            };
            if !valid_ep(remote) || !valid_ep(local) {
                return Err("invalid reverse endpoint specification".to_owned());
            }
            if local.starts_with("localfilesystem:") || local == "tcp:5037" {
                return Err(format!("disallowed reverse host target: {local}"));
            }
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            client.reverse(&serial, remote, local).map_err(|e| e.to_string())?;
            Ok(json!({ "serial": serial, "remote": remote, "local": local }))
        }
        "box_reverse_remove" => {
            let remote = args.get("remote").and_then(Value::as_str).ok_or("missing 'remote'")?;
            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
            let serial = pick_serial(&client, serial_opt)?;
            client.kill_reverse(&serial, remote).map_err(|e| e.to_string())?;
            Ok(json!({ "serial": serial, "removed": remote }))
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

pub fn handle_json_rpc(req: &Value) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "invalid request" }
        }));
    };
    let id = match obj.get("id") {
        Some(v) if !v.is_null() => v.clone(),
        _ => return None,
    };
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32600, "message": "invalid request: missing string 'method'" }
        }));
    };

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "box-device-mcp", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let params = obj.get("params").cloned().unwrap_or(Value::Null);
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(name, &args) {
                Ok(val) => Ok(json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val).unwrap_or_default() }]
                })),
                Err(err) => Ok(json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": err }]
                })),
            }
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    };

    match result {
        Ok(res) => Some(json!({ "jsonrpc": "2.0", "id": id, "result": res })),
        Err((code, msg)) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg }
        })),
    }
}

fn dispatch_json_payload(raw: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Array(items)) => {
            let responses: Vec<Value> = items.iter().filter_map(handle_json_rpc).collect();
            (!responses.is_empty()).then_some(Value::Array(responses))
        }
        Ok(val) => handle_json_rpc(&val),
        Err(err) => Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32700, "message": format!("parse error: {err}") }
        })),
    }
}

pub fn run_stdio() {
    if let Err(error) = ctrlc::set_handler(|| {
        operations::restore_stay_awake();
        if let Ok(mut pool) = REMOTE_POOL.lock() {
            pool.take();
        }
        std::process::exit(0);
    }) {
        eprintln!("could not register MCP shutdown handler: {error}");
    }
    let stdin = io::stdin();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut stdout = io::stdout();
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(n) = io::BufRead::read_line(&mut reader, &mut line) else {
            break;
        };
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let payload = if let Some(len_str) = trimmed
            .strip_prefix("Content-Length:")
            .or_else(|| trimmed.strip_prefix("content-length:"))
        {
            let Ok(content_len) = len_str.trim().parse::<usize>() else {
                continue;
            };
            loop {
                line.clear();
                match io::BufRead::read_line(&mut reader, &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if line.trim().is_empty() => break,
                    Ok(_) => {}
                }
            }
            if content_len > 16 * 1024 * 1024 {
                continue;
            }
            let mut buf = vec![0u8; content_len];
            if io::Read::read_exact(&mut reader, &mut buf).is_err() {
                break;
            }
            String::from_utf8_lossy(&buf).into_owned()
        } else {
            trimmed.to_owned()
        };

        if let Some(resp) = dispatch_json_payload(&payload) {
            let _ = writeln!(stdout, "{resp}");
            let _ = stdout.flush();
        }
    }
    operations::restore_stay_awake();
    if let Ok(mut pool) = REMOTE_POOL.lock() {
        pool.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn mcp_initialize_and_tools_list() {
        let init_req = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" });
        let init_resp = handle_json_rpc(&init_req).unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "box-device-mcp");

        let list_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        let list_resp = handle_json_rpc(&list_req).unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 30);
        assert!(tools.iter().any(|t| t["name"] == "box_shell"));
        assert!(tools.iter().any(|t| t["name"] == "box_text"));
        assert!(tools.iter().any(|t| t["name"] == "box_ui_find"));
        assert!(tools.iter().any(|t| t["name"] == "box_fs_list"));
        assert!(tools.iter().any(|t| t["name"] == "box_fs_pull"));
    }

    #[test]
    fn t12_01_box_text_schema_and_validation() {
        let list_req = json!({ "jsonrpc": "2.0", "id": 120, "method": "tools/list" });
        let list_resp = handle_json_rpc(&list_req).unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        let box_text = tools.iter().find(|t| t["name"] == "box_text").expect("box_text tool missing");
        assert_eq!(box_text["inputSchema"]["required"], json!(["text"]));

        let missing_req = json!({
            "jsonrpc": "2.0",
            "id": 121,
            "method": "tools/call",
            "params": { "name": "box_text", "arguments": {} }
        });
        let missing_resp = handle_json_rpc(&missing_req).unwrap();
        assert_eq!(missing_resp["result"]["isError"], true);
        assert!(missing_resp["result"]["content"][0]["text"].as_str().unwrap().contains("missing 'text'"));
    }

    fn read_mock_frame(sock: &mut std::net::TcpStream) -> ControlMsg {
        use std::io::Read;
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr).unwrap();
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut full = Vec::with_capacity(8 + len);
        full.extend_from_slice(&hdr);
        let mut body = vec![0u8; len];
        sock.read_exact(&mut body).unwrap();
        full.extend_from_slice(&body);
        ControlMsg::decode_frame(&full).unwrap()
    }

    #[test]
    fn t12_02_box_text_dispatch_set_clipboard_utf8() {
        let expected_text = "Mới bắt đầu dùng Creator Studio Bizbox!";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let msg = read_mock_frame(&mut sock);
            assert_eq!(
                msg,
                ControlMsg::SetClipboard {
                    text: expected_text.to_owned(),
                    paste: true,
                }
            );
            let pong = ControlMsg::Pong(0).encode_frame().unwrap();
            sock.write_all(&pong).unwrap();
        });

        let mut client = RemoteClient::connect(addr).unwrap();
        send_text_via_remote(&mut client, expected_text, true, false).unwrap();
        srv.join().unwrap();
    }

    #[test]
    fn t12_03_box_text_clear_first_packet_order() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            assert_eq!(
                read_mock_frame(&mut sock),
                ControlMsg::InjectKeyMeta {
                    keycode: 29,
                    metastate: 0x1000,
                }
            );
            assert_eq!(
                read_mock_frame(&mut sock),
                ControlMsg::InjectKeyFast { keycode: 67 }
            );
            assert_eq!(
                read_mock_frame(&mut sock),
                ControlMsg::SetClipboard {
                    text: "hello".to_owned(),
                    paste: true,
                }
            );
            let pong = ControlMsg::Pong(0).encode_frame().unwrap();
            sock.write_all(&pong).unwrap();
        });

        let mut client = RemoteClient::connect(addr).unwrap();
        send_text_via_remote(&mut client, "hello", true, true).unwrap();
        srv.join().unwrap();
    }

    #[test]
    fn mcp_unknown_tool_returns_is_error() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "nonexistent_tool", "arguments": {} }
        });
        let resp = handle_json_rpc(&req).unwrap();
        assert_eq!(resp["result"]["isError"], true);
    }

    #[test]
    fn t9_01_parse_agent_ui_json_and_tap_fast_mock() {
        let raw = r#"[{"id":"com.instagram.barcelona:id/create","text":"New thread","desc":"Create","clickable":true,"bounds":[843,2087,1025,2241]}]"#;
        let nodes = parse_agent_ui_json(raw).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].bounds.unwrap().center(), (934, 2164));
        assert!(parse_agent_ui_json("[]").unwrap().is_empty());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            use std::io::Read;
            for expected_tag in [0x08u8, 0x08u8, 0x01u8] {
                let mut hdr = [0u8; 8];
                sock.read_exact(&mut hdr).unwrap();
                let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                let mut body = vec![0u8; len];
                sock.read_exact(&mut body).unwrap();
                assert_eq!(body[0], expected_tag);
            }
            let pong = ControlMsg::Pong(0).encode_frame().unwrap();
            sock.write_all(&pong).unwrap();
        });

        let mut client = RemoteClient::connect(addr).unwrap();
        client.tap_fast(934, 2164).unwrap();
        srv.join().unwrap();
    }

    #[test]
    #[ignore]
    fn t9_02_and_t10_03_mcp_fast_socket_and_get_frame_on_pixel5() {
        let status_req = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "box_device_status", "arguments": {} }
        });
        let status_resp = handle_json_rpc(&status_req).unwrap();
        assert!(status_resp["result"]["content"][0]["text"].as_str().unwrap().contains("08101FDD4000BP"));

        let ui_req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "box_ui_snapshot", "arguments": {} }
        });
        let ui_resp = handle_json_rpc(&ui_req).unwrap();
        assert_ne!(ui_resp["result"]["isError"], true);

        let shot_path = "/Users/vongthai/.gemini/antigravity/brain/d8579c4f-0d88-4015-b67f-86b4ac0e40fd/scratch/t10_03_frame.jpg";
        let shot_req = json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": { "name": "box_screenshot", "arguments": { "save_path": shot_path, "max_size": 1080 } }
        });
        let shot_resp = handle_json_rpc(&shot_req).unwrap();
        let txt = shot_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(txt.contains("fast_socket"), "expected fast_socket GetFrame, got: {txt}");
        let bytes = fs::read(shot_path).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]), "expected valid JPEG header");

        // T11-04: box_fs_list & box_fs_pull
        let ls_req = json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": { "name": "box_fs_list", "arguments": { "path": "/data/local/tmp" } }
        });
        let ls_resp = handle_json_rpc(&ls_req).unwrap();
        assert!(ls_resp["result"]["content"][0]["text"].as_str().unwrap().contains("classes.dex"));

        let pulled_path = "/Users/vongthai/.gemini/antigravity/brain/d8579c4f-0d88-4015-b67f-86b4ac0e40fd/scratch/t11_04_classes.dex";
        let pull_req = json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": { "name": "box_fs_pull", "arguments": { "remote_path": "/data/local/tmp/classes.dex", "save_path": pulled_path } }
        });
        let pull_resp = handle_json_rpc(&pull_req).unwrap();
        assert_ne!(pull_resp["result"]["isError"], true);
        let local_dex = fs::read("../../target/android-shim/classes.dex").unwrap();
        assert_eq!(fs::read(pulled_path).unwrap(), local_dex);
    }

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    struct MockDevice {
        port: u16,
        requests: Arc<AtomicUsize>,
        drop_next: Arc<AtomicBool>,
    }

    fn spawn_mock_device(model: &'static str) -> MockDevice {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(AtomicUsize::new(0));
        let drop_next = Arc::new(AtomicBool::new(false));
        let req_bg = Arc::clone(&requests);
        let drop_bg = Arc::clone(&drop_next);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut sock) = stream else { break };
                let req_c = Arc::clone(&req_bg);
                let drop_c = Arc::clone(&drop_bg);
                thread::spawn(move || {
                    loop {
                        let Ok(msg) = read_mock_frame_opt(&mut sock) else {
                            break;
                        };
                        if drop_c.swap(false, Ordering::SeqCst) {
                            break;
                        }
                        match msg {
                            ControlMsg::Ping(seq) => {
                                let _ = sock.write_all(&ControlMsg::Pong(seq).encode_frame().unwrap());
                            }
                            ControlMsg::ExecShell { .. } => {
                                req_c.fetch_add(1, Ordering::SeqCst);
                                let _ = sock.write_all(
                                    &ControlMsg::ShellOutput {
                                        output: format!("{model}\n"),
                                    }
                                    .encode_frame()
                                    .unwrap(),
                                );
                            }
                            _ => break,
                        }
                    }
                });
            }
        });
        MockDevice {
            port,
            requests,
            drop_next,
        }
    }

    fn read_mock_frame_opt(sock: &mut std::net::TcpStream) -> io::Result<ControlMsg> {
        use std::io::Read;
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr)?;
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut full = Vec::with_capacity(8 + len);
        full.extend_from_slice(&hdr);
        let mut body = vec![0u8; len];
        sock.read_exact(&mut body)?;
        full.extend_from_slice(&body);
        ControlMsg::decode_frame(&full).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{e:?}")))
    }

    struct MockAdbState {
        devices: Vec<(String, bool)>, // (serial, online)
        forwards: Vec<(String, u16, String)>, // (serial, local_port, remote)
        discovery_count: usize,
        dev_ports: BTreeMap<String, u16>,
        proxies_started: Vec<u16>,
    }

    fn spawn_mock_adb(state: Arc<Mutex<MockAdbState>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut sock) = stream else { break };
                let st = Arc::clone(&state);
                thread::spawn(move || {
                    use std::io::Read;
                    let mut len_buf = [0u8; 4];
                    if sock.read_exact(&mut len_buf).is_err() {
                        return;
                    }
                    let hex_len = usize::from_str_radix(std::str::from_utf8(&len_buf).unwrap(), 16).unwrap();
                    let mut cmd_buf = vec![0u8; hex_len];
                    if sock.read_exact(&mut cmd_buf).is_err() {
                        return;
                    }
                    let cmd = String::from_utf8_lossy(&cmd_buf).to_string();
                    let write_okay_payload = |s: &mut std::net::TcpStream, payload: &str| {
                        let _ = s.write_all(b"OKAY");
                        let _ = s.write_all(format!("{:04x}{}", payload.len(), payload).as_bytes());
                    };
                    if cmd == "host:devices-l" {
                        let mut g = st.lock().unwrap();
                        g.discovery_count += 1;
                        let body: String = g
                            .devices
                            .iter()
                            .map(|(ser, on)| {
                                format!("{ser} {} model:Mock\n", if *on { "device" } else { "offline" })
                            })
                            .collect();
                        write_okay_payload(&mut sock, &body);
                    } else if cmd == "host:list-forward" {
                        let g = st.lock().unwrap();
                        let body: String = g
                            .forwards
                            .iter()
                            .map(|(ser, lp, rem)| format!("{ser} tcp:{lp} {rem}\n"))
                            .collect();
                        write_okay_payload(&mut sock, &body);
                    } else if let Some(rest) = cmd.strip_prefix("host-serial:") {
                        if let Some((ser, sub)) = rest.split_once(":forward:") {
                            let (local, remote) = sub.split_once(';').unwrap();
                            let lport: u16 = local.strip_prefix("tcp:").unwrap().parse().unwrap();
                            let mut g = st.lock().unwrap();
                            let target_port = *g.dev_ports.get(ser).unwrap();
                            g.forwards.retain(|(_, p, _)| *p != lport);
                            g.forwards.push((ser.to_owned(), lport, remote.to_owned()));
                            if !g.proxies_started.contains(&lport) {
                                g.proxies_started.push(lport);
                                if let Ok(proxy_l) = TcpListener::bind(("127.0.0.1", lport)) {
                                    thread::spawn(move || {
                                        for inc in proxy_l.incoming() {
                                            let Ok(mut c_in) = inc else { break };
                                            let Ok(mut c_out) = std::net::TcpStream::connect(("127.0.0.1", target_port)) else { continue };
                                            let mut c_in2 = c_in.try_clone().unwrap();
                                            let mut c_out2 = c_out.try_clone().unwrap();
                                            thread::spawn(move || { let _ = io::copy(&mut c_in, &mut c_out); });
                                            thread::spawn(move || { let _ = io::copy(&mut c_out2, &mut c_in2); });
                                        }
                                    });
                                }
                            }
                            let _ = sock.write_all(b"OKAY");
                        } else if let Some((ser, sub)) = rest.split_once(":killforward:") {
                            let lport: u16 = sub.strip_prefix("tcp:").unwrap().parse().unwrap();
                            let mut g = st.lock().unwrap();
                            g.forwards.retain(|(s, p, _)| !(s == ser && *p == lport));
                            let _ = sock.write_all(b"OKAY");
                        }
                    }
                });
            }
        });
        addr
    }

    #[test]
    fn t13_01_alternating_serial_ignores_foreign_forward() {
        let dev_a = spawn_mock_device("Model-A");
        let dev_b = spawn_mock_device("Model-B");
        let mut dev_ports = BTreeMap::new();
        dev_ports.insert("SER_A".to_owned(), dev_a.port);
        dev_ports.insert("SER_B".to_owned(), dev_b.port);
        let state = Arc::new(Mutex::new(MockAdbState {
            devices: vec![("SER_A".to_owned(), true), ("SER_B".to_owned(), true)],
            forwards: vec![("SER_A".to_owned(), 27183, "localabstract:pixel5_remote_ctrl".to_owned())],
            discovery_count: 0,
            dev_ports,
            proxies_started: vec![27183],
        }));
        let adb_addr = spawn_mock_adb(Arc::clone(&state));
        let mut pool = RemoteSessionPool::default();

        let (ser, model) = pool
            .with_remote(&adb_addr, Some("SER_B"), |r| r.exec_shell("getprop ro.product.model").map_err(|e| format!("{e:?}")))
            .unwrap();
        assert_eq!(ser, "SER_B");
        assert_eq!(model.trim(), "Model-B");
        assert_eq!(dev_a.requests.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn t13_02_cache_hit_skips_adb_discovery_and_switches_a_a_b_a() {
        let dev_a = spawn_mock_device("Model-A");
        let dev_b = spawn_mock_device("Model-B");
        let mut dev_ports = BTreeMap::new();
        dev_ports.insert("SER_A".to_owned(), dev_a.port);
        dev_ports.insert("SER_B".to_owned(), dev_b.port);
        let state = Arc::new(Mutex::new(MockAdbState {
            devices: vec![("SER_A".to_owned(), true), ("SER_B".to_owned(), true)],
            forwards: vec![
                ("SER_A".to_owned(), dev_a.port, "localabstract:pixel5_remote_ctrl".to_owned()),
                ("SER_B".to_owned(), dev_b.port, "localabstract:pixel5_remote_ctrl".to_owned()),
            ],
            discovery_count: 0,
            dev_ports,
            proxies_started: vec![dev_a.port, dev_b.port],
        }));
        let adb_addr = spawn_mock_adb(Arc::clone(&state));
        let mut pool = RemoteSessionPool::default();

        // Warm A
        let (_, m1) = pool.with_remote(&adb_addr, Some("SER_A"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        let disc_after_warm_a = state.lock().unwrap().discovery_count;
        // Two cache hits on A -> 0 additional ADB discoveries
        let (_, m2) = pool.with_remote(&adb_addr, Some("SER_A"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        let (_, m3) = pool.with_remote(&adb_addr, Some("SER_A"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        assert_eq!(state.lock().unwrap().discovery_count, disc_after_warm_a);

        // Switch to B, then back to A
        let (_, mb) = pool.with_remote(&adb_addr, Some("SER_B"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        let (_, ma2) = pool.with_remote(&adb_addr, Some("SER_A"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        assert_eq!((m1.trim(), m2.trim(), m3.trim(), mb.trim(), ma2.trim()), ("Model-A", "Model-A", "Model-A", "Model-B", "Model-A"));
    }

    #[test]
    fn t13_03_reconnect_online_and_offline_preserves_other_device() {
        let dev_a = spawn_mock_device("Model-A");
        let dev_b = spawn_mock_device("Model-B");
        let mut dev_ports = BTreeMap::new();
        dev_ports.insert("SER_A".to_owned(), dev_a.port);
        dev_ports.insert("SER_B".to_owned(), dev_b.port);
        let state = Arc::new(Mutex::new(MockAdbState {
            devices: vec![("SER_A".to_owned(), true), ("SER_B".to_owned(), true)],
            forwards: vec![
                ("SER_A".to_owned(), dev_a.port, "localabstract:pixel5_remote_ctrl".to_owned()),
                ("SER_B".to_owned(), dev_b.port, "localabstract:pixel5_remote_ctrl".to_owned()),
            ],
            discovery_count: 0,
            dev_ports,
            proxies_started: vec![dev_a.port, dev_b.port],
        }));
        let adb_addr = spawn_mock_adb(Arc::clone(&state));
        let mut pool = RemoteSessionPool::default();

        // Warm A and B
        pool.with_remote(&adb_addr, Some("SER_A"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        pool.with_remote(&adb_addr, Some("SER_B"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();

        // Drop B's cached connection while B is still online -> reconnect succeeds
        dev_b.drop_next.store(true, Ordering::SeqCst);
        let (_, mb) = pool.with_remote(&adb_addr, Some("SER_B"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        assert_eq!(mb.trim(), "Model-B");

        // Drop B's cached connection AND mark B offline -> error names SER_B, A still works
        dev_b.drop_next.store(true, Ordering::SeqCst);
        state.lock().unwrap().devices[1].1 = false;
        let err = pool.with_remote(&adb_addr, Some("SER_B"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap_err();
        assert!(err.contains("SER_B"), "expected error naming SER_B, got: {err}");

        let (_, ma) = pool.with_remote(&adb_addr, Some("SER_A"), |r| r.exec_shell("m").map_err(|e| format!("{e:?}"))).unwrap();
        assert_eq!(ma.trim(), "Model-A");
    }

    #[test]
    #[ignore]
    fn t13_04_two_devices_alternating_status_on_pixel5_and_zfold3() {
        for (ser, expected_model) in [("08101FDD4000BP", "Pixel 5"), ("RFCRA0MGGGT", "SM-F926B")] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 1304,
                "method": "tools/call",
                "params": { "name": "box_device_status", "arguments": { "serial": ser } }
            });
            let resp = handle_json_rpc(&req).unwrap();
            let txt = resp["result"]["content"][0]["text"].as_str().unwrap();
            assert!(txt.contains(expected_model), "expected {expected_model} for {ser}, got: {txt}");
        }
        // Alternate back to Pixel 5
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1305,
            "method": "tools/call",
            "params": { "name": "box_device_status", "arguments": { "serial": "08101FDD4000BP" } }
        });
        let resp = handle_json_rpc(&req).unwrap();
        let txt = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(txt.contains("Pixel 5"), "expected Pixel 5 on switchback, got: {txt}");
    }

    #[test]
    fn t14_01_and_t14_05_screenshot_default_native_and_tools_list() {
        let list_req = json!({ "jsonrpc": "2.0", "id": 1405, "method": "tools/list" });
        let list_resp = handle_json_rpc(&list_req).unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 30);
        let box_text = tools.iter().find(|t| t["name"] == "box_text").unwrap();
        assert_eq!(box_text["inputSchema"]["required"], json!(["text"]));
        let box_shot = tools.iter().find(|t| t["name"] == "box_screenshot").unwrap();
        assert_eq!(box_shot["inputSchema"]["properties"]["max_size"]["default"], json!(0));
    }

    #[test]
    fn t14_09_snapshot_refresh_reaches_agent_and_returns_active_package() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let agent = thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            assert_eq!(
                read_mock_frame(&mut connection),
                ControlMsg::GetUiSnapshot { refresh: true },
            );
            let mut payload = vec![0, 8];
            payload.extend_from_slice(b"test.app");
            payload.extend_from_slice(&[0, 0]);
            connection.write_all(&ControlMsg::UiSnapshot(payload).encode_frame().unwrap()).unwrap();
        });
        let mut remote = RemoteClient::connect(address).unwrap();
        assert_eq!(remote.get_ui_snapshot(true).unwrap().active_package.as_deref(), Some("test.app"));
        agent.join().unwrap();
    }

    #[test]
    #[ignore]
    fn t14_02_and_t14_04_and_t14_06_live_native_screenshot_and_box_text_on_pixel5() {
        let shot_native = "/Users/vongthai/.gemini/antigravity/brain/d8579c4f-0d88-4015-b67f-86b4ac0e40fd/scratch/t14_02_native.jpg";
        let r_native = handle_json_rpc(&json!({
            "jsonrpc": "2.0", "id": 14021, "method": "tools/call",
            "params": { "name": "box_screenshot", "arguments": { "serial": "08101FDD4000BP", "save_path": shot_native } }
        })).unwrap();
        let info_native: Value = serde_json::from_str(r_native["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(info_native["transport"], "fast_socket");
        assert_eq!(info_native["width"], 1080);
        assert_eq!(info_native["height"], 2340);

        let shot_720 = "/Users/vongthai/.gemini/antigravity/brain/d8579c4f-0d88-4015-b67f-86b4ac0e40fd/scratch/t14_02_720.jpg";
        let r_720 = handle_json_rpc(&json!({
            "jsonrpc": "2.0", "id": 14022, "method": "tools/call",
            "params": { "name": "box_screenshot", "arguments": { "serial": "08101FDD4000BP", "save_path": shot_720, "max_size": 720 } }
        })).unwrap();
        let info_720: Value = serde_json::from_str(r_720["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(info_720["transport"], "fast_socket");
        assert_eq!(info_720["width"], 332);
        assert_eq!(info_720["height"], 720);
    }

    #[test]
    fn t15_01_to_t15_08_validators_and_tool_schemas() {
        // I15-01 key modifiers
        let meta = parse_key_metastate(&json!({ "modifiers": ["ctrl", "shift"] })).unwrap();
        assert_eq!(meta, META_CTRL_ON | 0x0001);
        assert!(parse_key_metastate(&json!({ "modifiers": ["bogus"] })).is_err());

        // I15-03 intent builder & whitelist
        let cmd = build_intent_cmd(&json!({
            "action": "android.intent.action.VIEW",
            "data": "https://www.threads.com/search?q=AI+video",
            "package": "com.instagram.barcelona"
        }))
        .unwrap();
        assert!(cmd.contains("am start -W -a 'android.intent.action.VIEW'"));
        assert!(cmd.contains("'com.instagram.barcelona'"));
        assert!(build_intent_cmd(&json!({ "action": "android.intent.action.DELETE" })).is_err());
        assert!(build_intent_cmd(&json!({ "data": "https://x.com; rm -rf /" })).is_err());

        // I15-04 read-only shell whitelist
        assert!(validate_readonly_shell("dumpsys account").is_ok());
        assert!(validate_readonly_shell("pm list packages -3").is_ok());
        assert!(validate_readonly_shell("wm size").is_ok());
        assert!(validate_readonly_shell("wm size 800x600").is_err());
        assert_eq!(adb_key_command(29, 0x1001).unwrap(), "input keycombination 113 59 29");
        assert_eq!(adb_key_command(29, 0x2).unwrap(), "input keycombination 57 29");
        assert!(adb_key_command(29, 0x100000).is_err());
        assert!(validate_readonly_shell("rm -rf /sdcard/x").is_err());
        assert!(validate_readonly_shell("getprop a | sh").is_err());

        // I15-05 package validation
        assert!(validate_package_name("com.instagram.barcelona").is_ok());
        assert!(validate_package_name("com.foo;id").is_err());

        // I15-07 push path validation
        assert!(validate_push_remote_path("/sdcard/Download/a.png").is_ok());
        assert!(validate_push_remote_path("/data/local/tmp/test.bin").is_ok());
        assert!(validate_push_remote_path("/system/bin/sh").is_err());
        assert!(validate_push_remote_path("/sdcard/../system/x").is_err());
        let typed = build_intent_cmd(&json!({"extras":{"message":"hello world", "count":7,"enabled":true}})).unwrap();
        assert!(typed.contains("--es 'message' 'hello world'"));
        assert!(typed.contains("--ei 'count' 7"));
        assert!(typed.contains("--ez 'enabled' true"));

        // I15-08 tools/list includes all 19 tools
        let list_resp = handle_json_rpc(&json!({ "jsonrpc": "2.0", "id": 1500, "method": "tools/list" })).unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 30);
        for name in [
            "box_long_press",
            "box_shell_ro",
            "box_intent",
            "box_device_force_stop",
            "box_screen",
            "box_fs_push",
            "box_clipboard",
        ] {
            assert!(tools.iter().any(|t| t["name"] == name), "missing tool {name}");
        }
    }
}
