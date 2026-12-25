# @bizbox/box-adb

Prebuilt binary distribution of **box-adb** — high-speed Rust Android automation core and 31-tool MCP server built directly on the ADB protocol and the on-device BoxLens agent.

## Quick Start

Run directly with `npx` (no Rust toolchain required):

```bash
npx -y @bizbox/box-adb --box-version
npx -y @bizbox/box-adb devices -l
```

Or install globally:

```bash
npm install -g @bizbox/box-adb
box-adb --box-version
```

Platform packages ship both `box-adb` and `box-mirror`, so `box-adb mirror` works out of the box.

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

Requires an Android device with USB debugging enabled and ADB Server running on `127.0.0.1:5037`.

Full documentation, benchmarks, and the BoxLens UI guide: https://github.com/bizbox-asia/box-adb
