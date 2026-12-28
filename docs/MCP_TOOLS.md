# MCP Tools

`box-adb mcp` exposes **31 tools** to AI agents over stdio JSON-RPC.
Every device tool accepts an optional `serial` argument (device serial or saved alias)
for multi-device routing. This page is generated from
[`crates/box-device-mcp/src/tool_definitions.rs`](../crates/box-device-mcp/src/tool_definitions.rs)
by [`scripts/gen-mcp-tools-doc.py`](../scripts/gen-mcp-tools-doc.py) (do not edit it by hand).

> Read-only mode (`BOX_REMOTE_READ_ONLY_SHELL`) removes `box_shell` and `box_reverse_add`.

## Devices (5)

| Tool | What it does | Parameters |
| :--- | :--- | :--- |
| `box_device_list` | List connected Android devices with serial, alias, model, state, and transport (usb/wifi). | - |
| `box_device_status` | Get connected Android device status (serial, model, Android version, Wi-Fi IP). | `serial` string |
| `box_device_pair` | Pair with an Android 11+ device over Wireless Debugging (host:pair). | `addr` string **(required)**<br>`pairing_code` string **(required)** |
| `box_device_connect` | Connect to a networked ADB device over Wi-Fi (host:connect). | `addr` string **(required)** |
| `box_device_disconnect` | Disconnect a networked ADB Wi-Fi device (host:disconnect). | `addr` string **(required)** |

## UI (8)

| Tool | What it does | Parameters |
| :--- | :--- | :--- |
| `box_ui_snapshot` | Snapshot the active window, optionally refreshing the Android cache. Pass delta=true with since=<seq from the previous reply> to receive only the changed middle of the node list: splice it as base[..prefix] + nodes + base[old_count-suffix..]; an unchanged screen returns {unchanged:true}. A stale since returns the full list with since_mismatch=true. | `serial` string<br>`refresh` boolean = false<br>`delta` boolean = false<br>`since` integer |
| `box_ui_find` | Early-exit search for a UI node on-device via UiAutomation (~7ms). | `query` string **(required)**<br>`serial` string |
| `box_ui_tap` | Tap a UI element by selector (id_suffix, id_contains, text_contains, desc_contains, class_contains, enabled) or explicit (x, y) via fast pipelined touch. | `id_suffix` string<br>`id_contains` string<br>`text_contains` string<br>`desc_contains` string<br>`class_contains` string<br>`enabled` boolean<br>`x` integer<br>`y` integer<br>`serial` string |
| `box_ui_act` | One-call UI interaction: find a node by selector (or use x,y), tap/long-press (or just wait), then poll until the expect predicate holds and return only a compact delta instead of full trees. Set retries to re-read the UI tree and re-resolve the selector before re-acting. | `id_suffix` string<br>`id_contains` string<br>`text_contains` string<br>`desc_contains` string<br>`class_contains` string<br>`enabled` boolean<br>`x` integer<br>`y` integer<br>`action` string (tap \| long_press \| wait) = "tap"<br>`duration_ms` integer = 600<br>`expect` string (change \| gone \| appeared \| package_change) = "change"<br>`expect_text` string<br>`timeout_ms` integer = 1500<br>`poll_ms` integer = 100<br>`retries` integer = 0<br>`include_snapshot` boolean = false<br>`serial` string |
| `box_key` | Send an Android keycode (4=Back, 3=Home, 66=Enter, 67=Del) with optional modifiers (ctrl, shift, alt, meta). | `keycode` integer **(required)**<br>`modifiers` array<string><br>`metastate` integer<br>`serial` string |
| `box_text` | Type/paste UTF-8 text (Vietnamese, English, mixed, emoji) via clipboard without Gboard Telex distortion. | `text` string **(required)**<br>`paste` boolean = true<br>`clear_first` boolean = false<br>`serial` string |
| `box_swipe` | Swipe by direction (up, down, left, right) or exact coordinates (from: {x,y}, to: {x,y}, duration_ms). | `direction` string (up \| down \| left \| right)<br>`from` object<br>`to` object<br>`duration_ms` integer = 300<br>`serial` string |
| `box_long_press` | Long-press at exact (x, y) coordinates for duration_ms (default 600ms). | `x` integer **(required)**<br>`y` integer **(required)**<br>`duration_ms` integer = 600<br>`serial` string |

