# Using `box-adb`, `box-mirror` and MCP

**English** · [Tiếng Việt](vi/USAGE.vi.md)

A complete guide to `box-adb`, `box-mirror` and the box-adb MCP server: installation, device selection, every `box-adb device` command, screen mirroring, action recording/replay and AI-agent setup.

Related docs:
- [`BOXLENS.md`](BOXLENS.md): BoxLens UI introduction & detailed features ([Tiếng Việt](vi/BOXLENS.vi.md))
- [`CLI_MATRIX.md`](CLI_MATRIX.md): `adb` / `scrcpy` / `box-adb` command matrix
- [`MCP_TOOLS.md`](MCP_TOOLS.md): full reference for the 31 MCP tools (generated from source)
- [`FEATURES.md`](FEATURES.md): feature checklist & status
- [`CHANGELOG.md`](CHANGELOG.md): release history
- [`README.md`](../README.md): overview & benchmarks

---

## 1. Components and architecture

`box-adb` is a single multi-purpose Rust binary. Its role is chosen from the command or from the executable name:

| Invocation | Role |
| :--- | :--- |
| `box-adb device <cmd> ...` | Fast device CLI through the on-device agent |
| `box-adb <adb-command> ...` | Platform Tools `adb` compatibility, resolving `-s <alias>` |
| `box-adb mcp` (or binary named `box-device-mcp`) | MCP JSON-RPC 2.0 server over stdio for AI agents |
| `box-adb mirror ...` (launches `box-mirror`) | Mirror window + mouse/keyboard + clipboard + audio |
| `box-adb daemon start\|stop\|status` | Resident host daemon and zero-fork shell integration |
| `box-adb record ...` / `box-adb replay ...` | Record and replay device actions |
| `box-adb init zsh\|bash\|powershell` | Print the shell hook that routes `device` commands through the daemon |

```
AI agent / terminal
  └─ box-adb (host)
      ├─ box-client ── control socket ──► box-agent (Android: app_process + Rust JNI)
      │                                      ├─ UiAutomation / Accessibility tree (BoxLens)
      │                                      ├─ InputManager (touch/key/scroll/mouse), clipboard, display power
      │                                      ├─ NDK: AImageReader + VirtualDisplay, AMediaCodec H.264, AAudio
      │                                      └─ persistent /system/bin/sh
      ├─ Platform Tools adb ──► ADB server 127.0.0.1:5037 ──► device
      ├─ background daemon (~/.config/box-adb/daemon.info)
      └─ box-mirror (mirror GUI window)
```

### BoxLens UI protocol

**BoxLens** is box-adb's own UI snapshot protocol served by the Rust `box-agent`. It is named separately from Android's `uiautomator` / `uiautomator2` tools, which are unrelated. A BoxLens snapshot carries multi-window metadata (type, layer, bounds, active/focused, title) and the full node tree (class, enabled, editable, password, path, actions). The host can keep one BoxLens mirror per device, apply splice deltas (`UiDelta`) and invalidate on accessibility events. Legacy P5UI v1 payloads are still decoded; the wire marker and version are internal to the protocol (`BOX_LENS_MARKER`, `BOX_LENS_WIRE_VERSION`).

### On-device agent (`box-agent`)
- Ships `classes.dex` (a thin Java bootstrap: `main`, `UiAutomation`, `AccessibilityNodeInfo` node facade) plus a Rust native library.
- The bundle carries **both** `libbox_agent.so` (ARM64) and `libbox_agent_x86_64.so` (x86_64 emulator images); the agent picks the library from `getprop ro.product.cpu.abi`.
- `agent-id` is 24 hex characters = sha256 of `classes.dex` + `libbox_agent.so` (ARM64). Print it with `box-adb agent-info`.
- When a `device` command runs, the agent is deployed to `/data/local/tmp/box-adb-<agent-id>.dex` and `.so`; the control socket is `box_adb_<agent-id>_ctrl`.
- Android allows only **one** `UiAutomation` slot per user. A new agent stops older control agents before taking the slot; if another process holds it, `ensure_ui_automation()` returns a clear error and retries every 2 seconds.
- Without an agent, some UI commands (`dump-ui`, `find-text`) fall back to `uiautomator dump` over ADB (much slower).

---

## 2. Installation

### 2.1. One-line install

macOS / Linux:
```sh
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
```

Windows (PowerShell):
```powershell
irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
```

The installer downloads the latest release, verifies SHA-256, installs `box-adb` + `box-mirror`, configures the shell (`PATH`, `eval "$(box-adb init ...)"`, `adb`/`scrcpy` aliases) and starts the daemon.

### 2.2. npm / npx install (Node.js 18+)
```sh
npx -y @bizbox/box-adb --box-version
npx -y @bizbox/box-adb devices -l

# or install globally
npm install -g @bizbox/box-adb
```
- The main package `@bizbox/box-adb` selects the matching platform package (`darwin-x64`, `darwin-arm64`, `linux-x64`, `win32-x64`), each containing both `box-adb` and `box-mirror`.
- Set `BOX_ADB_BIN` to override the resolved binary path.
- To stage the packages locally after building the release archives: `node scripts/pack_npm.mjs` → `dist/npm/box-adb` and `dist/npm/box-adb-<platform>`.

