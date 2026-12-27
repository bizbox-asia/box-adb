//! Library entry points.

use crate::args::parse_args_from;
use crate::gui::run_gui;


pub fn run_with_prog(prog: &str, args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h")
        || args.first().map(String::as_str) == Some("help")
    {
        println!(
            "Usage: {prog} [-s|--serial SERIAL_OR_ALIAS] [-d|--select-usb] [-e|--select-tcpip] [-S|--turn-screen-off|--screen-off] [-w|--stay-awake] [-t|--show-touches] [--always-on-top] [--window-title TITLE] [--audio] [--audio-source mic|output] [--no-audio|--no-audio-playback] [--no-video] [-m|--max-size SIZE] [--max-fps FPS] [-r|--record PATH] [--keymap PATH] [--list-displays] [--display-id ID] [--new-display[=WIDTHxHEIGHT[/DPI]]] [--video-source display|camera] [--camera-facing front|back|external] [--camera-size WIDTHxHEIGHT] [--otg] [--keyboard sdk|uhid|aoa|disabled] [--mouse sdk|uhid|aoa|disabled] [--gamepad[=sdk|uhid|aoa|disabled]] [-K] [-M] [-G] [--start-app NAME] [--pause-on-exit[=true|false|if-error]] [--power-off-on-close] [--no-cleanup] [--keep-active] [--clipboard-autosync|--no-clipboard-autosync] [--legacy-paste] [--print-fps] [--no-window] [--v4l2-sink PATH] [--direct-usb] [SERIAL_OR_ALIAS]\nAudio capture is off by default; pass --audio (or --audio-source) to enable it.\n--audio-source selects the capture source: mic (the only source available today) or output (device playback, not supported yet).\n--no-video runs an audio-only session (requires --audio) with a small control window.\n--start-app starts an app when the session opens: a package name, or '?name' to match the app name (requires the embedded agent); '+' force-stops it first.\n--pause-on-exit waits for Enter after the session; --power-off-on-close turns the screen off at exit; --no-cleanup leaves device settings untouched; --keep-active simulates user activity every 4 s (requires the embedded agent).\n--no-clipboard-autosync disables automatic clipboard sync in both directions; --legacy-paste types the host clipboard as key events on paste.\n--print-fps logs the measured video frame rate once per second.\n--no-window runs without a window (recording / audio only); the session ends when the device disconnects or on Ctrl+C.\n--v4l2-sink writes the decoded screen to a V4L2 loopback device (Linux, e.g. /dev/video10) for video calls and streaming tools.\n--direct-usb falls back to the physically attached USB device (nusb discovery) when the ADB server device list is ambiguous or misses the target.\n--list-displays prints the device displays and exits; --new-display creates a separate virtual display (defaults to the main display size/density).\n--video-source=camera captures a camera instead of the screen; --camera-size defaults to the best size within --max-size.\n--otg controls the device over USB with AOA HID (no adb); without --otg keyboard/mouse default to sdk and --*-=uhid uses on-device /dev/uhid (requires the embedded agent).\n-K/--keyboard, -M/--mouse and -G/--gamepad enable UHID input (AOA with --otg; gamepad stays disabled unless enabled)."
        );
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-v" || arg == "-V")
        || args.first().map(String::as_str) == Some("version")
    {
        println!("{prog} {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    run_gui(parse_args_from(args)?)
}

pub fn run(args: &[String]) -> Result<(), String> {
    run_with_prog("box-adb mirror", args)
}
