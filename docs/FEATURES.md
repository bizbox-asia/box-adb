# Features & Status

**English** · [Tiếng Việt](vi/FEATURES.vi.md)

Checklist of implemented and planned capabilities in `box-adb`.

Sources for the ecosystem comparison: the [adb manual](https://android.googlesource.com/platform/packages/modules/adb/+/refs/heads/main/docs/user/adb.1.md)
and the [scrcpy documentation / v5.1 release](https://github.com/Genymobile/scrcpy).

## Legend

| Mark | Meaning |
| :---: | :--- |
| ✅ | Implemented |
| ⬜ | Not implemented |
| 🚫 | Considered and not recommended (yet) |

## Status summary

| Area | ✅ | ⬜ | 🚫 |
| :--- | ---: | ---: | ---: |
| Device & connection | 10 | 0 | 0 |
| UI automation | 11 | 0 | 0 |
| Recording & replay | 6 | 0 | 0 |
| MCP / agent | 4 | 1 | 0 |
| Mirroring | 21 | 1 | 0 |
| Files & apps | 6 | 0 | 1 |
| Build, docs & tests | 7 | 0 | 0 |

---

## 1. Device & connection

- [x] ✅ Pure-Rust ADB client over the local ADB server
- [x] ✅ Multi-device targeting (`-s`, `--serial=`, `ANDROID_SERIAL`, `-d`, `-e`)
- [x] ✅ Friendly device aliases in `~/.config/box-adb/devices.conf`
- [x] ✅ Wireless pairing / connect / disconnect
- [x] ✅ Direct USB discovery without the ADB server
- [x] ✅ Resident daemon + zero-fork shell integration (`init zsh|bash|powershell`)
- [x] ✅ `tcpip` / `usb` toggle (switch a USB device to TCP and back)
- [x] ✅ `mdns services` and `mdns check` discovery
- [x] ✅ `wait-for-*` states/transports
- [x] ✅ `get-state` / `get-serialno` / `get-devpath`

## 2. UI automation

- [x] ✅ BoxLens UI protocol (multi-window snapshots, node attributes, password redaction, host mirror + delta cache)
- [x] ✅ `dump-ui` (plus `--refresh`)
- [x] ✅ `find-text` via live on-device search
- [x] ✅ `tap-text` (find + tap in one connection)
- [x] ✅ `tap` / `swipe` / `long-press` / `key`
- [x] ✅ Clipboard read/write
- [x] ✅ Screen on/off/wake
- [x] ✅ Fast screenshots (agent + shared memory)
- [x] ✅ Slow-path fallbacks (`uiautomator` / ADB shell) when the agent is unavailable
- [x] ✅ Structured UI snapshot / find / tap-by-selector in MCP
- [x] ✅ Retry with pre-condition re-check, scroll-to-find, branching

## 3. Recording & replay

- [x] ✅ `record start|stop|status|show|clear`
- [x] ✅ `replay` with semantic target re-resolution
- [x] ✅ `wait` / `expect` guards, `when`/`else` branches, `retries`, and replay metrics
- [x] ✅ Composite target identity (`id` + `text`/`desc`)
- [x] ✅ UTF-8 text preserved in recordings
- [x] ✅ 0600 recording files (new files are created owner-only; `record start` also fixes an existing file)

## 4. MCP / agent

- [x] ✅ stdio JSON-RPC MCP server (`31` tools)
- [x] ✅ Multi-device via `serial`
- [x] ✅ Read-only mode (`BOX_REMOTE_READ_ONLY_SHELL` removes `box_shell` and `box_reverse_add`)
- [x] ✅ Shell / UI / input / apps / files / logs / wireless tools
- [ ] ⬜ More app-level tools (`facebook_create_post`, `youtube_upload`, ...)

## 5. Mirroring (`box-mirror`)

- [x] ✅ Video + audio forwarding
- [x] ✅ Keyboard / mouse input
- [x] ✅ Recording (`-r`)
- [x] ✅ `-m` / `--max-fps` / `--always-on-top` / `--window-title`
- [x] ✅ Audio capture is off by default; `--audio` enables it, `--no-audio` / `--no-audio-playback` keep it disabled
- [x] ✅ `-S` screen off / `-w` stay awake / `-t` show touches
- [x] ✅ Custom keymap
- [x] ✅ Clipboard in both directions (basic)
- [x] ✅ Windows / macOS / Linux build targets
- [x] ✅ Serial selection (`-s`, positional) plus `-d` / `-e`
- [x] ✅ OTG mode and UHID input (`--otg`, `--keyboard=uhid`, `--mouse=uhid`, `--gamepad`)
- [x] ✅ Virtual / secondary display (`--new-display`, `--display-id`, `--list-displays`)
- [x] ✅ Camera mirroring (`--video-source=camera`, `--camera-facing`, `--camera-size`)
- [x] ✅ Audio sources (`--audio-source=mic`, `--no-video`, audio-only)
- [x] ✅ `--start-app`
- [x] ✅ Lifecycle options (`--pause-on-exit`, `--power-off-on-close`, `--no-cleanup`, `--keep-active`)
- [x] ✅ Clipboard autosync options (`--clipboard-autosync`, `--no-clipboard-autosync`, `--legacy-paste`)
- [x] ✅ `--print-fps`
- [x] ✅ Headless / `--no-window`
- [x] ✅ V4L2 webcam sink (Linux)
- [x] ✅ Direct USB fallback (`--direct-usb`: in-process ADB server over USB)
- [ ] ⬜ Codec, bitrate, crop & orientation flags (`--video-bit-rate`, `--crop`, `--orientation`)

## 6. Files & apps

- [x] ✅ `push` / `pull` / `ls`
- [x] ✅ `install` / `uninstall`
- [x] ✅ `launch` / `force-stop`
- [x] ✅ `upgrade-agent`
- [x] ✅ APK install options (`-r -t -d -g -l`)
- [x] ✅ `install-multiple` / `install-multi-package`
- [ ] 🚫 `backup` / `restore` (deprecated by Android)

## 7. Build, docs & tests

- [x] ✅ Rust workspace across 9 crates
- [x] ✅ Cross-platform release script
- [x] ✅ Bilingual docs (EN / VI) plus 13 additional public README languages
- [x] ✅ Changelog in 6 languages
- [x] ✅ CLI migration matrix
- [x] ✅ Benchmarks (Rust benches + recorded measurements)
- [x] ✅ Rust unit + integration test suites

---

## Top 10 from the adb / scrcpy community to consider

Ranked by value for this project, not by upstream popularity. Priority:
**P1** = do next, **P2** = after the learning loop, **P3** = nice to have.

| # | Feature | From | Why it matters here | Status | Priority | Effort | Risk |
| ---: | :--- | :---: | :--- | :---: | :---: | :---: | :---: |
| 1 | `wait-for-*` (device/recovery/usb/local/any) + `get-state`/`get-serialno`/`get-devpath` | adb | Scripting/CI primitives; pairs naturally with `--direct-usb` and the daemon device cache | ✅ | **P1** | S | Low |
| 2 | `tcpip <port>` / `usb` toggle + `mdns services` | adb | Wireless is half done (pair/connect); this adds discovery and switching back | ✅ | **P1** | S | Low |
| 3 | `exec-out` + shell pty flags (`-t`, `-T`, `-n`) | adb | Binary-safe output avoids PTY newline corruption; useful for screenshots/tar/forensics | ✅ | **P1** | S-M | Low |
| 4 | `reboot [bootloader\|recovery\|sideload]` + wait-for-reboot | adb | Device lifecycle automation; required for agent upgrade/CI flows | ⬜ | **P2** | S | Medium |
| 5 | `--otg` + UHID input (`--keyboard=uhid`, `--mouse=uhid`, `--gamepad`) | scrcpy | Control without adb/debugging; works on locked-down devices | ✅ | **P2** | M | Low |
| 6 | Virtual / secondary display (`--new-display`, `--display-id`, `--list-displays`) | scrcpy | Very relevant for Fold/tablet and headless app automation | ✅ | **P2** | M | Medium |
| 7 | Camera mirroring (`--video-source=camera`, `--camera-facing`, `--camera-size`) | scrcpy | Content capture for creators; reuses the GetFrame pipeline | ✅ | **P2** | M | Low |
| 8 | Audio sources (`--audio-source=mic`, `--no-video`) | scrcpy | Voice capture and audio-only sessions | ✅ | **P3** | M | Low |
| 9 | `--start-app` | scrcpy | Makes mirror sessions deterministic in scripts | ✅ | **P3** | S | Low |
| 10 | Headless / streaming: `--no-window`, `--print-fps`, `--v4l2-sink` (Linux), codec/bitrate options | scrcpy | Recording and webcam use cases without a GUI (`--no-window`, `--print-fps`, `--v4l2-sink` shipped; codec/bitrate pending) | ⬜ | **P3** | M | Low |

### Watchlist (not top 10 yet)

`root` / `unroot` / `remount` / `disable-verity` (powerful but risky; only userdebug),
`adb sideload`, `bugreport`, `jdwp`, `emu`, `keygen`, `attach`/`detach` USB,
`ppp`, `sync`, `server-status`.

## How to update

- Mark ✅ once a feature ships in a release.
- A top-10 item only moves to ✅ when the test suite covers it.
- When adding an item, update the **Status summary** table and keep at most 10 items in the top 10; move the rest to the **Watchlist**.