### 2.3. Manual / offline install
- Download the archive for your OS from [GitHub Releases](https://github.com/bizbox-asia/box-adb/releases), extract it alongside `LICENSE`, `NOTICE`, `README`.
- On Windows use `box-adb.exe` / `box-mirror.exe`.
- You can symlink `adb`, `scrcpy`, `box-device-cli`, `box-device-mcp`, `box-mirror` to `box-adb`; the binary selects its mode from the file name.
- If Platform Tools `adb` is not in `PATH`, set `BOX_ADB_ADB_PATH=/path/to/adb`.
- If `box-mirror` is not next to `box-adb` or in `PATH`, set `BOX_ADB_MIRROR_PATH`.

### 2.4. Build from source (developers)
```sh
scripts/build-box-adb-release.sh
```
- Requires the Android SDK (`ANDROID_HOME` / `ANDROID_SDK_ROOT`), Android NDK (default `ndk/28.2.13676358`) and a Rust toolchain.
- The script builds the agent for `aarch64-linux-android` and `x86_64-linux-android`, compiles the Java bootstrap into `classes.dex`, computes `agent-id`, embeds everything into the binary, and creates `dist/box-adb-<version>-<platform>.tar.gz` with `BUILD_INFO.txt` and a `.sha256` file.
- Supported host targets: `macos-universal`, `x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-gnu`.
- After the release archives exist, stage the npm packages with `node scripts/pack_npm.mjs` → `dist/npm/box-adb` and `dist/npm/box-adb-<platform>`. Publish the platform directories first, then the main `box-adb` directory.

### 2.5. Device requirements
- Android 9+ (the agent is built with `min-api 28`).
- **USB debugging** enabled, and accept the RSA prompt the first time the phone is plugged in.
- Platform Tools `adb` for ADB-compatible commands: `box-adb device ...` uses the embedded agent (it does not fork the `adb` binary), but still needs a running ADB server to open forwards to the agent.

---

## 3. Quick check after install

```sh
box-adb --box-version
box-adb agent-info
box-adb devices -l
box-adb device devices
box-adb device status pixel5
box-adb -s pixel5 device dump-ui --refresh | head -5
```

Real output examples:
```text
$ box-adb --box-version
box-adb 0.2.3

$ box-adb agent-info
agent-id=e18484ae43747890412b6e00

$ box-adb device devices
pixel5	08101FDD4000BP	Device	model=Pixel_5	device=redfin
-	emulator-5554	Device	model=Android_SDK_built_for_x86_64	device=emulator64_x86_64

$ box-adb device status pixel5
Serial:  08101FDD4000BP
Device:  Pixel 5 (redfin) Android 14
Wi-Fi:   192.168.1.5
```

---

## 4. Device selection, aliases and connections

### 4.1. Device aliases
Aliases are stored in `~/.config/box-adb/devices.conf` (`%USERPROFILE%` on Windows):
```sh
box-adb device alias list
box-adb device alias set pixel5 08101FDD4000BP
box-adb device alias remove pixel5
```

Once saved, an alias can replace the serial everywhere:
```sh
box-adb -s pixel5 device status
box-adb device status pixel5
box-adb -s pixel5 shell getprop ro.product.model
```

### 4.2. Target selection order
1. `-s <target>`, `--serial <target>`, `--serial=<target>` (serial or alias).
2. `ANDROID_SERIAL=<target>` environment variable.
3. A trailing target argument on many subcommands (`box-adb device status pixel5`).
4. `-d` (USB) / `-e` (TCP/IP).
5. If exactly **one** device is online, the target can be omitted.
6. If several devices are online and none is selected, the command fails and lists the available serials.

Note: mode-switch commands (`tcpip` / `usb`) require an explicit `-s` when more than one device is attached, so adbd is never restarted on the wrong device.

### 4.3. Direct USB discovery (no ADB server)
```sh
box-adb device --direct-usb devices
box-adb mirror --direct-usb
```
Lists USB ADB devices directly (`vid/pid/product`) without a running ADB server (`device --direct-usb` only applies to `devices`; use `box-adb mirror --direct-usb` for direct USB mirroring).

### 4.4. Custom ADB server
`-H <host>`, `-P <port>`, `-L <socket>` before the `box-adb` command (or `ANDROID_ADB_SERVER_ADDRESS`, `ANDROID_ADB_SERVER_PORT`, `ADB_SERVER_SOCKET`):
```sh
box-adb -H 192.168.1.2 -P 5037 devices
box-adb -L tcp:127.0.0.1:5038 devices
```
Choose the backend with `--transport native|legacy-cli` (`devices` only on `box-adb device`, or `BOX_ADB_TRANSPORT`). Use `-d` (USB) or `-e` (TCP/IP) on `get-state`, `get-serialno`, `get-devpath`, `wait-for-*`, `shell`, and `mirror`.

### 4.5. Wireless (Wi-Fi)
```sh
# Android 11+: pair with Wireless debugging (ip:port + 6-digit code from the phone)
box-adb device pair 192.168.1.5:37123 123456

# Connect / disconnect
box-adb device connect 192.168.1.5:5555
box-adb device disconnect 192.168.1.5:5555

# Switch adbd to TCP (default port 5555) and back to USB
box-adb device tcpip 5555 pixel5
box-adb device usb pixel5

# Top-level adb-compatible forms
box-adb tcpip 5555
box-adb usb

# Discover devices advertised over mDNS (adb-compatible output)
box-adb mdns services
box-adb mdns check
```

---

## 5. `box-adb device` command reference

General syntax:
```sh
box-adb [-s <target>] device <command> [arguments...] [target]
```
- `box-adb device <command> -h` prints that command's usage.
- `[target]` may be appended instead of using `-s`.
- With shell integration (`eval "$(box-adb init zsh)"`) the command is served by the resident daemon and is much faster.

### 5.1. Command index

| Group | Commands |
| :--- | :--- |
| UI automation | `dump-ui`, `find-text`, `scroll-to-find`, `tap-text`, `act-text` |
| Input | `tap`, `long-press`, `swipe`, `key`, `type`, `clipboard`, `screen` |
| Screen capture | `screenshot` (alias `screencap`) |
| Apps & shell | `apps`, `launch`, `force-stop` (alias `stop`), `install`, `install-multiple`, `uninstall`, `shell`, `logcat` |
| Files & ports | `ls`, `pull`, `push`, `forward`/`forwards`/`kill-forward`, `reverse`/`reverses`/`kill-reverse` |
| Devices & connection | `devices`, `status`, `alias`, `pair`, `connect`, `disconnect`, `tcpip`, `usb` |
| Host queries | `get-state`, `get-serialno`, `get-devpath`, `wait-for-*`, `exec-out`, `mdns services\|check` |
| Agent & cache | `upgrade-agent [--rollback]`, `ui-mirror [status\|invalidate]` (daemon fast path) |

---

### 5.2. Reading and acting on the UI tree

#### `dump-ui`: structured UI tree
```sh
box-adb -s pixel5 device dump-ui
box-adb -s pixel5 device dump-ui --refresh
```
- By default the agent serves its cached snapshot when the tree has not changed; `--refresh` forces a fresh accessibility-tree read.
- Only "interactive or informative" nodes are printed: `clickable`, non-empty `text`, non-empty `desc`, `scrollable`, `editable` or `checkable`.
- Each window is printed as a `window ...` line before its nodes.

Example output:
```text
window id=19391 type=system layer=1 active=false focused=false bounds=[0, 0, 1080, 136] title=""
window id=19463 type=application layer=0 active=true focused=true bounds=[0, 0, 1080, 2340] title="Home"
clickable=false center=(216, 71) id=com.android.systemui:id/clock desc="2:01\u{202f}AM" text="2:01\u{202f}" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["select"] window=19391 path=0/2/0/0/0/0/0/0
clickable=true center=(943, 1901) id= desc="Chrome" text="Chrome" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["click", "long_click", "select", "focus"] window=19473 path=0/0/0/0/0/4/0/3
```

Field meanings:
- **Window:** `id`, `type` (`application`, `input_method`, `system`, `accessibility_overlay`, `other`), `layer`, `active`, `focused`, `bounds=[left, top, right, bottom]`, `title`.
- **Node:** `clickable`, `center=(x, y)`, `id` (resource id), `desc` (content description), `text`, `class`, `enabled`, `scrollable`, `checked`, `hint`, `actions` (action bitmask names), `window` (window id), `path` (tree path, e.g. `0/0/0/0/0/4/0/3`).
- Password nodes always print `text="<password>"` (and hide the hint) in `dump-ui`; the password flag is still present so the field can be identified.
- `center`/`bounds` are physical screen pixels and change when the screen rotates.

#### `find-text`: live on-device node search
```sh
box-adb -s pixel5 device find-text 'text_contains=Settings'
box-adb -s pixel5 device find-text 'id_contains=search_action_bar'
box-adb -s pixel5 device find-text 'editable=true'
box-adb -s pixel5 device find-text 'clickable=true;text_contains=Allow'
```
Match output:
```text
tap=(540, 1282) id="com.android.htmlviewer:id/webview" desc="" text="" clickable=true
```
No match:
```text
no match for "zzz_no_such_node"
```

Query interface:
- **Plain query** (no `=`): case-insensitive substring search in `text`, `desc` and `id`.
- **Key=value clauses** separated by `;` (all must match):

| Clause | Meaning |
| :--- | :--- |
| `id_suffix=<v>` | resource id ends with `<v>` |
| `id_contains=<v>` | resource id contains `<v>` |
| `text=<v>` | text equals `<v>` exactly |
| `text_contains=<v>` | text contains `<v>` (case-insensitive) |
| `desc_contains=<v>` | content description contains `<v>` (case-insensitive) |
| `class_contains=<v>` | Android class name contains `<v>` (e.g. `EditText`, `Button`, `android.webkit.WebView`) |
| `enabled=true\|false` | enabled flag |
| `clickable=true\|false` | clickable flag |
| `scrollable=true\|false` | scrollable flag |
| `checked=true\|false` | checked flag |
| `editable=true\|false` | editable flag |
| `password=true\|false` | password field flag |

> Note: there is no exact `id=` clause; use `id_suffix=` or `id_contains=`. Unknown clauses never match (for example `act-text 'id=com.android.systemui:id/key8' click` returns `ok=false node=-`; use `id_suffix=:id/key8`).

#### `scroll-to-find`: find an off-screen node by scrolling
```sh
box-adb -s pixel5 device scroll-to-find 'text_contains=About phone'
box-adb -s pixel5 device scroll-to-find 'id_suffix=save' --max-swipes 3 --direction up
box-adb -s pixel5 device scroll-to-find 'text_contains=Comment' --direction=right --duration 250
```
- Syntax: `box-adb device scroll-to-find <selector> [--max-swipes N] [--direction up|down|left|right] [--duration MS] [--settle-ms MS] [serial_or_alias]`.
- Re-reads the live UI tree via `findUiNode` before every search, and after each swipe; uses the largest scrollable node's bounds (or the content bounds as fallback) for the swipe gesture.
- `--direction` is the direction the content moves: `down` (default) swipes the finger up to reveal content below; `up` swipes down; `right`/`left` scroll horizontally.
- Defaults: `--max-swipes 5`, `--direction down`, `--duration 300`, `--settle-ms 200`.
- Found output: `tap=(x, y) id="..." desc="..." text="..." clickable=true swipes=N on <serial>`.
- No match: exits non-zero with `no UI node matches "..." after N swipe(s)` (or `(reached end after N swipe(s))` when the tree stops changing).

#### `tap-text`: find and tap a node in one command
```sh
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
box-adb -s pixel5 device tap-text 'text_contains=Chrome'
```
Output: `Tapped text="Chrome" at (943, 1901) on 08101FDD4000BP`.

#### `act-text`: semantic action (`uiPerform`)
Syntax:
```sh
box-adb -s pixel5 device act-text <selector> <action> [text] [target]
```
Examples:
```sh
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device act-text 'text_contains=Allow' click
box-adb -s pixel5 device act-text 'id_suffix=:id/key8' click
box-adb -s pixel5 device act-text 'scrollable=true' scroll-forward
```
Output: `set_text ok=true node=text="Search settings" on 08101FDD4000BP`.

Supported actions (both `-` and `_` are accepted, e.g. `scroll-forward` = `scroll_forward`):
`click`, `long-click`, `set-text`, `scroll-forward`, `scroll-backward`, `show-on-screen`, `expand`, `collapse`, `dismiss`, `check`, `uncheck`, `select`, `focus`, `copy`, `paste`, `cut`.

- `set-text` takes the extra `text` argument; other actions do not.
- `ok=true` means Android's `AccessibilityNodeInfo.performAction` returned `true`.
- The node must support the action (see the `actions` array in `dump-ui`); otherwise `ok=false`.

---

### 5.3. Input and device control

| Command | Syntax | Notes |
| :--- | :--- | :--- |
| Tap | `box-adb -s <target> device tap <x> <y>` | Prints `Tapped (x, y) on <serial>` |
| Long press | `box-adb -s <target> device long-press <x> <y> [duration_ms]` | Default 600 ms |
| Swipe | `box-adb -s <target> device swipe <x1> <y1> <x2> <y2> [duration_ms]` | Default 300 ms |
| Key event | `box-adb -s <target> device key <keycode>` | Prints `Sent keycode <n> on <serial>` |
| Type text | `box-adb -s <target> device type <text> [--clear] [--no-paste]` | UTF-8/Vietnamese/emoji via clipboard paste; `--clear` clears the field first; `--no-paste` only sets the clipboard |
| Clipboard | `box-adb -s <target> device clipboard get`<br>`box-adb -s <target> device clipboard set <text> [--paste]` | `--paste` pastes into the focused field |
| Display | `box-adb -s <target> device screen <on\|off\|wake>` | `wake` = turn display ON + send `KEYCODE_WAKEUP` (224) |

Common Android keycodes: `3` Home, `4` Back, `24`/`25` Volume +/- , `26` Power, `66` Enter, `67` Del, `82` Menu, `187` App switch, `223` Sleep, `224` Wakeup. Digits `0`–`9` are `7`–`16` (`KEYCODE_0=7` … `KEYCODE_9=16`).

Examples:
```sh
box-adb -s pixel5 device tap 540 1200
box-adb -s pixel5 device swipe 540 1800 540 500 300
box-adb -s pixel5 device key 4
box-adb -s pixel5 device type "Xin chào 👋" --clear
box-adb -s pixel5 device clipboard set "hello" --paste
box-adb -s pixel5 device screen off
box-adb -s pixel5 device screen wake
```

Notes on `screen`:
- `screen off` turns the display off through `SurfaceControl` (Android 14+) or the corresponding API. With a charger connected and "Stay awake" enabled (`settings get global stay_on_while_plugged_in` non-zero, usually `7`), Android may keep or immediately turn the screen back on.
- `screen on` only sets the display power mode to ON; if the device is sleeping (`mWakefulness=Dozing`) it can stay OFF. Use `screen wake` to wake it (display ON + `KEYCODE_WAKEUP`), then enter the PIN if the device has a secure keyguard.

#### Unlocking a PIN keyguard (example)
With a PIN keyguard you can either tap the keypad through `act-text` or inject digit keycodes:
```sh
# Wake and swipe up to show the PIN keypad
box-adb -s pixel5 device screen wake
box-adb -s pixel5 device swipe 540 1800 540 500 300

# Option 1: tap a keypad key by resource id
box-adb -s pixel5 device act-text 'id_suffix=:id/key8' click

# Option 2: inject a digit keycode (KEYCODE_8 = 15; KEYCODE_0 = 7)
box-adb -s pixel5 device key 15
```
Full keyguard/PIN verification script (the PIN is never stored in the repo):
```sh
scripts/check-keyguard.py --serial 08101FDD4000BP --pin <PIN>
# or: BOX_KEYGUARD_PIN=<PIN> scripts/check-keyguard.py --serial 08101FDD4000BP
```
Checks: `keyguard-dump` (bouncer + `pinEntry` `text="<password>"` + keypad), `pin-redaction`, `keypad-unlock`, `keycode-unlock`.

#### `screenshot` / `screencap`
```sh
box-adb -s pixel5 device screenshot out.jpg         # full, 1080x2340
box-adb -s pixel5 device screenshot preview.jpg 720 # warm 720p, 332x720
```
- `[save_path]` defaults to `screenshot.jpg`; `[max_size]` defaults to `0` (native size).
- `max_size <= 720` uses the warm frame reader (`AImageReader` + `VirtualDisplay`) for speed; `max_size=0` uses `UiAutomation.takeScreenshot()` (full) or the shared-memory frame if `box-mirror` is running.
- Writes atomically (temp sibling + rename); retries the fast socket up to 3 times (bounded to 5 s), then falls back to `screencap -p` with identical scaling and JPEG q85. On failure the destination file is removed so a stale frame is never mistaken for the new capture.
- Output: `Saved 1080x2340 screenshot -> out.jpg (225674 bytes)`.

---

### 5.4. Apps, shell and logcat

| Command | Syntax | Notes |
| :--- | :--- | :--- |
| List apps | `box-adb -s <target> device apps [filter]` | One third-party package per line |
| Launch app | `box-adb -s <target> device launch <package>` | Prints `Launched <pkg> on <serial>` |
| Force-stop | `box-adb -s <target> device force-stop <package>` (alias `stop`) | Validates the package name |
| Install APK | `box-adb -s <target> device install [-r\|-t\|-d\|-g\|-l] <apk_path>` | `-r` (replace) is the default; `-g` grants permissions, `-d` allows downgrade |
| Install split APKs | `box-adb -s <target> device install-multiple [-r\|-t\|-d\|-g\|-l] <apk_path>...` | Installs multiple APKs in one `pm` session (`install-create`/`install-write`/`install-commit`; alias `install-multi-package`; pass target via `-s`) |
| Uninstall | `box-adb -s <target> device uninstall [-k] <package> --yes` | `--yes` is required; `-k` keeps data |
| Shell | `box-adb -s <target> device shell [-t\|-T\|-n] <command...>` | `-t` PTY, `-T` disable PTY, `-n` close stdin |
| Logcat | `box-adb -s <target> device logcat [filter] [-d] [-t N\|--lines N]` | Default 50 lines |

Examples:
```sh
box-adb -s pixel5 device apps
box-adb -s pixel5 device apps browser
box-adb -s pixel5 device launch com.android.settings
box-adb -s pixel5 device force-stop com.android.settings
box-adb -s pixel5 device install -r -g app.apk
box-adb -s pixel5 device install-multiple base.apk split_config.arm64.apk
box-adb -s pixel5 device uninstall com.example.app --yes
box-adb -s pixel5 device shell -T -n 'getprop ro.product.model'
box-adb -s pixel5 device shell -n 'id'
box-adb -s pixel5 device logcat -d -t 50
box-adb -s pixel5 device logcat ActivityManager -d -t 20
```
> Tip: `device shell` uses `shell,v2`; in non-interactive scripts add `-n` (close remote stdin) so the command finishes cleanly and returns its full output. For a simple shell command you can also use the top-level `box-adb -s <target> shell "<cmd>"` (Platform Tools pass-through) or `box-adb -s <target> shell -T -n "<cmd>"`.

---

### 5.5. Files and ports

| Command | Syntax | Notes |
| :--- | :--- | :--- |
| List directory | `box-adb -s <target> device ls [remote_path]` | Default `/sdcard`; prints `size mode name` |
| Pull | `box-adb -s <target> device pull <remote_path> [local_path]` | Download a file from the device |
| Push | `box-adb -s <target> device push <local_path> <remote_path>` | Prints `Pushed <local> -> <remote> (N bytes)` |
| Forward | `box-adb -s <target> device forward [--no-rebind] <local> <remote>` | e.g. `tcp:9222 localabstract:chrome_devtools_remote` |
| List forwards | `box-adb -s <target> device forward --list` or `forwards` | |
| Remove forward | `box-adb -s <target> device forward --remove <local>` or `kill-forward <local>` | `--remove-all` removes all |
| Reverse | `box-adb -s <target> device reverse [--no-rebind] <remote> <local>` | |
| List reverses | `box-adb -s <target> device reverse --list` or `reverses` | |
| Remove reverse | `box-adb -s <target> device reverse --remove <remote>` or `kill-reverse <remote>` | `--remove-all` removes all |

Examples:
```sh
box-adb -s pixel5 device ls /sdcard/Download
box-adb -s pixel5 device pull /sdcard/Download/photo.jpg ./photo.jpg
box-adb -s pixel5 device push ./photo.jpg /sdcard/Download/photo.jpg
box-adb -s pixel5 device forward tcp:9222 localabstract:chrome_devtools_remote
box-adb -s pixel5 device forward --list
box-adb -s pixel5 device forward --remove tcp:9222
box-adb -s pixel5 device reverse tcp:8080 tcp:8080
box-adb -s pixel5 device reverse --list
box-adb -s pixel5 device reverse --remove tcp:8080
```

---

### 5.6. Agent management

```sh
box-adb agent-info
box-adb device upgrade-agent pixel5
box-adb device upgrade-agent pixel5 --rollback
```
- `upgrade-agent`: stops older control agents, backs up the currently running agent (newest PID) to `/data/local/tmp/box-adb-rollback.dex` and `/data/local/tmp/box-adb-rollback.so`, deploys the embedded agent and restarts it.
- `upgrade-agent --rollback`: restores `/data/local/tmp/box-adb-rollback.{dex,so}` and starts the agent. Requires an earlier `upgrade-agent` run.
- Output: `Agent <agent-id> ready on <serial>` / `Agent rolled back on <serial>`.

---

## 6. Daemon and shell integration (zero-fork)

Running `box-adb device ...` directly is already fast (on-device agent), but for ~1–12 ms latency with zero `fork+exec`/`dyld` overhead use the background daemon:
```sh
box-adb daemon start
box-adb daemon status
box-adb daemon stop

# Add to ~/.zshrc / ~/.bashrc:
eval "$(box-adb init zsh)"    # or bash / powershell
```

- The daemon keeps the device list in RAM and warm `RemoteClient` connections per device.
- Daemon info is written to `~/.config/box-adb/daemon.info` (line `<port> <token> <pid>`, mode `0600`, ephemeral port bound on `127.0.0.1`).
- The shell hook routes `device ...` commands and `--box-version` to the daemon over a local TCP socket; mode switches (`tcpip`/`usb`) keep their own path.
- If the daemon is not running, the hook starts it with `box-adb daemon start`.

### UI mirror cache (daemon fast path only)
With the shell hook, the daemon keeps a per-device UI mirror snapshot (fast reads, delta updates):
```sh
eval "$(box-adb init zsh)"
box-adb -s pixel5 device dump-ui --refresh >/dev/null
box-adb -s pixel5 device ui-mirror status
# serial=08101FDD4000BP seq=4 nodes=63 windows=2 stale=false source=delta shm=/var/folders/.../box-adb-ui-08101FDD4000BP.bin

box-adb -s pixel5 device ui-mirror invalidate
# invalidated 08101FDD4000BP
```
- `status` shows `seq`, `nodes`, `windows`, `stale`, `source` (`full` or `delta`) and the shm file path.
- `invalidate` drops the cached mirror so the next read fetches the full tree.
- Note: `box-adb device ui-mirror ...` is only routed through the daemon fast path (after `eval "$(box-adb init zsh)"`). Calling the binary directly without the hook reports `unknown device command "ui-mirror"`.
- The mirror file lives in the system temp directory (`$TMPDIR/box-adb-ui-<serial>.bin` on macOS), mode `0600`, with CRC32 and password redaction before publishing.

---

## 7. Recording and replaying actions (`record` / `replay`)

### 7.1. Record
```sh
box-adb record start                 # default ~/.config/box-adb/actions.jsonl
box-adb record start --file demo.jsonl
box-adb record status
box-adb record show --last 10
box-adb record show --raw
box-adb record stop
box-adb record clear
```
- Default recording file: `~/.config/box-adb/actions.jsonl`; the on/off state lives in `~/.config/box-adb/record.conf`.
- `BOX_ADB_RECORD=1|0|<path>` overrides the saved state for one command.
- New recording files are created with `0600`; `record start` also tightens an existing file.
- Each JSONL line is one `box-adb device ...` step: `argv`, `ok`, `ms`, `target` (`id`, `text`, `desc`, `bounds`), and optionally `when` / `else`, `retries`, `wait` / `expect`, `timeout_ms`, `poll_ms`, `settle_ms`, `adb_server`, `adb_serial`.

### 7.2. Replay
```sh
box-adb replay                      # default file, semantic mode by default
box-adb replay demo.jsonl --dry-run
box-adb replay demo.jsonl --semantic
box-adb replay demo.jsonl --exact
box-adb replay demo.jsonl --from 2 --to 5 --delay 300 --keep-going
box-adb replay demo.jsonl --json
```
- **Semantic** (default): `tap`/`long-press` steps re-resolve the UI node by composite identity (`id` + `text` + `desc`) instead of reusing old coordinates; it falls back to coordinates when the node is gone.
- `--exact`: reuse recorded coordinates verbatim.
- `--dry-run`: print steps without touching the device.
- `--keep-going`: continue after a failing step.
- `--from N` / `--to N`: replay a 1-based step range.
- `--delay MS`: sleep between steps.
- `--quiet`, `--json`: quiet output / JSON summary.
- `wait` / `expect` guards: a step may carry JSON UI conditions, for example:
```json
{
  "argv": ["tap", "393", "702"],
  "wait": { "ui": { "id_suffix": "search_action_bar_title" } },
  "expect": { "ui": { "text_contains": "Search settings" } },
  "timeout_ms": 5000,
  "poll_ms": 150,
  "settle_ms": 150
}
```
  - `wait` is polled before each attempt; on timeout the action is **skipped**.
  - `expect` is polled after the action; a failure is reported (and retried when `retries` is set).
  - Each condition may use `ui` (must be present) and/or `ui_absent` (must be absent) with a selector containing `id_suffix`, `text_contains`, `desc_contains`, `clickable` (or nested `all`). Defaults: `timeout_ms=5000`, `poll_ms=150`, `settle_ms=150`.
- `when` / `else` branching and `retries`: a step may pick an alternative `argv` from a fresh UI read, and retry a failed execution/expectation. Every retry **re-reads the UI tree** and re-evaluates `when` and `wait` before re-acting (never reuses stale coordinates or state):
```json
{
  "argv": ["tap-text", "id_suffix=login"],
  "when": { "ui": { "text_contains": "Sign in" } },
  "else": ["tap-text", "id_suffix=continue"],
  "retries": 2,
  "expect": { "ui_absent": { "text_contains": "Sign in" } }
}
```
  - If `when` does not match and `else` is omitted, the step is skipped.
  - `retries` is `0..=10` (default `0`). The replay summary reports `branches_then`, `branches_else` and `retries`.

Quick example:
```sh
box-adb record start demo.jsonl
box-adb -s pixel5 device tap 540 1200
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
box-adb record stop
box-adb record show demo.jsonl
box-adb replay demo.jsonl --dry-run
box-adb replay demo.jsonl --semantic
```

---

## 8. Top-level ADB-compatible commands

Any `adb` command is passed straight through to Platform Tools `adb`, preserving syntax, output and exit code, while resolving `-s` aliases:
```sh
box-adb devices -l
box-adb -s pixel5 shell getprop ro.product.model
box-adb -s pixel5 push ./app.apk /data/local/tmp/app.apk
box-adb -s pixel5 pull /sdcard/Download/photo.jpg ./photo.jpg
box-adb -s pixel5 logcat -d -t 20
```

Some commands are implemented natively (no `adb` fork):
```sh
box-adb -s pixel5 get-state          # device
box-adb -s pixel5 get-serialno       # 08101FDD4000BP
box-adb -s pixel5 get-devpath        # e.g. usb:339738624X
box-adb -s pixel5 exec-out screencap -p > out.png
box-adb wait-for-device
box-adb wait-for-recovery
box-adb -s pixel5 wait-for-usb-device
box-adb -s pixel5 wait-for-disconnect
box-adb -s pixel5 shell -T -n 'getprop ro.product.model'
box-adb -s pixel5 shell -t 'echo interactive'
box-adb mdns services
box-adb mdns check
```
- `mdns services` prints `List of discovered mdns services` followed by `instance\tservice_type\tip:port` lines from the ADB server, matching `adb mdns services`; `mdns check` queries the mDNS daemon.
- `get-state`, `get-serialno`, `get-devpath`, `exec-out`, `mdns`, and `wait-for-*` also work under `box-adb device ...`, and `-s <target>` can appear right before `device` or `mirror` (`box-adb -s pixel5 device status`, `box-adb -s pixel5 mirror`).
- `wait-for-[<transport>-]<state>`: `transport` = `any`, `usb`, `local`; `state` = `device`, `recovery`, `sideload`, `bootloader`, `rescue`, `disconnect` (a trailing command can be chained to run after the wait).
- `shell -t` (one `-t` requests a PTY only if stdin is a terminal; `-t -t` forces one), `-T` disables the PTY, `-n` closes stdin.
- Plain `box-adb shell "<cmd>"` (no PTY flags) goes through Platform Tools `adb` as usual. Use `box-adb -s <target> shell -T -n "<cmd>"` when a script needs native `shell,v2` without a PTY.

---

## 9. `box-mirror` / `box-adb mirror`

### 9.1. Run
```sh
box-adb mirror
box-adb mirror -s pixel5
box-adb mirror -s pixel5 -m 1280 --max-fps 30 --always-on-top --window-title "Pixel 5"
box-adb mirror -s pixel5 -Sw -t
box-adb mirror -s pixel5 --audio
box-adb mirror -s pixel5 -r out.h264
box-adb mirror -s pixel5 --keymap game.cfg
box-adb mirror -s pixel5 --list-displays
box-adb mirror -s pixel5 --display-id=2
box-adb mirror -s pixel5 --new-display=1920x1080/420
box-adb mirror -s pixel5 --video-source=camera --camera-facing=back --camera-size=1920x1080
box-adb mirror -s pixel5 --keyboard=uhid --mouse=uhid
box-adb mirror -s pixel5 --otg
box-adb mirror -s pixel5 --otg --gamepad=aoa
box-adb mirror -s pixel5 --audio-source=mic
box-adb mirror -s pixel5 --no-video --audio
box-adb mirror -s pixel5 --start-app=com.android.chrome
box-adb mirror -s pixel5 --start-app=?chrome
box-adb mirror -s pixel5 --keep-active
box-adb mirror -s pixel5 --pause-on-exit=if-error
box-adb mirror -s pixel5 --no-clipboard-autosync
box-adb mirror -s pixel5 --legacy-paste
box-adb mirror -s pixel5 --print-fps
box-adb mirror -s pixel5 --no-window -r out.h264
box-adb mirror -s pixel5 --v4l2-sink=/dev/video10

# Direct box-mirror binary (same functionality)
box-mirror -s pixel5 -m 1024
```
`box-adb mirror` looks for `box-mirror` next to `box-adb`, then in `PATH`, or uses `BOX_ADB_MIRROR_PATH`.

### 9.2. Full option list

| Option | Meaning | Default |
| :--- | :--- | :--- |
| `-s`, `--serial <target>` | Device serial/alias | `ANDROID_SERIAL` / the only device |
| `<target>` (trailing) | Device without `-s` | - |
| `-d`, `--select-usb` | Only select USB devices | off |
| `-e`, `--select-tcpip` | Only select TCP/IP devices | off |
| `-S`, `--screen-off`, `--turn-screen-off` | Turn the screen off when mirroring starts | off |
| `-w`, `--stay-awake` | Keep the device awake (`stay_on_while_plugged_in=7`, restored on exit) | off |
| `-t`, `--show-touches` | Show touch indicators (`show_touches=1`, restored on exit) | off |
| `--always-on-top` | Keep the window on top | off |
| `--window-title <title>` | Window title | - |
| `--audio` | Enable audio capture | off (audio is **off** by default) |
| `--audio-source mic\|output` | Select the audio capture source; `mic` forwards the device microphone (also enables audio), `output`/`playback` is not supported yet | `mic` |
| `--no-video` | Audio-only session: no video stream, small control window (requires `--audio`) | off |
| `--start-app <name>` | Start an app when the session opens: a package name, or `?name` to match the app name; `+` prefix force-stops it first | - |
| `--pause-on-exit[=true\|false\|if-error]` | Wait for Enter after the session ends (bare flag = `true`) | `false` |
| `--power-off-on-close` | Turn the device screen off when the window closes | off |
| `--no-cleanup` | Do not restore device settings (stay-awake, show-touches, screen power) on exit | off |
| `--keep-active` | Simulate user activity every 4 s so the screen does not time out (requires the embedded agent) | off |
| `--clipboard-autosync`, `--no-clipboard-autosync` | Enable/disable automatic clipboard sync (host → device before paste, device → host when it changes); last flag wins | on |
| `--legacy-paste` | Type the host clipboard as key events on paste instead of setting the device clipboard | off |
| `--print-fps` | Log the measured video frame rate once per second | off |
| `--no-window` | Run without a window (recording / audio only); ends when the device disconnects or on Ctrl+C | off |
| `--v4l2-sink <path>` | Write the mirrored screen to a V4L2 loopback device (Linux) as YUYV for video calls / streaming | - |
| `--direct-usb` | Talk to the device over USB directly (in-process ADB server over the USB ADB interface); falls back to the ADB server when USB is unavailable | off |
| `--no-audio`, `--no-audio-playback` | Keep audio off (overrides an earlier `--audio`) | off |
| `-m`, `--max-size <px>` | Maximum video dimension | `1280` |
| `--max-fps <fps>` | FPS limit | - |
| `-r`, `--record <path>` | Record the video stream | - |
| `--keymap <path>` | Load a custom keymap file | - |
| `--list-displays` | List the device displays (`List of displays:` + `--display-id` lines) and exit | - |
| `--display-id <id>` | Mirror an existing display by id | `0` |
| `--new-display[=WIDTHxHEIGHT[/DPI]]` | Create and mirror a separate virtual display; bare flag uses the main display size/density | - |
| `--video-source display\|camera` | Capture the screen or a camera | `display` |
| `--camera-facing front\|back\|external` | Camera facing when using `--video-source=camera` | first camera |
| `--camera-size <WIDTHxHEIGHT>` | Explicit camera capture size | best size within `--max-size` |
| `--otg` | OTG mode over USB with AOA HID (no adb, no video); keyboard and mouse default to `aoa` | off |
| `--keyboard sdk\|uhid\|aoa\|disabled` | Keyboard input path (`uhid` uses on-device `/dev/uhid`, needs the embedded agent; `aoa` needs `--otg`) | `sdk`, or `aoa` with `--otg` |
| `--mouse sdk\|uhid\|aoa\|disabled` | Mouse input path (same modes as keyboard) | `sdk`, or `aoa` with `--otg` |
| `--gamepad[=sdk\|uhid\|aoa\|disabled]` | Gamepad input path; the bare flag or `-G` enables it (UHID, or AOA with `--otg`) | `disabled` |
| `-K`, `-M`, `-G` | Shorthand flags for zero-argument `--keyboard`, `--mouse`, `--gamepad` | off |

Short flags can be combined: `-Swt` = `-S -w -t`; `-s<target>`, `-m1280`, `-rout.h264` are also accepted.

OTG mode (`--otg`) skips adb and video entirely: it opens the selected USB device, switches it to Android Open Accessory (AOA v2), registers the requested HID devices (keyboard, mouse, gamepad) and forwards input from a small capture window. In OTG mode only `aoa` and `disabled` input modes are accepted, and `--audio`, `--record`, `--list-displays`, display/camera options and screen flags are rejected. AOA input modes outside `--otg` are rejected too. `--keyboard`/`--mouse`/`--gamepad` must be passed as a separate value or with `=`.

Audio (`--audio`) forwards 48 kHz stereo PCM from the device. `--audio-source=mic` captures the device microphone (the only source the device agent implements); `--audio-source=output`/`playback` (whole-device playback capture) is rejected because it needs a `MediaProjection` the agent does not have. `--no-video --audio` runs an audio-only session with a small control window (quick bar + shortcuts, no video stream); video-only options (`--record`, display/camera flags) are rejected in that mode.

`--start-app` launches an app once the mirror session is up (on the primary display): pass a package name (`com.android.chrome`), or `?name` to match an installed app by name prefix, case-insensitive (`?chrome`; requires the embedded box-adb agent). A `+` prefix force-stops the app first (`+?chrome`). It cannot be combined with `--otg`.

`--pause-on-exit` waits for Enter when the window closes (useful from a terminal that would close immediately); `--pause-on-exit=if-error` only pauses when the session failed. `--power-off-on-close` turns the device screen off at exit, `--no-cleanup` skips restoring device settings (stay-awake, show-touches, screen power), and `--keep-active` signals user activity on the device every 4 s so the screen does not time out while mirroring.

Clipboard sync is automatic by default: the host clipboard is pushed to the device before pasting, and device clipboard changes are pulled back to the host. `--no-clipboard-autosync` disables both directions (paste still sends PASTE for the device clipboard, and copy/cut no longer overwrite the host clipboard). `--legacy-paste` types the host clipboard text as key events on paste, for devices where setting the clipboard programmatically does not work.

`--no-window` runs the session without a window: useful with `-r` recording or when only audio is forwarded. It keeps running until the device connection goes away or Ctrl+C; `--print-fps`, `--keep-active` and clipboard autosync keep working.

`--v4l2-sink` (Linux only) writes decoded frames as YUYV to a V4L2 loopback device (`v4l2loopback`, e.g. `/dev/video10`), so video call or streaming apps can use the phone screen as a webcam. It works with or without `--no-window`, and cannot be combined with `--no-video` or `--otg`.

`--direct-usb` runs an in-process ADB server over the USB ADB interface (`nusb` + CNXN/AUTH with `~/.android/adbkey`), so mirroring can work without the Platform Tools ADB server: stop it first (`adb kill-server`) since it holds the USB interface. Cannot be combined with `-e`/`--select-tcpip`; when the USB device cannot be opened (for example because the ADB server is still running), box-mirror warns and falls back to the ADB server.

Recognized but **not yet supported** `scrcpy` flags (warning printed and ignored): `--no-playback`, `-b`/`--video-bit-rate`/`--bit-rate`, `--port`, `--tcpip`, `--crop`, `--orientation` (and their `--flag=value` forms).

### 9.3. Recording
- `-r <path>` writes a **raw Annex-B H.264 stream** (not MP4); a warning is printed if the extension is not `.h264`.
- Convert with ffmpeg if needed:
```sh
box-adb mirror -s pixel5 -r capture.h264
ffmpeg -r 30 -i capture.h264 -c copy capture.mp4
```

### 9.4. Window shortcuts

On macOS use **Option** / **Cmd**; on Linux & Windows use **Alt** / **Ctrl** (`Alt+F4` closes the window on Windows/Linux).

| Action | Keys |
| :--- | :--- |
| Turn phone screen off | `Option/Alt+O` or the **Screen-Off** button on the Quick Bar |
| Turn screen back on | `Option/Alt+Shift+O` |
| Home / Back / Recents | `Option/Alt+H` / `B` / `S`, middle click (Home), right click (Back/wake) |
| Power / Volume up & down | `Option/Alt+P` / `Up` / `Down` |
| Save screenshot | **Shot** button on the Quick Bar (`screenshot.png`) |
| Open / close notification shade | `Option/Alt+N` / `Shift+N` |
| Clipboard | `Cmd/Ctrl+C` / `X` / `V` (`Option+V` on macOS) |
| Select all / Undo / Redo | `Cmd/Ctrl+A` / `Z` / `Shift+Z` |
| Pinch zoom | `Ctrl+Drag` or `Option/Alt+Drag` |
| Reload keymap file | `Option/Alt+R` |
| Close window | `Cmd+Q` / `Cmd+W` (macOS) · `Alt+F4` (Linux/Windows) |

### 9.5. Custom keymap
Line-based `key=value` file (comma separated values):
```text
# toggle=<key> enables/disables the keymap (default `)
toggle=`
# tap=<key>,nx,ny (normalized 0..1 screen coordinates)
tap=space,0.85,0.75
tap=e,0.5,0.9
# dpad=up,down,left,right,cx,cy,radius
dpad=w,s,a,d,0.2,0.75,0.12
```
- `#` starts a comment; blank lines are ignored.
- Coordinates are normalized 0..1 over the phone screen; the dpad `radius` is clamped to `0.01..0.5`.
- Launch with `box-adb mirror -s pixel5 --keymap game.cfg`; press the `toggle` key to enable/disable the keymap.

