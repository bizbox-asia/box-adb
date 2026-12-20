//! Pure-Rust host CLI (`box-device-cli`) with device aliases, wireless pairing, app launcher, and UI inspection.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::Duration;

use box_adb::{AdbClient, ForwardLease, default_alias_path, resolve_target};
use box_device_client::RemoteClient;
use box_device_proto::{ControlMsg, FrameFormat};
use box_ui_tree::{By, Rect, UiNode, dump_ui_via_adb, find_all};

fn load_aliases(path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return map;
    };
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((alias, serial)) = line.split_once('=') {
            map.insert(alias.trim().to_owned(), serial.trim().to_owned());
        }
    }
    map
}

fn save_aliases(path: &Path, map: &BTreeMap<String, String>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut out = String::from("# box-remote device aliases (alias=serial)\n");
    for (k, v) in map {
        out.push_str(&format!("{k}={v}\n"));
    }
    fs::write(path, out).map_err(|e| e.to_string())
}

fn pick_serial(client: &AdbClient, explicit: Option<&str>, aliases: &BTreeMap<String, String>) -> Result<String, String> {
    let devices = client.list_devices().map_err(|e| e.to_string())?;
    resolve_target(&devices, aliases, explicit).map_err(|e| e.to_string())
}

fn parse_wlan_ip(ip_out: &str) -> Option<String> {
    ip_out.lines().find_map(|line| {
        let trimmed = line.trim();
        let after = trimmed.strip_prefix("inet ")?;
        let cidr = after.split_whitespace().next()?;
        Some(cidr.split('/').next()?.to_owned())
    })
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

fn user_home_dir() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| if cfg!(windows) { env::var_os("USERPROFILE") } else { None })
        .unwrap_or_else(|| ".".into())
        .into()
}

fn find_agent_artifact(rel_target: &str, file_name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe()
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

fn connect_remote(adb: &AdbClient, serial: &str) -> Result<(RemoteClient, ForwardLease), String> {
    if let Some(agent) = box_device_client::agent::embedded() {
        return agent.connect_control(adb, serial);
    }
    let lease = adb
        .acquire_forward(serial, Some(27183), "localabstract:pixel5_remote_ctrl")
        .map_err(|e| e.to_string())?;
    if let Ok(mut c) = RemoteClient::connect(("127.0.0.1", lease.port))
        && c.ping(1).is_ok()
    {
        return Ok((c, lease));
    }

    let dex_path = find_agent_artifact("target/android-shim/classes.dex", "classes.dex")
        .ok_or("classes.dex not found")?;
    let so_path = find_agent_artifact(
        "target/aarch64-linux-android/release/libbox_device_agent.so",
        "libbox_device_agent.so",
    )
    .ok_or("libbox_device_agent.so not found")?;

    push_if_needed(adb, serial, &dex_path, "/data/local/tmp/classes.dex", 0o644)?;
    push_if_needed(adb, serial, &so_path, "/data/local/tmp/libbox_device_agent.so", 0o755)?;

    let adb_bg = adb.clone();
    let serial_bg = serial.to_owned();
    thread::spawn(move || {
        let _ = adb_bg.shell_long_lived(
            &serial_bg,
            "CLASSPATH=/data/local/tmp/classes.dex app_process / com.bizbox.boxagent.Server /data/local/tmp/libbox_device_agent.so pixel5_remote_ctrl '' '' 1280",
        );
    });

    for _ in 0..35 {
        if let Ok(mut c) = RemoteClient::connect(("127.0.0.1", lease.port))
            && c.ping(1).is_ok()
        {
            return Ok((c, lease));
        }
        thread::sleep(Duration::from_millis(120));
    }
    Err("timed out starting box-device-agent".to_owned())
}

pub fn usage() -> &'static str {
    "Usage: box-device-cli <devices|alias|pair|connect|disconnect|status|apps|launch|force-stop|ls|pull|push|screenshot|tap|swipe|key|type|logcat|install|uninstall|forward|forwards|kill-forward|reverse|reverses|kill-reverse|dump-ui|find-text|upgrade-agent>"
}