## Screen (2)

| Tool | What it does | Parameters |
| :--- | :--- | :--- |
| `box_screenshot` | Capture an on-demand screenshot (GetFrame fast socket or screencap fallback) and write to save_path. max_size defaults to 0 (native 1:1 pixels); pass e.g. 720 for a smaller fast preview. | `save_path` string<br>`max_size` integer = 0<br>`serial` string |
| `box_screen` | Control screen power/wake state (on, off, wake), stay_awake, and swipe-to-unlock. | `state` string (on \| off \| wake)<br>`stay_awake` boolean<br>`unlock` boolean = false<br>`serial` string |

## Apps (5)

| Tool | What it does | Parameters |
| :--- | :--- | :--- |
| `box_device_apps` | List installed third-party packages on the Android device. | `filter` string<br>`serial` string |
| `box_device_launch` | Launch an Android app by package name. | `package` string **(required)**<br>`serial` string |
| `box_device_force_stop` | Force-stop an Android app package (optionally clear app data). | `package` string **(required)**<br>`clear_data` boolean = false<br>`confirm` boolean = false<br>`serial` string |
| `box_app_install` | Install or update an APK on the device (keeps app data by default). | `local_path` string **(required)**<br>`keep_data` boolean = true<br>`serial` string |
| `box_app_uninstall` | Uninstall an app package on the device (requires confirm=true). | `package` string **(required)**<br>`keep_data` boolean = false<br>`confirm` boolean = false<br>`serial` string |

## Files (3)

| Tool | What it does | Parameters |
| :--- | :--- | :--- |
| `box_fs_list` | List files and directories on the Android device via sync:LIST. | `path` string **(required)**<br>`serial` string |
| `box_fs_pull` | Download a file from the Android device to local save_path via sync:RECV. | `remote_path` string **(required)**<br>`save_path` string **(required)**<br>`serial` string |
| `box_fs_push` | Upload a local file to /sdcard/ or /data/local/tmp/ on the device via sync:SEND. | `local_path` string **(required)**<br>`remote_path` string **(required)**<br>`serial` string |

## Shell & system (5)

| Tool | What it does | Parameters |
| :--- | :--- | :--- |
| `box_shell` | Execute a shell command via persistent device-agent socket (in-RAM getprop + persistent sh). | `cmd` string **(required)**<br>`serial` string |
| `box_shell_ro` | Execute a whitelisted read-only shell command (getprop, dumpsys account/window, pm list packages, wm size/density, settings get, content query). | `cmd` string **(required)**<br>`serial` string |
| `box_intent` | Launch an Android VIEW/MAIN/SEND intent or deep link safely. | `action` string = "android.intent.action.VIEW"<br>`data` string<br>`extras` object<br>`package` string<br>`component` string<br>`serial` string |
| `box_clipboard` | Read (get=true) or write (set=...) the Android device clipboard via IClipboard. | `get` boolean = false<br>`set` string<br>`paste` boolean = false<br>`serial` string |
| `box_logcat` | Read bounded logcat lines from the device and cleanly close the stream. | `filter` string<br>`lines` integer = 50<br>`timeout_ms` integer = 400<br>`serial` string |

## Ports (3)

| Tool | What it does | Parameters |
| :--- | :--- | :--- |
| `box_reverse_list` | List active ADB reverse port mappings on the device. | `serial` string |
| `box_reverse_add` | Create an ADB reverse port mapping from device remote spec to host local spec. | `remote` string **(required)**<br>`local` string **(required)**<br>`serial` string |
| `box_reverse_remove` | Remove an ADB reverse port mapping on the device. | `remote` string **(required)**<br>`serial` string |
