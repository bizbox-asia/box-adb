//! Resident host daemon (`box-adb daemon`) and zero-fork shell hooks (`box-adb init zsh|bash|powershell`).
//!
//! Keeps an in-RAM device cache (`host:track-devices`) and warm `RemoteClient` control sockets per
//! Android device so `box-adb device ...` runs in ~0.3–16 ms with zero `fork+exec`, zero `dyld`
//! overhead, and zero per-command ADB discovery across macOS, Linux, and Windows.

use std::collections::{BTreeMap, HashMap};
use std::collections::hash_map::RandomState;
use std::env;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use box_adb::{
    AdbClient, DeviceInfo, ForwardLease, InstallOptions, default_alias_path, load_aliases_checked,
    resolve_target,
};
use box_device_client::RemoteClient;
use box_device_proto::{ControlMsg, DisplayPowerMode, FrameFormat, TouchAction};
use box_ui_tree::{By, Rect, UiNode, dump_ui_via_adb, find_all};

pub fn daemon_info_path() -> PathBuf {
    default_alias_path()
        .parent()
        .map(|p| p.join("daemon.info"))
        .unwrap_or_else(|| PathBuf::from(".box-adb-daemon.info"))
}

fn generate_auth_token() -> String {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0u8; 16];
        if let Ok(mut f) = fs::File::open("/dev/urandom") {
            if f.read_exact(&mut bytes).is_ok() {
                return bytes.iter().map(|b| format!("{b:02x}")).collect();
            }
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let h1 = {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(stamp);
        h.write_u64(pid);
        h.finish()
    };
    let h2 = {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(h1 ^ 0x9E37_79B9_7F4A_7C15);
        h.write_u128(stamp.rotate_left(17));
        h.finish()
    };
    format!("{h1:016x}{h2:016x}")
}

fn write_daemon_info(path: &Path, port: u16, token: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("info.tmp");
    let content = format!("{port} {token} {}\n", std::process::id());
    fs::write(&tmp, &content).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn read_daemon_info(path: &Path) -> Option<(u16, String, u32)> {
    let raw = fs::read_to_string(path).ok()?;
    let mut parts = raw.split_whitespace();
    let port: u16 = parts.next()?.parse().ok()?;
    let token = parts.next()?.to_owned();
    let pid: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    if token.is_empty() {
        return None;
    }
    Some((port, token, pid))
}

fn escape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

struct WarmSession {
    remote: RemoteClient,
    _lease: ForwardLease,
}

struct DaemonState {
    adb: AdbClient,
    devices_cache: Arc<RwLock<Vec<DeviceInfo>>>,
    cache_ready: Arc<AtomicBool>,
    sessions: Mutex<HashMap<String, WarmSession>>,
    shutdown: Arc<AtomicBool>,
}

impl DaemonState {
    fn new(adb: AdbClient) -> Self {
        let devices_cache = Arc::new(RwLock::new(Vec::new()));
        let cache_ready = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));

        // Seed cache immediately if ADB server is reachable.
        if let Ok(initial) = adb.list_devices()
            && let Ok(mut guard) = devices_cache.write()
        {
            *guard = initial;
            cache_ready.store(true, Ordering::Release);
        }

        // Background push-watcher via `host:track-devices` so `devices` reads straight from RAM (<0.1ms).
        let adb_bg = adb.clone();
        let cache_bg = Arc::clone(&devices_cache);
        let ready_bg = Arc::clone(&cache_ready);
        let stop_bg = Arc::clone(&shutdown);
        thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match adb_bg.watch_devices() {
                    Ok((rx, handle)) => {
                        while !stop_bg.load(Ordering::Relaxed) {
                            match rx.recv_timeout(Duration::from_millis(250)) {
                                Ok(list) => {
                                    if let Ok(mut guard) = cache_bg.write() {
                                        *guard = list;
                                        ready_bg.store(true, Ordering::Release);
                                    }
                                }
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        drop(handle);
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(500));
                    }
                }
            }
        });

        Self {
            adb,
            devices_cache,
            cache_ready,
            sessions: Mutex::new(HashMap::new()),
            shutdown,
        }
    }

    fn current_devices(&self) -> Result<Vec<DeviceInfo>, String> {
        if self.cache_ready.load(Ordering::Acquire)
            && let Ok(guard) = self.devices_cache.read()
        {
            return Ok(guard.clone());
        }
        let list = self.adb.list_devices().map_err(|e| e.to_string())?;
        if let Ok(mut guard) = self.devices_cache.write() {
            *guard = list.clone();
            self.cache_ready.store(true, Ordering::Release);
        }
        Ok(list)
    }

    fn pick_serial(
        &self,
        explicit: Option<&str>,
        aliases: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let devices = self.current_devices()?;
        let env_serial = env::var("ANDROID_SERIAL").ok().filter(|s| !s.is_empty());
        let target = explicit.or(env_serial.as_deref());
        resolve_target(&devices, aliases, target).map_err(|e| e.to_string())
    }

    fn with_warm_remote<T, F>(&self, serial: &str, mut f: F) -> Result<T, String>
    where
        F: FnMut(&mut RemoteClient) -> Result<T, String>,
    {
        let mut sessions = self.sessions.lock().map_err(|_| "session lock poisoned".to_owned())?;
        if let Some(sess) = sessions.get_mut(serial) {
            match f(&mut sess.remote) {
                Ok(val) => return Ok(val),
                Err(_) => {
                    sessions.remove(serial);
                }
            }
        }
        let (remote, lease) = crate::connect_remote(&self.adb, serial)?;
        sessions.insert(
            serial.to_owned(),
            WarmSession {
                remote,
                _lease: lease,
            },
        );
        let sess = sessions.get_mut(serial).unwrap();
        let res = f(&mut sess.remote);
        if res.is_err() {
            sessions.remove(serial);
        }
        res
    }

    fn fast_ui_nodes(&self, serial: &str) -> Result<Vec<UiNode>, String> {
        if let Ok(nodes) = self.with_warm_remote(serial, |remote| {
            let bin = remote
                .get_ui_snapshot(false)
                .map(|snap| snap.nodes)
                .or_else(|_| remote.get_ui_tree_bin())
                .map_err(|e| format!("{e:?}"))?;
            Ok(bin
                .into_iter()
                .map(|n| UiNode {
                    resource_id: n.id,
                    text: n.text,
                    content_desc: n.desc,
                    class_name: String::new(),
                    clickable: n.clickable,
                    enabled: true,
                    bounds: Some(Rect {
                        left: n.bounds[0],
                        top: n.bounds[1],
                        right: n.bounds[2],
                        bottom: n.bounds[3],
                    }),
                })
                .collect::<Vec<_>>())
        }) {
            return Ok(nodes);
        }
        dump_ui_via_adb(&self.adb, serial).map_err(|e| e.to_string())
    }
}