### 9.6. Cleanup on exit
When the window closes, `box-mirror` automatically:
- restores `stay_on_while_plugged_in` and `show_touches` to their previous values;
- turns the display back on if it was turned off;
- removes the temporary shared-memory frame file (`$TMPDIR/box-adb-shm-<serial>.bin`, or `/dev/shm` on Linux when available);
- stops the legacy server if one was started.

---

## 10. MCP server (`box-adb mcp`)

### 10.1. Start and register with an AI agent

The server speaks JSON-RPC 2.0 over stdio:
```sh
box-adb mcp
# or a binary named box-device-mcp
box-device-mcp
```

Register in OpenCode (`~/.config/opencode/opencode.json` or `opencode.jsonc`):
```json
{
  "mcp": {
    "box-adb": {
      "type": "local",
      "command": ["/path/to/box-adb", "mcp"],
      "enabled": true
    }
  }
}
```
Register in clients using the standard `mcpServers` shape (Claude Desktop / Cursor / many agents):
```json
{
  "mcpServers": {
    "box-adb": {
      "command": "/path/to/box-adb",
      "args": ["mcp"]
    }
  }
}
```
On Windows use `/path/to/box-adb.exe`.

### 10.2. Protocol and handshake check

- JSON-RPC 2.0 over stdio; accepts both newline-delimited JSON and `Content-Length: <n>` framing.
- Supported methods: `initialize`, `ping`, `tools/list`, `tools/call` (messages without `id` are notifications and get no reply).
- `initialize` returns `protocolVersion: "2024-11-05"`, `capabilities: {"tools": {}}`, `serverInfo: {"name":"box-device-mcp","version":"0.2.3"}`.
- `tools/call` returns `result.content[0].text` as a JSON string; tool errors return `isError: true` with an error message text.

