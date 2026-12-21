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
