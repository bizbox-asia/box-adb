//! Pure-Rust host CLI (`box-device-cli`) with device aliases, wireless pairing, app launcher, and UI inspection.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::Duration;

use box_adb::{
    AdbClient, ForwardLease, default_alias_path as adb_default_alias_path, resolve_target,
};
use box_device_client::RemoteClient;
use box_device_proto::ControlMsg;
use box_ui_tree::{By, dump_ui_via_adb, find_all};

fn default_alias_path() -> PathBuf {
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_owned());
    PathBuf::from(home).join(".config/box-remote/devices.conf")
}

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

fn connect_remote(adb: &AdbClient, serial: &str) -> Result<(RemoteClient, ForwardLease), String> {
    let lease = adb
        .acquire_forward(serial, Some(27183), "localabstract:pixel5_remote_ctrl")
        .map_err(|e| e.to_string())?;
    if let Ok(mut c) = RemoteClient::connect(("127.0.0.1", lease.port))
        && c.ping(1).is_ok()
    {
        return Ok((c, lease));
    }

    let home = env::var("HOME").unwrap_or_else(|_| ".".to_owned());
    let dex_path = [
        Path::new("target/android-shim/classes.dex").to_path_buf(),
        Path::new("../../target/android-shim/classes.dex").to_path_buf(),
        PathBuf::from(&home).join(".config/box-remote/classes.dex"),
    ]
    .into_iter()
    .find(|p| p.exists())
    .ok_or("classes.dex not found")?;
    let so_path = [
        Path::new("target/aarch64-linux-android/release/libbox_device_agent.so").to_path_buf(),
        Path::new("../../target/aarch64-linux-android/release/libbox_device_agent.so").to_path_buf(),
        PathBuf::from(&home).join(".config/box-remote/libbox_device_agent.so"),
    ]
    .into_iter()
    .find(|p| p.exists())
    .ok_or("libbox_device_agent.so not found")?;

    push_if_needed(adb, serial, &dex_path, "/data/local/tmp/classes.dex", 0o644)?;
    push_if_needed(adb, serial, &so_path, "/data/local/tmp/libbox_device_agent.so", 0o755)?;

    let adb_bg = adb.clone();
    let serial_bg = serial.to_owned();
    thread::spawn(move || {
        let _ = adb_bg.shell_long_lived(
            &serial_bg,
            "CLASSPATH=/data/local/tmp/classes.dex app_process / com.pixel5remote.Server /data/local/tmp/libbox_device_agent.so pixel5_remote_ctrl '' '' 1280",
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

fn run(args: &[String]) -> Result<(), String> {
    let cmd = args.first().map(String::as_str).unwrap_or("help");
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
                .unwrap_or_else(|| remote.rsplit('/').next().unwrap_or("pulled.bin"));
            let serial = pick_serial(&client, args.get(3).map(String::as_str), &aliases)?;
            let bytes = client.sync_recv(&serial, remote).map_err(|e| e.to_string())?;
            fs::write(local, &bytes).map_err(|e| e.to_string())?;
            println!("Pulled {remote} -> {local} ({} bytes)", bytes.len());
        }
        "dump-ui" => {
            let serial = pick_serial(&client, args.get(1).map(String::as_str), &aliases)?;
            let nodes = dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;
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
            let nodes = dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;
            let mut matches = find_all(&nodes, &By::TextContains(query));
            matches.extend(find_all(&nodes, &By::DescContains(query)));
            for m in matches {
                let pt = m.bounds.map(|b| b.jittered_point(1));
                println!("tap={pt:?} id={} desc={:?} text={:?}", m.resource_id, m.content_desc, m.text);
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
            let _ = adb_default_alias_path();
            println!("Usage: box-device-cli <devices|alias|pair|connect|disconnect|status|apps|launch|ls|pull|type|install|uninstall|reverse|reverses|kill-reverse|dump-ui|find-text>");
        }
    }
    Ok(())
}

fn main() {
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
