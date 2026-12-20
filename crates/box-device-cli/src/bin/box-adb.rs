use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

const ADAPTER_ACTIVE: &str = "BOX_ADB_ADAPTER_ACTIVE";

fn arguments(args: Vec<OsString>) -> Result<Vec<String>, String> {
    args.into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "Box arguments must be UTF-8".to_owned())
        })
        .collect()
}

fn same_executable(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(left), Ok(right)) = (fs::metadata(left), fs::metadata(right)) {
            return (left.dev(), left.ino()) == (right.dev(), right.ino());
        }
    }
    false
}

fn platform_tools() -> Result<PathBuf, String> {
    let this = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|error| error.to_string())?;
    let configured = env::var_os("BOX_ADB_ADB_PATH");
    let adb_name = if cfg!(windows) { "adb.exe" } else { "adb" };
    let path = env::var_os("PATH").unwrap_or_default();
    let mut candidates = env::split_paths(&path).map(|dir| dir.join(adb_name));
    let mut canonical = |path: PathBuf| {
        let path = fs::canonicalize(path).ok()?;
        let metadata = fs::metadata(&path).ok()?;
        if !metadata.is_file() || same_executable(&path, &this) {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        Some(path)
    };
    match configured {
        Some(path) => canonical(path.into()).ok_or_else(|| {
            "BOX_ADB_ADB_PATH must point to an executable Platform Tools adb, distinct from box-adb".to_owned()
        }),
        None => candidates.find_map(&mut canonical).ok_or_else(|| {
            "Platform Tools adb was not found on PATH. Set BOX_ADB_ADB_PATH to its executable.".to_owned()
        }),
    }
}

fn resolve_adb_alias_args(
    args: Vec<OsString>,
    aliases: &std::collections::BTreeMap<String, String>,
) -> Vec<OsString> {
    if aliases.is_empty() {
        return args;
    }
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let Some(cur) = args[i].to_str() else {
            out.extend_from_slice(&args[i..]);
            break;
        };
        if matches!(cur, "-s" | "--one-device") && i + 1 < args.len() {
            out.push(args[i].clone());
            if let Some(target) = args[i + 1].to_str()
                && let Some(serial) = aliases.get(target)
            {
                out.push(OsString::from(serial));
            } else {
                out.push(args[i + 1].clone());
            }
            i += 2;
        } else if let Some(target) = cur.strip_prefix("-s").filter(|v| !v.is_empty()) {
            if let Some(serial) = aliases.get(target) {
                out.push(OsString::from(format!("-s{serial}")));
            } else {
                out.push(args[i].clone());
            }
            i += 1;
        } else if matches!(cur, "-a" | "-d" | "-e") {
            out.push(args[i].clone());
            i += 1;
        } else if matches!(cur, "-t" | "-H" | "-P" | "-L") && i + 1 < args.len() {
            out.push(args[i].clone());
            out.push(args[i + 1].clone());
            i += 2;
        } else {
            // Reached the adb subcommand (or an unknown token): pass everything remaining untouched.
            out.extend_from_slice(&args[i..]);
            break;
        }
    }
    out
}

fn adb_compat(args: Vec<OsString>) -> Result<(), String> {
    if env::var_os(ADAPTER_ACTIVE).is_some() {
        return Err("recursive Platform Tools adapter invocation".to_owned());
    }
    let aliases = match box_adb::load_aliases_checked(&box_adb::default_alias_path()) {
        Ok(map) => map,
        Err(e) => {
            eprintln!("box-adb: warning: {e}");
            std::collections::BTreeMap::new()
        }
    };
    let args = resolve_adb_alias_args(args, &aliases);
    let executable = platform_tools()?;
    let mut command = Command::new(executable);
    command.args(args).env(ADAPTER_ACTIVE, "1");
    if let Ok(env_serial) = env::var("ANDROID_SERIAL")
        && let Some(resolved) = aliases.get(&env_serial)
    {
        command.env("ANDROID_SERIAL", resolved);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("launch Platform Tools adb: {}", command.exec()))
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .map_err(|error| format!("launch Platform Tools adb: {error}"))?;
        process::exit(status.code().unwrap_or(1));
    }
}

