//! Usage text and per-subcommand help.

pub fn usage() -> &'static str {
    "Usage: box-device-cli [-s|--serial <serial_or_alias>] [-d|-e] [--direct-usb] [--transport <native|legacy-cli>] <devices|alias|pair|connect|disconnect|tcpip|usb|mdns|status|apps|launch|force-stop|ls|pull|push|screenshot|screen|clipboard|tap|long-press|swipe|key|type|shell|logcat|install|install-multiple|uninstall|forward|forwards|kill-forward|reverse|reverses|kill-reverse|dump-ui|find-text|scroll-to-find|upgrade-agent|get-state|get-serialno|get-devpath|exec-out|wait-for-*>"
}

pub(crate) fn subcommand_help(prog: &str, cmd: &str) -> Option<String> {
    let msg = match cmd {
        "devices" => format!("Usage: {prog} devices\nList connected ADB devices and aliases."),
        "alias" => format!("Usage: {prog} alias <set <name> <serial>|remove <name>|list>\nManage device aliases in ~/.config/box-adb/devices.conf."),
        "pair" => format!("Usage: {prog} pair <ip:port> <code>\nPair with an Android 11+ device over Wireless Debugging."),
        "connect" => format!("Usage: {prog} connect <ip:port>\nConnect to a networked ADB device."),
        "disconnect" => format!("Usage: {prog} disconnect [ip:port]\nDisconnect from a networked ADB device (or all if omitted)."),
        "tcpip" => format!("Usage: {prog} tcpip [port] [serial_or_alias]\nRestart adbd in TCP mode (default port 5555) for wireless ADB."),
        "usb" => format!("Usage: {prog} usb [serial_or_alias]\nRestart adbd in USB mode."),
        "mdns" => format!(
            "Usage: {prog} mdns <services|check>\nList discovered ADB mDNS services or check the mDNS daemon."
        ),
        "status" => format!("Usage: {prog} status [serial_or_alias]\nShow device model, Android version, and Wi-Fi IP."),
        "apps" => format!("Usage: {prog} apps [filter] [serial_or_alias]\nList installed third-party packages."),
        "launch" => format!("Usage: {prog} launch <package> [serial_or_alias]\nLaunch an app by package name."),
        "force-stop" | "stop" => format!("Usage: {prog} force-stop <package> [serial_or_alias]\nForce-stop an app by package name."),
        "ls" => format!("Usage: {prog} ls [remote_path] [serial_or_alias]\nList a directory on the device."),
        "pull" => format!("Usage: {prog} pull <remote_path> [local_path] [serial_or_alias]\nPull a file from the device."),
        "push" => format!("Usage: {prog} push <local_path> <remote_path> [serial_or_alias]\nPush a file to the device."),
        "screenshot" | "screencap" => format!("Usage: {prog} screenshot [save_path] [max_size] [serial_or_alias]\nCapture a screenshot via the fast agent (retries, then `screencap -p` fallback).\nThe file is written atomically and removed if the capture fails."),
        "screen" => format!("Usage: {prog} screen <on|off|wake> [serial_or_alias]\nControl device display power or wake state."),
        "clipboard" => format!("Usage: {prog} clipboard <get|set <text> [--paste]> [serial_or_alias]\nRead or write device clipboard via the fast agent."),
        "tap" => format!("Usage: {prog} tap <x> <y> [serial_or_alias]\nTap screen coordinates."),
        "long-press" => format!("Usage: {prog} long-press <x> <y> [duration_ms] [serial_or_alias]\nLong-press screen coordinates (default 600 ms)."),
        "swipe" => format!("Usage: {prog} swipe <x1> <y1> <x2> <y2> [duration_ms] [serial_or_alias]\nSwipe between screen coordinates (default 300 ms)."),
        "key" => format!("Usage: {prog} key <keycode> [serial_or_alias]\nSend an Android KeyEvent keycode."),
        "type" => format!("Usage: {prog} type <text> [--clear] [--no-paste] [serial_or_alias]\nType UTF-8 text on the device via clipboard paste."),
        "shell" => format!("Usage: {prog} [-s <serial_or_alias>] shell [-t|-T|-n] <command...>\nRun a shell command on the device. -t forces a PTY (twice forces it without a terminal), -T disables it, -n closes stdin."),
        "logcat" => format!("Usage: {prog} logcat [filter] [-d] [-t N|--lines N] [serial_or_alias]\nPrint recent logcat lines (default 50)."),
        "install" => format!("Usage: {prog} install [-r|-t|-d|-g|-l] <apk_path> [serial_or_alias]\nInstall an APK onto the device."),
        "install-multiple" | "install-multi-package" => format!("Usage: {prog} install-multiple [-r|-t|-d|-g|-l] <apk_path>...\nInstall several APKs (split APKs) in one install session (device via -s/--serial)."),
        "uninstall" => format!("Usage: {prog} uninstall [-k] <package> --yes [serial_or_alias]\nUninstall a package (requires --yes)."),
        "forwards" => format!("Usage: {prog} forwards\nList active ADB port forwards."),
        "forward" => format!("Usage: {prog} forward [--no-rebind] <local> <remote> [serial_or_alias] | --list | --remove <local> | --remove-all\nCreate, list, or remove ADB port forwards."),
        "kill-forward" => format!("Usage: {prog} kill-forward <local> [serial_or_alias]\nRemove an ADB port forward."),
        "reverses" => format!("Usage: {prog} reverses [serial_or_alias]\nList active ADB reverse port mappings."),
        "reverse" => format!("Usage: {prog} reverse [--no-rebind] <remote> <local> [serial_or_alias] | --list | --remove <remote> | --remove-all\nCreate, list, or remove ADB reverse port mappings."),
        "kill-reverse" => format!("Usage: {prog} kill-reverse <remote> [serial_or_alias]\nRemove an ADB reverse port mapping."),
        "dump-ui" => format!("Usage: {prog} dump-ui [--refresh] [serial_or_alias]\nDump interactive UI nodes (--refresh forces a fresh accessibility tree)."),
        "scroll-to-find" => format!("Usage: {prog} scroll-to-find <selector> [--max-swipes N] [--direction up|down|left|right] [--duration MS] [--settle-ms MS] [serial_or_alias]\nScroll until a matching UI node appears and print its tap coordinates."),
        "find-text" => format!("Usage: {prog} find-text <query> [serial_or_alias]\nFind a UI node by text/desc/id with the live on-device search."),
        "act-text" => format!("Usage: {prog} act-text <query> <action> [text] [serial_or_alias]\nAct on the first matching node (click, long-click, set-text, scroll-forward, ...)."),
        "tap-text" => format!("Usage: {prog} tap-text <query> [serial_or_alias]\nFind a UI node on-device and tap its center."),
        "upgrade-agent" => format!("Usage: {prog} upgrade-agent <serial_or_alias>\nHand off and upgrade the on-device agent."),
        "ui-mirror" => format!("Usage: {prog} ui-mirror [status|invalidate] [serial_or_alias]\nShow or drop the daemon's UI mirror cache for a device."),
        "get-state" => format!("Usage: {prog} [-s <serial_or_alias>] [-d|-e] get-state\nPrint the device state (device, offline, unauthorized, recovery, ...)."),
        "get-serialno" => format!("Usage: {prog} [-s <serial_or_alias>] [-d|-e] get-serialno\nPrint the device serial number."),
        "get-devpath" => format!("Usage: {prog} [-s <serial_or_alias>] [-d|-e] get-devpath\nPrint the device path (for example usb:1-1)."),
        "exec-out" => format!("Usage: {prog} [-s <serial_or_alias>] exec-out <command...>\nRun a command with binary-safe output and no PTY."),
        cmd if cmd.starts_with("wait-for-") => format!(
            "Usage: {prog} [-s <serial_or_alias>] [-d|-e] wait-for-[<transport>-]<state> [command...]\nWait for device, recovery, sideload, bootloader, rescue or disconnect; transport is any, usb or local. A trailing command runs once the wait succeeds."
        ),
        _ => return None,
    };
    Some(msg)
}

pub(crate) fn subcommand_help_pub(prog: &str, cmd: &str) -> Option<String> {
    subcommand_help(prog, cmd)
}
