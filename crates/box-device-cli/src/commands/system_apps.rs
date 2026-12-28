//! `box-adb device` CLI command handlers (system_apps).

use std::collections::BTreeMap;
use std::io::{IsTerminal, Read};
use std::path::Path;

use box_adb::{AdbClient, HostTransport, InstallOptions, ShellOptions};

use crate::target::{pick_serial, pick_serial_for_mode_switch, pick_serial_with_transport};

pub(crate) fn run(
    client: &AdbClient,
    args: &[String],
    global_target: Option<&str>,
    aliases: &BTreeMap<String, String>,
    prog: &str,
    host_transport: HostTransport,
) -> Result<(), String> {
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    match cmd {
        "shell" => {
            let shell = crate::shell_args::parse(&args[1..]);
            if shell.command.is_empty() {
                return Err(format!(
                    "usage: {prog} [-s <serial_or_alias>] shell [-t|-T|-n] <command...>"
                ));
            }
            let serial =
                pick_serial_with_transport(client, global_target, aliases, host_transport)?;
            let (pty, warn) = crate::shell_args::resolve_pty(
                shell.pty_requests,
                shell.no_pty,
                std::io::stdin().is_terminal(),
            );
            if warn {
                eprintln!(
                    "Remote PTY will not be allocated because stdin is not a terminal.\n\
                     Use multiple -t options to force remote PTY allocation"
                );
            }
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
            let stdin: Option<Box<dyn Read + Send>> = if shell.close_stdin {
                None
            } else {
                Some(Box::new(std::io::stdin()))
            };
            let mut stdout = std::io::stdout();
            let mut stderr = std::io::stderr();
            let code = client
                .shell_v2_with_options(
                    &serial,
                    &shell.command,
                    &options,
                    stdin,
                    &mut stdout,
                    &mut stderr,
                )
                .map_err(|e| e.to_string())?;
            if let Some(code) = code
                && code != 0
            {
                return Err(format!("shell exited with code {code}"));
            }
        }
        "upgrade-agent" => {
            let rollback = args.iter().any(|arg| arg == "--rollback");
            let target = args
                .iter()
                .skip(1)
                .find(|arg| !arg.starts_with('-'))
                .map(String::as_str)
                .or(global_target);
            let serial = pick_serial(client, target, aliases)?;
            let agent = box_client::agent::embedded().ok_or("this build has no embedded Android agent")?;
            if rollback {
                agent.rollback_control(client, &serial)?;
                println!("Agent rolled back on {serial}");
            } else {
                agent.upgrade_control(client, &serial)?;
                println!("Agent {} ready on {serial}", agent.id);
            }
        }
        "disconnect" => {
            let addr = args.get(1).map(String::as_str).unwrap_or("");
            println!("{}", client.disconnect_wireless(addr).map_err(|e| e.to_string())?);
        }
        "tcpip" => {
            let (port, target) = parse_tcpip_args(args, global_target)?;
            let serial = pick_serial_for_mode_switch(client, target, aliases)?;
            let msg = client.tcpip(&serial, port).map_err(|e| e.to_string())?;
            if !msg.is_empty() {
                println!("{msg}");
            }
        }
        "usb" => {
            let target = args.get(1).map(String::as_str).or(global_target);
            let serial = pick_serial_for_mode_switch(client, target, aliases)?;
            let msg = client.usb(&serial).map_err(|e| e.to_string())?;
            if !msg.is_empty() {
                println!("{msg}");
            }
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
            let serial = pick_serial(client, pos.get(1).copied().or(global_target), aliases)?;
            let res = client
                .install_apk_with_options(&serial, Path::new(apk), opts)
                .map_err(|e| e.to_string())?;
            println!("{}", res.stdout_lossy().trim());
        }
        "install-multiple" | "install-multi-package" => {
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
            if pos.is_empty() {
                return Err(format!(
                    "usage: {prog} install-multiple [-r|-t|-d|-g|-l] <apk_path>... (device via -s/--serial)"
                ));
            }
            let serial = pick_serial(client, global_target, aliases)?;
            let apks: Vec<&Path> = pos.iter().map(|apk| Path::new(apk)).collect();
            let res = client
                .install_apks_with_options(&serial, &apks, opts)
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
            let serial = pick_serial(client, explicit.or(global_target), aliases)?;
            let res = client.uninstall_app(&serial, pkg, keep_data, confirmed).map_err(|e| e.to_string())?;
            println!("{}", res.stdout_lossy().trim());
        }
        "reverses" => {
            let serial = pick_serial(client, args.get(1).map(String::as_str).or(global_target), aliases)?;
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
                    let serial = pick_serial(client, filtered.get(1).copied().or(global_target), aliases)?;
                    for r in client.list_reverses(&serial).map_err(|e| e.to_string())? {
                        println!("{}\t{}\t{}", r.serial, r.remote, r.local);
                    }
                }
                Some("--remove-all") => {
                    let serial = pick_serial(client, filtered.get(1).copied().or(global_target), aliases)?;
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
                    let serial = pick_serial(client, filtered.get(2).copied().or(global_target), aliases)?;
                    client.kill_reverse(&serial, remote).map_err(|e| e.to_string())?;
                    println!("Removed reverse {remote} on {serial}");
                }
                _ => {
                    let remote = filtered.first().copied().ok_or_else(|| format!("usage: {prog} reverse <remote> <local> [serial_or_alias]"))?;
                    let local = filtered.get(1).copied().ok_or_else(|| format!("usage: {prog} reverse <remote> <local> [serial_or_alias]"))?;
                    let serial = pick_serial(client, filtered.get(2).copied().or(global_target), aliases)?;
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
            let serial = pick_serial(client, args.get(2).map(String::as_str).or(global_target), aliases)?;
            client.kill_reverse(&serial, remote).map_err(|e| e.to_string())?;
            println!("Removed reverse {remote} on {serial}");
        }
        _ => unreachable!("routed by dispatcher: {cmd}"),
    }
    Ok(())
}

