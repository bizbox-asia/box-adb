<div align="center">

# box-adb

**Fast Rust ADB client, Android UI automation toolkit, screen mirror, and 31-tool MCP server built on the ADB protocol and the BoxLens UI agent.**

*Zero per-command process spawns, sub-4 ms UI snapshots, direct UTF-8 input, and drop-in `adb` / `scrcpy` compatibility across macOS, Linux, and Windows.*

[![Rust](https://img.shields.io/badge/Rust-1.88%2B-000000?style=flat&logo=rust&logoColor=white)](Cargo.toml) [![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE) [![MCP](https://img.shields.io/badge/MCP-31_tools-8A2BE2?style=flat)](#mcp-server) [![OS](https://img.shields.io/badge/OS-Win%20%7C%20macOS%20%7C%20Linux-lightgrey?style=flat)](#quick-start) [![Android](https://img.shields.io/badge/Android-9%2B-3DDC84?style=flat&logo=android&logoColor=white)](docs/BOXLENS.md) [![ADB](https://img.shields.io/badge/ADB-Protocol-00ADD8?style=flat)](docs/CLI_MATRIX.md) [![BoxLens](https://img.shields.io/badge/BoxLens-UI_protocol-FF6B35?style=flat)](docs/BOXLENS.md)

[Overview](#overview) · [Benchmarks](#benchmarks) · [Comparison](#feature-comparison) · [Quick Start](#quick-start) · [MCP Server](#mcp-server) · [BoxLens UI](docs/BOXLENS.md) · [31 MCP Tools](docs/MCP_TOOLS.md)

`Rust edition 2024` · `macOS · Linux · Windows + Android` · `9 crates` · `31 MCP tools` · `Up to 823x faster`

**English** · [Tiếng Việt](docs/vi/README.vi.md) · [简体中文](docs/zh-CN/README.zh-CN.md) · [繁體中文 (香港)](docs/zh-HK/README.zh-HK.md) · [日本語](docs/ja/README.ja.md) · [한국어](docs/ko/README.ko.md) · [Русский](docs/ru/README.ru.md) · [Español](docs/es/README.es.md) · [Português](docs/pt-BR/README.pt-BR.md) · [Bahasa Indonesia](docs/id/README.id.md) · [Français](docs/fr/README.fr.md) · [Deutsch](docs/de/README.de.md) · [हिन्दी](docs/hi/README.hi.md) · [العربية](docs/ar/README.ar.md) · [ไทย](docs/th/README.th.md) · [Changelog](docs/CHANGELOG.md)

</div>

![box-adb: Rust ADB client and Android automation toolkit, up to 823x faster](pr-images/box-adb-pr-1-benchmark_en.png)

---

## Overview

`box-adb` is a single Rust binary for controlling Android devices from macOS, Linux, and Windows. It keeps your existing `adb` and `scrcpy` commands working while replacing slow per-command process spawns and brittle coordinate scripts with a resident host daemon, a Rust on-device agent, and the **BoxLens** UI protocol.

![box-adb 31 MCP tools for AI-driven Android automation](pr-images/box-adb-pr-4-mcp-wide_en.png)

### Key Capabilities

- **Sub-4 ms UI snapshots and fast frames**: A resident daemon, persistent device sockets, and shared-memory screenshots (`dump-ui`, `find-text`, `screenshot`) avoid repeated cold startups, with automatic `uiautomator` and `adb` fallbacks when an agent is not present.
- **BoxLens multi-window UI protocol**: Reads every visible window (foreground app, IME keyboard, system bars, dialogs, and keyguard) with node attributes, password redaction (`<password>`), and host-side delta caching.
- **Semantic UI actions and guarded replay**: `tap-text` and `act-text` match elements by resource ID, text, description, class, or state; `record` and `replay` re-resolve targets semantically with `wait` and `expect` guards.
- **Direct UTF-8 and emoji input**: Injects Vietnamese diacritics, multilingual text, and emojis over the clipboard/agent channel without IME or Telex mangling.
- **Drop-in `adb` and `scrcpy` workflow**: Keeps Platform Tools `adb` syntax and flags (`-s`, `-d`, `-e`, `tcpip`, `usb`, `mdns`, `wait-for-*`, `exec-out`, `install-multiple`), adds saved device aliases (`pixel5`, `zfold3`), and handles two-way files, port forwards/reverses, and logcat.
- **Cross-platform `box-mirror`**: Built-in screen mirroring with mouse/keyboard input, optional `--audio`, two-way clipboard sync, H.264 recording (`-r`), virtual displays (`--new-display`), camera mirroring, OTG/UHID input, V4L2 sink (Linux), and custom keymaps across macOS, Linux, and Windows without external FFmpeg.
- **AI-agent ready (31 MCP tools)**: Built-in stdio JSON-RPC 2.0 MCP server (`box-adb mcp`) with multi-device `serial` routing, one-call `box_ui_act`, delta snapshots, and `BOX_REMOTE_READ_ONLY_SHELL` safety lock.

Full feature checklist: [`FEATURES.md`](docs/FEATURES.md) | [`FEATURES.vi.md`](docs/vi/FEATURES.vi.md).

---

## Benchmarks

Measured live over USB on **Samsung Galaxy Z Fold 3 (Android 15)** and **Google Pixel 5 (Android 14)** on 2026-12-21 using `box-adb v0.2.0` (lower is better). Full single-device and dual-device tables: [`BENCHMARK.md`](docs/BENCHMARK.md) | [`BENCHMARK.vi.md`](docs/vi/BENCHMARK.vi.md).

| Task | adb / scrcpy 5.1 | box-adb v0.2.0 | Speedup |
| :--- | ---: | ---: | ---: |
| 720p screenshot (Z Fold 3) | 1,243.35 ms | **1.51 ms** | **823.4x** |
| UI tree snapshot (Z Fold 3) | 2,418.38 ms | **3.82 ms** | **633.1x** |
| Session reconnect (Pixel 5) | 783.75 ms *(scrcpy 5.1)* | **2.05 ms** | **382.3x** |
| Tap & key input (Z Fold 3) | 173.45 ms | **1.17 ms** | **148.2x** |
| 2 phones in parallel: screenshot | 1,187.30 ms | **10.53 ms** | **112.8x** |
| 2 phones in parallel: full 10-op workflow | 4,179.16 ms | **44.48 ms** | **94.0x** |

Methodology note: `adb` incurs process startup and `uiautomator` dump overhead on each invocation, whereas `box-adb` maintains a warm daemon and persistent on-device agent sockets.

![Benchmark methodology and latency breakdown](pr-images/box-adb-pr-2-controversy_en.png)

---

## Feature Comparison

![Feature comparison: adb vs scrcpy vs box-adb](pr-images/box-adb-pr-3-comparison_en.png)

| Feature | adb | scrcpy | box-adb |
| :--- | :---: | :---: | :---: |
| Screen mirroring + mouse/keyboard | No | Yes | Yes (`box-mirror`) |
| Structured multi-window UI tree | Limited (raw XML) | No | Yes (BoxLens) |
| Find and tap by UI node | No | No | Yes |
| Key events, swipe & long press | Yes | Yes | Yes |
| Unicode, Vietnamese & emoji text input | Limited | Yes (clipboard) | Yes |
| Fast screenshot | Yes | No | Yes |
| App management (install / split APK / launch / stop) | Yes | Limited (APK install) | Yes |
| Two-way file transfer | Yes | Limited (APK drag & drop) | Yes |
| Port forward / reverse with session cleanup | Yes | Via adb | Yes |
| Logcat & Wi-Fi pairing | Yes | Via adb | Yes |
| Device aliases | No | No | Yes |
| Multi-device control | Yes (serial) | Yes (serial) | Yes (alias or serial) |
| AI Agent API (MCP) | No | No | Yes (31 tools) |

---

## Quick Start

### 1. One-line install (macOS, Linux, and Windows)

Downloads the latest release, verifies SHA-256 checksums, installs `box-adb` and `box-mirror`, configures shell integration (`PATH`, daemon hook, and optional `adb` / `scrcpy` aliases), and starts the host daemon.

**macOS & Linux:**
```sh
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
```

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
```

<details>
<summary>Installer options (pin version, keep original adb/scrcpy aliases, offline archive, uninstall)</summary>

```sh
# Pin a version or skip adding adb/scrcpy aliases
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh -s -- --version v0.2.3 --no-aliases

# Offline install from a downloaded release archive
sh install.sh --from-file ./box-adb-0.2.3-macos-universal.tar.gz

# Uninstall cleanly
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh -s -- --uninstall
```

</details>

### 2. Install via npm / npx (Node.js 18+)

No Rust toolchain required. Platform packages include both `box-adb` and `box-mirror`:

```sh
npx -y @bizbox/box-adb --box-version
npx -y @bizbox/box-adb devices -l

# Or install globally
npm install -g @bizbox/box-adb
box-adb --box-version
```

Supported npm targets: macOS (`darwin-x64`, `darwin-arm64`), Linux (`linux-x64`), and Windows (`win32-x64`).

### 3. Let your AI agent install it

Paste this prompt into Claude Code, OpenCode, Cursor, Codex, or Antigravity:

```text
Install box-adb on my machine and configure its MCP server:
1. Check my OS and run the official installer:
   - macOS / Linux: curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
   - Windows (PowerShell): irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
2. Verify installation with `box-adb --box-version` and list connected Android devices (`box-adb devices -l`).
3. Register `box-adb mcp` (stdio) in my active AI agent / MCP config if not already configured, and test it with `echo '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | box-adb mcp`.
4. Report the installed version, connected devices (or remind me to enable USB Debugging if none are attached), and confirm MCP is ready.
```

### 4. Manual install from a release archive

Download an archive from [GitHub Releases](https://github.com/bizbox-asia/box-adb/releases). Each release ships `box-adb` (`box-adb.exe` on Windows) and `box-mirror` (`box-mirror.exe` on Windows), with both ARM64 and x86_64 Android agent libraries embedded inside `box-adb`. Extract the binaries alongside `LICENSE` and `NOTICE`. Platform Tools provides the ADB server (`127.0.0.1:5037`).

```sh
./box-adb devices -l
./box-adb --box-version
./box-adb device status pixel5
./box-adb mcp
./box-adb mirror --serial pixel5
```

For zero-friction migration, add `alias adb="box-adb"` and `alias scrcpy="box-adb mirror"` (or symlink `adb` and `scrcpy` to `box-adb`). Set `BOX_ADB_ADB_PATH` if the Platform Tools `adb` executable lives outside `PATH`. Device aliases are stored in `~/.config/box-adb/devices.conf`.

When upgrading a device running an older Box agent, close any legacy mirror window and run `box-adb device upgrade-agent <serial_or_alias>` to hand off Android's `UiAutomation` slot cleanly.

### Everyday commands

With USB debugging enabled on your Android phone (Android 9+):

```sh
# Devices and aliases
box-adb device devices
box-adb device alias set pixel5 <DEVICE_SERIAL>
box-adb device status pixel5

# Apps, input, and UI inspection
box-adb device apps
box-adb device launch com.android.settings pixel5
box-adb device type "Xin chào 👋" pixel5
box-adb device dump-ui pixel5
box-adb device find-text "Wi-Fi" pixel5
box-adb device tap-text 'text_contains=Wi-Fi' pixel5

# Files and APKs
box-adb device ls /sdcard/Download
box-adb device pull /sdcard/Download/photo.jpg
box-adb device install -r -g app.apk
box-adb device install-multiple base.apk split_config.arm64.apk
```

---

## MCP Server

`box-adb mcp` runs a stdio JSON-RPC 2.0 MCP server exposing **31 tools** (full parameter reference: [`MCP_TOOLS.md`](docs/MCP_TOOLS.md)). Every device tool accepts an optional `serial` argument (device serial or saved alias). Set `BOX_REMOTE_READ_ONLY_SHELL=1` to disable `box_shell` and `box_reverse_add`.

- **Devices (5)**: `box_device_list`, `box_device_status`, `box_device_pair`, `box_device_connect`, `box_device_disconnect`
- **UI (8)**: `box_ui_snapshot`, `box_ui_find`, `box_ui_tap`, `box_ui_act`, `box_key`, `box_text`, `box_swipe`, `box_long_press`
- **Screen (2)**: `box_screenshot`, `box_screen`
- **Apps (5)**: `box_device_apps`, `box_device_launch`, `box_device_force_stop`, `box_app_install`, `box_app_uninstall`
- **Files (3)**: `box_fs_list`, `box_fs_pull`, `box_fs_push`
- **Shell & system (5)**: `box_shell`, `box_shell_ro`, `box_intent`, `box_clipboard`, `box_logcat`
- **Ports (3)**: `box_reverse_list`, `box_reverse_add`, `box_reverse_remove`

```sh
# Start MCP server over stdio
box-adb mcp
```

Or configure any MCP client via `npx`:

```json
{
  "mcpServers": {
    "box-adb": {
      "command": "npx",
      "args": ["-y", "@bizbox/box-adb", "mcp"]
    }
  }
}
```

---

## Workspace Architecture

The repository is organized as a Rust 2024 workspace with 9 crates:

| Crate | Path | Purpose |
| :--- | :--- | :--- |
| `box-adb` | `crates/box-adb` | Pure-Rust ADB client: shell v2, file sync, forward/reverse, logcat, wireless pairing, APK install, mDNS, device watcher, aliases |
| `box-proto` | `crates/box-device-proto` | Shared binary control and BoxLens protocol between host and agent |
| `box-client` | `crates/box-device-client` | Host client and embedded agent lifecycle manager |
| `box-ui` | `crates/box-ui-tree` | BoxLens UI hierarchy model, composite selectors, and ADB XML fallback parser |
| `box-agent` | `crates/box-device-agent` | On-device Android agent (Rust JNI `cdylib` + thin `app_process` Java bootstrap) |
| `box-cli` | `crates/box-device-cli` | Host CLI binaries (`box-adb`, `box-device-cli`), resident daemon, and record/replay engine |
| `box-mirror` | `crates/box-mirror` | Cross-platform screen mirror with input, audio, OTG/UHID, V4L2 sink, and VideoToolbox/OpenH264 decode |
| `box-mcp` | `crates/box-device-mcp` | MCP server binary (`box-device-mcp`) exposing 31 tools to AI agents |
| `box-media-probe` | `crates/box-media-probe` | Android NDK media probe binary (`AAudio` and `AMediaCodec` diagnostics) |

---

## Using with a2a

[a2a](https://a2a.bizbox.asia) connects agent hosts into a mesh. Keep your Android phones plugged into the machine running `box-adb mcp`, join that machine to the mesh, and agents on other nodes can drive the devices via `box_*` tools:

```sh
curl -fsSL https://a2a.bizbox.asia/install.sh | sh
a2a init --name pixel5-mac --mode opencode --workspace .
a2a setup-mcp --target opencode
a2a serve --name pixel5-mac
```

From another machine:

```sh
a2a send pixel5-mac "snapshot the UI and tap the Like button"
```

---

## Documentation

- [`BOXLENS.md`](docs/BOXLENS.md): BoxLens UI protocol introduction and feature guide ([Tiếng Việt](docs/vi/BOXLENS.vi.md))
- [`USAGE.md`](docs/USAGE.md): Complete guide for `box-adb`, `box-mirror`, record/replay, and MCP ([Tiếng Việt](docs/vi/USAGE.vi.md))
- [`MCP_TOOLS.md`](docs/MCP_TOOLS.md): Generated reference for all 31 MCP tools
- [`CLI_MATRIX.md`](docs/CLI_MATRIX.md): `adb` / `scrcpy` / `box-adb` command matrix and migration guide ([Tiếng Việt](docs/vi/CLI_MATRIX.vi.md))
- [`FEATURES.md`](docs/FEATURES.md): Feature checklist and roadmap status ([Tiếng Việt](docs/vi/FEATURES.vi.md))
- [`BENCHMARK.md`](docs/BENCHMARK.md): Single-device and parallel dual-device benchmarks ([Tiếng Việt](docs/vi/BENCHMARK.vi.md))
- [`DEVICES.md`](docs/DEVICES.md): Device alias and multi-device targeting configuration
- [`CONTRIBUTING.md`](docs/CONTRIBUTING.md): Development workflow, lints, and contribution guidelines ([Tiếng Việt](docs/vi/CONTRIBUTING.vi.md))
- [`CHANGELOG.md`](docs/CHANGELOG.md): Release history ([Tiếng Việt](docs/vi/CHANGELOG.vi.md))

---

## License

`box-adb` is copyright © Bizbox.asia and licensed under the [Apache License 2.0](LICENSE).

The distribution integrates with Android SDK Platform Tools installed on the host. Third-party attributions (including AOSP ADB, libusb, and OpenH264) are recorded in [NOTICE](NOTICE).