const MIRROR_ENV: &str = "BOX_ADB_MIRROR_PATH";

fn mirror_executable() -> Result<PathBuf, String> {
    let current = env::current_exe().ok();
    if let Some(override_path) = env::var_os(MIRROR_ENV).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(override_path);
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!("BOX_ADB_MIRROR_PATH does not exist: {}", p.display()));
    }
    let bin_name = format!("box-mirror{}", env::consts::EXE_SUFFIX);
    if let Some(ref exe) = current
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&bin_name);
        if sibling.is_file() && !same_executable(&sibling, exe) {
            return Ok(sibling);
        }
    }
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(&bin_name);
            if candidate.is_file()
                && !current
                    .as_deref()
                    .is_some_and(|cur| same_executable(&candidate, cur))
            {
                return Ok(candidate);
            }
        }
    }
    Err("box-mirror executable was not found next to box-adb or on PATH. Set BOX_ADB_MIRROR_PATH or build `box-mirror`.".to_owned())
}

fn mirror(prog: &str, args: Vec<OsString>) -> Result<(), String> {
    let str_args: Vec<&str> = args.iter().filter_map(|a| a.to_str()).collect();
    if str_args.iter().any(|a| *a == "--help" || *a == "-h")
        || str_args.first().copied() == Some("help")
    {
        println!(
            "Usage: {prog} [-s|--serial SERIAL_OR_ALIAS] [-d|--select-usb] [-e|--select-tcpip] [-S|--turn-screen-off|--screen-off] [-w|--stay-awake] [-t|--show-touches] [--always-on-top] [--window-title TITLE] [--no-audio|--no-audio-playback] [-m|--max-size SIZE] [--max-fps FPS] [-r|--record PATH] [--keymap PATH] [SERIAL_OR_ALIAS]"
        );
        return Ok(());
    }
    if str_args.iter().any(|a| matches!(*a, "--version" | "-v" | "-V"))
        || str_args.first().copied() == Some("version")
    {
        println!("{prog} {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let executable = mirror_executable()?;
    let mut command = Command::new(executable);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("launch box-mirror: {}", command.exec()))
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .map_err(|error| format!("launch box-mirror: {error}"))?;
        process::exit(status.code().unwrap_or(1));
    }
}

fn box_help() {
    println!(
        "box-adb {} — Rust ADB client, device CLI, daemon, MCP server, and screen mirror\n\n\
         Box subcommands:\n  \
           box-adb device <cmd>     Device CLI (status, apps, push/pull, screenshot, screen, tap/swipe, logcat, UI, aliases)\n  \
           box-adb device <cmd> -h  Show per-subcommand usage\n  \
           box-adb daemon [start|stop|status]\n  \
                                    Run/manage resident zero-fork host daemon (RAM device cache + warm agent sockets)\n  \
           box-adb record [start|stop|status|show|clear]\n  \
                                    Record device action steps to JSONL for later replay\n  \
           box-adb replay [file] [--exact|--semantic] [--dry-run]\n  \
                                    Replay recorded steps, re-resolving tap targets by UI identity\n  \
           box-adb init <zsh|bash|powershell>\n  \
                                    Print zero-fork shell integration hook (eval \"$(box-adb init zsh)\")\n  \
           box-adb mcp              Run MCP stdio server (30 AI agent tools)\n  \
           box-adb mirror [opts]    Screen mirror with mouse/keyboard/audio (macOS/Windows/Linux via sibling box-mirror)\n  \
           box-adb agent-info       Print embedded Android agent build ID\n  \
           box-adb --box-help       Show this Box help without invoking Platform Tools adb\n  \
           box-adb --box-version    Show box-adb version\n\n\
         Drop-in ADB & alias features:\n  \
           box-adb -s <alias> <adb-cmd>      Auto-resolves saved device aliases before calling adb\n  \
           box-adb -s <target> device|mirror Target a device before device/mirror subcommands\n\n\
         Environment:\n  \
           BOX_ADB_ADB_PATH         Override path to Platform Tools adb executable\n  \
           BOX_ADB_MIRROR_PATH      Override path to sibling box-mirror executable\n\n\
         All other commands pass through directly to Platform Tools adb.\n",
        env!("CARGO_PKG_VERSION")
    );
}