Quick handshake:
```sh
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | box-adb mcp
```
Output:
```json
{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"tools":{}},"protocolVersion":"2024-11-05","serverInfo":{"name":"box-device-mcp","version":"0.2.3"}}}
```

Calling a real tool:
```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_device_status","arguments":{"serial":"pixel5"}}}' \
  | box-adb mcp
```
Result (text payload):
```json
{
  "android_version": "14",
  "device": "redfin",
  "model": "Pixel 5",
  "serial": "08101FDD4000BP",
  "transport": "fast_socket",
  "wifi_ip": "192.168.1.5"
}
```

List the tools:
```sh
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize"}' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' | box-adb mcp
```
`tools/list` currently returns 31 tools.

### 10.3. Device selection and safety modes

- Every device tool accepts `serial` (a serial or an alias from `devices.conf`). With a single online device it can be omitted; with multiple devices a missing `serial` returns an error listing the online serials.
- Environment variables:
  - `BOX_REMOTE_READ_ONLY_SHELL=1`: removes `box_shell` and `box_reverse_add` from `tools/list` and rejects calls to them; `box_shell_ro` (read-only whitelist) stays available.
  - `BOX_REMOTE_ADB_ONLY=1`: forces agent-backed paths (`box_screen`, MCP session) to fall back to plain ADB (useful for testing without the fast agent).
