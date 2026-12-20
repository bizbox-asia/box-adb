//! Pure-Rust host CLI (`box-device-cli`) with device aliases, wireless pairing, app launcher, and UI inspection.

pub mod daemon;
pub mod record;
pub mod shm;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::Duration;

use box_adb::{
    AdbClient, ForwardLease, InstallOptions, default_alias_path, load_aliases_checked,
    resolve_target,
};
use box_device_client::RemoteClient;
use box_device_proto::{ControlMsg, DisplayPowerMode, FrameFormat};
use box_ui_tree::{By, Rect, UiNode, dump_ui_via_adb, find_all};

pub(crate) fn save_aliases(path: &Path, map: &BTreeMap<String, String>) -> Result<(), String> {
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
    let env_serial = env::var("ANDROID_SERIAL").ok().filter(|s| !s.is_empty());
    let target = explicit.or(env_serial.as_deref());
    resolve_target(&devices, aliases, target).map_err(|e| e.to_string())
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

pub(crate) fn parse_wlan_ip_pub(ip_out: &str) -> Option<String> {
    parse_wlan_ip(ip_out)
}

pub(crate) fn subcommand_help_pub(prog: &str, cmd: &str) -> Option<String> {
    subcommand_help(prog, cmd)
}

pub(crate) fn connect_remote(adb: &AdbClient, serial: &str) -> Result<(RemoteClient, ForwardLease), String> {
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
    "Usage: box-device-cli [-s|--serial <serial_or_alias>] [--direct-usb] <devices|alias|pair|connect|disconnect|status|apps|launch|force-stop|ls|pull|push|screenshot|screen|clipboard|tap|long-press|swipe|key|type|shell|logcat|install|uninstall|forward|forwards|kill-forward|reverse|reverses|kill-reverse|dump-ui|find-text|upgrade-agent>"
}

fn subcommand_help(prog: &str, cmd: &str) -> Option<String> {
    let msg = match cmd {
        "devices" => format!("Usage: {prog} devices\nList connected ADB devices and aliases."),
        "alias" => format!("Usage: {prog} alias <set <name> <serial>|remove <name>|list>\nManage device aliases in ~/.config/box-remote/devices.conf."),
        "pair" => format!("Usage: {prog} pair <ip:port> <code>\nPair with an Android 11+ device over Wireless Debugging."),
        "connect" => format!("Usage: {prog} connect <ip:port>\nConnect to a networked ADB device."),
        "disconnect" => format!("Usage: {prog} disconnect [ip:port]\nDisconnect from a networked ADB device (or all if omitted)."),
        "status" => format!("Usage: {prog} status [serial_or_alias]\nShow device model, Android version, and Wi-Fi IP."),
        "apps" => format!("Usage: {prog} apps [filter] [serial_or_alias]\nList installed third-party packages."),
        "launch" => format!("Usage: {prog} launch <package> [serial_or_alias]\nLaunch an app by package name."),
        "force-stop" | "stop" => format!("Usage: {prog} force-stop <package> [serial_or_alias]\nForce-stop an app by package name."),
        "ls" => format!("Usage: {prog} ls [remote_path] [serial_or_alias]\nList a directory on the device."),
        "pull" => format!("Usage: {prog} pull <remote_path> [local_path] [serial_or_alias]\nPull a file from the device."),
        "push" => format!("Usage: {prog} push <local_path> <remote_path> [serial_or_alias]\nPush a file to the device."),
        "screenshot" | "screencap" => format!("Usage: {prog} screenshot [save_path] [max_size] [serial_or_alias]\nCapture a screenshot via the fast agent."),
        "screen" => format!("Usage: {prog} screen <on|off|wake> [serial_or_alias]\nControl device display power or wake state."),
        "clipboard" => format!("Usage: {prog} clipboard <get|set <text> [--paste]> [serial_or_alias]\nRead or write device clipboard via the fast agent."),
        "tap" => format!("Usage: {prog} tap <x> <y> [serial_or_alias]\nTap screen coordinates."),
        "long-press" => format!("Usage: {prog} long-press <x> <y> [duration_ms] [serial_or_alias]\nLong-press screen coordinates (default 600 ms)."),
        "swipe" => format!("Usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]\nSwipe between screen coordinates (default 300 ms)."),
        "key" => format!("Usage: {prog} key <keycode> [serial_or_alias]\nSend an Android KeyEvent keycode."),
        "type" => format!("Usage: {prog} type <text> [--clear] [--no-paste] [serial_or_alias]\nType UTF-8 text on the device via clipboard paste."),
        "shell" => format!("Usage: {prog} [-s <serial_or_alias>] shell <command...>\nRun a shell command on the device."),
        "logcat" => format!("Usage: {prog} logcat [filter] [-d] [-t N|--lines N] [serial_or_alias]\nPrint recent logcat lines (default 50)."),
        "install" => format!("Usage: {prog} install [-r|-t|-d|-g|-l] <apk_path> [serial_or_alias]\nInstall an APK onto the device."),
        "uninstall" => format!("Usage: {prog} uninstall [-k] <package> --yes [serial_or_alias]\nUninstall a package (requires --yes)."),
        "forwards" => format!("Usage: {prog} forwards\nList active ADB port forwards."),
        "forward" => format!("Usage: {prog} forward [--no-rebind] <local> <remote> [serial_or_alias] | --list | --remove <local> | --remove-all\nCreate, list, or remove ADB port forwards."),
        "kill-forward" => format!("Usage: {prog} kill-forward <local> [serial_or_alias]\nRemove an ADB port forward."),
        "reverses" => format!("Usage: {prog} reverses [serial_or_alias]\nList active ADB reverse port mappings."),
        "reverse" => format!("Usage: {prog} reverse [--no-rebind] <remote> <local> [serial_or_alias] | --list | --remove <remote> | --remove-all\nCreate, list, or remove ADB reverse port mappings."),
        "kill-reverse" => format!("Usage: {prog} kill-reverse <remote> [serial_or_alias]\nRemove an ADB reverse port mapping."),
        "dump-ui" => format!("Usage: {prog} dump-ui [serial_or_alias]\nDump interactive UI nodes."),
        "find-text" => format!("Usage: {prog} find-text <query> [serial_or_alias]\nFind UI nodes matching text or content-desc."),
        "upgrade-agent" => format!("Usage: {prog} upgrade-agent <serial_or_alias>\nHand off and upgrade the on-device agent."),
        _ => return None,
    };
    Some(msg)
}

fn to_ui_nodes(nodes: Vec<box_device_proto::UiNodeBin>) -> Vec<UiNode> {
    nodes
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
        .collect()
}

fn fast_or_adb_ui_nodes(adb: &AdbClient, serial: &str) -> Result<Vec<UiNode>, String> {
    if let Ok((mut remote, _lease)) = connect_remote(adb, serial) {
        let bin_nodes = remote
            .get_ui_snapshot(false)
            .map(|snap| snap.nodes)
            .or_else(|_| remote.get_ui_tree_bin());
        if let Ok(nodes) = bin_nodes {
            return Ok(to_ui_nodes(nodes));
        }
    }
    dump_ui_via_adb(adb, serial).map_err(|e| e.to_string())
}

/// Record the UI element under a pointer point for the active action step.
fn note_pointer_target(adb: &AdbClient, serial: &str, x: i32, y: i32) {
    if !record::is_active() {
        return;
    }
    if let Ok(nodes) = fast_or_adb_ui_nodes(adb, serial)
        && let Some(target) = record::target_at(&nodes, x, y)
    {
        record::note_target(target);
    }
}

#[cfg(test)]
fn version() -> String {
    format!("box-device-cli {}", env!("CARGO_PKG_VERSION"))
}

pub fn run(args: &[String]) -> Result<(), String> {
    run_with_prog("box-device-cli", args)
}

pub fn run_with_prog(prog: &str, args: &[String]) -> Result<(), String> {
    record::with_recording(args, || run_with_prog_inner(prog, args))
}

fn run_with_prog_inner(prog: &str, args: &[String]) -> Result<(), String> {
    let mut global_target: Option<String> = None;
    let mut direct_usb = false;
    let mut rest_owned: Vec<String> = Vec::with_capacity(args.len());
    let mut idx = 0;
    while idx < args.len() {
        let a = &args[idx];
        let is_pass_subcmd = rest_owned
            .first()
            .is_some_and(|c| matches!(c.as_str(), "shell" | "type"));
        if !is_pass_subcmd && a == "--direct-usb" {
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
            && let Some(val) = a
                .strip_prefix("--serial=")
                .or_else(|| if rest_owned.is_empty() { a.strip_prefix("-s").filter(|v| !v.is_empty()) } else { None })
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
            let bin = prog.split_whitespace().next().unwrap_or(prog);
            println!("{bin} {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "-h" | "--help" | "help" => {
            println!("{}", usage().replace("box-device-cli", prog));
            return Ok(());
        }
        _ => {}
    }
    if args.len() == 2
        && (args[1] == "--help" || (args[1] == "-h" && !matches!(cmd, "shell" | "type")))
        && let Some(help) = subcommand_help(prog, cmd)
    {
        println!("{help}");
        return Ok(());
    }
    let alias_path = default_alias_path();
    let mut aliases = load_aliases_checked(&alias_path).map_err(|e| e.to_string())?;

    if cmd == "alias" {
        let sub = args.get(1).map(String::as_str).unwrap_or("list");
        match sub {
            "set" => {
                let name = args.get(2).ok_or_else(|| format!("usage: {prog} alias set <name> <serial>"))?;
                let serial = args.get(3).ok_or_else(|| format!("usage: {prog} alias set <name> <serial>"))?;
                aliases.insert(name.clone(), serial.clone());
                save_aliases(&alias_path, &aliases)?;
                println!("Saved alias {name} -> {serial}");
            }
            "remove" | "rm" => {
                let name = args.get(2).ok_or_else(|| format!("usage: {prog} alias remove <name>"))?;
                if aliases.remove(name).is_some() {
                    save_aliases(&alias_path, &aliases)?;
                    println!("Removed alias {name}");
                } else {
                    return Err(format!("alias '{name}' not found"));
                }
            }
            "list" => {
                for (k, v) in &aliases {
                    println!("{k}\t{v}");
                }
            }
            _ => return Err(format!("usage: {prog} alias <set|remove|list>")),
        }
        return Ok(());
    }

    if direct_usb && cmd == "devices" {
        for d in box_adb::usb::list_usb_adb_devices().map_err(|e| e.to_string())? {
            let serial = d.serial.as_deref().unwrap_or("-");
            let alias = aliases
                .iter()
                .find(|(_, v)| v.as_str() == serial)
                .map(|(k, _)| k.as_str())
                .unwrap_or("-");
            println!(
                "{}\t{}\tDirectUsb\tvid={:04x}\tpid={:04x}\tproduct={}",
                alias,
                serial,
                d.vendor_id,
                d.product_id,
                d.product.as_deref().unwrap_or("-")
            );
        }
        return Ok(());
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
            let addr = args.get(1).ok_or_else(|| format!("usage: {prog} pair <ip:port> <code>"))?;
            let code = args.get(2).ok_or_else(|| format!("usage: {prog} pair <ip:port> <code>"))?;
            println!("{}", client.pair(addr, code).map_err(|e| e.to_string())?);
        }
        "connect" => {
            let addr = args.get(1).ok_or_else(|| format!("usage: {prog} connect <ip:port>"))?;
            println!("{}", client.connect_wireless(addr).map_err(|e| e.to_string())?);
        }
        "status" => {
            let serial = pick_serial(&client, args.get(1).map(String::as_str).or(global_target.as_deref()), &aliases)?;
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
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            for pkg in client.list_apps(&serial).map_err(|e| e.to_string())? {
                if filter.is_none_or(|f| pkg.contains(f)) {
                    println!("{pkg}");
                }
            }
        }
        "launch" => {
            let pkg = args.get(1).ok_or_else(|| format!("usage: {prog} launch <package> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            client.launch_app(&serial, pkg).map_err(|e| e.to_string())?;
            println!("Launched {pkg} on {serial}");
        }
        "ls" => {
            let remote = args.get(1).map(String::as_str).unwrap_or("/sdcard");
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            for e in client.sync_list(&serial, remote).map_err(|e| e.to_string())? {
                if e.name != "." && e.name != ".." {
                    println!("{:>10}  {:o}  {}", e.size, e.mode, e.name);
                }
            }
        }
        "pull" => {
            let remote = args.get(1).ok_or_else(|| format!("usage: {prog} pull <remote_path> [local_path] [serial_or_alias]"))?;
            let basename = remote
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("pulled.bin");
            let local_arg = args.get(2).map(String::as_str).unwrap_or(basename);
            let local_path = if Path::new(local_arg).is_dir() {
                Path::new(local_arg).join(basename)
            } else {
                PathBuf::from(local_arg)
            };
            let serial = pick_serial(&client, args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let bytes = client.sync_recv(&serial, remote).map_err(|e| e.to_string())?;
            fs::write(&local_path, &bytes).map_err(|e| e.to_string())?;
            println!("Pulled {remote} -> {} ({} bytes)", local_path.display(), bytes.len());
        }
        "dump-ui" => {
            let serial = pick_serial(&client, args.get(1).map(String::as_str).or(global_target.as_deref()), &aliases)?;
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
            let query = args.get(1).ok_or_else(|| format!("usage: {prog} find-text <query> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let nodes = fast_or_adb_ui_nodes(&client, &serial)?;
            let mut matches = find_all(&nodes, &By::TextContains(query));
            matches.extend(find_all(&nodes, &By::DescContains(query)));
            for m in matches {
                let pt = m.bounds.map(|b| b.jittered_point(1));
                println!("tap={pt:?} id={} desc={:?} text={:?}", m.resource_id, m.content_desc, m.text);
            }
        }
        "force-stop" | "stop" => {
            let pkg = args.get(1).ok_or_else(|| format!("usage: {prog} force-stop <package> [serial_or_alias]"))?;
            if pkg.is_empty()
                || !pkg.contains('.')
                || !pkg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
            {
                return Err(format!("invalid package name: {pkg}"));
            }
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            client.shell(&serial, &format!("am force-stop '{pkg}'")).map_err(|e| e.to_string())?;
            println!("Stopped {pkg} on {serial}");
        }
        "push" => {
            let local = args.get(1).ok_or_else(|| format!("usage: {prog} push <local_path> <remote_path> [serial_or_alias]"))?;
            let remote = args.get(2).ok_or_else(|| format!("usage: {prog} push <local_path> <remote_path> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let data = fs::read(local).map_err(|e| e.to_string())?;
            client.sync_send(&serial, remote, 0o644, 1_700_000_000, &data).map_err(|e| e.to_string())?;
            println!("Pushed {local} -> {remote} ({} bytes)", data.len());
        }
        "screenshot" | "screencap" => {
            let save_path = args.get(1).map(String::as_str).unwrap_or("screenshot.jpg");
            let max_size: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
            let serial = pick_serial(&client, args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            if max_size == 0
                && let Some((w, h, data)) = shm::read_fresh_jpeg(&serial, 500)
            {
                fs::write(save_path, &data).map_err(|e| e.to_string())?;
                println!("Saved {w}x{h} screenshot -> {save_path} ({} bytes, shm)", data.len());
                return Ok(());
            }
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            let (w, h, data) = remote
                .get_frame(max_size, FrameFormat::Jpeg, 85)
                .map_err(|e| format!("{e:?}"))?;
            fs::write(save_path, &data).map_err(|e| e.to_string())?;
            println!("Saved {w}x{h} screenshot -> {save_path} ({} bytes)", data.len());
        }
        "tap" => {
            let x: i32 = args.get(1).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} tap <x> <y> [serial_or_alias]"))?;
            let y: i32 = args.get(2).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} tap <x> <y> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(3).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            note_pointer_target(&client, &serial, x, y);
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            remote.tap_fast(x, y).map_err(|e| format!("{e:?}"))?;
            println!("Tapped ({x}, {y}) on {serial}");
        }
        "swipe" => {
            let x1: i32 = args.get(1).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let y1: i32 = args.get(2).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let x2: i32 = args.get(3).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let y2: i32 = args.get(4).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]"))?;
            let dur_ms: u64 = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(300);
            let serial_arg = if args.get(5).and_then(|s| s.parse::<u64>().ok()).is_some() {
                args.get(6).map(String::as_str)
            } else {
                args.get(5).map(String::as_str)
            };
            let serial = pick_serial(&client, serial_arg.or(global_target.as_deref()), &aliases)?;
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            remote.timed_swipe((x1, y1), (x2, y2), Duration::from_millis(dur_ms)).map_err(|e| format!("{e:?}"))?;
            println!("Swiped ({x1},{y1}) -> ({x2},{y2}) on {serial}");
        }
        "key" => {
            let keycode: i32 = args.get(1).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} key <keycode> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            remote.inject_key(keycode).map_err(|e| format!("{e:?}"))?;
            println!("Sent keycode {keycode} on {serial}");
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
                            .ok_or_else(|| format!("usage: {prog} logcat [filter] [-d] [-t N|--lines N] [serial_or_alias]"))?;
                        i += 2;
                    }
                    "-d" => {
                        i += 1;
                    }
                    s if s.starts_with("--lines=") => {
                        lines_count = s["--lines=".len()..]
                            .parse()
                            .map_err(|_| format!("usage: {prog} logcat [filter] [-d] [-t N|--lines N] [serial_or_alias]"))?;
                        i += 1;
                    }
                    _ => {
                        pos.push(args[i].as_str());
                        i += 1;
                    }
                }
            }
            let connected_serials: Vec<String> = client
                .list_devices()
                .map(|ds| ds.into_iter().map(|d| d.serial).collect())
                .unwrap_or_default();
            let (filter, explicit) = match pos.as_slice() {
                [] => (None, None),
                [a] if aliases.contains_key(*a) || connected_serials.iter().any(|s| s == a) => (None, Some(*a)),
                [a] => (Some(*a), None),
                [f, s, ..] => (Some(*f), Some(*s)),
            };
            let serial = pick_serial(&client, explicit.or(global_target.as_deref()), &aliases)?;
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
            let norebind = args.iter().skip(1).any(|a| a == "--no-rebind");
            let filtered: Vec<&str> = args
                .iter()
                .skip(1)
                .map(String::as_str)
                .filter(|a| *a != "--no-rebind")
                .collect();
            match filtered.first().copied() {
                Some("--list") => {
                    for f in client.list_forwards().map_err(|e| e.to_string())? {
                        println!("{}\t{}\t{}", f.serial, f.local, f.remote);
                    }
                }
                Some("--remove-all") => {
                    let target = filtered.get(1).copied().or(global_target.as_deref());
                    let serial = pick_serial(&client, target, &aliases)?;
                    let forwards = client.list_forwards().map_err(|e| e.to_string())?;
                    let mut count = 0usize;
                    for f in forwards.into_iter().filter(|f| f.serial == serial) {
                        client.kill_forward(&serial, &f.local).map_err(|e| e.to_string())?;
                        count += 1;
                    }
                    println!("Removed {count} forward(s) on {serial}");
                }
                Some("--remove") => {
                    let local = filtered.get(1).copied().ok_or_else(|| format!("usage: {prog} forward --remove <local> [serial_or_alias]"))?;
                    let serial = pick_serial(&client, filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    client.kill_forward(&serial, local).map_err(|e| e.to_string())?;
                    println!("Removed forward {local} on {serial}");
                }
                _ => {
                    let local = filtered.first().copied().ok_or_else(|| format!("usage: {prog} forward <local> <remote> [serial_or_alias]"))?;
                    let remote = filtered.get(1).copied().ok_or_else(|| format!("usage: {prog} forward <local> <remote> [serial_or_alias]"))?;
                    let serial = pick_serial(&client, filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    if norebind {
                        client.forward_norebind(&serial, local, remote).map_err(|e| e.to_string())?;
                    } else {
                        client.forward(&serial, local, remote).map_err(|e| e.to_string())?;
                    }
                    println!("Forwarded {local} -> {remote} on {serial}");
                }
            }
        }
        "kill-forward" => {
            let local = args.get(1).ok_or_else(|| format!("usage: {prog} kill-forward <local> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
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
                .ok_or_else(|| format!("usage: {prog} type <text> [--clear] [--no-paste] [serial_or_alias]"))?;
            let explicit = pos.get(1).copied();
            let serial = pick_serial(&client, explicit.or(global_target.as_deref()), &aliases)?;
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
        "long-press" => {
            let x: i32 = args.get(1).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} long-press <x> <y> [duration_ms] [serial_or_alias]"))?;
            let y: i32 = args.get(2).and_then(|s| s.parse().ok()).ok_or_else(|| format!("usage: {prog} long-press <x> <y> [duration_ms] [serial_or_alias]"))?;
            let dur_ms: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(600);
            let serial_arg = if args.get(3).and_then(|s| s.parse::<u64>().ok()).is_some() {
                args.get(4).map(String::as_str)
            } else {
                args.get(3).map(String::as_str)
            };
            let serial = pick_serial(&client, serial_arg.or(global_target.as_deref()), &aliases)?;
            note_pointer_target(&client, &serial, x, y);
            let (mut remote, _lease) = connect_remote(&client, &serial)?;
            remote.timed_swipe((x, y), (x, y), Duration::from_millis(dur_ms)).map_err(|e| format!("{e:?}"))?;
            println!("Long-pressed ({x}, {y}) for {dur_ms} ms on {serial}");
        }
        "screen" => {
            let state = args.get(1).map(String::as_str).ok_or_else(|| format!("usage: {prog} screen <on|off|wake> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            match state {
                "on" => {
                    if let Ok((mut remote, _lease)) = connect_remote(&client, &serial) {
                        remote.set_display_power(DisplayPowerMode::On).map_err(|e| format!("{e:?}"))?;
                    } else {
                        client.shell(&serial, "input keyevent 224").map_err(|e| e.to_string())?;
                    }
                }
                "off" => {
                    if let Ok((mut remote, _lease)) = connect_remote(&client, &serial) {
                        remote.set_display_power(DisplayPowerMode::Off).map_err(|e| format!("{e:?}"))?;
                    } else {
                        client.shell(&serial, "input keyevent 223").map_err(|e| e.to_string())?;
                    }
                }
                "wake" => {
                    client.shell(&serial, "input keyevent 224").map_err(|e| e.to_string())?;
                }
                _ => return Err(format!("usage: {prog} screen <on|off|wake> [serial_or_alias]")),
            }
            println!("Screen {state} on {serial}");
        }
        "clipboard" => {
            let sub = args.get(1).map(String::as_str).ok_or_else(|| format!("usage: {prog} clipboard <get|set <text> [--paste]> [serial_or_alias]"))?;
            match sub {
                "get" => {
                    let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
                    let (mut remote, _lease) = connect_remote(&client, &serial)?;
                    println!("{}", remote.get_clipboard().map_err(|e| format!("{e:?}"))?);
                }
                "set" => {
                    let paste = args.iter().skip(2).any(|a| a == "--paste");
                    let pos: Vec<&str> = args.iter().skip(2).filter(|a| a.as_str() != "--paste").map(String::as_str).collect();
                    let text = pos.first().copied().ok_or_else(|| format!("usage: {prog} clipboard set <text> [--paste] [serial_or_alias]"))?;
                    let serial = pick_serial(&client, pos.get(1).copied().or(global_target.as_deref()), &aliases)?;
                    let (mut remote, _lease) = connect_remote(&client, &serial)?;
                    remote.set_clipboard(text, paste).map_err(|e| format!("{e:?}"))?;
                    println!("Set clipboard ({} chars, paste={paste}) on {serial}", text.chars().count());
                }
                _ => return Err(format!("usage: {prog} clipboard <get|set <text> [--paste]> [serial_or_alias]")),
            }
        }
        "shell" => {
            if args.len() < 2 {
                return Err(format!("usage: {prog} [-s <serial_or_alias>] shell <command...>"));
            }
            let shell_cmd = args[1..].join(" ");
            let serial = pick_serial(&client, global_target.as_deref(), &aliases)?;
            let res = client.shell_v2(&serial, &shell_cmd).map_err(|e| e.to_string())?;
            print!("{}", res.stdout_lossy());
            let err = res.stderr_lossy();
            if !err.is_empty() {
                eprint!("{err}");
            }
            if let Some(code) = res.exit_code
                && code != 0
            {
                return Err(format!("shell exited with code {code}"));
            }
        }
        "upgrade-agent" => {
            let target = args
                .get(1)
                .map(String::as_str)
                .or(global_target.as_deref());
            let serial = pick_serial(&client, target, &aliases)?;
            let agent = box_device_client::agent::embedded().ok_or("this build has no embedded Android agent")?;
            agent.upgrade_control(&client, &serial)?;
            println!("Agent {} ready on {serial}", agent.id);
        }
        "disconnect" => {
            let addr = args.get(1).map(String::as_str).unwrap_or("");
            println!("{}", client.disconnect_wireless(addr).map_err(|e| e.to_string())?);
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
            let apk = pos
                .first()
                .copied()
                .ok_or_else(|| format!("usage: {prog} install [-r|-t|-d|-g|-l] <apk_path> [serial_or_alias]"))?;
            let serial = pick_serial(&client, pos.get(1).copied().or(global_target.as_deref()), &aliases)?;
            let res = client
                .install_apk_with_options(&serial, Path::new(apk), opts)
                .map_err(|e| e.to_string())?;
            println!("{}", res.stdout_lossy().trim());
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
            let explicit = pos.get(1).copied();
            let serial = pick_serial(&client, explicit.or(global_target.as_deref()), &aliases)?;
            let res = client.uninstall_app(&serial, pkg, keep_data, confirmed).map_err(|e| e.to_string())?;
            println!("{}", res.stdout_lossy().trim());
        }
        "reverses" => {
            let serial = pick_serial(&client, args.get(1).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            for r in client.list_reverses(&serial).map_err(|e| e.to_string())? {
                println!("{}\t{}\t{}", r.serial, r.remote, r.local);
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
                    let serial = pick_serial(&client, filtered.get(1).copied().or(global_target.as_deref()), &aliases)?;
                    for r in client.list_reverses(&serial).map_err(|e| e.to_string())? {
                        println!("{}\t{}\t{}", r.serial, r.remote, r.local);
                    }
                }
                Some("--remove-all") => {
                    let serial = pick_serial(&client, filtered.get(1).copied().or(global_target.as_deref()), &aliases)?;
                    let reverses = client.list_reverses(&serial).map_err(|e| e.to_string())?;
                    let mut count = 0usize;
                    for r in reverses {
                        client.kill_reverse(&serial, &r.remote).map_err(|e| e.to_string())?;
                        count += 1;
                    }
                    println!("Removed {count} reverse(s) on {serial}");
                }
                Some("--remove") => {
                    let remote = filtered.get(1).copied().ok_or_else(|| format!("usage: {prog} reverse --remove <remote> [serial_or_alias]"))?;
                    let serial = pick_serial(&client, filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    client.kill_reverse(&serial, remote).map_err(|e| e.to_string())?;
                    println!("Removed reverse {remote} on {serial}");
                }
                _ => {
                    let remote = filtered.first().copied().ok_or_else(|| format!("usage: {prog} reverse <remote> <local> [serial_or_alias]"))?;
                    let local = filtered.get(1).copied().ok_or_else(|| format!("usage: {prog} reverse <remote> <local> [serial_or_alias]"))?;
                    let serial = pick_serial(&client, filtered.get(2).copied().or(global_target.as_deref()), &aliases)?;
                    if norebind {
                        client.reverse_norebind(&serial, remote, local).map_err(|e| e.to_string())?;
                    } else {
                        client.reverse(&serial, remote, local).map_err(|e| e.to_string())?;
                    }
                    println!("Reversed {remote} -> {local} on {serial}");
                }
            }
        }
        "kill-reverse" => {
            let remote = args.get(1).ok_or_else(|| format!("usage: {prog} kill-reverse <remote> [serial_or_alias]"))?;
            let serial = pick_serial(&client, args.get(2).map(String::as_str).or(global_target.as_deref()), &aliases)?;
            client.kill_reverse(&serial, remote).map_err(|e| e.to_string())?;
            println!("Removed reverse {remote} on {serial}");
        }
        _ => {
            return Err(format!(
                "unknown device command {cmd:?}\n{}",
                usage().replace("box-device-cli", prog)
            ));
        }
    }
    Ok(())
}

/// Re-run action steps recorded by [`record`], optionally re-resolving pointer
/// targets by UI identity instead of raw coordinates.
pub fn replay_actions(
    path: &Path,
    options: &record::ReplayOptions,
) -> Result<record::ReplaySummary, String> {
    let steps = record::load_steps(path)?;
    let mut summary = record::ReplaySummary {
        total: steps.len(),
        ..Default::default()
    };
    let started = std::time::Instant::now();
    let client = if options.semantic && !options.dry_run {
        AdbClient::connect_default().ok()
    } else {
        None
    };
    let aliases = load_aliases_checked(&default_alias_path()).unwrap_or_default();
    let last = options.to.unwrap_or(steps.len());
    for (offset, step) in steps.iter().enumerate() {
        let number = offset + 1;
        if number < options.from || number > last {
            summary.skipped += 1;
            continue;
        }
        let mut argv = step.argv.clone();
        if options.semantic
            && !options.dry_run
            && let Some(target) = &step.target
        {
            let resolved = client.as_ref().and_then(|client| {
                let serial =
                    pick_serial(client, record::explicit_target(&argv).as_deref(), &aliases).ok()?;
                let nodes = fast_or_adb_ui_nodes(client, &serial).ok()?;
                record::find_target(&nodes, target)
            });
            match resolved {
                Some((x, y)) if record::rewrite_pointer(&mut argv, x, y) => {
                    summary.semantic_hits += 1;
                }
                _ => summary.semantic_fallbacks += 1,
            }
        }
        if options.dry_run {
            println!("[{number}] {}", argv.join(" "));
            summary.executed += 1;
            continue;
        }
        let result = record::without_recording(|| run_with_prog_inner("box-adb device", &argv));
        summary.executed += 1;
        match result {
            Ok(()) => summary.ok += 1,
            Err(err) => {
                summary.failed += 1;
                eprintln!("[{number}] failed: {err}");
                if !options.keep_going {
                    summary.skipped += steps.len() - number;
                    break;
                }
            }
        }
        if options.delay_ms > 0 {
            thread::sleep(Duration::from_millis(options.delay_ms));
        }
    }
    summary.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(summary)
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
        let loaded = load_aliases_checked(&dir).unwrap();
        assert_eq!(loaded.get("pixel5-work").map(String::as_str), Some("08101FDD4000BP"));
        let _ = fs::remove_file(&dir);
    }

    #[test]
    fn issue_shell_and_type_dash_h_not_hijacked_by_subcommand_help() {
        // Target a nonexistent serial so real execution returns Err(...) even when a phone is connected.
        let res_shell = run_with_prog(
            "box-adb device",
            &[
                "-s".to_owned(),
                "__nonexistent_serial__".to_owned(),
                "shell".to_owned(),
                "df".to_owned(),
                "-h".to_owned(),
            ],
        );
        assert!(
            res_shell.is_err(),
            "box-adb device shell df -h must NOT be hijacked by local subcommand_help"
        );

        let res_type = run_with_prog(
            "box-adb device",
            &[
                "-s".to_owned(),
                "__nonexistent_serial__".to_owned(),
                "type".to_owned(),
                "-h".to_owned(),
            ],
        );
        assert!(
            res_type.is_err(),
            "box-adb device type -h must NOT be hijacked by local subcommand_help"
        );
    }

    #[test]
    fn issue_stop_and_screencap_aliases_have_subcommand_help() {
        assert!(
            subcommand_help("box-adb device", "stop").is_some(),
            "stop alias should have subcommand help"
        );
        assert!(
            subcommand_help("box-adb device", "screencap").is_some(),
            "screencap alias should have subcommand help"
        );
    }

    #[test]
    fn issue_shell_forward_reverse_help_matches_implementation() {
        let shell_help = subcommand_help("box-adb device", "shell").unwrap();
        assert!(
            !shell_help.contains("shell <command> [serial_or_alias]"),
            "shell --help must not falsely document trailing [serial_or_alias], got: {shell_help}"
        );
        assert!(
            shell_help.contains("-s") && shell_help.contains("<command"),
            "shell --help should document -s before shell and <command...>, got: {shell_help}"
        );

        let fwd_help = subcommand_help("box-adb device", "forward").unwrap();
        assert!(
            fwd_help.contains("--list") && fwd_help.contains("--remove"),
            "forward --help should document --list and --remove, got: {fwd_help}"
        );

        let rev_help = subcommand_help("box-adb device", "reverse").unwrap();
        assert!(
            rev_help.contains("--list") && rev_help.contains("--remove"),
            "reverse --help should document --list and --remove, got: {rev_help}"
        );
    }

    #[test]
    fn issue_usage_lists_long_serial_and_no_hardcoded_legacy_prog_in_errors() {
        assert!(
            usage().contains("--serial"),
            "usage() should document --serial alongside -s"
        );

        for args in [
            vec!["pair".to_owned()],
            vec!["connect".to_owned()],
            vec!["force-stop".to_owned()],
        ] {
            let err = run_with_prog("box-adb device", &args).unwrap_err();
            assert!(
                !err.contains("box-device-cli"),
                "error for {args:?} should use prog name instead of hardcoded 'box-device-cli': {err}"
            );
        }
    }

    #[test]
    fn issue_device_supports_serial_equals_flag() {
        let res = run_with_prog(
            "box-adb device",
            &["--serial=pixel5".to_owned(), "--help".to_owned()],
        );
        assert!(
            res.is_ok(),
            "box-adb device --serial=pixel5 --help should be accepted, got: {res:?}"
        );
    }

    #[test]
    fn issue_upgrade_agent_respects_global_dash_s() {
        let err = run_with_prog(
            "box-adb device",
            &["-s".to_owned(), "pixel5".to_owned(), "upgrade-agent".to_owned()],
        )
        .unwrap_err();
        assert!(
            !err.starts_with("usage:"),
            "box-adb device -s pixel5 upgrade-agent should accept -s without usage error, got: {err}"
        );
    }

    #[test]
    fn issue_install_uninstall_logcat_accept_standard_adb_flags() {
        let tmp_apk = env::temp_dir().join("box_device_cli_dummy_test.apk");
        let _ = fs::write(&tmp_apk, b"PK\x03\x04");

        let install_err = run_with_prog(
            "box-adb device",
            &[
                "-s".to_owned(),
                "__nonexistent_serial__".to_owned(),
                "install".to_owned(),
                "-r".to_owned(),
                tmp_apk.display().to_string(),
            ],
        )
        .unwrap_err();
        let _ = fs::remove_file(&tmp_apk);
        assert!(
            !install_err.contains("APK not found: -r") && !install_err.starts_with("usage:"),
            "install -r <apk> should not treat -r as APK path, got: {install_err}"
        );

        let uninstall_err = run_with_prog(
            "box-adb device",
            &[
                "-s".to_owned(),
                "__nonexistent_serial__".to_owned(),
                "uninstall".to_owned(),
                "-k".to_owned(),
                "com.example.app".to_owned(),
                "--yes".to_owned(),
            ],
        )
        .unwrap_err();
        assert!(
            !uninstall_err.contains("invalid package") && !uninstall_err.starts_with("usage:"),
            "uninstall -k <pkg> --yes should not treat -k as package name, got: {uninstall_err}"
        );

        let logcat_d_err = run_with_prog(
            "box-adb device",
            &[
                "-s".to_owned(),
                "__nonexistent_serial__".to_owned(),
                "logcat".to_owned(),
                "-d".to_owned(),
            ],
        )
        .unwrap_err();
        assert!(
            !logcat_d_err.contains("logcat flags are not allowed"),
            "logcat -d should be accepted as standard adb flag, got: {logcat_d_err}"
        );

        let logcat_t_err = run_with_prog(
            "box-adb device",
            &[
                "-s".to_owned(),
                "__nonexistent_serial__".to_owned(),
                "logcat".to_owned(),
                "-t".to_owned(),
                "20".to_owned(),
            ],
        )
        .unwrap_err();
        assert!(
            !logcat_t_err.contains("logcat flags are not allowed") && !logcat_t_err.starts_with("usage:"),
            "logcat -t 20 should be accepted as alias for --lines 20, got: {logcat_t_err}"
        );
    }
}