const RECORD_HELP: &str = "Usage: box-adb record <start [file|--file PATH]|stop|status|show [file] [--last N] [--raw]|clear [file]>\n\
Record device action steps to JSONL so a workflow can be replayed or optimized later.\n\
  start   Begin recording (default: ~/.config/box-remote/actions.jsonl)\n\
  stop    Stop recording (the JSONL file is kept)\n\
  status  Show whether recording is on, the file, step count and size\n\
  show    Print recorded steps (or the raw JSONL with --raw)\n\
  clear   Delete the recording file\n\
Env: BOX_ADB_RECORD=1|0|<path> overrides the saved state for one command.";

const REPLAY_HELP: &str = "Usage: box-adb replay [file] [--exact|--semantic] [--dry-run] [--keep-going] [--from N] [--to N] [--delay MS] [--quiet] [--json]\n\
Re-run recorded device action steps.\n\
  --semantic     Re-resolve recorded tap/long-press targets by UI identity (default)\n\
  --exact        Reuse recorded coordinates verbatim\n\
  --dry-run      Print the steps without touching the device\n\
  --keep-going   Continue after a failing step\n\
  --from/--to    Replay a 1-based step range\n\
  --delay MS     Sleep between steps\n\
  --json         Print a machine-readable summary";

fn record_command(args: &[String]) -> Result<(), String> {
    use box_device_cli::record;
    let sub = args.first().map(String::as_str).unwrap_or("status");
    match sub {
        "start" => {
            let mut file: Option<PathBuf> = None;
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--file" | "-f" => {
                        file = Some(PathBuf::from(args.get(index + 1).ok_or("--file needs a path")?));
                        index += 2;
                    }
                    other => {
                        file = Some(PathBuf::from(other));
                        index += 1;
                    }
                }
            }
            println!("{}", record::start(file.as_deref())?);
        }
        "stop" => println!("{}", record::stop()?),
        "status" => println!("{}", record::status()?),
        "clear" => {
            let file = args.get(1).map(PathBuf::from);
            println!("{}", record::clear(file.as_deref())?);
        }
        "show" => {
            let mut file: Option<PathBuf> = None;
            let mut last: Option<usize> = None;
            let mut raw = false;
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--raw" => {
                        raw = true;
                        index += 1;
                    }
                    "--last" | "-n" => {
                        last = Some(
                            args.get(index + 1)
                                .ok_or("--last needs a count")?
                                .parse()
                                .map_err(|_| "invalid --last count")?,
                        );
                        index += 2;
                    }
                    other => {
                        file = Some(PathBuf::from(other));
                        index += 1;
                    }
                }
            }
            let path = file
                .or_else(record::record_path)
                .ok_or("no recording file: pass a path or run `box-adb record start`")?;
            if raw {
                print!("{}", fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?);
                return Ok(());
            }
            let steps = record::load_steps(&path)?;
            let skip = last.map(|n| steps.len().saturating_sub(n)).unwrap_or(0);
            for (index, step) in steps.iter().enumerate().skip(skip) {
                let status = match step.ok {
                    Some(true) => "ok",
                    Some(false) => "err",
                    None => "?",
                };
                let target = step
                    .target
                    .as_ref()
                    .map(|target| format!(" target={}", target.label()))
                    .unwrap_or_default();
                println!(
                    "#{}\t{status}\t{:.1} ms\t{}{}",
                    index + 1,
                    step.ms,
                    step.argv.join(" "),
                    target
                );
            }
        }
        "--help" | "-h" | "help" => println!("{RECORD_HELP}"),
        other => return Err(format!("unknown record command {other:?}\n{RECORD_HELP}")),
    }
    Ok(())
}

