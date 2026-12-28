# Changelog

[English](CHANGELOG.md) · [Tiếng Việt](vi/CHANGELOG.vi.md) · [简体中文](zh-CN/CHANGELOG.cn.md) · [繁體中文](zh-HK/CHANGELOG.hk.md) · [日本語](ja/CHANGELOG.jp.md) · [Русский](ru/CHANGELOG.ru.md)

---

## v0.2.3 (2026-12-29)

### What's New
- **In-process USB ADB (`--direct-usb`):** `box-mirror --direct-usb` runs an in-process ADB server over USB (`nusb`) with RSA handshake/token signing, concurrent stream multiplexing, `shell,v2`, sync push, and `localabstract:` forwarding, falling back to the host ADB server when the USB interface is busy.
- **Split APK installs (`install-multiple`):** `box-adb device install-multiple` installs multiple APKs in a single `pm` session (`install-create`, `install-write`, `install-commit`) with `-r`, `-t`, `-d`, `-g`, `-l`.
- **Mirror display, camera, audio, and OTG/UHID modes:** Added `--list-displays`, `--display-id`, `--new-display`, `--video-source=camera` (`--camera-facing`, `--camera-size`), `--audio-source=mic`, `--no-video`, `--otg` (AOA HID), and `--keyboard`/`--mouse`/`--gamepad` (`sdk`, `uhid`, `aoa`, `disabled`).
- **Mirror session lifecycle & headless streaming:** Added `--start-app` (package or `?name` app lookup with `+` force-stop), `--pause-on-exit`, `--power-off-on-close`, `--no-cleanup`, `--keep-active`, `--clipboard-autosync` / `--no-clipboard-autosync`, `--legacy-paste`, `--print-fps`, `--no-window`, and Linux `--v4l2-sink`.
- **UI scroll, retries, and branching:** Added `box-adb device scroll-to-find`, retry-with-reread in `box_ui_act` (`retries`), and `when`/`else`/per-retry UI re-read in `box-adb replay`.
- **Native mDNS discovery:** Added native `box-adb mdns services` and `box-adb mdns check`.

### Improvements
- Rewrote and standardized repository documentation across [README.md](../README.md), [npm/box-adb/README.md](../npm/box-adb/README.md), [BOXLENS.md](BOXLENS.md), [USAGE.md](USAGE.md), [CLI_MATRIX.md](CLI_MATRIX.md), [FEATURES.md](FEATURES.md), [DEVICES.md](DEVICES.md), [CONTRIBUTING.md](CONTRIBUTING.md), [MCP_TOOLS.md](MCP_TOOLS.md), and localized READMEs (`9` workspace crates, `v0.2.3` alignment, consistent `31` MCP tools, and cleaner formatting).
- `test(compat)`: gated `otool` checks to macOS and added `ldd`/`readelf` checks on Linux.

### Fixes
- `build(box-mirror)`: gated the VideoToolbox C shim compilation on `CARGO_CFG_TARGET_OS == "macos"` in `crates/box-mirror/build.rs` so cross-compiling from macOS to Windows and Linux targets succeeds cleanly.

---

## v0.2.2 (2026-12-25)

### What's New
- **Rust device agent and client:** UI automation now runs through the Rust `box-agent` (`crates/box-device-agent`) and `box-client`/`box-proto`; the Java layer is a thin `app_process` bootstrap for `UiAutomation` and the accessibility node facade. `box-adb device upgrade-agent` deploys the bundled agent and `upgrade-agent --rollback` restores the previous one; the bundle carries ARM64 and x86_64 libraries and picks one from `ro.product.cpu.abi`.
- **BoxLens UI snapshots and host-side UI mirror:** the on-device UI protocol formerly called "UI envelope v2" is now **BoxLens**, keeping its own name instead of being confused with `uiautomator` v2. It provides multi-window snapshots with window metadata (type, layer, bounds, active/focused, title) and richer node fields (class, enabled, editable, password, path, actions). Password fields are redacted as `<password>` in CLI/MCP output and the mirror; v1 snapshots still decode. The host mirror serves cached snapshots, applies `UiDelta` updates and invalidates on accessibility events; `dump-ui --refresh` forces a full dump.
- **Semantic UI actions and richer selectors:** `box-adb device act-text <query> <action> [text]` performs `uiPerform` actions such as `click`, `long-click`, `set-text` and `scroll-forward`; `find-text` accepts composite selectors (`id_contains`, `id_suffix`, `text`, `text_contains`, `desc_contains`, `class_contains`, `enabled`, `clickable`, `scrollable`, `checked`, `editable`, `password`).
- **Native media in the agent:** H.264 video encoding through `AMediaCodec` + EGL is the default, audio capture uses `AAudio`, and warm screenshots use `AImageReader` + `VirtualDisplay`; input, clipboard, display power, shell and frame encoding run in Rust.
- **Native ADB coverage and MCP:** native `tcpip`/`usb` toggles, `wait-for-*`, `get-state`/`get-serialno`/`get-devpath`, `exec-out` and PTY flags (`-t`/`-T`/`-n`) for `shell`; MCP adds one-call `box_ui_act` and opt-in repeat-snapshot deltas (31 tools).

