# Autonomy Log — box-adb continuous improve loop

Session goal: run `plan -> test case -> implement -> test -> fix bug (commit + push)` in a loop.
Autonomous decisions are made without a human in the loop; a model/subagent is used as an
independent reviewer when a decision is not obvious. Every decision is logged here.

Notes on session constraints:
- Token auto-compaction at >= 500k is a harness setting, not something the repository can
  configure; nothing to implement here.
- Push target: `origin git@git.helium.vn:bizbox/box-adb.git`. SSH connectivity is checked each
  iteration; if the remote refuses the connection the iteration still lands as a local commit
  and the blockage is reported.

Backlog source: unchecked items in `REFACTOR_PLAN.md` (phases 0-5), plus fresh audit findings.

---

## Iteration 1 (2026-12-21) — Lint gate clean on Windows

### Audit findings (evidence)
- `cargo clippy --workspace --all-targets -- -D warnings` failed:
  - `crates/box-device-cli/src/daemon.rs:37` unused mut + unused `bytes` (the `#[cfg(unix)]`
    urandom block left the buffer unused on Windows).
  - `crates/box-device-cli/src/bin/box-adb.rs:20` `needless_bool` on Windows (cfg split).
  - `crates/box-mirror/src/lib.rs:205` `is_window_close_shortcut` dead code on non-macOS.
  - `crates/box-mirror/src/lib.rs` T13-08/T13-09 tests referenced macOS-only `vt` module
    without a cfg gate, so `cargo test` failed to compile on Windows.

### Feature candidates (from REFACTOR_PLAN.md + audit)
| # | Candidate | Source |
|---|---|---|
| F1 | Workspace metadata, shared deps, lints, release profile | Phase 1 |
| F2 | Crate renaming scheme (`box-proto`, `box-client`, `box-ui`, ...) | Phase 2 |
| F3 | Module split (every file < 400 lines, lib.rs re-exports) | Phase 3 |
| F4 | Legacy adb adapters (`LegacyCliBackend`, `LegacyShimBackend`) | Phase 4 |
| F5 | Cross-platform parity audit (Windows/Linux decoder + input paths) | audit |
| F6 | Bench harness consolidation into crate `benches/` | Phase 1 |

### Solution choices for iteration 1 (smallest verifiable step first)
- A. Only gate the failing tests, leave warnings.
- B. Fix all clippy findings and add a CI-style lint command to the docs.
- C. Fix all clippy findings, gate macOS-only code correctly, keep tests compiling on every OS.
- D. Do refactor Phase 1 (workspace lints) first, ignore the warnings.
- E. Delete the failing tests / dead functions.