fn replay_command(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{REPLAY_HELP}");
        return Ok(());
    }
    let (path, options) = box_device_cli::record::parse_replay_options(args)?;
    let path = path
        .or_else(box_device_cli::record::record_path)
        .ok_or("no recording file: pass a path or run `box-adb record start`")?;
    let summary = box_device_cli::replay_actions(&path, &options)?;
    if options.json {
        println!("{}", summary.to_json());
    } else if !options.quiet {
        println!("{}", summary.human());
    }
    if summary.failed > 0 {
        return Err(format!("{} step(s) failed", summary.failed));
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let mut argv = env::args_os();
    let name = argv.next().unwrap_or_default();
    let name = Path::new(&name)
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("box-adb");
    let mut args: Vec<_> = argv.collect();
    match name {
        "box-device-cli" => return box_device_cli::run(&arguments(args)?),
        "box-device-mcp" => {
            if args
                .first()
                .and_then(|a| a.to_str())
                .is_some_and(|a| matches!(a, "--help" | "-h" | "help"))
            {
                println!("Usage: box-device-mcp\nRun the box-device MCP server over stdio (30 tools).");
                return Ok(());
            }
            box_device_mcp::run_stdio();
            return Ok(());
        }
        "box-mirror" | "scrcpy" => return mirror(name, args),
        _ => {}
    }

    // Allow leading adb global flags (`-s`, `--serial`, `--serial=`, `-s<val>`, `-H`, `-P`, `-L`)
    // before `device` or `mirror`.
    {
        let mut idx = 0usize;
        let mut pre_target: Option<OsString> = None;
        let mut server_host: Option<String> = None;
        let mut server_port_raw: Option<String> = None;
        let mut server_socket: Option<OsString> = None;
        let mut matched_sub: Option<bool> = None; // Some(true) = device, Some(false) = mirror
        while idx < args.len() {
            let Some(cur) = args[idx].to_str() else {
                break;
            };
            if matches!(cur, "device" | "mirror") && idx > 0 {
                matched_sub = Some(cur == "device");
                idx += 1;
                break;
            }
            if matches!(cur, "-s" | "--serial") && idx + 1 < args.len() {
                pre_target = Some(args[idx + 1].clone());
                idx += 2;
            } else if let Some(val) = cur
                .strip_prefix("--serial=")
                .or_else(|| cur.strip_prefix("-s").filter(|v| !v.is_empty()))
            {
                pre_target = Some(OsString::from(val));
                idx += 1;
            } else if cur == "-H" && idx + 1 < args.len() {
                server_host = args[idx + 1].to_str().map(str::to_owned);
                idx += 2;
            } else if cur == "-P" && idx + 1 < args.len() {
                server_port_raw = Some(args[idx + 1].to_string_lossy().into_owned());
                idx += 2;
            } else if cur == "-L" && idx + 1 < args.len() {
                server_socket = Some(args[idx + 1].clone());
                idx += 2;
            } else {
                break;
            }
        }
        if let Some(is_device) = matched_sub {
            if let Some(sock) = server_socket {
                // SAFETY: single-threaded CLI entrypoint before spawning threads.
                unsafe { env::set_var("ADB_SERVER_SOCKET", sock) };
            } else if server_host.is_some() || server_port_raw.is_some() {
                let port: u16 = match server_port_raw.as_deref() {
                    Some(raw) => raw
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| format!("invalid ADB server port: {raw}"))?,
                    None => 5037,
                };
                let host = server_host.as_deref().unwrap_or("127.0.0.1");
                // SAFETY: single-threaded CLI entrypoint before spawning threads.
                unsafe { env::set_var("ADB_SERVER_SOCKET", format!("tcp:{host}:{port}")) };
            }
            let rest = args.split_off(idx);
            let mut reordered = Vec::with_capacity(rest.len() + 2);
            if let Some(target) = pre_target {
                reordered.push(OsString::from("-s"));
                reordered.push(target);
            }
            reordered.extend(rest);
            if is_device {
                let dev_args = arguments(reordered)?;
                return box_device_cli::run_with_prog("box-adb device", &dev_args);
            }
            return mirror("box-adb mirror", reordered);
        }
    }

    match args.first().and_then(|arg| arg.to_str()) {
        Some("--box-help") if args.len() == 1 => {
            box_help();
            Ok(())
        }
        Some("--box-version") if args.len() == 1 => {
            println!("box-adb {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("--help" | "-h" | "help") if args.len() == 1 => {
            box_help();
            let _ = std::io::stdout().flush();
            if platform_tools().is_ok() {
                return adb_compat(args);
            }
            Ok(())
        }
        Some("device") => {
            let args = arguments(args.split_off(1))?;
            match args.first().map(String::as_str) {
                Some("--version" | "-V" | "version") => {
                    println!("box-adb {}", env!("CARGO_PKG_VERSION"));
                    Ok(())
                }
                None | Some("--help" | "-h" | "help") => {
                    println!(
                        "{}",
                        box_device_cli::usage().replace("box-device-cli", "box-adb device")
                    );
                    Ok(())
                }
                _ => box_device_cli::run_with_prog("box-adb device", &args),
            }
        }
        Some("daemon") => {
            let sub = args.get(1).and_then(|a| a.to_str());
            match sub {
                None => box_device_cli::daemon::run_daemon(),
                Some("start") => {
                    let exe = env::current_exe().map_err(|e| e.to_string())?;
                    println!("{}", box_device_cli::daemon::daemon_start_detached(&exe)?);
                    Ok(())
                }
                Some("stop") => {
                    println!("{}", box_device_cli::daemon::daemon_stop()?);
                    Ok(())
                }
                Some("status") => {
                    println!("{}", box_device_cli::daemon::daemon_status()?);
                    Ok(())
                }
                Some("--help" | "-h" | "help") => {
                    println!(
                        "Usage: box-adb daemon [start|stop|status]\nRun or manage the resident zero-fork box-adb host daemon."
                    );
                    Ok(())
                }
                Some(other) => Err(format!("usage: box-adb daemon [start|stop|status] (unknown: {other})")),
            }
        }
        Some("record") => {
            let rest = arguments(args.split_off(1))?;
            record_command(&rest)
        }
        Some("replay") => {
            let rest = arguments(args.split_off(1))?;
            replay_command(&rest)
        }
        Some("init") => {
            let shell = args.get(1).and_then(|a| a.to_str());
            match shell {
                None | Some("--help" | "-h" | "help") => {
                    println!(
                        "Usage: box-adb init <zsh|bash|powershell>\nPrint zero-fork shell integration script."
                    );
                    Ok(())
                }
                Some(sh) => {
                    print!("{}", box_device_cli::daemon::init_script(sh)?);
                    Ok(())
                }
            }
        }
        Some("mcp") => {
            if args
                .get(1)
                .and_then(|a| a.to_str())
                .is_some_and(|a| matches!(a, "--help" | "-h" | "help"))
            {
                println!("Usage: box-adb mcp\nRun the box-device MCP server over stdio (30 tools).");
                return Ok(());
            }
            if args.len() != 1 {
                return Err("usage: box-adb mcp".to_owned());
            }
            box_device_mcp::run_stdio();
            Ok(())
        }
        Some("mirror") => mirror("box-adb mirror", args.split_off(1)),
        Some("agent-info") => {
            if args
                .get(1)
                .and_then(|a| a.to_str())
                .is_some_and(|a| matches!(a, "--help" | "-h" | "help"))
            {
                println!("Usage: box-adb agent-info\nPrint the embedded Android agent build ID.");
                return Ok(());
            }
            if args.len() != 1 {
                return Err("usage: box-adb agent-info".to_owned());
            }
            let agent = box_device_client::agent::embedded()
                .ok_or("this build has no embedded Android agent")?;
            println!("agent-id={}", agent.id);
            Ok(())
        }
        _ => adb_compat(args),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("box-adb: {error}");
        process::exit(1);
    }
}
