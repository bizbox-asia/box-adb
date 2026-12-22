#!/usr/bin/env python3
"""Generate docs/MCP_TOOLS.md from the MCP tool catalog in tool_definitions.rs."""

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "crates/box-device-mcp/src/tool_definitions.rs"
OUTPUT = ROOT / "docs/MCP_TOOLS.md"

CATEGORIES = [
    (
        "Devices",
        [
            "box_device_list",
            "box_device_status",
            "box_device_pair",
            "box_device_connect",
            "box_device_disconnect",
        ],
    ),
    (
        "UI",
        [
            "box_ui_snapshot",
            "box_ui_find",
            "box_ui_tap",
            "box_ui_act",
            "box_key",
            "box_text",
            "box_swipe",
            "box_long_press",
        ],
    ),
    ("Screen", ["box_screenshot", "box_screen"]),
    (
        "Apps",
        [
            "box_device_apps",
            "box_device_launch",
            "box_device_force_stop",
            "box_app_install",
            "box_app_uninstall",
        ],
    ),
    ("Files", ["box_fs_list", "box_fs_pull", "box_fs_push"]),
    (
        "Shell & system",
        ["box_shell", "box_shell_ro", "box_intent", "box_clipboard", "box_logcat"],
    ),
    ("Ports", ["box_reverse_list", "box_reverse_add", "box_reverse_remove"]),
]


def load_tools():
    source = SOURCE.read_text()
    body = source.split("json!(", 1)[1].split("]);", 1)[0] + "]"
    return json.loads(body)


def type_label(schema):
    kind = schema.get("type", "any")
    if kind == "array":
        item = schema.get("items", {}).get("type")
        kind = f"array<{item}>" if item else "array"
    if "enum" in schema:
        kind += " (" + " \\| ".join(str(value) for value in schema["enum"]) + ")"
    if "default" in schema:
        kind += f" = {json.dumps(schema['default'])}"
    return kind


def parameters(tool):
    schema = tool.get("inputSchema", {})
    properties = schema.get("properties", {})
    required = set(schema.get("required", []))
    ordered = [name for name in properties if name in required]
    ordered += [name for name in properties if name not in required]
    parts = []
    for name in ordered:
        label = f"`{name}` {type_label(properties[name])}"
        if name in required:
            label += " **(required)**"
        parts.append(label)
    return "<br>".join(parts) if parts else "—"


def main():
    tools = load_tools()
    by_name = {tool["name"]: tool for tool in tools}
    categorized = {name for _, names in CATEGORIES for name in names}
    if categorized != set(by_name):
        raise SystemExit(
            f"catalog mismatch: uncategorized={sorted(set(by_name) - categorized)}, "
            f"missing={sorted(categorized - set(by_name))}"
        )

    lines = [
        "# MCP Tools",
        "",
        f"`box-adb mcp` exposes **{len(tools)} tools** to AI agents over stdio JSON-RPC.",
        "Every device tool accepts an optional `serial` argument (device serial or saved alias)",
        "for multi-device routing. This page is generated from",
        "[`crates/box-device-mcp/src/tool_definitions.rs`](../crates/box-device-mcp/src/tool_definitions.rs)",
        "by [`scripts/gen-mcp-tools-doc.py`](../scripts/gen-mcp-tools-doc.py) — do not edit it by hand.",
        "",
        "> Read-only mode (`BOX_REMOTE_READ_ONLY_SHELL`) removes `box_shell` and `box_reverse_add`.",
        "",
    ]
    for category, names in CATEGORIES:
        lines += [
            f"## {category} ({len(names)})",
            "",
            "| Tool | What it does | Parameters |",
            "| :--- | :--- | :--- |",
        ]
        for name in names:
            tool = by_name[name]
            description = tool["description"].replace("|", "\\|")
            lines.append(f"| `{name}` | {description} | {parameters(tool)} |")
        lines.append("")

    OUTPUT.write_text("\n".join(lines))
    print(f"wrote {OUTPUT.relative_to(ROOT)} ({len(tools)} tools)")


if __name__ == "__main__":
    main()