- `box_shell_ro` only allows safe read-only commands: `getprop`, `wm size`, `wm density`, `uname ...`, `dumpsys account`, `dumpsys window [displays|windows|policy|tokens|animator|lastanr]`, `pm list packages ...`, `settings get global|secure|system <key>`, `pidof <pkg>`, `pgrep <name>`, `content query --uri content://...`. Shell metacharacters (`;`, `|`, `&`, `>`, `<`, `$`, backtick, newline) are rejected.
- `box_fs_push` only writes under `/sdcard/` or `/data/local/tmp/` (no `..`).
- `box_app_uninstall` requires `confirm: true`; `box_device_force_stop` requires `confirm: true` when clearing data (`clear_data: true`) or stopping the foreground app.

### 10.4. The 31 tools

#### Devices (5)
| Tool | Main parameters | Example `arguments` |
| :--- | :--- | :--- |
| `box_device_list` | - | `{}` |
| `box_device_status` | `serial` | `{"serial":"pixel5"}` |
| `box_device_pair` | `addr`*, `pairing_code`* | `{"addr":"192.168.1.5:37123","pairing_code":"123456"}` |
| `box_device_connect` | `addr`* | `{"addr":"192.168.1.5:5555"}` |
| `box_device_disconnect` | `addr`* | `{"addr":"192.168.1.5:5555"}` |