fn fast_or_adb_ui_nodes(adb: &AdbClient, serial: &str) -> Result<Vec<UiNode>, String> {
    if let Ok((mut remote, _lease)) = connect_remote(adb, serial) {
        let bin_nodes = remote
            .get_ui_snapshot(false)
            .map(|snap| snap.nodes)
            .or_else(|_| remote.get_ui_tree_bin());
        if let Ok(nodes) = bin_nodes {
            return Ok(nodes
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
                .collect());
        }
    }
    dump_ui_via_adb(adb, serial).map_err(|e| e.to_string())
}

fn version() -> String {
    format!("box-device-cli {}", env!("CARGO_PKG_VERSION"))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    match cmd {
        "-V" | "--version" | "version" => {
            println!("{}", version());
            return Ok(());
        }
        "-h" | "--help" | "help" => {
            println!("{}", usage());
            return Ok(());
        }
        _ => {}
    }
    let alias_path = default_alias_path();
    let mut aliases = load_aliases(&alias_path);

    match cmd {
        "alias" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("list");
            match sub {
                "set" => {
                    let name = args.get(2).ok_or("usage: box-device-cli alias set <name> <serial>")?;
                    let serial = args.get(3).ok_or("usage: box-device-cli alias set <name> <serial>")?;
                    aliases.insert(name.clone(), serial.clone());
                    save_aliases(&alias_path, &aliases)?;
                    println!("Saved alias {name} -> {serial}");
                }
                "list" => {
                    for (k, v) in &aliases {
                        println!("{k}\t{v}");
                    }
                }
                _ => return Err("usage: box-device-cli alias <set|list>".to_owned()),
            }
            return Ok(());
        }
        _ => {}
    }

    let client = AdbClient::connect_default().map_err(|e| e.to_string())?;

    match cmd {
        "devices" => {
            for d in client.list_devices().map_err(|e| e.to_string())? {
                let alias = aliases
                    .iter()
                    .find(|(_, v)| *v == &d.serial)
                    .map(|(k, _)| k.as_str())
                    .unwrap_or("-");
                println!(
                    "{}\t{}\t{:?}\tmodel={}\tdevice={}",
                    alias,
                    d.serial,
                    d.state,
                    d.model.as_deref().unwrap_or("-"),
                    d.device.as_deref().unwrap_or("-")
                );
            }
        }
        "pair" => {
            let addr = args.get(1).ok_or("usage: box-device-cli pair <ip:port> <code>")?;
            let code = args.get(2).ok_or("usage: box-device-cli pair <ip:port> <code>")?;
            println!("{}", client.pair(addr, code).map_err(|e| e.to_string())?);
        }
        "connect" => {
            let addr = args.get(1).ok_or("usage: box-device-cli connect <ip:port>")?;
            println!("{}", client.connect_wireless(addr).map_err(|e| e.to_string())?);
        }
        "status" => {
            let serial = pick_serial(&client, args.get(1).map(String::as_str), &aliases)?;
            let model = client.shell(&serial, "getprop ro.product.model").map_err(|e| e.to_string())?;
            let device = client.shell(&serial, "getprop ro.product.device").map_err(|e| e.to_string())?;
            let release = client.shell(&serial, "getprop ro.build.version.release").map_err(|e| e.to_string())?;
            let wlan = client.shell(&serial, "ip -f inet addr show wlan0").unwrap_or_default();
            let ip = parse_wlan_ip(&wlan).unwrap_or_else(|| "unavailable".to_owned());
            println!("Serial:  {serial}");
            println!("Device:  {} ({}) Android {}", model.trim(), device.trim(), release.trim());
            println!("Wi-Fi:   {ip}");
        }
        "apps" => {
            let filter = args.get(1).map(String::as_str);
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            for pkg in client.list_apps(&serial).map_err(|e| e.to_string())? {
                if filter.is_none_or(|f| pkg.contains(f)) {
                    println!("{pkg}");
                }
            }
        }
        "launch" => {
            let pkg = args.get(1).ok_or("usage: box-device-cli launch <package> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            client.launch_app(&serial, pkg).map_err(|e| e.to_string())?;
            println!("Launched {pkg} on {serial}");
        }
        "ls" => {
            let remote = args.get(1).map(String::as_str).unwrap_or("/sdcard");
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            for e in client.sync_list(&serial, remote).map_err(|e| e.to_string())? {
                if e.name != "." && e.name != ".." {
                    println!("{:>10}  {:o}  {}", e.size, e.mode, e.name);
                }
            }
        }
        "pull" => {
            let remote = args.get(1).ok_or("usage: box-device-cli pull <remote_path> [local_path] [serial_or_alias]")?;
            let local = args
                .get(2)
                .map(String::as_str)
                .unwrap_or_else(|| {
                    remote
                        .rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("pulled.bin")
                });
            let serial = pick_serial(&client, args.get(3).map(String::as_str), &aliases)?;
            let bytes = client.sync_recv(&serial, remote).map_err(|e| e.to_string())?;
            fs::write(local, &bytes).map_err(|e| e.to_string())?;
            println!("Pulled {remote} -> {local} ({} bytes)", bytes.len());
        }
        "dump-ui" => {
            let serial = pick_serial(&client, args.get(1).map(String::as_str), &aliases)?;
            let nodes = fast_or_adb_ui_nodes(&client, &serial)?;
            for n in nodes.iter().filter(|n| n.clickable || !n.text.is_empty() || !n.content_desc.is_empty()) {
                let pt = n.bounds.map(|b| b.center());
                println!(
                    "clickable={} center={:?} id={} desc={:?} text={:?}",
                    n.clickable, pt, n.resource_id, n.content_desc, n.text
                );
            }
        }
        "find-text" => {
            let query = args.get(1).ok_or_else(|| "usage: box-device-cli find-text <query> [serial_or_alias]".to_owned())?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            let nodes = fast_or_adb_ui_nodes(&client, &serial)?;
            let mut matches = find_all(&nodes, &By::TextContains(query));
            matches.extend(find_all(&nodes, &By::DescContains(query)));
            for m in matches {
                let pt = m.bounds.map(|b| b.jittered_point(1));
                println!("tap={pt:?} id={} desc={:?} text={:?}", m.resource_id, m.content_desc, m.text);
            }
        }
        "force-stop" => {
            let pkg = args.get(1).ok_or("usage: box-device-cli force-stop <package> [serial_or_alias]")?;
            if pkg.is_empty()
                || !pkg.contains('.')
                || !pkg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
            {
                return Err(format!("invalid package name: {pkg}"));
            }
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            client.shell(&serial, &format!("am force-stop '{pkg}'")).map_err(|e| e.to_string())?;
            println!("Stopped {pkg} on {serial}");
        }
        "push" => {
            let local = args.get(1).ok_or("usage: box-device-cli push <local_path> <remote_path> [serial_or_alias]")?;
            let remote = args.get(2).ok_or("usage: box-device-cli push <local_path> <remote_path> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(3).map(String::as_str), &aliases)?;
            let data = fs::read(local).map_err(|e| e.to_string())?;
            client.sync_send(&serial, remote, 0o644, 1_700_000_000, &data).map_err(|e| e.to_string())?;
            println!("Pushed {local} -> {remote} ({} bytes)", data.len());
        }
        "screenshot" => {
            let save_path = args.get(1).map(String::as_str).unwrap_or("screenshot.jpg");
            let max_size: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
            let serial = pick_serial(&client, args.get(3).map(String::as_str), &aliases)?;
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            let (w, h, data) = remote
                .get_frame(max_size, FrameFormat::Jpeg, 85)
                .map_err(|e| format!("{e:?}"))?;
            fs::write(save_path, &data).map_err(|e| e.to_string())?;
            println!("Saved {w}x{h} screenshot -> {save_path} ({} bytes)", data.len());
        }
        "tap" => {
            let x: i32 = args.get(1).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli tap <x> <y> [serial_or_alias]")?;
            let y: i32 = args.get(2).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli tap <x> <y> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(3).map(String::as_str), &aliases)?;
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            remote.tap_fast(x, y).map_err(|e| format!("{e:?}"))?;
            println!("Tapped ({x}, {y}) on {serial}");
        }
        "swipe" => {
            let x1: i32 = args.get(1).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]")?;
            let y1: i32 = args.get(2).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]")?;
            let x2: i32 = args.get(3).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]")?;
            let y2: i32 = args.get(4).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]")?;
            let dur_ms: u64 = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(300);
            let serial_arg = if args.get(5).and_then(|s| s.parse::<u64>().ok()).is_some() {
                args.get(6).map(String::as_str)
            } else {
                args.get(5).map(String::as_str)
            };
            let serial = pick_serial(&client, serial_arg, &aliases)?;
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            remote.timed_swipe((x1, y1), (x2, y2), Duration::from_millis(dur_ms)).map_err(|e| format!("{e:?}"))?;
            println!("Swiped ({x1},{y1}) -> ({x2},{y2}) on {serial}");
        }
        "key" => {
            let keycode: i32 = args.get(1).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli key <keycode> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            remote.inject_key(keycode).map_err(|e| format!("{e:?}"))?;
            println!("Sent keycode {keycode} on {serial}");
        }
        "logcat" => {
            let mut lines_count: usize = 50;
            let mut pos: Vec<&str> = Vec::new();
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--lines" {
                    lines_count = args.get(i + 1).and_then(|s| s.parse().ok()).ok_or("usage: box-device-cli logcat [filter] [--lines N] [serial_or_alias]")?;
                    i += 2;
                } else {
                    pos.push(args[i].as_str());
                    i += 1;
                }
            }
            let (filter, explicit) = match pos.as_slice() {
                [] => (None, None),
                [a] if aliases.contains_key(*a) => (None, Some(*a)),
                [a] => (Some(*a), None),
                [f, s, ..] => (Some(*f), Some(*s)),
            };
            let serial = pick_serial(&client, explicit, &aliases)?;
            for line in client.recent_logcat(&serial, filter, lines_count).map_err(|e| e.to_string())? {
                println!("{line}");
            }
        }
        "forwards" => {
            for f in client.list_forwards().map_err(|e| e.to_string())? {
                println!("{}\t{}\t{}", f.serial, f.local, f.remote);
            }
        }
        "forward" => {
            let local = args.get(1).ok_or("usage: box-device-cli forward <local> <remote> [serial_or_alias]")?;
            let remote = args.get(2).ok_or("usage: box-device-cli forward <local> <remote> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(3).map(String::as_str), &aliases)?;
            client.forward(&serial, local, remote).map_err(|e| e.to_string())?;
            println!("Forwarded {local} -> {remote} on {serial}");
        }
        "kill-forward" => {
            let local = args.get(1).ok_or("usage: box-device-cli kill-forward <local> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            client.kill_forward(&serial, local).map_err(|e| e.to_string())?;
            println!("Removed forward {local} on {serial}");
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
                .ok_or("usage: box-device-cli type <text> [--clear] [--no-paste] [serial_or_alias]")?;
            let explicit = pos.get(1).copied();
            let serial = pick_serial(&client, explicit, &aliases)?;
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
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
            }
            remote.set_clipboard(text, paste).map_err(|e| format!("{e:?}"))?;
            println!("Typed {} chars on {serial} (paste={paste}, clear_first={clear_first})", text.chars().count());
        }
        "upgrade-agent" => {
            let target = args.get(1).filter(|_| args.len() == 2)
                .ok_or("usage: box-device-cli upgrade-agent <serial_or_alias>")?;
            let serial = pick_serial(&client, Some(target), &aliases)?;
            let agent = box_device_client::agent::embedded().ok_or("this build has no embedded Android agent")?;
            agent.upgrade_control(&client, &serial)?;
            println!("Agent {} ready on {serial}", agent.id);
        }
        "disconnect" => {
            let addr = args.get(1).ok_or("usage: box-device-cli disconnect <ip:port>")?;
            println!("{}", client.disconnect_wireless(addr).map_err(|e| e.to_string())?);
        }
        "install" => {
            let apk = args.get(1).ok_or("usage: box-device-cli install <apk_path> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            let res = client.install_apk(&serial, Path::new(apk), true).map_err(|e| e.to_string())?;
            println!("{}", res.stdout_lossy().trim());
        }
        "uninstall" => {
            let pkg = args.get(1).ok_or("usage: box-device-cli uninstall <package> --yes [serial_or_alias]")?;
            let confirmed = args.iter().any(|a| a == "--yes");
            let explicit = args.iter().skip(2).find(|a| a.as_str() != "--yes").map(String::as_str);
            let serial = pick_serial(&client, explicit, &aliases)?;
            let res = client.uninstall_app(&serial, pkg, false, confirmed).map_err(|e| e.to_string())?;
            println!("{}", res.stdout_lossy().trim());
        }
        "reverses" => {
            let serial = pick_serial(&client, args.get(1).map(String::as_str), &aliases)?;
            for r in client.list_reverses(&serial).map_err(|e| e.to_string())? {
                println!("{}\t{}\t{}", r.serial, r.remote, r.local);
            }
        }
        "reverse" => {
            let remote = args.get(1).ok_or("usage: box-device-cli reverse <remote> <local> [serial_or_alias]")?;
            let local = args.get(2).ok_or("usage: box-device-cli reverse <remote> <local> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(3).map(String::as_str), &aliases)?;
            client.reverse(&serial, remote, local).map_err(|e| e.to_string())?;
            println!("Reversed {remote} -> {local} on {serial}");
        }
        "kill-reverse" => {
            let remote = args.get(1).ok_or("usage: box-device-cli kill-reverse <remote> [serial_or_alias]")?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str), &aliases)?;
            client.kill_reverse(&serial, remote).map_err(|e| e.to_string())?;
            println!("Removed reverse {remote} on {serial}");
        }
        _ => {
            return Err(format!("unknown device command {cmd:?}\n{}", usage()));
        }
    }
    Ok(())
}

pub fn run_legacy() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("Error: {e}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_and_usage_are_available_without_adb() {
        assert!(run(&["--version".to_owned()]).is_ok());
        assert!(run(&["-h".to_owned()]).is_ok());
        assert!(version().starts_with("box-device-cli "));
        assert!(usage().contains("dump-ui"));
    }

    #[test]
    fn parse_wlan_ip_extracts_ipv4() {
        let sample = "26: wlan0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500\n    inet 192.168.1.5/24 brd 192.168.1.255 scope global wlan0\n";
        assert_eq!(parse_wlan_ip(sample).as_deref(), Some("192.168.1.5"));
        assert_eq!(parse_wlan_ip("no inet here"), None);
    }

    #[test]
    fn alias_roundtrip_and_resolution() {
        let mut dir = env::temp_dir();
        dir.push("box_device_cli_alias_test.conf");
        let mut map = BTreeMap::new();
        map.insert("pixel5-work".to_owned(), "08101FDD4000BP".to_owned());
        save_aliases(&dir, &map).unwrap();
        let loaded = load_aliases(&dir);
        assert_eq!(loaded.get("pixel5-work").map(String::as_str), Some("08101FDD4000BP"));
        let _ = fs::remove_file(&dir);
    }
}