fn resolve_path(cwd: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

struct CmdOutput {
    stdout: String,
    stderr: String,
    code: i32,
}

impl CmdOutput {
    fn ok(stdout: String) -> Self {
        Self {
            stdout,
            stderr: String::new(),
            code: 0,
        }
    }

    fn err(stderr: String) -> Self {
        Self {
            stdout: String::new(),
            stderr,
            code: 1,
        }
    }
}

fn dispatch_daemon_args(state: &DaemonState, cwd: &Path, raw_args: &[String]) -> CmdOutput {
    if raw_args.is_empty() {
        return CmdOutput::err("empty daemon request".to_owned());
    }
    if raw_args.len() == 1 && raw_args[0] == "--box-version" {
        return CmdOutput::ok(format!("box-adb {}\n", env!("CARGO_PKG_VERSION")));
    }

    // Normalize leading `-s <target> device ...` / `--serial=<target> device ...` / `device ...`
    let mut pre_target: Option<String> = None;
    let mut idx = 0usize;
    while idx < raw_args.len() {
        let cur = raw_args[idx].as_str();
        if cur == "device" {
            idx += 1;
            break;
        }
        if matches!(cur, "-s" | "--serial") && idx + 1 < raw_args.len() {
            pre_target = Some(raw_args[idx + 1].clone());
            idx += 2;
        } else if let Some(val) = cur
            .strip_prefix("--serial=")
            .or_else(|| cur.strip_prefix("-s").filter(|v| !v.is_empty()))
        {
            pre_target = Some(val.to_owned());
            idx += 1;
        } else {
            return CmdOutput::err(format!("unsupported daemon command: {}", raw_args.join(" ")));
        }
    }

    let mut dev_args: Vec<String> = Vec::new();
    if let Some(t) = pre_target {
        dev_args.push("-s".to_owned());
        dev_args.push(t);
    }
    dev_args.extend_from_slice(&raw_args[idx..]);

    let result = crate::record::with_recording(&dev_args, || {
        run_device_in_daemon(state, cwd, &dev_args)
    });
    match result {
        Ok(out) => CmdOutput::ok(out),
        Err(err) => CmdOutput::err(format!("box-adb: {err}\n")),
    }
}

fn run_device_in_daemon(
    state: &DaemonState,
    cwd: &Path,
    args: &[String],
) -> Result<String, String> {
    let prog = "box-adb device";
    let mut global_target: Option<String> = None;
    let mut direct_usb = false;
    let mut rest_owned: Vec<String> = Vec::with_capacity(args.len());
    let mut idx = 0usize;
    while idx < args.len() {
        let a = &args[idx];
        let is_pass_subcmd = rest_owned
            .first()
            .is_some_and(|c| matches!(c.as_str(), "shell" | "type"));
        if !is_pass_subcmd && rest_owned.is_empty() && a == "--direct-usb" {
            direct_usb = true;
            idx += 1;
            continue;
        }
        if !is_pass_subcmd && (a == "-s" || a == "--serial") {
            let val = args
                .get(idx + 1)
                .ok_or_else(|| format!("usage: {prog} -s <serial_or_alias> <command> ..."))?;
            global_target = Some(val.clone());
            idx += 2;
            continue;
        }
        if !is_pass_subcmd
            && let Some(val) = a.strip_prefix("--serial=").or_else(|| {
                if rest_owned.is_empty() {
                    a.strip_prefix("-s").filter(|v| !v.is_empty())
                } else {
                    None
                }
            })
        {
            global_target = Some(val.to_owned());
            idx += 1;
            continue;
        }
        rest_owned.push(a.clone());
        idx += 1;
    }

    let args = &rest_owned;
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    match cmd {
        "-V" | "--version" | "version" => {
            return Ok(format!("box-adb {}\n", env!("CARGO_PKG_VERSION")));
        }
        "-h" | "--help" | "help" => {
            return Ok(format!(
                "{}\n",
                crate::usage().replace("box-device-cli", prog)
            ));
        }
        _ => {}
    }
    if args.len() == 2
        && (args[1] == "--help" || (args[1] == "-h" && !matches!(cmd, "shell" | "type")))
        && let Some(help) = crate::subcommand_help_pub(prog, cmd)
    {
        return Ok(format!("{help}\n"));
    }

    let alias_path = default_alias_path();
    let mut aliases = load_aliases_checked(&alias_path).map_err(|e| e.to_string())?;
    let mut out = String::new();

    if cmd == "alias" {
        let sub = args.get(1).map(String::as_str).unwrap_or("list");
        match sub {
            "set" => {
                let name = args
                    .get(2)
                    .ok_or_else(|| format!("usage: {prog} alias set <name> <serial>"))?;
                let serial = args
                    .get(3)
                    .ok_or_else(|| format!("usage: {prog} alias set <name> <serial>"))?;
                aliases.insert(name.clone(), serial.clone());
                crate::save_aliases(&alias_path, &aliases)?;
                out.push_str(&format!("Saved alias {name} -> {serial}\n"));
            }
            "remove" | "rm" => {
                let name = args
                    .get(2)
                    .ok_or_else(|| format!("usage: {prog} alias remove <name>"))?;
                if aliases.remove(name).is_some() {
                    crate::save_aliases(&alias_path, &aliases)?;
                    out.push_str(&format!("Removed alias {name}\n"));
                } else {
                    return Err(format!("alias '{name}' not found"));
                }
            }
            "list" => {
                for (k, v) in &aliases {
                    out.push_str(&format!("{k}\t{v}\n"));
                }
            }
            _ => return Err(format!("usage: {prog} alias <set|remove|list>")),
        }
        return Ok(out);
    }

    if direct_usb && cmd == "devices" {
        for d in box_adb::usb::list_usb_adb_devices().map_err(|e| e.to_string())? {
            let serial = d.serial.as_deref().unwrap_or("-");
            let alias = aliases
                .iter()
                .find(|(_, v)| v.as_str() == serial)
                .map(|(k, _)| k.as_str())
                .unwrap_or("-");
            out.push_str(&format!(
                "{}\t{}\tDirectUsb\tvid={:04x}\tpid={:04x}\tproduct={}\n",
                alias,
                serial,
                d.vendor_id,
                d.product_id,
                d.product.as_deref().unwrap_or("-")
            ));
        }
        return Ok(out);
    }

    match cmd {
        "devices" => {
            for d in state.current_devices()? {
                let alias = aliases
                    .iter()
                    .find(|(_, v)| *v == &d.serial)
                    .map(|(k, _)| k.as_str())
                    .unwrap_or("-");
                out.push_str(&format!(
                    "{}\t{}\t{:?}\tmodel={}\tdevice={}\n",
                    alias,
                    d.serial,
                    d.state,
                    d.model.as_deref().unwrap_or("-"),
                    d.device.as_deref().unwrap_or("-")
                ));
            }
        }
        "tap" => {
            let x: i32 = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} tap <x> <y> [serial_or_alias]"))?;
            let y: i32 = args
                .get(2)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} tap <x> <y> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            if crate::record::is_active()
                && let Ok(nodes) = state.fast_ui_nodes(&serial)
                && let Some(target) = crate::record::target_at(&nodes, x, y)
            {
                crate::record::note_target(target);
            }
            state.with_warm_remote(&serial, |remote| {
                remote
                    .send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Down,
                        pointer_id: 1,
                        x,
                        y,
                    })
                    .map_err(|e| format!("{e:?}"))?;
                remote
                    .send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Up,
                        pointer_id: 1,
                        x,
                        y,
                    })
                    .map_err(|e| format!("{e:?}"))?;
                remote.flush().map_err(|e| format!("{e:?}"))
            })?;
            out.push_str(&format!("Tapped ({x}, {y}) on {serial}\n"));
        }
        "key" => {
            let keycode: i32 = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} key <keycode> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            state.with_warm_remote(&serial, |remote| {
                remote
                    .send_pipelined(&ControlMsg::InjectKeyFast { keycode })
                    .map_err(|e| format!("{e:?}"))?;
                remote.flush().map_err(|e| format!("{e:?}"))
            })?;
            out.push_str(&format!("Sent keycode {keycode} on {serial}\n"));
        }
        "swipe" => {
            let x1: i32 = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let y1: i32 = args
                .get(2)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let x2: i32 = args
                .get(3)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let y2: i32 = args
                .get(4)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let (dur_ms, explicit) = match args.get(5).and_then(|s| s.parse::<u64>().ok()) {
                Some(ms) => (ms, args.get(6).map(String::as_str)),
                None => (300, args.get(5).map(String::as_str)),
            };
            let serial = state.pick_serial(explicit.or(global_target.as_deref()), &aliases)?;
            state.with_warm_remote(&serial, |remote| {
                remote
                    .timed_swipe((x1, y1), (x2, y2), Duration::from_millis(dur_ms))
                    .map_err(|e| format!("{e:?}"))
            })?;
            out.push_str(&format!("Swiped ({x1},{y1}) -> ({x2},{y2}) on {serial}\n"));
        }
        "long-press" => {
            let x: i32 = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} long-press <x> <y> [duration_ms] [serial_or_alias]"))?;
            let y: i32 = args
                .get(2)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("usage: {prog} long-press <x> <y> [duration_ms] [serial_or_alias]"))?;
            let (dur_ms, explicit) = match args.get(3).and_then(|s| s.parse::<u64>().ok()) {
                Some(ms) => (ms, args.get(4).map(String::as_str)),
                None => (600, args.get(3).map(String::as_str)),
            };
            let serial = state.pick_serial(explicit.or(global_target.as_deref()), &aliases)?;
            if crate::record::is_active()
                && let Ok(nodes) = state.fast_ui_nodes(&serial)
                && let Some(target) = crate::record::target_at(&nodes, x, y)
            {
                crate::record::note_target(target);
            }
            state.with_warm_remote(&serial, |remote| {
                remote
                    .timed_swipe((x, y), (x, y), Duration::from_millis(dur_ms))
                    .map_err(|e| format!("{e:?}"))
            })?;
            out.push_str(&format!("Long-pressed ({x}, {y}) for {dur_ms}ms on {serial}\n"));
        }
        "dump-ui" => {
            let serial =
                state.pick_serial(args.get(1).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let nodes = state.fast_ui_nodes(&serial)?;
            for n in nodes
                .iter()
                .filter(|n| n.clickable || !n.text.is_empty() || !n.content_desc.is_empty())
            {
                let pt = n.bounds.map(|b| b.center());
                out.push_str(&format!(
                    "clickable={} center={:?} id={} desc={:?} text={:?}\n",
                    n.clickable, pt, n.resource_id, n.content_desc, n.text
                ));
            }
        }
        "find-text" => {
            let query = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} find-text <query> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let nodes = state.fast_ui_nodes(&serial)?;
            let mut matches = find_all(&nodes, &By::TextContains(query));
            matches.extend(find_all(&nodes, &By::DescContains(query)));
            for m in matches {
                let pt = m.bounds.map(|b| b.jittered_point(1));
                out.push_str(&format!(
                    "tap={pt:?} id={} desc={:?} text={:?}\n",
                    m.resource_id, m.content_desc, m.text
                ));
            }
        }
        "screenshot" | "screencap" => {
            let save_raw = args.get(1).map(String::as_str).unwrap_or("screenshot.jpg");
            let save_path = resolve_path(cwd, save_raw);
            let max_size: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
            let serial =
                state.pick_serial(args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            // Step 3A fast-path: if box-mirror has a fresh shared-memory frame (<500ms old),
            // encode straight from SHM on the host CPU (~2–5 ms vs ~112 ms on device).
            if max_size == 0
                && let Some((w, h, data)) = crate::shm::read_fresh_jpeg(&serial, 500)
            {
                fs::write(&save_path, &data).map_err(|e| e.to_string())?;
                out.push_str(&format!(
                    "Saved {w}x{h} screenshot -> {save_raw} ({} bytes, shm)\n",
                    data.len()
                ));
                return Ok(out);
            }
            let (w, h, data) = state.with_warm_remote(&serial, |remote| {
                remote
                    .get_frame(max_size, FrameFormat::Jpeg, 85)
                    .map_err(|e| format!("{e:?}"))
            })?;
            fs::write(&save_path, &data).map_err(|e| e.to_string())?;
            out.push_str(&format!(
                "Saved {w}x{h} screenshot -> {save_raw} ({} bytes)\n",
                data.len()
            ));
        }
        "screen" => {
            let action = args
                .get(1)
                .map(String::as_str)
                .ok_or_else(|| format!("usage: {prog} screen <on|off|wake> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            match action {
                "off" => {
                    state.with_warm_remote(&serial, |r| {
                        r.set_display_power(DisplayPowerMode::Off).map_err(|e| format!("{e:?}"))
                    })?;
                    out.push_str(&format!("Screen OFF on {serial}\n"));
                }
                "on" => {
                    state.with_warm_remote(&serial, |r| {
                        r.set_display_power(DisplayPowerMode::On).map_err(|e| format!("{e:?}"))
                    })?;
                    out.push_str(&format!("Screen ON on {serial}\n"));
                }
                "wake" => {
                    state.with_warm_remote(&serial, |r| {
                        r.set_display_power(DisplayPowerMode::On).map_err(|e| format!("{e:?}"))?;
                        r.send_pipelined(&ControlMsg::InjectKeyFast { keycode: 224 })
                            .map_err(|e| format!("{e:?}"))?;
                        r.flush().map_err(|e| format!("{e:?}"))
                    })?;
                    out.push_str(&format!("Screen WAKE on {serial}\n"));
                }
                _ => return Err(format!("usage: {prog} screen <on|off|wake> [serial_or_alias]")),
            }
        }
        "clipboard" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("get");
            match sub {
                "get" => {
                    let serial = state.pick_serial(
                        args.get(2).map(String::as_str).or(global_target.as_deref()),
                        &aliases,
                    )?;
                    let text = state.with_warm_remote(&serial, |r| {
                        r.get_clipboard().map_err(|e| format!("{e:?}"))
                    })?;
                    out.push_str(&text);
                    out.push('\n');
                }
                "set" => {
                    let mut paste = false;
                    let mut pos: Vec<&str> = Vec::new();
                    for a in args.iter().skip(2) {
                        if a == "--paste" {
                            paste = true;
                        } else {
                            pos.push(a.as_str());
                        }
                    }
                    let text = pos
                        .first()
                        .copied()
                        .ok_or_else(|| format!("usage: {prog} clipboard set <text> [--paste] [serial_or_alias]"))?;
                    let serial = state.pick_serial(pos.get(1).copied().or(global_target.as_deref()), &aliases)?;
                    state.with_warm_remote(&serial, |r| {
                        r.set_clipboard(text, paste).map_err(|e| format!("{e:?}"))
                    })?;
                    out.push_str(&format!(
                        "Set clipboard ({} chars, paste={paste}) on {serial}\n",
                        text.chars().count()
                    ));
                }
                _ => {
                    return Err(format!(
                        "usage: {prog} clipboard <get|set <text> [--paste]> [serial_or_alias]"
                    ));
                }
            }
        }
        "type" => {
            let mut clear_first = false;
            let mut paste = true;
            let mut pos: Vec<&str> = Vec::new();
            for a in args.iter().skip(1) {
                match a.as_str() {
                    "--clear" => clear_first = true,
                    "--no-paste" => paste = false,
                    _ => pos.push(a.as_str()),
                }
            }
            let text = pos
                .first()
                .copied()
                .ok_or_else(|| format!("usage: {prog} type <text> [--clear] [--no-paste] [serial_or_alias]"))?;
            let serial = state.pick_serial(pos.get(1).copied().or(global_target.as_deref()), &aliases)?;
            state.with_warm_remote(&serial, |remote| {
                if clear_first {
                    remote
                        .send_pipelined(&ControlMsg::InjectKeyMeta {
                            keycode: 29,
                            metastate: 0x1000,
                        })
                        .map_err(|e| format!("{e:?}"))?;
                    remote
                        .send_pipelined(&ControlMsg::InjectKeyFast { keycode: 67 })
                        .map_err(|e| format!("{e:?}"))?;
                    remote.flush().map_err(|e| format!("{e:?}"))?;
                    thread::sleep(Duration::from_millis(60));
                }
                remote
                    .set_clipboard(text, paste)
                    .map_err(|e| format!("{e:?}"))
            })?;
            out.push_str(&format!(
                "Typed {} chars on {serial} (paste={paste}, clear={clear_first})\n",
                text.chars().count()
            ));
        }
        "status" => {
            let serial =
                state.pick_serial(args.get(1).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let model = state.adb.shell(&serial, "getprop ro.product.model").map_err(|e| e.to_string())?;
            let device = state.adb.shell(&serial, "getprop ro.product.device").map_err(|e| e.to_string())?;
            let release = state
                .adb
                .shell(&serial, "getprop ro.build.version.release")
                .map_err(|e| e.to_string())?;
            let wlan = state.adb.shell(&serial, "ip -f inet addr show wlan0").unwrap_or_default();
            let ip = crate::parse_wlan_ip_pub(&wlan).unwrap_or_else(|| "unavailable".to_owned());
            out.push_str(&format!("Serial:  {serial}\n"));
            out.push_str(&format!(
                "Device:  {} ({}) Android {}\n",
                model.trim(),
                device.trim(),
                release.trim()
            ));
            out.push_str(&format!("Wi-Fi:   {ip}\n"));
        }
        "apps" => {
            let filter = args.get(1).map(String::as_str);
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            for pkg in state.adb.list_apps(&serial).map_err(|e| e.to_string())? {
                if filter.is_none_or(|f| pkg.contains(f)) {
                    out.push_str(&pkg);
                    out.push('\n');
                }
            }
        }
        "shell" => {
            if args.len() < 2 {
                return Err(format!("usage: {prog} [-s <serial_or_alias>] shell <command...>"));
            }
            let shell_cmd = args[1..].join(" ");
            let serial = state.pick_serial(global_target.as_deref(), &aliases)?;
            let res = state.adb.shell_v2(&serial, &shell_cmd).map_err(|e| e.to_string())?;
            out.push_str(&res.stdout_lossy());
            let err = res.stderr_lossy();
            if !err.is_empty() {
                return Err(err);
            }
            if let Some(code) = res.exit_code
                && code != 0
            {
                return Err(format!("shell exited with code {code}"));
            }
        }
        "logcat" => {
            let mut lines_count: usize = 50;
            let mut pos: Vec<&str> = Vec::new();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--lines" | "-t" => {
                        lines_count = args
                            .get(i + 1)
                            .and_then(|s| s.parse().ok())
                            .ok_or_else(|| {
                                format!("usage: {prog} logcat [filter] [-d] [-t N|--lines N] [serial_or_alias]")
                            })?;
                        i += 2;
                    }
                    "-d" => i += 1,
                    s if s.starts_with("--lines=") => {
                        lines_count = s["--lines=".len()..].parse().map_err(|_| {
                            format!("usage: {prog} logcat [filter] [-d] [-t N|--lines N] [serial_or_alias]")
                        })?;
                        i += 1;
                    }
                    _ => {
                        pos.push(args[i].as_str());
                        i += 1;
                    }
                }
            }
            let connected: Vec<String> = state
                .current_devices()
                .unwrap_or_default()
                .into_iter()
                .map(|d| d.serial)
                .collect();
            let (filter, explicit) = match pos.as_slice() {
                [] => (None, None),
                [a] if aliases.contains_key(*a) || connected.iter().any(|s| s == a) => (None, Some(*a)),
                [a] => (Some(*a), None),
                [f, s, ..] => (Some(*f), Some(*s)),
            };
            let serial = state.pick_serial(explicit.or(global_target.as_deref()), &aliases)?;
            for line in state
                .adb
                .recent_logcat(&serial, filter, lines_count)
                .map_err(|e| e.to_string())?
            {
                out.push_str(&line);
                out.push('\n');
            }
        }
        "ls" => {
            let remote = args.get(1).map(String::as_str).unwrap_or("/sdcard");
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            for e in state.adb.sync_list(&serial, remote).map_err(|e| e.to_string())? {
                if e.name != "." && e.name != ".." {
                    out.push_str(&format!("{:>10}  {:o}  {}\n", e.size, e.mode, e.name));
                }
            }
        }
        "pull" => {
            let remote = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} pull <remote_path> [local_path] [serial_or_alias]"))?;
            let basename = remote
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("pulled.bin");
            let local_arg = args.get(2).map(String::as_str).unwrap_or(basename);
            let resolved = resolve_path(cwd, local_arg);
            let local_path = if resolved.is_dir() {
                resolved.join(basename)
            } else {
                resolved
            };
            let serial =
                state.pick_serial(args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let bytes = state.adb.sync_recv(&serial, remote).map_err(|e| e.to_string())?;
            fs::write(&local_path, &bytes).map_err(|e| e.to_string())?;
            out.push_str(&format!(
                "Pulled {remote} -> {} ({} bytes)\n",
                local_path.display(),
                bytes.len()
            ));
        }
        "push" => {
            let local_raw = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} push <local_path> <remote_path> [serial_or_alias]"))?;
            let remote = args
                .get(2)
                .ok_or_else(|| format!("usage: {prog} push <local_path> <remote_path> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let local_path = resolve_path(cwd, local_raw);
            let data = fs::read(&local_path).map_err(|e| e.to_string())?;
            state
                .adb
                .sync_send(&serial, remote, 0o644, 1_700_000_000, &data)
                .map_err(|e| e.to_string())?;
            out.push_str(&format!("Pushed {local_raw} -> {remote} ({} bytes)\n", data.len()));
        }
        "forwards" => {
            for f in state.adb.list_forwards().map_err(|e| e.to_string())? {
                out.push_str(&format!("{}\t{}\t{}\n", f.serial, f.local, f.remote));
            }
        }
        "forward" => {
            let norebind = args.iter().skip(1).any(|a| a == "--no-rebind");
            let filtered: Vec<&str> = args
                .iter()
                .skip(1)
                .map(String::as_str)
                .filter(|a| *a != "--no-rebind")
                .collect();
            match filtered.first().copied() {
                Some("--list") => {
                    for f in state.adb.list_forwards().map_err(|e| e.to_string())? {
                        out.push_str(&format!("{}\t{}\t{}\n", f.serial, f.local, f.remote));
                    }
                }
                Some("--remove-all") => {
                    let serial = state.pick_serial(filtered.get(1).copied().or(global_target.as_deref()), &aliases)?;
                    let forwards = state.adb.list_forwards().map_err(|e| e.to_string())?;
                    let mut count = 0usize;
                    for f in forwards.into_iter().filter(|f| f.serial == serial) {
                        state.adb.kill_forward(&serial, &f.local).map_err(|e| e.to_string())?;
                        count += 1;
                    }
                    out.push_str(&format!("Removed {count} forward(s) on {serial}\n"));
                }
                Some("--remove") => {
                    let local = filtered
                        .get(1)
                        .copied()
                        .ok_or_else(|| format!("usage: {prog} forward --remove <local> [serial_or_alias]"))?;
                    let serial = state.pick_serial(filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    state.adb.kill_forward(&serial, local).map_err(|e| e.to_string())?;
                    out.push_str(&format!("Removed forward {local} on {serial}\n"));
                }
                _ => {
                    let local = filtered
                        .first()
                        .copied()
                        .ok_or_else(|| format!("usage: {prog} forward <local> <remote> [serial_or_alias]"))?;
                    let remote = filtered
                        .get(1)
                        .copied()
                        .ok_or_else(|| format!("usage: {prog} forward <local> <remote> [serial_or_alias]"))?;
                    let serial = state.pick_serial(filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    if norebind {
                        state.adb.forward_norebind(&serial, local, remote).map_err(|e| e.to_string())?;
                    } else {
                        state.adb.forward(&serial, local, remote).map_err(|e| e.to_string())?;
                    }
                    out.push_str(&format!("Forwarded {local} -> {remote} on {serial}\n"));
                }
            }
        }
        "reverses" => {
            let serial =
                state.pick_serial(args.get(1).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            for r in state.adb.list_reverses(&serial).map_err(|e| e.to_string())? {
                out.push_str(&format!("{}\t{}\t{}\n", r.serial, r.remote, r.local));
            }
        }
        "reverse" => {
            let norebind = args.iter().skip(1).any(|a| a == "--no-rebind");
            let filtered: Vec<&str> = args
                .iter()
                .skip(1)
                .map(String::as_str)
                .filter(|a| *a != "--no-rebind")
                .collect();
            match filtered.first().copied() {
                Some("--list") => {
                    let serial = state.pick_serial(filtered.get(1).copied().or(global_target.as_deref()), &aliases)?;
                    for r in state.adb.list_reverses(&serial).map_err(|e| e.to_string())? {
                        out.push_str(&format!("{}\t{}\t{}\n", r.serial, r.remote, r.local));
                    }
                }
                Some("--remove-all") => {
                    let serial = state.pick_serial(filtered.get(1).copied().or(global_target.as_deref()), &aliases)?;
                    let reverses = state.adb.list_reverses(&serial).map_err(|e| e.to_string())?;
                    let mut count = 0usize;
                    for r in reverses {
                        state.adb.kill_reverse(&serial, &r.remote).map_err(|e| e.to_string())?;
                        count += 1;
                    }
                    out.push_str(&format!("Removed {count} reverse(s) on {serial}\n"));
                }
                Some("--remove") => {
                    let remote = filtered
                        .get(1)
                        .copied()
                        .ok_or_else(|| format!("usage: {prog} reverse --remove <remote> [serial_or_alias]"))?;
                    let serial = state.pick_serial(filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    state.adb.kill_reverse(&serial, remote).map_err(|e| e.to_string())?;
                    out.push_str(&format!("Removed reverse {remote} on {serial}\n"));
                }
                _ => {
                    let remote = filtered
                        .first()
                        .copied()
                        .ok_or_else(|| format!("usage: {prog} reverse <remote> <local> [serial_or_alias]"))?;
                    let local = filtered
                        .get(1)
                        .copied()
                        .ok_or_else(|| format!("usage: {prog} reverse <remote> <local> [serial_or_alias]"))?;
                    let serial = state.pick_serial(filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    if norebind {
                        state.adb.reverse_norebind(&serial, remote, local).map_err(|e| e.to_string())?;
                    } else {
                        state.adb.reverse(&serial, remote, local).map_err(|e| e.to_string())?;
                    }
                    out.push_str(&format!("Reversed {remote} -> {local} on {serial}\n"));
                }
            }
        }
        "launch" => {
            let pkg = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} launch <package> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            state.adb.launch_app(&serial, pkg).map_err(|e| e.to_string())?;
            out.push_str(&format!("Launched {pkg} on {serial}\n"));
        }
        "force-stop" | "stop" => {
            let pkg = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} force-stop <package> [serial_or_alias]"))?;
            if pkg.is_empty()
                || !pkg.contains('.')
                || !pkg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
            {
                return Err(format!("invalid package name: {pkg}"));
            }
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            state
                .adb
                .shell(&serial, &format!("am force-stop '{pkg}'"))
                .map_err(|e| e.to_string())?;
            out.push_str(&format!("Stopped {pkg} on {serial}\n"));
        }
        "install" => {
            let mut pos: Vec<&str> = Vec::new();
            let mut opts = InstallOptions {
                replace: true,
                ..InstallOptions::default()
            };
            for a in args.iter().skip(1) {
                match a.as_str() {
                    "-r" => opts.replace = true,
                    "-t" => opts.allow_test = true,
                    "-d" => opts.allow_downgrade = true,
                    "-g" => opts.grant_permissions = true,
                    "-l" => opts.forward_lock = true,
                    _ => pos.push(a.as_str()),
                }
            }
            let apk_raw = pos
                .first()
                .copied()
                .ok_or_else(|| format!("usage: {prog} install [-r|-t|-d|-g|-l] <apk_path> [serial_or_alias]"))?;
            let apk_path = resolve_path(cwd, apk_raw);
            let serial = state.pick_serial(pos.get(1).copied().or(global_target.as_deref()), &aliases)?;
            let res = state
                .adb
                .install_apk_with_options(&serial, &apk_path, opts)
                .map_err(|e| e.to_string())?;
            out.push_str(res.stdout_lossy().trim());
            out.push('\n');
        }
        "uninstall" => {
            let mut confirmed = false;
            let mut keep_data = false;
            let mut pos: Vec<&str> = Vec::new();
            for a in args.iter().skip(1) {
                match a.as_str() {
                    "--yes" => confirmed = true,
                    "-k" => keep_data = true,
                    _ => pos.push(a.as_str()),
                }
            }
            let pkg = pos
                .first()
                .copied()
                .ok_or_else(|| format!("usage: {prog} uninstall [-k] <package> --yes [serial_or_alias]"))?;
            let serial = state.pick_serial(pos.get(1).copied().or(global_target.as_deref()), &aliases)?;
            let res = state
                .adb
                .uninstall_app(&serial, pkg, keep_data, confirmed)
                .map_err(|e| e.to_string())?;
            out.push_str(res.stdout_lossy().trim());
            out.push('\n');
        }
        "pair" => {
            let addr = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} pair <ip:port> <code>"))?;
            let code = args
                .get(2)
                .ok_or_else(|| format!("usage: {prog} pair <ip:port> <code>"))?;
            let resp = state.adb.pair(addr, code).map_err(|e| e.to_string())?;
            out.push_str(&resp);
            out.push('\n');
        }
        "connect" => {
            let addr = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} connect <ip:port>"))?;
            let resp = state.adb.connect_wireless(addr).map_err(|e| e.to_string())?;
            out.push_str(&resp);
            out.push('\n');
        }
        "disconnect" => {
            let addr = args.get(1).map(String::as_str).unwrap_or("");
            let resp = state
                .adb
                .disconnect_wireless(addr)
                .map_err(|e| e.to_string())?;
            out.push_str(&resp);
            out.push('\n');
        }
        "kill-forward" => {
            let local = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} kill-forward <local> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            state
                .adb
                .kill_forward(&serial, local)
                .map_err(|e| e.to_string())?;
            out.push_str(&format!("Removed forward {local} on {serial}\n"));
        }
        "kill-reverse" => {
            let remote = args
                .get(1)
                .ok_or_else(|| format!("usage: {prog} kill-reverse <remote> [serial_or_alias]"))?;
            let serial =
                state.pick_serial(args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            state
                .adb
                .kill_reverse(&serial, remote)
                .map_err(|e| e.to_string())?;
            out.push_str(&format!("Removed reverse {remote} on {serial}\n"));
        }
        "upgrade-agent" => {
            let target = args
                .get(1)
                .map(String::as_str)
                .or(global_target.as_deref());
            let serial = state.pick_serial(target, &aliases)?;
            if let Ok(mut guard) = state.sessions.lock() {
                guard.remove(&serial);
            }
            let agent = box_device_client::agent::embedded()
                .ok_or("this build has no embedded Android agent")?;
            agent.upgrade_control(&state.adb, &serial)?;
            out.push_str(&format!("Agent {} ready on {serial}\n", agent.id));
        }
        _ => {
            return Err(format!(
                "unknown device command {cmd:?}\n{}",
                crate::usage().replace("box-device-cli", prog)
            ));
        }
    }
    Ok(out)
}