#### UI (8)
| Tool | Main parameters | Example `arguments` |
| :--- | :--- | :--- |
| `box_ui_snapshot` | `serial`, `refresh=false`, `delta=false`, `since` | `{"serial":"pixel5"}`<br>`{"serial":"pixel5","refresh":true}`<br>`{"serial":"pixel5","delta":true,"since":1}` |
| `box_ui_find` | `query`*, `serial` | `{"query":"text_contains=Settings","serial":"pixel5"}` |
| `box_ui_tap` | `id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled` or `x`+`y`; `serial` | `{"text_contains":"Search","serial":"pixel5"}`<br>`{"x":540,"y":1200,"serial":"pixel5"}` |
| `box_ui_act` | selector or `x`+`y`; `action` = `tap\|long_press\|wait` (default `tap`), `duration_ms=600`, `expect` = `change\|gone\|appeared\|package_change` (default `change`), `expect_text`, `timeout_ms=1500`, `poll_ms=100`, `retries=0`, `include_snapshot=false`, `serial` | `{"text_contains":"Allow","action":"tap","expect":"appeared","expect_text":"Allow","serial":"pixel5"}`<br>`{"text_contains":"Like","expect":"gone","retries":1,"serial":"pixel5"}` |
| `box_key` | `keycode`*, `modifiers` (`ctrl`/`shift`/`alt`/`meta`), `metastate`, `serial` | `{"keycode":4,"serial":"pixel5"}`<br>`{"keycode":29,"modifiers":["ctrl"],"serial":"pixel5"}` |
| `box_text` | `text`*, `paste=true`, `clear_first=false`, `serial` | `{"text":"Xin chào 👋","serial":"pixel5"}` |
| `box_swipe` | `direction` (`up\|down\|left\|right`) or `from`+`to` ({x,y}); `duration_ms=300`; `serial` | `{"direction":"up","serial":"pixel5"}`<br>`{"from":{"x":540,"y":1800},"to":{"x":540,"y":600},"duration_ms":300,"serial":"pixel5"}` |
| `box_long_press` | `x`*, `y`*, `duration_ms=600`, `serial` | `{"x":540,"y":1200,"duration_ms":600,"serial":"pixel5"}` |

