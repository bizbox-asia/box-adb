//! `box-adb mirror` launcher for the box-mirror executable.

use std::env;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{self, Command};

use box_cli::server::same_executable;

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

pub(crate) fn mirror(prog: &str, args: Vec<OsString>) -> Result<(), String> {
    let str_args: Vec<&str> = args.iter().filter_map(|a| a.to_str()).collect();
    if str_args.iter().any(|a| *a == "--help" || *a == "-h")
        || str_args.first().copied() == Some("help")
    {
        println!(
            "Usage: {prog} [-s|--serial SERIAL_OR_ALIAS] [-d|--select-usb] [-e|--select-tcpip] [-S|--turn-screen-off|--screen-off] [-w|--stay-awake] [-t|--show-touches] [--always-on-top] [--window-title TITLE] [--audio] [--audio-source mic|output] [--no-audio|--no-audio-playback] [--no-video] [-m|--max-size SIZE] [--max-fps FPS] [-r|--record PATH] [--keymap PATH] [--list-displays] [--display-id ID] [--new-display[=WIDTHxHEIGHT[/DPI]]] [--video-source display|camera] [--camera-facing front|back|external] [--camera-size WIDTHxHEIGHT] [--otg] [--keyboard sdk|uhid|aoa|disabled] [--mouse sdk|uhid|aoa|disabled] [--gamepad[=sdk|uhid|aoa|disabled]] [-K] [-M] [-G] [--start-app NAME] [--pause-on-exit[=true|false|if-error]] [--power-off-on-close] [--no-cleanup] [--keep-active] [--clipboard-autosync|--no-clipboard-autosync] [--legacy-paste] [--print-fps] [--no-window] [--v4l2-sink PATH] [--direct-usb] [SERIAL_OR_ALIAS]\nAudio capture is off by default; pass --audio (or --audio-source) to enable it.\n--audio-source selects the capture source: mic (the only source available today) or output (device playback, not supported yet).\n--no-video runs an audio-only session (requires --audio) with a small control window.\n--start-app starts an app when the session opens: a package name, or '?name' to match the app name (requires the embedded agent); '+' force-stops it first.\n--pause-on-exit waits for Enter after the session; --power-off-on-close turns the screen off at exit; --no-cleanup leaves device settings untouched; --keep-active simulates user activity every 4 s (requires the embedded agent).\n--no-clipboard-autosync disables automatic clipboard sync in both directions; --legacy-paste types the host clipboard as key events on paste.\n--print-fps logs the measured video frame rate once per second.\n--no-window runs without a window (recording / audio only); the session ends when the device disconnects or on Ctrl+C.\n--v4l2-sink writes the decoded screen to a V4L2 loopback device (Linux, e.g. /dev/video10) for video calls and streaming tools.\n--direct-usb falls back to the physically attached USB device (nusb discovery) when the ADB server device list is ambiguous or misses the target.\n--list-displays prints the device displays and exits; --new-display creates a separate virtual display (defaults to the main display size/density).\n--video-source=camera captures a camera instead of the screen; --camera-size defaults to the best size within --max-size.\n--otg controls the device over USB with AOA HID (no adb); without --otg keyboard/mouse default to sdk and --*-=uhid uses on-device /dev/uhid (requires the embedded agent).\n-K/--keyboard, -M/--mouse and -G/--gamepad enable UHID input (AOA with --otg; gamepad stays disabled unless enabled)."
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
