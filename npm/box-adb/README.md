# @bizbox/box-adb

Prebuilt cross-platform binary distribution of **box-adb**: a fast Rust ADB client, Android UI automation core, screen mirror (`box-mirror`), and 31-tool MCP server built on the ADB protocol and the on-device BoxLens agent.

## Quick Start

Run directly with `npx` (Node.js 18+, no Rust toolchain required):

```bash
npx -y @bizbox/box-adb --box-version
npx -y @bizbox/box-adb devices -l
```

Or install globally:

```bash
npm install -g @bizbox/box-adb
box-adb --box-version
```

Supported platforms: macOS (`darwin-arm64`, `darwin-x64`), Linux (`linux-x64`), and Windows (`win32-x64`). Each platform package includes both `box-adb` and `box-mirror`, so `box-adb mirror` works out of the box.

## Key Features

- **Drop-in `adb` & `scrcpy` compatibility**: Preserves Platform Tools `adb` syntax and adds saved device aliases (`-s pixel5`).
- **BoxLens UI automation**: Multi-window UI tree snapshots, semantic node search (`find-text`, `tap-text`, `act-text`), and password redaction.
- **Direct UTF-8 text input**: Injects Vietnamese diacritics, multilingual text, and emojis cleanly without IME distortion.
- **31 MCP tools for AI agents**: Multi-device `serial` routing, one-call `box_ui_act`, delta snapshots, screenshots, app management, file sync, and read-only safety lock.

## MCP Client Configuration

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

Requires an Android device (Android 9+) with USB debugging enabled and the ADB server running on `127.0.0.1:5037`.

Full documentation, benchmarks, and the BoxLens UI guide: https://github.com/bizbox-asia/box-adb