### Improvements
- New detailed usage guide: `docs/USAGE.md` (English) and `docs/vi/USAGE.vi.md` (Vietnamese) covering `box-adb`, `box-mirror` and MCP; plus the BoxLens UI introduction and feature list in `docs/BOXLENS.md` / `docs/vi/BOXLENS.vi.md`.
- `box-mirror` audio capture is off by default; pass `--audio` to enable it (`--no-audio` / `--no-audio-playback` keep it off).
- New verification scripts: `scripts/check-device-parity.py`, `scripts/ui-matrix.py`, `scripts/check-keyguard.py`, `scripts/bench-agent.sh`, `scripts/read-video-stream.py` and `scripts/box-emulator.sh` (lightweight AOSP API 31 x86_64 AVD).
- Faster repeated UI reads and actions through persistent agent connections, delta updates and the zero-fork daemon.
- README (EN/VI) now opens with a badge/quick-navigation header and a concise “Why box-adb?” section.
- npm distribution: `@bizbox/box-adb` launcher + platform packages (`@bizbox/box-adb-{darwin-x64,darwin-arm64,linux-x64,win32-x64}`) staged by `scripts/pack_npm.mjs`; each platform package ships `box-adb` and `box-mirror`.

### Fixes
- Android 12–15 hardening: pending JNI exceptions no longer abort the agent when another process holds `UiAutomation` or optional APIs such as `InputManagerGlobal` (pre-Android 14) are missing; `takeScreenshot()` hardware bitmaps are copied to `ARGB_8888`.
- A newly deployed agent hands off the single `UiAutomation` slot from older agents; `ensure_ui_automation()` reports a clear error and reconnects automatically; client and agent startup timeouts accommodate slow devices and emulators.
- Keyguard/PIN flow verified on Pixel 5 (Android 14): bouncer dump with `<password>` redaction, unlock via keypad nodes and injected digit keycodes, and cache/delta updates across lock/unlock.
- `box-adb device screenshot` writes atomically, retries transient empty frames (bounded to 5 s) and falls back to `screencap -p` with the same integer scaling and display-aware capture; a failed capture removes the destination so a stale frame is never mistaken for a new one. MCP `box_screenshot` also writes atomically and removes the destination when capture fails.
- Target resolution matches USB, mDNS and Wi-Fi `host:port` serials across transport changes, prefers an online entry, restricts stale-alias fallback to transport-unstable serials (honoring `-d`/`-e`) and warns on stderr.

---

## v0.2.1 (2026-12-21)

### What's New
- **Live on-device UI search:** `box-adb device find-text <query>` now reads the current accessibility tree through `findUiNodeJson` instead of a cached snapshot, and `tap-text <query>` finds a node and taps its center in one agent connection.
- **Guarded replay:** recorded steps can carry `wait` / `expect` conditions with timeout and poll interval. A `wait` timeout skips the action; a failed `expect` is reported without retrying the action.
- **Replay metrics:** the replay summary now reports polls, wait time and wait/expect outcomes, in text and `--json`.
- **Fresh UI dumps:** `box-adb device dump-ui --refresh` forces a fresh accessibility tree.

### Improvements
- Semantic replay prefers composite identity (id + text/description) over shared container ids such as `android:id/title`, and falls back to coordinates only when the element is gone.
- `box-adb record show` prints the `wait` / `expect` guards attached to each step.
- Runtime state (aliases, daemon info, recordings, agent shim files) now lives in `~/.config/box-adb` (`%USERPROFILE%` on Windows).

### Fixes
- Recording files are created with `0600` permissions, and `record start` tightens an existing recording file on Unix.
- `box-device-mcp --help` prints usage instead of starting the server.

---

## v0.2.0 (2026-12-21)

### What's New
- **Lighter, unified toolkit:** Reduced CLI footprint by 40% (`2.7 MB`) for faster setup and out-of-the-box use.
- **Drop-in replacement for `adb` and `scrcpy`:** Keep your existing commands and workflow, with automatic support for friendly device aliases instead of long serial IDs.
- **Cross-platform screen mirroring:** Full mirroring with audio across **macOS, Windows, and Linux**, with no external FFmpeg installation required.
- **Faster single- and multi-device control:** Major responsiveness gains for everyday actions as well as parallel runs across multiple phones.
- **Expanded AI Agent toolkit:** Grew from 25 to **30 MCP tools**, adding wireless setup, clipboard access, and device logs.
- **New docs & migration guides:** Added the `adb` / `scrcpy` / `box-adb` command matrix ([`CLI_MATRIX.md`](CLI_MATRIX.md)) and bilingual benchmark tables ([`BENCHMARK.md`](BENCHMARK.md)).

### Improvements
- Significant speedups across screenshots, UI tree inspection, touch/key input, and session reconnects (see [`BENCHMARK.md`](BENCHMARK.md)).
- General stability, security, and smoother upgrades for devices running an earlier version.
- Refreshed `v0.2.0` visuals and updated release packages for macOS, Linux, and Windows.

---

## v0.1.0 (2026-12-20)

### What's New
- **Initial preview release of `box-adb`:** Fast Android control across CLI, AI Agent (MCP), and screen mirroring.
- **Smart UI control & direct text input:** Structured UI tree inspection, tap/swipe by node, native UTF-8 and Vietnamese typing without IME issues, and fast screenshots.
- **Device, app, and file management:** Friendly device aliases, live plug/unplug detection, two-way file transfer, app install/launch/stop, and automatic port cleanup.
- **AI Agent ready:** Initial set of **25 MCP tools**.
- **Initial builds & bilingual docs** for macOS, Linux, and Windows.