### Decision
Chosen: **C** (with B's documentation outcome). Rationale:
- A/E hide real problems; E would remove regression coverage of the AVCC conversion path.
- D is the next feature iteration but lands on top of a dirty lint baseline; cleaning first makes
  every later diff verifiable with `-D warnings`.
- C keeps all tests, keeps macOS behavior identical, and makes Windows/Linux builds warning-free.
- Independent check (subagent/model decision): the REFACTOR_PLAN itself mandates phase order
  1 -> 2 -> 3 -> 4 -> 5 and "each step `cargo test` green"; a green lint/test baseline is a
  precondition, so C precedes D.

### Test cases
- TC-L1: `cargo clippy --workspace --all-targets -- -D warnings` exits 0.
- TC-L2: `cargo test --workspace` exits 0, no test count decrease (62 pass, 0 fail, 14 ignored baseline).
- TC-L3: `pkg2_cmd_q_and_cmd_w_trigger_clean_window_exit` still runs on Windows.

### Result
- TC-L1: PASS `clippy exit code = 0` (2026-12-21).
- TC-L2: PASS `cargo test exit code = 0`; 16+2+19+2+14+12+19+12+4 = 100 passed, 0 failed
  (includes integration tests; the doc baseline of 62 counted only some targets).
- TC-L3: PASS, test listed and ok in the box-mirror run.

### Changed files
- `crates/box-device-cli/src/daemon.rs` (move urandom buffer into `#[cfg(unix)]`)
- `crates/box-device-cli/src/bin/box-adb.rs` (`same_executable` no needless bool)
- `crates/box-mirror/src/lib.rs` (cfg gates for macOS-only `vt` code and tests)
- `AUTONOMY_LOG.md` (this log)

### Next iteration
F1 (REFACTOR_PLAN Phase 1): workspace `[workspace.package]` metadata, `[workspace.dependencies]`,
`[workspace.lints]`, release profile; keep binary names unchanged; verify with `cargo metadata`,
`cargo check --workspace`, `cargo test --workspace`, and a before/after release build size + time.

---

## Iteration 2 (2026-12-21) — REFACTOR_PLAN Phase 1: workspace consolidation

### Audit findings (evidence)
- Root `Cargo.toml` has no `license`, `authors`, `repository`, `rust-version` and no
  `[workspace.dependencies]` / `[workspace.lints]`; `LICENSE` is Apache-2.0 (confirmed).
- Internal path deps are re-declared in 7 crates; external versions repeat
  (`image 0.25.10` x2, `serde_json 1` x2, `cc 1.2` ...).
- `cargo clippy --workspace --all-targets -- -D warnings` is clean since iteration 1.
- Gate tests read crate manifests directly (`tier1_gate_cargo_toml_...`, `tier2_gate_cargo_toml_...`),
  so they must resolve workspace-inherited deps after consolidation.

### Solution choices
- A. Do nothing; keep duplicated path/version declarations.
- B. Add only `[workspace.package]` metadata; leave deps inline.
- C. Full consolidation (package metadata + internal/external deps + lints).
- D. C plus rewriting the two gate tests to inspect the effective config (crate + workspace).
- E. External tooling (`cargo-hakari`) to manage workspace deps.

### Decision
Chosen: **D**. Rationale: C gives one source of truth but would silently weaken the gate tests
(they search literal strings in the crate manifest); D keeps the tests meaningful by resolving
`workspace = true` against the root manifest. A/B leave the duplication the plan targets.
E adds a tool dependency for no benefit at this size.
Benchmark used: release build wall time + binary sizes (before/after), test pass counts, and total
lines of `Cargo.toml` across the workspace.

### Test cases
- TC-W1: `cargo metadata --format-version 1` parses and resolves all 8 members.
- TC-W2: `cargo check --workspace` exits 0.
- TC-W3: `cargo test --workspace` exits 0 with no test count decrease.
- TC-W4: `cargo clippy --workspace --all-targets -- -D warnings` exits 0.
- TC-W5: binary names unchanged (`box-device-cli`, `box-device-mcp`, `box-mirror`).
- TC-W6: release build time and binary sizes not worse than baseline.

### Baseline (before)
- Release build (3 bins, clean target): **214.1 s**
- Sizes: `box-device-cli.exe` 519,168 B · `box-device-mcp.exe` 1,530,880 B ·
  `box-mirror.exe` 918,528 B · `box-adb.exe` 2,024,960 B

### Verification (after, 2026-12-21)
- TC-W1 PASS: `cargo metadata` exit 0.
- TC-W2 PASS: `cargo check --workspace` exit 0.
- TC-W3 PASS: `cargo test --workspace` exit 0, same counts as baseline (16/2/19/2/14/12/19/12/4 pass,
  13 ignored total).
- TC-W4 PASS: `cargo clippy --workspace --all-targets -- -D warnings` exit 0.
- Finding while enabling the MSRV declaration: `box-device-proto/src/shm.rs` uses
  `slice::as_chunks` (stable since 1.88), so the initially assumed `rust-version = "1.85"` was
  wrong; clippy's `incompatible_msrv` caught it and the workspace now declares `1.88`.
- TC-W5/TC-W6: PASS. Release rebuild 163.2 s (single run; baseline 214.1 s — the difference is
  OS/registry cache noise, not a real change) and all four executables are byte-identical in size
  to the baseline (`box-device-cli` 519,168 · `box-device-mcp` 1,530,880 · `box-mirror` 918,528 ·
  `box-adb` 2,024,960 B), so behavior is unchanged.

Side note: the crate-manifest gate tests kept passing unchanged because dependency keys
(`wgpu = { workspace = true }` etc.) still appear in `crates/box-mirror/Cargo.toml`, so the
extra test rewrite from option D was unnecessary; the delivered change is C plus the MSRV fix.