fn write_response(stream: &mut TcpStream, resp: &CmdOutput) -> io::Result<()> {
    for line in resp.stdout.lines() {
        writeln!(stream, "O:{}", escape_field(line))?;
    }
    for line in resp.stderr.lines() {
        writeln!(stream, "E:{}", escape_field(line))?;
    }
    writeln!(stream, "X:{}", resp.code)?;
    stream.flush()
}

fn handle_client(stream: TcpStream, state: Arc<DaemonState>, token: Arc<String>) {
    let _ = stream.set_nodelay(true);
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let mut fields = trimmed.split('\t');
        let Some(got_token) = fields.next() else {
            break;
        };
        if !constant_time_eq(got_token.as_bytes(), token.as_bytes()) {
            let _ = write_response(&mut writer, &CmdOutput::err("unauthorized".to_owned()));
            break;
        }
        let cwd_raw = fields.next().map(unescape_field).unwrap_or_else(|| ".".to_owned());
        let args: Vec<String> = fields.map(unescape_field).collect();
        if args.len() == 1 && args[0] == "__PING__" {
            if write_response(&mut writer, &CmdOutput::ok("PONG\n".to_owned())).is_err() {
                break;
            }
            continue;
        }
        if args.len() == 1 && args[0] == "__STOP__" {
            state.shutdown.store(true, Ordering::Release);
            let _ = write_response(&mut writer, &CmdOutput::ok("STOPPED\n".to_owned()));
            break;
        }
        let resp = dispatch_daemon_args(&state, Path::new(&cwd_raw), &args);
        if write_response(&mut writer, &resp).is_err() {
            break;
        }
    }
}