/// Parse `tcpip [port] [serial_or_alias]`.
///
/// A numeric first argument is always a port: an out-of-range value is an error,
/// never a device selector (which could restart the wrong device).
pub(crate) fn parse_tcpip_args<'a>(
    args: &'a [String],
    global_target: Option<&'a str>,
) -> Result<(u16, Option<&'a str>), String> {
    let mut port = 5555u16;
    let mut target = global_target;
    if let Some(first) = args.get(1) {
        if !first.is_empty() && first.chars().all(|c| c.is_ascii_digit()) {
            port = first
                .parse()
                .map_err(|_| format!("invalid TCP port: {first} (expected 1-65535)"))?;
            if port == 0 {
                return Err(format!("invalid TCP port: {first} (expected 1-65535)"));
            }
            target = args.get(2).map(String::as_str).or(global_target);
        } else {
            target = Some(first.as_str());
        }
    }
    Ok((port, target))
}

#[cfg(test)]
mod tests {
    use super::parse_tcpip_args;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tcpip_parses_port_then_serial() {
        assert_eq!(
            parse_tcpip_args(&args(&["tcpip", "5555", "1234"]), None).unwrap(),
            (5555, Some("1234"))
        );
        assert_eq!(
            parse_tcpip_args(&args(&["tcpip", "1234"]), Some("A")).unwrap(),
            (1234, Some("A"))
        );
        assert_eq!(
            parse_tcpip_args(&args(&["tcpip", "pixel5"]), None).unwrap(),
            (5555, Some("pixel5"))
        );
        assert_eq!(
            parse_tcpip_args(&args(&["tcpip"]), Some("A")).unwrap(),
            (5555, Some("A"))
        );
    }

    #[test]
    fn tcpip_rejects_out_of_range_ports_before_target_resolution() {
        for bad in ["0", "65536", "999999"] {
            let err = parse_tcpip_args(&args(&["tcpip", bad]), Some("A")).unwrap_err();
            assert!(err.contains("invalid TCP port"), "{bad}: {err}");
        }
    }
}
