//! `box-adb device` command handlers (host).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use box_adb::{HostTransport, ShellOptions};

use crate::daemon::output::resolve_path;
use crate::daemon::state::DaemonState;

pub(crate) fn run(
    state: &DaemonState,
    cwd: &Path,
    args: &[String],
    global_target: Option<&str>,
    aliases: &BTreeMap<String, String>,
    out: &mut String,
    host_transport: HostTransport,
) -> Result<(), String> {
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let prog = "box-adb device";
    match cmd {
        "status" => {
            let serial =
                state.pick_serial(args.get(1).map(String::as_str).or(global_target), aliases)?;
            let model = state
                .adb
                .shell(&serial, "getprop ro.product.model")
                .map_err(|e| e.to_string())?;
            let device = state
                .adb
                .shell(&serial, "getprop ro.product.device")
                .map_err(|e| e.to_string())?;
            let release = state
                .adb
                .shell(&serial, "getprop ro.build.version.release")
                .map_err(|e| e.to_string())?;
            let wlan = state
                .adb
                .shell(&serial, "ip -f inet addr show wlan0")
                .unwrap_or_default();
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
                state.pick_serial(args.get(2).map(String::as_str).or(global_target), aliases)?;
            for pkg in state.adb.list_apps(&serial).map_err(|e| e.to_string())? {
                if filter.is_none_or(|f| pkg.contains(f)) {
                    out.push_str(&pkg);
                    out.push('\n');
                }
            }
        }
        "shell" => {
            let shell = crate::shell_args::parse(&args[1..]);
            if shell.command.is_empty() {
                return Err(format!(
                    "usage: {prog} [-s <serial_or_alias>] shell [-t|-T|-n] <command...>"
                ));
            }
            let serial =
                state.pick_serial_with_transport(global_target, aliases, host_transport)?;
            let (pty, _) = crate::shell_args::resolve_pty(shell.pty_requests, shell.no_pty, false);
            let options = ShellOptions {
                pty,
                term: Some(
                    std::env::var("TERM")
                        .ok()
                        .filter(|term| !term.is_empty())
                        .unwrap_or_else(|| "dumb".to_owned()),
                ),
                close_stdin: shell.close_stdin,
            };
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let code = state
                .adb
                .shell_v2_with_options(
                    &serial,
                    &shell.command,
                    &options,
                    None,
                    &mut stdout,
                    &mut stderr,
                )
                .map_err(|e| e.to_string())?;
            out.push_str(&String::from_utf8_lossy(&stdout));
            let err = String::from_utf8_lossy(&stderr);
            if !err.is_empty() {
                return Err(err.into_owned());
            }
            if let Some(code) = code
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
                [a] if aliases.contains_key(*a) || connected.iter().any(|s| s == a) => {
                    (None, Some(*a))
                }
                [a] => (Some(*a), None),
                [f, s, ..] => (Some(*f), Some(*s)),
            };
            let serial = state.pick_serial(explicit.or(global_target), aliases)?;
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
                state.pick_serial(args.get(2).map(String::as_str).or(global_target), aliases)?;
            for e in state
                .adb
                .sync_list(&serial, remote)
                .map_err(|e| e.to_string())?
            {
                if e.name != "." && e.name != ".." {
                    out.push_str(&format!("{:>10}  {:o}  {}\n", e.size, e.mode, e.name));
                }
            }
        }
        "pull" => {
            let remote = args.get(1).ok_or_else(|| {
                format!("usage: {prog} pull <remote_path> [local_path] [serial_or_alias]")
            })?;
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
                state.pick_serial(args.get(3).map(String::as_str).or(global_target), aliases)?;
            let bytes = state
                .adb
                .sync_recv(&serial, remote)
                .map_err(|e| e.to_string())?;
            fs::write(&local_path, &bytes).map_err(|e| e.to_string())?;
            out.push_str(&format!(
                "Pulled {remote} -> {} ({} bytes)\n",
                local_path.display(),
                bytes.len()
            ));
        }
        "push" => {
            let local_raw = args.get(1).ok_or_else(|| {
                format!("usage: {prog} push <local_path> <remote_path> [serial_or_alias]")
            })?;
            let remote = args.get(2).ok_or_else(|| {
                format!("usage: {prog} push <local_path> <remote_path> [serial_or_alias]")
            })?;
            let serial =
                state.pick_serial(args.get(3).map(String::as_str).or(global_target), aliases)?;
            let local_path = resolve_path(cwd, local_raw);
            let data = fs::read(&local_path).map_err(|e| e.to_string())?;
            state
                .adb
                .sync_send(&serial, remote, 0o644, 1_700_000_000, &data)
                .map_err(|e| e.to_string())?;
            out.push_str(&format!(
                "Pushed {local_raw} -> {remote} ({} bytes)\n",
                data.len()
            ));
        }
        _ => unreachable!("routed by dispatcher"),
    }
    Ok(())
}

/// `get-state` / `get-serialno` / `get-devpath` through the daemon's ADB client.
pub(crate) fn run_host_query(
    state: &DaemonState,
    cmd: &str,
    global_target: Option<&str>,
    aliases: &BTreeMap<String, String>,
    out: &mut String,
    host_transport: HostTransport,
) -> Result<(), String> {
    let selector = crate::commands::host_selector(global_target, host_transport, aliases);
    let value = match cmd {
        "get-state" => state.adb.get_state(&selector),
        "get-serialno" => state.adb.get_serialno(&selector),
        _ => state.adb.get_devpath(&selector),
    }
    .map_err(|e| e.to_string())?;
    out.push_str(&value);
    out.push('\n');
    Ok(())
}

/// Wait for a `wait-for-*` condition, reading the daemon's device cache.
pub(crate) fn run_wait(
    state: &DaemonState,
    cmd: &str,
    global_target: Option<&str>,
    aliases: &BTreeMap<String, String>,
    _out: &mut String,
    host_transport: HostTransport,
) -> Result<(), String> {
    let options = crate::commands::wait_options(cmd, global_target, host_transport, aliases)?;
    loop {
        let devices = state.current_devices()?;
        if options.satisfied(&devices) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