Notes on `box_ui_snapshot`:
- Returns `{seq, active_package, activity, transport, refresh_applied, windows, nodes}`; `transport` is `boxlens` when the BoxLens agent path is used (`legacy_socket` or `adb` on fallbacks).
- Each node in the snapshot is `{id, text, desc, clickable, center}` (password text is redacted to `<password>`).
- `delta: true` with `since: <previous seq>`: unchanged screens return `{unchanged: true, node_count, base_seq}`; changed screens return `delta: {prefix, suffix, old_count, new_count}` + `nodes` for the changed middle, spliced as `base[..prefix] + nodes + base[old_count-suffix..]`. A stale `since` returns the full list with `since_mismatch: true`.

Notes on `box_ui_act`:
- Finds the node in the current snapshot (or uses coordinates), performs tap/long-press/wait, polls until the `expect` predicate holds, and returns a compact delta instead of full trees.
- Reply fields: `action`, `expect`, `verified`, `polls`, `attempts`, `elapsed_ms`, `active_package`, `delta`, `target` (when a selector was used), `nodes` (when `include_snapshot: true`), `poll_error` (when polling failed).
- `timeout_ms` must be in `1..=10000`, `poll_ms` in `20..=1000` and not greater than `timeout_ms`.
- `retries` (`0..=5`, default `0`) retries an attempt that did not find the selector or did not verify the expectation. Before every retry `box_ui_act` reads a **fresh** UI snapshot (`refresh=true`), re-resolves the selector and acts on the new coordinates.
- When `action` != `wait`, a selector or `(x, y)` is required.

Notes on `box_ui_tap`:
- JSON selector supports `id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled`; multiple fields are ANDed.
- Returns `{"tapped":[x,y]}`.

#### Screen (2)
| Tool | Main parameters | Example `arguments` |
| :--- | :--- | :--- |
| `box_screenshot` | `save_path` (`.jpg`, `.jpeg`, `.png`; default `$TMPDIR/box-screenshot.jpg`), `max_size=0`, `serial` | `{"save_path":"/tmp/screen.jpg","max_size":720,"serial":"pixel5"}` |
| `box_screen` | `state` (`on\|off\|wake`), `stay_awake`, `unlock=false`, `serial` | `{"state":"wake","serial":"pixel5"}`<br>`{"state":"wake","unlock":true,"serial":"pixel5"}` |

> `unlock: true` runs `wm dismiss-keyguard`, which only dismisses a non-secure keyguard. For a secure PIN keyguard use `box_key` (KEYCODE_0=7 … KEYCODE_9=16) or `box_ui_act`/`box_ui_tap` on the PIN keypad.

`box_screenshot` returns `{saved, width, height, bytes, format, transport}`.

#### Apps (5)
| Tool | Main parameters | Example `arguments` |
| :--- | :--- | :--- |
| `box_device_apps` | `filter`, `serial` | `{"filter":"browser","serial":"pixel5"}` |
| `box_device_launch` | `package`*, `serial` | `{"package":"com.android.settings","serial":"pixel5"}` |
| `box_device_force_stop` | `package`*, `clear_data=false`, `confirm=false`, `serial` | `{"package":"com.android.settings","serial":"pixel5"}`<br>`{"package":"com.example.app","clear_data":true,"confirm":true,"serial":"pixel5"}` |
| `box_app_install` | `local_path`*, `keep_data=true`, `serial` | `{"local_path":"/tmp/app.apk","serial":"pixel5"}` |
| `box_app_uninstall` | `package`*, `keep_data=false`, `confirm=false` (must be `true`), `serial` | `{"package":"com.example.app","confirm":true,"serial":"pixel5"}` |

