# Contributing to box-adb

**English** · [Tiếng Việt](vi/CONTRIBUTING.vi.md)

Thank you for testing **box-adb** and helping improve its speed and reliability across macOS, Linux, Windows, and Android. We welcome bug reports, device compatibility feedback, feature requests, benchmark reports, and pull requests for code, documentation, installers, and translations.

---

## How You Can Contribute

### 1. Bug Reports & Device Compatibility
If you run into a crash, hang, or unexpected output, please open an issue with:
- **OS & Architecture:** e.g. macOS (Intel / Apple Silicon), Linux (distro/kernel), or Windows 11.
- **Versions:** output of `box-adb --box-version` and `adb version`.
- **Android Device:** model, Android version (e.g. Pixel 5 / Android 14, Galaxy Z Fold 3 / Android 15), and connection type (USB vs Wi-Fi).
- **Steps to Reproduce:** exact command(s) or MCP tool call(s) and observed vs expected output.

### 2. Feature Requests & Benchmarks
- Share workflows where `adb` or `scrcpy` still feels slow or awkward, or MCP tools your AI agent needs.
- If you run [`BENCHMARK.md`](BENCHMARK.md) comparisons on other Android devices, share your hardware and timing numbers in an issue.

### 3. Documentation, Installers & Translations
Pull requests are welcome for:
- Fixing typos, clarifying examples, or improving [`CLI_MATRIX.md`](CLI_MATRIX.md), [`install.sh`](../install.sh), or [`install.ps1`](../install.ps1).
- Updating or adding localized `README.<lang>.md` files while keeping command flags, version numbers (`v0.2.2`), crate counts (`9 crates`), and benchmark numbers consistent with [`README.md`](../README.md).
- Regenerating [`MCP_TOOLS.md`](MCP_TOOLS.md) with `python3 scripts/gen-mcp-tools-doc.py` whenever MCP tool definitions change in `crates/box-device-mcp/src/tool_definitions.rs`.

---

## Development & Workspace Conventions

Clone the repository and ensure you have the Rust toolchain installed:

- **Toolchain:** Rust `1.88+` (`edition = "2024"`).
- **Workspace Crates (9):** `box-adb` (`crates/box-adb`), `box-proto` (`crates/box-device-proto`), `box-client` (`crates/box-device-client`), `box-ui` (`crates/box-ui-tree`), `box-agent` (`crates/box-device-agent`), `box-cli` (`crates/box-device-cli`), `box-mirror` (`crates/box-mirror`), `box-mcp` (`crates/box-device-mcp`), and `box-media-probe` (`crates/box-media-probe`).
- **Lints:** `unsafe_op_in_unsafe_fn = "deny"` and `clippy::all = "warn"` (defined in [`Cargo.toml`](../Cargo.toml)).

Run these checks before opening a PR:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

Keep PRs focused, update [`CHANGELOG.md`](CHANGELOG.md) / [`CHANGELOG.vi.md`](vi/CHANGELOG.vi.md) when user-facing behavior changes, and verify device-facing changes on real hardware (`adb` server at `127.0.0.1:5037`) when applicable.

---

## Security & Licensing

- **Security:** Report vulnerabilities privately to `security@bizbox.asia` instead of opening a public issue.
- **Licensing:** See [`LICENSE`](../LICENSE), [`LICENSE-LGPL-2.1`](../LICENSE-LGPL-2.1), and [`NOTICE`](../NOTICE) for component attributions.