/// Run the foreground `box-adb daemon` loop on `127.0.0.1:0` and publish `daemon.info`.
pub fn run_daemon() -> Result<(), String> {
    let info_path = daemon_info_path();
    run_daemon_at(&info_path, AdbClient::connect_default().map_err(|e| e.to_string())?)
}

pub fn run_daemon_at(info_path: &Path, adb: AdbClient) -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind daemon: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("daemon local_addr: {e}"))?
        .port();
    let token = Arc::new(generate_auth_token());
    write_daemon_info(info_path, port, &token)?;
    let _ = listener.set_nonblocking(true);

    let state = Arc::new(DaemonState::new(adb));
    while !state.shutdown.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let st = Arc::clone(&state);
                let tok = Arc::clone(&token);
                thread::spawn(move || handle_client(stream, st, tok));
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => break,
        }
    }
    let _ = fs::remove_file(info_path);
    Ok(())
}

pub fn send_daemon_command(
    port: u16,
    token: &str,
    cwd: &str,
    args: &[&str],
) -> Result<(String, String, i32), String> {
    let mut stream = TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_secs(2),
    )
    .map_err(|e| format!("connect daemon: {e}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));

    let mut req = format!("{token}\t{}", escape_field(cwd));
    for a in args {
        req.push('\t');
        req.push_str(&escape_field(a));
    }
    req.push('\n');
    stream
        .write_all(req.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|e| format!("write daemon: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| format!("read daemon: {e}"))?;
        if n == 0 {
            return Err("daemon closed connection unexpectedly".to_owned());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = trimmed.strip_prefix("O:") {
            stdout.push_str(&unescape_field(rest));
            stdout.push('\n');
        } else if let Some(rest) = trimmed.strip_prefix("E:") {
            stderr.push_str(&unescape_field(rest));
            stderr.push('\n');
        } else if let Some(code_str) = trimmed.strip_prefix("X:") {
            let code: i32 = code_str.parse().unwrap_or(1);
            return Ok((stdout, stderr, code));
        }
    }
}

pub fn daemon_status() -> Result<String, String> {
    let path = daemon_info_path();
    let Some((port, token, pid)) = read_daemon_info(&path) else {
        return Ok("box-adb daemon: stopped".to_owned());
    };
    match send_daemon_command(port, &token, ".", &["__PING__"]) {
        Ok((out, _, 0)) if out.trim() == "PONG" => {
            Ok(format!("box-adb daemon: running (port={port}, pid={pid})"))
        }
        _ => {
            let _ = fs::remove_file(&path);
            Ok("box-adb daemon: stopped (cleaned stale daemon.info)".to_owned())
        }
    }
}

pub fn daemon_stop() -> Result<String, String> {
    let path = daemon_info_path();
    let Some((port, token, _pid)) = read_daemon_info(&path) else {
        return Ok("box-adb daemon is not running".to_owned());
    };
    let _ = send_daemon_command(port, &token, ".", &["__STOP__"]);
    let _ = fs::remove_file(&path);
    Ok("Stopped box-adb daemon".to_owned())
}

pub fn daemon_start_detached(exe: &Path) -> Result<String, String> {
    let path = daemon_info_path();
    if let Some((port, token, pid)) = read_daemon_info(&path)
        && let Ok((out, _, 0)) = send_daemon_command(port, &token, ".", &["__PING__"])
        && out.trim() == "PONG"
    {
        return Ok(format!("box-adb daemon already running (port={port}, pid={pid})"));
    }
    Command::new(exe)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn box-adb daemon: {e}"))?;
    for _ in 0..40 {
        thread::sleep(Duration::from_millis(50));
        if let Some((port, token, pid)) = read_daemon_info(&path)
            && let Ok((out, _, 0)) = send_daemon_command(port, &token, ".", &["__PING__"])
            && out.trim() == "PONG"
        {
            return Ok(format!("Started box-adb daemon (port={port}, pid={pid})"));
        }
    }
    Err("timed out waiting for box-adb daemon to start".to_owned())
}

/// Generate zero-fork shell integration script for `zsh`, `bash`, or `powershell`.
pub fn init_script(shell: &str) -> Result<String, String> {
    let info_unix = "~/.config/box-remote/daemon.info";
    match shell {
        "zsh" => Ok(format!(
            r#"# box-adb zero-fork zsh integration — add `eval "$(box-adb init zsh)"` to ~/.zshrc
zmodload zsh/net/tcp 2>/dev/null || true
typeset -g _BOX_ADB_FD=""
typeset -g _BOX_ADB_TOKEN=""
typeset -g _BOX_ADB_PORT=""

_box_adb_connect() {{
  local info_file="{info_unix}"
  info_file="${{info_file/#\~/$HOME}}"
  if [[ ! -f "$info_file" ]]; then
    command box-adb daemon start >/dev/null 2>&1 || return 1
  fi
  local port tok pid
  read -r port tok pid < "$info_file" 2>/dev/null || return 1
  if [[ -n "$_BOX_ADB_FD" && "$_BOX_ADB_PORT" == "$port" && "$_BOX_ADB_TOKEN" == "$tok" ]]; then
    return 0
  fi
  [[ -n "$_BOX_ADB_FD" ]] && ztcp -c "$_BOX_ADB_FD" 2>/dev/null
  _BOX_ADB_FD=""
  if ! ztcp 127.0.0.1 "$port" 2>/dev/null; then
    command box-adb daemon start >/dev/null 2>&1 || return 1
    read -r port tok pid < "$info_file" 2>/dev/null || return 1
    ztcp 127.0.0.1 "$port" 2>/dev/null || return 1
  fi
  _BOX_ADB_FD="$REPLY"
  _BOX_ADB_PORT="$port"
  _BOX_ADB_TOKEN="$tok"
  return 0
}}

box-adb() {{
  # Route fast device commands + --box-version through zero-fork TCP to `box-adb daemon`.
  local fast=0
  if [[ "$1" == "device" || "$1" == "--box-version" ]]; then
    fast=1
  elif [[ ( "$1" == "-s" || "$1" == "--serial" ) && "$3" == "device" ]]; then
    fast=1
  elif [[ "$1" == --serial=* && "$2" == "device" ]]; then
    fast=1
  fi
  if (( ! fast )); then
    command box-adb "$@"
    return $?
  fi
  if ! _box_adb_connect; then
    command box-adb "$@"
    return $?
  fi
  local payload="${{_BOX_ADB_TOKEN}}	${{PWD}}"
  local arg
  for arg in "$@"; do
    arg="${{arg//\\/\\\\}}"
    arg="${{arg//$'\t'/\\t}}"
    arg="${{arg//$'\n'/\\n}}"
    payload+="	${{arg}}"
  done
  if ! print -r -u "$_BOX_ADB_FD" -- "$payload" 2>/dev/null; then
    ztcp -c "$_BOX_ADB_FD" 2>/dev/null
    _BOX_ADB_FD=""
    command box-adb "$@"
    return $?
  fi
  local line code=0
  while IFS= read -r -u "$_BOX_ADB_FD" line; do
    case "$line" in
      O:*) printf '%b\n' "${{line#O:}}" ;;
      E:*) printf '%b\n' "${{line#E:}}" >&2 ;;
      X:*) code="${{line#X:}}"; break ;;
    esac
  done
  return "$code"
}}
"#
        )),
        "bash" => Ok(r#"# box-adb zero-fork bash integration — add `eval "$(box-adb init bash)"` to ~/.bashrc
_BOX_ADB_TOKEN=""
_BOX_ADB_PORT=""
_BOX_ADB_OPEN=0

_box_adb_connect() {
  local info_file="$HOME/.config/box-remote/daemon.info"
  if [[ ! -f "$info_file" ]]; then
    command box-adb daemon start >/dev/null 2>&1 || return 1
  fi
  local port tok pid
  read -r port tok pid < "$info_file" 2>/dev/null || return 1
  if [[ "$_BOX_ADB_OPEN" -eq 1 && "$_BOX_ADB_PORT" == "$port" && "$_BOX_ADB_TOKEN" == "$tok" ]]; then
    return 0
  fi
  exec 9>&- 9<&- 2>/dev/null || true
  _BOX_ADB_OPEN=0
  if ! exec 9<>"/dev/tcp/127.0.0.1/$port" 2>/dev/null; then
    command box-adb daemon start >/dev/null 2>&1 || return 1
    read -r port tok pid < "$info_file" 2>/dev/null || return 1
    exec 9<>"/dev/tcp/127.0.0.1/$port" 2>/dev/null || return 1
  fi
  _BOX_ADB_PORT="$port"
  _BOX_ADB_TOKEN="$tok"
  _BOX_ADB_OPEN=1
  return 0
}

box-adb() {
  local fast=0
  if [[ "$1" == "device" || "$1" == "--box-version" ]]; then
    fast=1
  elif [[ ( "$1" == "-s" || "$1" == "--serial" ) && "$3" == "device" ]]; then
    fast=1
  elif [[ "$1" == --serial=* && "$2" == "device" ]]; then
    fast=1
  fi
  if [[ "$fast" -eq 0 ]]; then
    command box-adb "$@"
    return $?
  fi
  if ! _box_adb_connect; then
    command box-adb "$@"
    return $?
  fi
  local payload="${_BOX_ADB_TOKEN}	${PWD}"
  local arg
  for arg in "$@"; do
    arg="${arg//\\/\\\\}"
    arg="${arg//$'\t'/\\t}"
    arg="${arg//$'\n'/\\n}"
    payload+="	${arg}"
  done
  if ! printf '%s\n' "$payload" >&9 2>/dev/null; then
    exec 9>&- 9<&- 2>/dev/null || true
    _BOX_ADB_OPEN=0
    command box-adb "$@"
    return $?
  fi
  local line code=0
  while IFS= read -r -u 9 line; do
    case "$line" in
      O:*) printf '%b\n' "${line#O:}" ;;
      E:*) printf '%b\n' "${line#E:}" >&2 ;;
      X:*) code="${line#X:}"; break ;;
    esac
  done
  return "$code"
}
"#
            .to_owned()),
        "powershell" | "pwsh" => Ok(
            r#"# box-adb zero-fork PowerShell integration — add `box-adb init powershell | Invoke-Expression` to $PROFILE
$script:BoxAdbClient = $null
$script:BoxAdbReader = $null
$script:BoxAdbWriter = $null
$script:BoxAdbToken  = ""
$script:BoxAdbPort   = 0

function script:Connect-BoxAdbDaemon {
    $infoPath = Join-Path $env:USERPROFILE ".config\box-remote\daemon.info"
    if (-not (Test-Path $infoPath)) {
        & (Get-Command box-adb.exe -CommandType Application | Select-Object -First 1) daemon start *> $null
        if (-not (Test-Path $infoPath)) { return $false }
    }
    $parts = (Get-Content -Raw $infoPath).Trim() -split '\s+'
    if ($parts.Length -lt 2) { return $false }
    $port = [int]$parts[0]
    $tok  = $parts[1]
    if ($script:BoxAdbClient -and $script:BoxAdbClient.Connected -and $script:BoxAdbPort -eq $port -and $script:BoxAdbToken -eq $tok) {
        return $true
    }
    try {
        if ($script:BoxAdbClient) { $script:BoxAdbClient.Dispose() }
        $client = [System.Net.Sockets.TcpClient]::new("127.0.0.1", $port)
        $client.NoDelay = $true
        $stream = $client.GetStream()
        $script:BoxAdbClient = $client
        $script:BoxAdbReader = [System.IO.StreamReader]::new($stream, [System.Text.Encoding]::UTF8)
        $script:BoxAdbWriter = [System.IO.StreamWriter]::new($stream, [System.Text.UTF8Encoding]::new($false))
        $script:BoxAdbWriter.AutoFlush = $true
        $script:BoxAdbPort = $port
        $script:BoxAdbToken = $tok
        return $true
    } catch {
        return $false
    }
}

function global:box-adb {
    param([Parameter(ValueFromRemainingArguments = $true)][string[]]$Args)
    $fast = $false
    if ($Args.Length -ge 1 -and ($Args[0] -eq "device" -or $Args[0] -eq "--box-version")) { $fast = $true }
    elseif ($Args.Length -ge 3 -and ($Args[0] -eq "-s" -or $Args[0] -eq "--serial") -and $Args[2] -eq "device") { $fast = $true }
    elseif ($Args.Length -ge 2 -and $Args[0].StartsWith("--serial=") -and $Args[1] -eq "device") { $fast = $true }

    if (-not $fast -or -not (Connect-BoxAdbDaemon)) {
        $exe = (Get-Command box-adb.exe -CommandType Application | Select-Object -First 1)
        & $exe @Args
        return
    }
    $escaped = @($script:BoxAdbToken, (Get-Location).Path) + ($Args | ForEach-Object {
        $_.Replace('\', '\\').Replace("`t", '\t').Replace("`n", '\n')
    })
    try {
        $script:BoxAdbWriter.WriteLine(($escaped -join "`t"))
        while ($null -ne ($line = $script:BoxAdbReader.ReadLine())) {
            if ($line.StartsWith("O:")) { Write-Output ($line.Substring(2).Replace('\t', "`t").Replace('\n', "`n").Replace('\\', '\')) }
            elseif ($line.StartsWith("E:")) { [Console]::Error.WriteLine($line.Substring(2).Replace('\t', "`t").Replace('\n', "`n").Replace('\\', '\')) }
            elseif ($line.StartsWith("X:")) { $global:LASTEXITCODE = [int]$line.Substring(2); break }
        }
    } catch {
        if ($script:BoxAdbClient) { $script:BoxAdbClient.Dispose(); $script:BoxAdbClient = $null }
        $exe = (Get-Command box-adb.exe -CommandType Application | Select-Object -First 1)
        & $exe @Args
    }
}
"#
            .to_owned(),
        ),
        _ => Err(format!(
            "unsupported shell {shell:?}; expected one of: zsh, bash, powershell"
        )),
    }
}