#### Files (3)
| Tool | Main parameters | Example `arguments` |
| :--- | :--- | :--- |
| `box_fs_list` | `path`*, `serial` | `{"path":"/sdcard/Download","serial":"pixel5"}` |
| `box_fs_pull` | `remote_path`*, `save_path`*, `serial` | `{"remote_path":"/sdcard/Download/a.jpg","save_path":"./a.jpg","serial":"pixel5"}` |
| `box_fs_push` | `local_path`*, `remote_path`* (`/sdcard/` or `/data/local/tmp/`), `serial` | `{"local_path":"./a.jpg","remote_path":"/sdcard/Download/a.jpg","serial":"pixel5"}` |

#### Shell & system (5)
| Tool | Main parameters | Example `arguments` |
| :--- | :--- | :--- |
| `box_shell` | `cmd`*, `serial` | `{"cmd":"getprop ro.product.model","serial":"pixel5"}` |
| `box_shell_ro` | `cmd`* (read-only whitelist), `serial` | `{"cmd":"dumpsys window displays","serial":"pixel5"}` |
| `box_intent` | `action` (default `android.intent.action.VIEW`; allows `VIEW`/`MAIN`/`SEND`), `data`, `extras`, `package`, `component`, `serial` | `{"action":"android.intent.action.VIEW","data":"https://example.com","serial":"pixel5"}` |
| `box_clipboard` | `get=false`, `set`, `paste=false`, `serial` | `{"get":true,"serial":"pixel5"}`<br>`{"set":"hello","paste":false,"serial":"pixel5"}` |
| `box_logcat` | `filter`, `lines=50`, `timeout_ms=400`, `serial` | `{"lines":50,"filter":"ActivityManager","serial":"pixel5"}` |

#### Ports (3)
| Tool | Main parameters | Example `arguments` |
| :--- | :--- | :--- |
| `box_reverse_list` | `serial` | `{"serial":"pixel5"}` |
| `box_reverse_add` | `remote`*, `local`*, `serial` | `{"remote":"tcp:8080","local":"tcp:8080","serial":"pixel5"}` |
| `box_reverse_remove` | `remote`*, `serial` | `{"remote":"tcp:8080","serial":"pixel5"}` |

### 10.5. Complete MCP flow example

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_device_list","arguments":{}}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"box_ui_find","arguments":{"query":"editable=true","serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5","delta":true,"since":1}}}' \
  | box-adb mcp
```
Note: `since` must be the `seq` returned by the previous `box_ui_snapshot` call (the example assumes the first snapshot returned `seq=1`).

---

## 11. Environment variables and state files

### 11.1. Environment variables

| Variable | Meaning |
| :--- | :--- |
| `BOX_ADB_ADB_PATH` | Path to the Platform Tools `adb` binary (when not in `PATH`) |
| `BOX_ADB_MIRROR_PATH` | Path to the `box-mirror` binary |
| `BOX_ADB_TRANSPORT` | `native` (default) or `legacy-cli` |
| `ANDROID_SERIAL` | Default target (serial/alias) for the CLI and box-mirror |
| `ANDROID_ADB_SERVER_ADDRESS`, `ANDROID_ADB_SERVER_PORT`, `ADB_SERVER_SOCKET` | ADB server selection |
| `BOX_ADB_RECORD` | `1` / `0` / `<path>`: enable/disable/redirect action recording for one command |
| `BOX_REMOTE_READ_ONLY_SHELL` | Any value → MCP removes `box_shell` & `box_reverse_add` |
| `BOX_REMOTE_ADB_ONLY` | Any value → MCP skips the fast agent and uses plain ADB |
| `BOX_ADB_AGENT_DIR` | Agent directory when building (dev) |
| `BOX_KEYGUARD_PIN` | PIN for `scripts/check-keyguard.py` (optional; `--pin` also works) |

### 11.2. Files and directories

| Path | Contents |
| :--- | :--- |
| `~/.config/box-adb/devices.conf` | Alias list (name<TAB>serial) |
| `~/.config/box-adb/daemon.info` | Daemon info `<port> <token> <pid>`, mode `0600` |
| `~/.config/box-adb/actions.jsonl` | Default action recording file |
| `~/.config/box-adb/record.conf` | Recording on/off state |
| `$TMPDIR/box-adb-ui-<serial>.bin` | Host-side UI mirror shared memory (0600, CRC32, redacted) |
| `$TMPDIR/box-adb-shm-<serial>.bin` | Cached decoded frame from box-mirror (`/dev/shm` on Linux when available) |
| `/data/local/tmp/box-adb-<agent-id>.dex` | Java bootstrap on the device |
| `/data/local/tmp/box-adb-<agent-id>.so` | Rust native library on the device |
| `/data/local/tmp/box-adb-rollback.{dex,so}` | Previous agent image for rollback |

---

## 12. Troubleshooting

| Symptom | Fix |
| :--- | :--- |
| `No device` / `0 devices` | Check the cable, enable USB debugging, accept the RSA prompt, run `adb devices` or `box-adb devices -l` |
| Multiple devices → ambiguous error | Add `-s <serial\|alias>`; list with `box-adb device devices` |
| `UI automation is not connected (another process may hold the UiAutomation slot)` | An older agent or `uiautomator` holds the slot. The agent retries every 2 s; run `box-adb device upgrade-agent <target>` to hand off from older agents |
| New agent starts but UI tree is empty | Check `box-adb agent-info`, `box-adb device devices`, `adb -s <serial> shell ps -A \| grep boxagent`; try `box-adb device upgrade-agent <target>` to redeploy the agent |
| `unknown device command "ui-mirror"` | Run through the daemon fast path: `eval "$(box-adb init zsh)"`, then call `ui-mirror` |
| `screen off` does not turn the screen off | Device is charging with `stay_on_while_plugged_in=7`: temporarily `adb shell settings put global stay_on_while_plugged_in 0` (restore afterwards) or use `key 26` |
| `screen on` does not light the screen from sleep | Use `box-adb device screen wake` (display ON + KEYCODE_WAKEUP) |
| Device is locked with a PIN/keyguard | Use keypad/PIN: `scripts/check-keyguard.py --serial <serial> --pin <PIN>` or `act-text 'id_suffix=:id/key8' click` / `device key <keycode>` |
| `box-adb mcp` shows no tools | Check the handshake `printf '{"jsonrpc":"2.0","id":1,"method":"initialize"}\n' \| box-adb mcp`; make sure the MCP client points at the right binary (`.exe` on Windows) |
| `box-adb mcp --help` | Prints usage; the real server runs with `box-adb mcp` (no arguments) |
| `upgrade-agent --rollback` says there is no rollback image | `upgrade-agent` has never run; run `box-adb device upgrade-agent <target>` first |

### Quick full check
```sh
box-adb --box-version
box-adb agent-info
box-adb device devices
python3 scripts/check-device-parity.py --serial <serial> --box-adb target/release/box-adb
python3 scripts/ui-matrix.py --serial <serial> --box-adb target/release/box-adb
scripts/check-keyguard.py --serial <serial> --pin <PIN>
```

---

## 13. Related docs
- `adb` / `scrcpy` / `box-adb` command matrix: [`CLI_MATRIX.md`](CLI_MATRIX.md)
- Full parameters of all 31 MCP tools: [`MCP_TOOLS.md`](MCP_TOOLS.md)
- Feature checklist: [`FEATURES.md`](FEATURES.md)
- Release history: [`CHANGELOG.md`](CHANGELOG.md)
- Overview & benchmarks: [`README.md`](../README.md), [`BENCHMARK.md`](BENCHMARK.md)
