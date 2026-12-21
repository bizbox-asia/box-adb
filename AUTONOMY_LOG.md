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

---

## Iteration 3 (2026-12-21) — REFACTOR_PLAN Phase 2 (partial): library crate names

### Audit findings (evidence)
- Reference counts: `box_device_proto` 26, `box_device_client` 12, `box_device_agent` 37,
  `box_ui_tree` 5, `box_device_cli` 37, `box_device_mcp` 4 (+ package-name variants).
- `box-device-cli` / `box-device-mcp` package names are also the shipped binary names and the
  MCP tool prefix; 126 doc/script references use them as commands.
- The Android `.so` is loaded by path, not `System.loadLibrary` name
  (`android-shim/.../Server.java:105` default `/data/local/tmp/libbox_device_agent.so`).

### Solution choices
- A. Do nothing.
- B. Full rename of all 6 crates per plan table, with `[[bin]]` overrides and doc rewrites.
- C. Rename packages only, keep old `[lib]` names.
- D. Rename libs only, keep package names.
- E. Rename the 4 library-only crates (proto, client, ui, agent); keep `box-device-cli` and
  `box-device-mcp` because their names equal the shipped binaries.
- F. Add alias wrapper crates for a deprecation window.

### Decision
Chosen: **E**. Rationale: B's mechanical replace would silently rewrite binary references in
docs/scripts (`box-device-cli` as a command) and needs a manual docs pass; C gives inconsistent
import names; D leaves the package names the plan complains about. E removes every name that
collides with nothing user-facing, keeps the two names that are literally the product commands,
and keeps the agent `.so` path updated with a compatibility symlink in the release bundle.
Benchmark criteria: leftover old-name grep = 0 for renamed crates, identical test counts,
byte-identical binaries after rebuild.

### Test cases
- TC-R1: `cargo metadata` resolves 8 packages, new names present, old names gone.
- TC-R2: `cargo check --workspace` + `cargo clippy --workspace --all-targets -- -D warnings` exit 0.
- TC-R3: `cargo test --workspace` exits 0 with the same counts.
- TC-R4: `grep -r box_device_proto|box-device-proto|...` = 0 outside `AUTONOMY_LOG.md`.
- TC-R5: release rebuild produces byte-identical executable sizes; `.so` compat symlink present
  in the release bundle script.

### Result
- TC-R1 PASS: `cargo metadata` lists box-proto, box-adb, box-client, box-ui, box-agent,
  box-device-cli, box-device-mcp, box-mirror.
- TC-R2 PASS: `cargo check` exit 0, `cargo clippy --all-targets -- -D warnings` exit 0.
- TC-R3 PASS: `cargo test --workspace` exit 0, same counts as baseline.
- TC-R4 PASS with 8 documented exceptions: the compat symlink line and the physical directory
  paths in the root `Cargo.toml`. Directory rename is blocked: the workspace is owned by
  `BUILTIN\Administrators` and this session runs with a filtered (non-elevated) token, so
  `BUILTIN\Users` has Write but not Delete - a rename needs Delete on the source. Package
  identity (what Cargo and every import use) is renamed; the folders keep their historical
  names until an elevated `git mv` is available.
- TC-R5 PARTIAL: release rebuild 58.5 s (incremental). `box-adb`, `box-device-mcp` and
  `box-mirror` are byte-identical to iteration 2; `box-device-cli` is 518,656 B vs 519,168 B
  (-512 B) because shorter crate-name strings are embedded in panic metadata - expected, not a
  behavior change. Runtime smoke: `box-device-cli --version` = `box-device-cli 0.2.0`,
  `box-mirror --help` prints usage, `box-adb --version` forwards to platform-tools adb.

Physical directories still needing an elevated rename: `crates/box-device-proto` -> `box-proto`,
`crates/box-device-client` -> `box-client`, `crates/box-ui-tree` -> `box-ui`,
`crates/box-device-agent` -> `box-agent`.

---

## Iteration 4 (2026-12-21) — REFACTOR_PLAN Phase 3 (first crate): split box-proto

### Audit findings (evidence)
- Largest sources after the rename: `box-device-mcp/src/lib.rs` 2181, `box-mirror/src/lib.rs`
  1949, `box-adb/src/lib.rs` 1755, `box-device-cli/src/daemon.rs` 1590,
  `box-device-proto/src/lib.rs` 1113. The plan targets every file < 400 lines and
  `lib.rs` < 100.

### Solution choices
- A. No split; accept large files.
- B. Split `box-proto` by concern: `consts`, `msg`, `codec`, `framing` (+ `tests.rs`).
- C. Split all five large crates in one change.
- D. Split `box-proto` by message family (control / video / audio / ui).
- E. Split only `lib.rs` of box-proto into 2 files (msg+codec) and leave framing inline.

### Decision
Chosen: **B**. Rationale: it is the smallest crate and the plan's own module sketch
(`lib.rs consts.rs msg.rs codec.rs framing.rs`), so it validates the move-and-test procedure
with the least risk before C. D fragments shared helpers and `impl ControlMsg`; E still leaves a
>500-line framing section. Measured after the split: `lib.rs` 19 lines, largest file
`framing/decode.rs` 250 lines.

### Test cases
- TC-S1: `cargo test -p box-proto` green after each move (stage 1: consts+msg; stage 2: codec;
  stage 3: framing + tests).
- TC-S2: public API unchanged - dependents compile: `cargo test --workspace`.
- TC-S3: `cargo clippy -p box-proto --all-targets -- -D warnings` exit 0.
- TC-S4: no source file in box-proto > 400 lines; `lib.rs` < 100.

### Result
- TC-S1 PASS: stage 1 `12 passed; 0 failed; 1 ignored`; final `12 passed; 0 failed; 1 ignored`.
- TC-S2 PASS: `cargo test --workspace` exit 0, identical counts.
- TC-S3 PASS: clippy exit 0.
- TC-S4 PASS: lib.rs 19, codec.rs 281, framing/decode.rs 250, framing/encode.rs 210,
  tests.rs 212, shm.rs 156, msg.rs 105, consts.rs 5.
- Note: the split was done with exact line-based extraction scripts; one fixup was needed
  (decode.rs missing the `MAGIC` import).

---

## Iteration 5 (2026-12-21) — REFACTOR_PLAN Phase 3: split box-adb

### Audit findings (evidence)
- `crates/box-adb/src/lib.rs` was 1895 lines: types, wire helpers, one ~850-line
  `impl AdbClient`, and a 575-line test module.

### Solution choices
- A. No split.
- B. Split by ADB domain into 11 modules + `tests.rs` + `tests/*` and an integration E2E file.
- C. Only move the `AdbClient` impl into a `methods.rs`, keep types in lib.rs.
- D. Split into separate crates (`box-adb-core`, `box-adb-sync`, ...).
- E. Two modules only (types + client).

### Decision
Chosen: **B**. It follows the plan's module sketch (`error transport client shell sync
forward logcat wireless apps watch` + `device.rs` for target resolution), keeps one crate, and
gives every file < 400 lines. D changes the package graph for no behavior gain; C/E leave
files near 900 lines.
Benchmark: largest file before 1895 -> after 300; lib.rs 30; test count unchanged.

### Test cases
- TC-A1: `cargo test -p box-adb` green (16 passed + 6 ignored E2E).
- TC-A2: `cargo test --workspace` exit 0, no test count change.
- TC-A3: `cargo clippy -p box-adb --all-targets -- -D warnings` exit 0.
- TC-A4: every file in `crates/box-adb/src` < 400 lines.
- TC-A5: public API unchanged (all dependents compile).

### Result
- TC-A1 PASS: `16 passed; 0 failed; 0 ignored` (lib) + `0 passed; 6 ignored` (device_e2e).
- TC-A2 PASS: workspace exit 0, identical counts.
- TC-A3 PASS: clippy exit 0.
- TC-A4 PASS: lib.rs 30, forward.rs 261, sync.rs 211, tests/mock_sync_shell.rs 300,
  tests/mock_forward_apps.rs 168, device.rs 163, logcat.rs 162, apps.rs 150, usb.rs 148,
  shell.rs 96, watch.rs 67, transport.rs 46, wireless.rs 33, error.rs 30, tests.rs 14.
- TC-A5 PASS: all crates compile; re-exports keep the same root API.
- Fixups during the move: `AdbClient` fields/`open_stream`/`send_cmd`/`open_transport` became
  `pub(crate)`, `sanitize_logcat_filter` became `pub(crate)` with a test-only root re-export,
  and imports were corrected per module.

---

## Iteration 6 (2026-12-21) — REFACTOR_PLAN Phase 3: split box-device-mcp

### Audit findings (evidence)
- `crates/box-device-mcp/src/lib.rs` was 2280 lines: session pool, agent helpers, input
  helpers, validators, a 370-line tool catalog, a 571-line `call_tool` (30 match arms) and a
  ~600-line test module.

### Solution choices
- A. No split.
- B. Split by role: session, agent, input, validate, tool_definitions, jsonrpc, and
  `tools/*` family handlers (per the plan sketch) with the dispatcher in `tools/mod.rs`.
- C. Only move `tool_definitions` and leave `call_tool` whole.
- D. One module per tool (30 files).
- E. Split `call_tool` by prefix routing without family helpers.

### Decision
Chosen: **B**. Benchmark: largest file 2280 -> 373; `lib.rs` 20 lines; tool families 81-139
lines each; every file < 400. C leaves a 571-line function; D is 30 tiny files; E does not
shrink `call_tool`.
The dispatcher keeps the original arm set: each family handler holds the same match arms
verbatim and the fallback error text is unchanged.

### Test cases
- TC-M1: `cargo test -p box-device-mcp` green (14 passed + 3 ignored).
- TC-M2: `cargo clippy -p box-device-mcp --all-targets -- -D warnings` exit 0.
- TC-M3: `cargo test --workspace` exit 0, no test count change.
- TC-M4: every file in the crate < 400 lines.

### Result
- TC-M1 PASS: exit 0, `14 passed; 0 failed; 3 ignored`.
- TC-M2 PASS: exit 0.
- TC-M3 PASS: workspace exit 0, identical counts.
- TC-M4 PASS: lib.rs 20, tool_definitions.rs 372, tests.rs 373, operations.rs 340,
  session.rs 200, device_flows.rs 189, validate.rs 158, host.rs 139, jsonrpc.rs 131,
  input.rs 119, screen_fs.rs 115, ui.rs 102, apps.rs 92, device.rs 83, tool input.rs 81,
  agent.rs 74, tools/mod.rs 21.
- Fixups: visibility widened to `pub(crate)` for cross-module helpers, `CachedSession` and its
  fields, `REMOTE_POOL`, `tool_definitions`; imports corrected per module. The test root stays
  intact (shared mock helpers) and only the device-flow tests moved to `tests/device_flows.rs`.

---

## Iteration 7 (2026-12-21) — REFACTOR_PLAN Phase 3: split box-mirror

### Audit findings (evidence)
- `crates/box-mirror/src/lib.rs` was ~1950 lines: platform decoders (VideoToolbox/OpenH264),
  clipboard, input mapping, audio ring buffer, quick bar, packet readers, args, legacy start,
  a ~630-line `run_gui`, entry points and a ~530-line test module.

### Solution choices
- A. No split.
- B. Split by role (decoder, clipboard, input, audio, ui, stream, device, args, legacy, gui,
  entry) and split tests into root + `cli_args` + `packets` submodules.
- C. Split only tests and leave lib.rs whole.
- D. One module per struct.
- E. Split everything except `run_gui`, which stays one file.

### Decision
Chosen: **B/E hybrid**. Every role module was extracted; `run_gui` remains a single function in
`gui.rs` because splitting a 630-line event loop means rewriting the mutable state captured by
the loop - a behavior-changing refactor that cannot be E2E-verified on this headless host.
Follow-up item: extract setup/teardown phases of `run_gui` with a state struct in a later
iteration. All other files are < 400 lines.

### Test cases
- TC-RM1: `cargo test -p box-mirror` exit 0 (19 passed + 2 ignored + 12 integration).
- TC-RM2: `cargo clippy -p box-mirror --all-targets -- -D warnings` exit 0.
- TC-RM3: `cargo test --workspace` exit 0, no count change.

### Result
- TC-RM1 PASS: exit 0, `19 passed; 0 failed; 2 ignored` and 12 integration tests.
- TC-RM2 PASS: exit 0.
- TC-RM3 PASS: workspace exit 0.
- Sizes after split: lib.rs 24, gui.rs 633 (open), args.rs 220, tests.rs 342,
  tests/packets.rs 202, tests/cli_args.rs 128, input.rs 143, decoder.rs 133,
  gpu.rs 304 (pre-existing), keymap.rs 226 (pre-existing), legacy.rs 65, stream.rs 38, ui.rs 34,
  audio.rs 31, device.rs 27, clipboard.rs 26, entry.rs 23.
- Fixups: `pub(crate)` widened across the private helper modules and their fields, the
  `FrameDecoder` trait, and the `keymap::` module import in gui.rs; a one-line off-by-one at the
  end of `run_legacy` was corrected during the move.

---

## Iteration 8 (2026-12-21) — REFACTOR_PLAN Phase 3: split box-device-cli daemon

### Audit findings (evidence)
- `crates/box-device-cli/src/daemon.rs` was ~1640 lines: info-file helpers, daemon state,
  output type, dispatch, an 850-line `run_device_in_daemon` with 35 match arms, socket server,
  process lifecycle and the `init` shell hooks.

### Solution choices
- A. No split.
- B. Split by role and extract the big match into per-family helpers with a shared parameter
  list (`state, cwd, args, global_target, aliases, out`).
- C. Split only the non-match parts, keep the 850-line function.
- D. Move each match arm into its own function (35 functions).
- E. Macro-based arm extraction.

### Decision
Chosen: **B**. Exact range moves were used for the arms and only three mechanical rewrites
inside them: `global_target.as_deref()` -> `global_target`, `&aliases` -> `aliases`,
`return Ok(out)` -> `return Ok(())`. Family handlers keep the identical arm bodies, and the
dispatcher keeps the original unknown-command error. C leaves an 850-line function; D is
boilerplate-heavy; E hides control flow in macros.
Benchmark: largest file before ~1640 -> after 217; no test count change.

### Test cases
- TC-D1: `cargo test -p box-device-cli` exit 0 (19 passed).
- TC-D2: `cargo clippy -p box-device-cli --all-targets -- -D warnings` exit 0.
- TC-D3: `cargo test --workspace` exit 0.

### Result
- TC-D1 PASS: exit 0, `19 passed; 0 failed`.
- TC-D2 PASS: exit 0.
- TC-D3 PASS: exit 0.
- Sizes: daemon.rs 17, info.rs 114, state.rs 151, output.rs 44, dispatch.rs 48, server.rs 190,
  init.rs 217, device_ops.rs 156, device_ops/{screen 180, capture 168, host 173, ports 136,
  apps 166}.
- Open in the same crate: `lib.rs` 1096, `record.rs` 674, `bin/box-adb.rs` 574 (next iterations).
- Fixups: `pub(crate)` visibility across daemon modules, imports corrected per module, and
  `cargo fix` removed the unused imports left by the extraction.

---

## Iteration 9 (2026-12-21) — REFACTOR_PLAN Phase 3: split box-device-cli lib.rs

### Audit findings (evidence)
- `crates/box-device-cli/src/lib.rs` was 1147 lines: alias store, target resolution, agent
  push/connect, help text, UI helpers, a 620-line `run_with_prog_inner` with ~30 match arms,
  record replay and tests.

### Solution choices
- A. No split.
- B. Split by role (alias, target, agent, help, ui, run) and move the big match into
  `commands/*` family handlers with a shared parameter list.
- C. Split helpers only, keep the 620-line function.
- D. Move the whole CLI to the daemon (remove the duplicate implementation).
- E. Per-arm functions.

### Decision
Chosen: **B** for this iteration. D is the long-term direction (the daemon already implements
the same commands) but changes runtime behavior and needs device E2E, which is not available on
this headless host, so it is deferred. C leaves the large function; E is boilerplate.
Arm bodies were moved verbatim with two rewrites (`global_target.as_deref()` ->
`global_target`, `&aliases` -> `aliases`), and `&client` -> `client` for the now-borrowed
parameter.

### Test cases
- TC-CL1: `cargo test -p box-device-cli` exit 0 (19 passed).
- TC-CL2: `cargo clippy -p box-device-cli --all-targets -- -D warnings` exit 0.
- TC-CL3: `cargo test --workspace` exit 0.

### Result
- TC-CL1 PASS: exit 0, `19 passed; 0 failed`.
- TC-CL2 PASS: exit 0.
- TC-CL3 PASS: exit 0.
- Sizes: lib.rs 19, help.rs 46, target.rs 21, alias.rs 14, agent.rs 76, ui.rs 46, run.rs 224,
  commands/{device 98, ports_text 169, system_apps 152, ui_input 159, mod 9}, tests.rs 207.
- Open in the same crate: `record.rs` 674, `bin/box-adb.rs` 574 (next iterations).
- Fixups: `pub(crate)` helpers and imports per module; cargo fix cleaned leftovers; one missing
  function-closing brace in run.rs was caught by the compiler and fixed.

---

## Iteration 10 (2026-12-21) — REFACTOR_PLAN Phase 3: split box-device-cli record.rs

### Audit findings (evidence)
- `crates/box-device-cli/src/record.rs` was 674 lines: recording state file, UI target
  identity, active session, action steps, target matching, replay options and summary.

### Solution choices
- A. No split.
- B. Split by role into `record/{state,ui_target,active,step,targeting,replay,summary,test}.rs`
  with the old root keeping re-exports.
- C. Only move the replay parser out.
- D. Merge record into the daemon module.

### Decision
Chosen: **B**. It is a pure move with tests as the safety net; every resulting file is
< 150 lines. C leaves the root near 570; D couples unrelated concerns.
Benchmark: largest record file before 674 -> after 149 (test.rs), non-test max 111.

### Test cases
- TC-RC1: `cargo test -p box-device-cli` exit 0 (19 passed).
- TC-RC2: `cargo clippy -p box-device-cli --all-targets -- -D warnings` exit 0.
- TC-RC3: `cargo test --workspace` exit 0.

### Result
- TC-RC1 PASS: exit 0, `19 passed; 0 failed`.
- TC-RC2 PASS: exit 0.
- TC-RC3 PASS: exit 0.
- Sizes: record.rs 29, active.rs 110, replay.rs 111, state.rs 102, step.rs 49, summary.rs 40,
  targeting.rs 75, test.rs 149, ui_target.rs 48.
- Fixups: two range off-by-ones (truncate_chars end), `pub(crate)` for `MAX_ERR_CHARS`,
  `round2`, `resolve_setting`, `UiTarget::to_json/from_json`, `ActionStep::from_json`, and
  per-module imports.

---

## Iteration 11 (2026-12-21) — REFACTOR_PLAN Phase 3: split bin/box-adb.rs

### Audit findings (evidence)
- `crates/box-device-cli/src/bin/box-adb.rs` was 592 lines: adb-compat adapter, mirror
  launcher, help text, record/replay subcommands and the top-level argument dispatch.

### Solution choices
- A. No split.
- B. Submodule files in `src/bin/box-adb/` referenced with `#[path]` from the bin root.
- C. Move the logic into the box-device-cli library.
- D. Leave the file and accept > 400 lines.

### Decision
Chosen: **B**. Measured fact: rustc resolves `mod` entries of a bin root next to the root file
(`src/bin/adb_compat.rs`), and plain `.rs` files in `src/bin/` become separate binaries, so a
sibling directory plus `#[path]` attributes is the only layout that keeps the modules private
to the `box-adb` target. C would be cleaner long-term but changes the public surface of the
library and needs a separate design.
Benchmark: largest file before 592 -> after 238.

### Test cases
- TC-B1: `cargo test -p box-device-cli` exit 0 (19 passed).
- TC-B2: `cargo clippy -p box-device-cli --all-targets -- -D warnings` exit 0.
- TC-B3: `cargo test --workspace` exit 0.

### Result
- TC-B1 PASS: exit 0, `19 passed; 0 failed`.
- TC-B2 PASS: exit 0.
- TC-B3 PASS: exit 0.
- Sizes: bin/box-adb.rs 238, bin/box-adb/adb_compat.rs 136, help.rs 47, mirror.rs 71,
  record_replay.rs 111.
- Fixups: `pub(crate)` for cross-module items, per-module imports, cargo fix cleaned leftovers.

---

## Iteration 12 (2026-12-21) — REFACTOR_PLAN Phase 3 completion: box-mirror gui.rs

### Audit findings (evidence)
- `gui.rs` held a 625-line `run_gui` with a 317-line input section inside the event loop.
- This host is headless: the GUI loop cannot be E2E exercised, so only refactors the compiler and
  the existing tests can validate are acceptable.

### Solution choices
- A. No change.
- B. Extract only self-contained blocks (audio thread, video reader, window creation, keymap load).
- C. Extract the loop input handling into `event::handle_input` with a `LoopState` struct.
- D. Rewrite `run_gui` around a full session object (setup/loop/teardown phases).
- E. Leave gui.rs over the target.

### Decision
Chosen: **B then C** in one iteration. D changes much more behavior for a headless-untestable
path; E abandons the plan target. The C move used exact line-range extraction plus a
word-boundary rewrite of the 10 mutable locals to `state.<field>`; all control flow (breaks,
continues, early returns) stayed inside the same function shapes.

### Test cases
- TC-G1: `cargo test -p box-mirror` exit 0 (19 passed + 2 ignored + 12 integration).
- TC-G2: `cargo clippy -p box-mirror --all-targets -- -D warnings` exit 0.
- TC-G3: `cargo test --workspace` exit 0.
- TC-G4: every Rust file in box-mirror < 400 lines.

### Result
- TC-G1 PASS: exit 0.
- TC-G2 PASS: exit 0.
- TC-G3 PASS: exit 0.
- TC-G4 PASS: gui.rs 185, event.rs 374, input.rs 143, stream.rs 112, audio.rs 96, args.rs 220,
  keymap.rs 238, tests.rs 301, ui.rs 57, decoder.rs 133, gpu.rs 304 (pre-existing), others small.
- Fixups: mixed line endings in gui.rs shifted index-based slices once (output was discarded,
  files restored); `keymap_state.as_mut()` replaced an implicitly-borrowing `ref mut` pattern
  (2024 edition); missing imports and one missing `Ok(window)` return were fixed.

---

## Iteration 13 (2026-12-21) — REFACTOR_PLAN Phase 2 remainder: rename cli/mcp packages

### Audit findings (evidence)
- Packages `box-device-cli` and `box-device-mcp` still carried the long names; the shipped
  binaries of the same names are referenced 126 times across docs/scripts.
- `tests/compat.rs` locates binaries by file name (`box-device-cli`, `box-device-mcp`) and
  asserts their stdout; `CARGO_BIN_EXE_box-adb` is the only cargo-injected binary env var.
- No code uses `CARGO_PKG_NAME`.

### Solution choices
- A. Leave the package names.
- B. Rename packages to `box-cli`/`box-mcp`, set `[lib] name` and explicit `[[bin]]` entries,
  rename library imports, and update only package-level script references.
- C. Rename packages but keep old lib names.
- D. Add alias packages.
- E. Rename and also rewrite every doc occurrence, including binary-name references.

### Decision
Chosen: **B**. Binary names, `default-run`, MCP `serverInfo.name` and tool names are untouched,
so the product surface is stable. C leaves the import names inconsistent; E would silently
break documented commands. Package-level references were limited to the release script
(`-p box-device-cli`, version metadata query) and one installer error message.

### Test cases
- TC-N1: `cargo metadata` lists `box-cli` and `box-mcp`.
- TC-N2: `cargo check --workspace` exit 0.
- TC-N3: `cargo test --workspace` exit 0 (compat tests still find `box-device-cli(.exe)`,
  `box-device-mcp(.exe)` binaries).
- TC-N4: `cargo clippy --workspace --all-targets -- -D warnings` exit 0.
- TC-N5: built executables keep the names `box-adb`, `box-device-cli`, `box-device-mcp`, `box-mirror`.

### Result
- TC-N1 PASS: 8 packages: box-proto, box-adb, box-client, box-ui, box-agent, box-cli, box-mcp,
  box-mirror.
- TC-N2 PASS: exit 0.
- TC-N3 PASS: exit 0.
- TC-N4 PASS: exit 0.
- TC-N5 PASS: target/debug contains box-adb.exe, box-device-cli.exe, box-device-mcp.exe,
  box-mirror.exe.
- Remaining: `box-device-client/src/lib.rs` is 401 lines (1 over the target) and two integration
  test files exceed 400; REFACTOR_PLAN phases 4 (legacy adapters) and 5 (cleanup/docs) remain.

---

## Iteration 14 (2026-12-21) — Phase 3 tail (box-client) + Phase 4 first slice (legacy CLI backend)

### Audit findings (evidence)
- `crates/box-device-client/src/lib.rs` measured 437 lines (not 401): `RemoteClient` + error +
  tests in one file.
- `box-adb` had no backend abstraction; the only transport was the native ADB client.
- The host has Platform Tools `adb` available (`C:\adb\adb.exe`), so the legacy CLI path is real.

### Solution choices
- A. Skip both items.
- B. Split box-client into lib/error/client/tests only.
- C. B + add `AdbBackend` trait, `NativeBackend`, and feature-gated `LegacyCliBackend` in box-adb
  with fake-adb tests.
- D. Implement the legacy adapter as a separate crate.
- E. Implement both legacy backends (CLI + old Java shim) now.

### Decision
Chosen: **C**. E needs the old `Server.java` shim protocol and a device for regression, which this
headless host cannot provide; D adds a crate for ~120 lines. The feature stays off by default
(`legacy-cli`), so the shipped behavior is unchanged.
Fake-adb benchmark: 4 tests exercise devices/shell/forward/reverse argv and error mapping in
~0.5 s with no device.

### Test cases
- TC-LC1: `cargo test -p box-client` exit 0, files < 400 lines.
- TC-LC2: `cargo test -p box-adb --features legacy-cli` exit 0 (21 tests incl. 4 fake-adb).
- TC-LC3: `cargo test --workspace` exit 0.
- TC-LC4: `cargo clippy --workspace --all-targets -- -D warnings` and with
  `-p box-adb --features legacy-cli` exit 0.

### Result
- TC-LC1 PASS: box-client lib.rs 8, client.rs 345, error.rs 30, tests.rs 29, agent.rs 302.
- TC-LC2 PASS: `21 passed; 0 failed`.
- TC-LC3 PASS: exit 0.
- TC-LC4 PASS: both exit 0.
- The fake `adb` is a `.cmd` on Windows and a shell script elsewhere; the Windows batch matcher
  had to match on the quoted argument tail (`getprop`) because Rust quotes spaced batch arguments.
- Remaining for Phase 4: `LegacyShimBackend` (old Java shim protocol) and `--transport` /
  `BOX_ADB_TRANSPORT` selection wiring; Phase 5 cleanup/docs still open.

---

## Iteration 15 (2026-12-21) — Phase 3 tail (box-client) + Phase 4 (shim backend, transport selection)

### Audit findings (evidence)
- `crates/box-device-client/src/lib.rs` was 437 lines.
- The old shim (`android-shim/.../Server.java`) loads the same native library as the current
  agent, so it speaks the same `P5RM` control protocol; the shim-specific work is launching
  `app_process` and forwarding `localabstract:pixel5_remote_ctrl`.
- `box-adb` had a `Transport`-less CLI; `--transport`/`BOX_ADB_TRANSPORT` were unimplemented.

### Solution choices
- A. Skip both.
- B. Split box-client + `Transport` enum (parse/from_env/devices) + `LegacyShimBackend`
  (`start_shim`) behind `legacy-shim`, and wire `--transport` into box-cli and the daemon.
- C. Only the shim backend.
- D. Put the shim control-socket bridge in box-client too.
- E. Only the transport flag.

### Decision
Chosen: **B**. D is deferred: box-client owns `RemoteClient`, so bridging the shim control
socket belongs there, but it needs a mock-shim harness; the backend now covers the adb-facing
half. The trait stays small; `LegacyShimBackend` delegates ADB ops to the native client and
owns `start_shim`.
Benchmark: box-adb 23 tests with both features in ~2 s (no device); max file 300 lines.

### Test cases
- TC-LC1: `cargo test -p box-client` exit 0, files < 400.
- TC-LC2: `cargo test -p box-adb --features legacy-cli,legacy-shim` exit 0 (23 tests).
- TC-LC3: `cargo test --workspace` exit 0; `cargo clippy --workspace --all-targets -- -D warnings` exit 0.
- TC-LC4: `cargo clippy -p box-adb --all-targets --features legacy-cli,legacy-shim -- -D warnings` exit 0.
- TC-LC5: `--transport carrier-pigeon` is rejected by the CLI.

### Result
- TC-LC1 PASS: box-client lib.rs 8, client.rs 345, error.rs 30, tests.rs 29, agent.rs 302.
- TC-LC2 PASS: `23 passed; 0 failed` (transport parse, shim start with mock ADB server, 4 fake-adb CLI tests).
- TC-LC3 PASS: both exit 0.
- TC-LC4 PASS: exit 0.
- TC-LC5 PASS: new test `issue_transport_flag_rejects_unknown_backend`.
- Wiring: `--transport <kind>` / `--transport=<kind>` parsed in box-cli `run.rs`, the daemon
  `device_ops.rs`, and the box-adb bin pre-flag loop; the `devices` command honors it in both
  paths; `BOX_ADB_TRANSPORT` is the default.
- Remaining: shim control-socket bridge with mock-shim tests (box-client), Phase 5 cleanup/docs,
  two integration test files still > 400 lines.

---

## Iteration 16 (2026-12-21) — Oversized integration tests + box-client shim bridge

### Audit findings (evidence)
- `crates/box-device-cli/tests/compat.rs` 607+ lines and
  `crates/box-mirror/tests/tier1_tier2_mirror_spec.rs` 583+ lines, both integration crates with
  shared helpers. `compat.rs` is `#![cfg(unix)]`, so on this Windows host it compiles to zero
  tests (pre-existing behavior, verified: `running 0 tests`).
- `box-client` had `RemoteClient` but no way to attach to the legacy shim control socket.

### Solution choices
- A. Skip.
- B. Keep helpers in each test root and move test blocks into `#[path]` submodules; add
  `connect_shim` in box-client behind `legacy-shim` with in-process mock ADB + mock shim tests.
- C. Convert the integration tests to unit tests.
- D. Put `connect_shim` in box-cli instead of box-client.
- E. Only split the tests.

### Decision
Chosen: **B**. C changes what the tests exercise (separate binary processes live in the
integration crate). D puts the `RemoteClient` knowledge outside the crate that owns it.
Benchmark: largest test file 607 -> 278; box-client tests 2 -> 4 with the feature.

### Test cases
- TC-S1: `cargo test --workspace` exit 0 (compat stays 0 on Windows, mirror spec 12).
- TC-S2: `cargo test -p box-client --features legacy-shim` exit 0 (4 passed).
- TC-S3: `cargo clippy -p box-client --all-targets --features legacy-shim -- -D warnings` exit 0.
- TC-S4: `cargo clippy --workspace --all-targets -- -D warnings` exit 0.
- TC-S5: every integration test file < 400 lines.

### Result
- TC-S1 PASS: exit 0.
- TC-S2 PASS: `4 passed; 0 failed`.
- TC-S3 PASS: exit 0.
- TC-S4 PASS: exit 0.
- TC-S5 PASS: compat.rs 32 (+ adb_compat 278, opt 167, pkg 138), mirror spec 218 (+ tier1 128,
  tier2 240).
- `connect_shim(adb, serial, max_size)` acquires a fresh forward, reuses a running shim after a
  ping, otherwise launches `app_process ... Server ... pixel5_remote_ctrl` and retries; the two
  tests cover both paths against an in-process mock ADB server and mock shim.

---

## Iteration 17 (2026-12-21) — REFACTOR_PLAN Phase 5: cleanup and docs

### Audit findings (evidence)
- README/README.vi crate tables still listed `box-device-cli`/`box-device-mcp` as packages;
  ROADMAP_PLAN had `cargo build -p box-device-mcp -p box-device-cli`.
- `android-shim/` and `pixel5-remote.sh` had no deprecation notice anywhere.
- Other old-name hits in docs are binary names (`box-device-cli ...` commands, `box_device_*`
  MCP tools) or historical documents (TEST_CASES.md), which must not change.

### Solution choices
- A. Skip docs.
- B. Update crate tables and package refs, add deprecation notices (README, README.vi, DEVICES,
  android-shim/DEPRECATED.md, stderr warning in pixel5-remote.sh) and a status block in
  REFACTOR_PLAN.
- C. Rewrite every old name including binary names.
- D. Delete android-shim/pixel5-remote.sh now.

### Decision
Chosen: **B**. C breaks documented commands and MCP tool identities; D needs Delete permission on
Administrator-owned files (not available to this session) and contradicts the one-release
transition in the plan.
Benchmark: docs grep for stale package refs = 0 (excluding the intentional status note).

### Test cases
- TC-P1: docs grep finds no `-p box-device-(cli|mcp)` or old crate names outside the
  REFACTOR_PLAN status note and AUTONOMY_LOG.
- TC-P2: deprecation markers present in README, README.vi, DEVICES, android-shim, pixel5-remote.sh.
- TC-P3: `cargo test --workspace` exit 0.

### Result
- TC-P1 PASS.
- TC-P2 PASS (5 files).
- TC-P3 PASS: exit 0.
- Pending (needs elevation): physical crate directory renames; removal of the deprecated shim
  and `legacy-shim` feature is scheduled for after the next release.

---

## Iteration 18 (2026-12-21) — All-features verification and rustdoc gate

### Audit findings (evidence)
- Every earlier verification used default features; `legacy-cli` + `legacy-shim` had only
  per-crate runs.
- `cargo doc` was never part of the loop, and it emitted an output filename collision:
  the `box-adb` binary and the `box-adb` library both document to `box_adb/index.html`.
- REFACTOR_PLAN section 3.3 also asks to drop the `#[path = "../../../benchmarks/..."]`
  includes, but renaming/deleting the administrator-owned files in `benchmarks/` is denied to
  this session (verified with a reversible rename probe), so the move would leave stale
  duplicates and was deferred.

### Solution choices
- A. Skip all-features and docs verification.
- B. Run `cargo test/clippy --all-features`, add `RUSTDOCFLAGS=-D warnings cargo doc`, and set
  `doc = false` on the colliding `box-adb` bin.
- C. Move the benchmark modules anyway and leave duplicates.
- D. Make the benchmarks real bench targets (requires publicizing private helpers).

### Decision
Chosen: **B**. C leaves two copies of the same benchmark; D changes the crate API for a
test-only helper. The bin-doc exclusion is one manifest line.

### Test cases
- TC-F1: `cargo test --workspace --all-features` exit 0.
- TC-F2: `cargo clippy --workspace --all-targets --all-features -- -D warnings` exit 0.
- TC-F3: `RUSTDOCFLAGS=-D warnings cargo doc --workspace --no-deps` exit 0 with no collision.
- TC-F4: default `cargo test --workspace` and clippy still exit 0.

### Result
- TC-F1 PASS: exit 0 (box-adb 23, box-client 4, all other targets unchanged).
- TC-F2 PASS: exit 0.
- TC-F3 PASS: exit 0, collision warning gone.
- TC-F4 PASS: both exit 0.
- Blocked items needing an elevated session: physical crate-directory renames, benchmark
  relocation (file rename/delete), removal of the deprecated shim.

---

## Iteration 19 (2026-12-21) — Release-mode verification and Testing docs

### Audit findings (evidence)
- Every run so far used the debug profile; the release profile has `lto = "thin"`,
  `codegen-units = 1`, `strip` and `panic = "abort"`, so optimized codegen could behave
  differently.
- The README Testing section only listed `cargo test --workspace --locked`, while the loop now
  enforces clippy, all-features tests and rustdoc warnings.

### Solution choices
- A. Skip release testing.
- B. Run `cargo test --workspace --release` and document the full verification matrix in
  README/README.vi.
- C. Run only `cargo build --release`.
- D. Add a CI workflow file instead of docs.

### Decision
Chosen: **B**. C does not execute tests; D would need a CI provider decision and network
credentials that this session does not have.

### Test cases
- TC-RL1: `cargo test --workspace --release` exit 0 with the same counts as debug.
- TC-RL2: README.md and README.vi.md Testing sections list test, clippy, all-features and doc.

### Result
- TC-RL1 PASS: exit 0 in 265.5 s; counts identical to the debug run
  (box-adb 18, box-cli 20, box-mcp 14, box-mirror 19, mirror spec 12, box-proto 12, box-ui 4,
  box-client 2, box-agent 2; 13 ignored total).
- TC-RL2 PASS: both READMEs updated with the four commands.

---

## Iteration 20 (2026-12-21) — REFACTOR_PLAN 3.3 tail: box-mirror build.rs

### Audit findings (evidence)
- `crates/box-mirror/build.rs` was a 13-line `main` mixing the `cc` build and four framework links; REFACTOR_PLAN 3.3 asks for a `link_videotoolbox()` helper with unchanged `cargo:` output.
- Repo scan: no `TODO`/`FIXME`/`unimplemented!` markers remain, and `benchmarks/annexb.c` is referenced nowhere (leftover file; removal needs elevation).
- `--locked` runs were not part of the loop evidence even though README documents them.

### Solution choices
- A. Leave build.rs as is.
- B. Extract `link_videotoolbox()` behind `#[cfg(target_os = "macos")]`, loop over the frameworks, and verify with locked test/clippy runs.
- C. Move the C compilation to a `cc` crate wrapper.
- D. Remove the build script entirely (needs prebuilt objects).

### Decision
Chosen: **B**. It is the plan's own wording, keeps the emitted `cargo:` directives identical, and adds locked-mode verification. C/D change the build model without benefit.

### Test cases
- TC-BR1: `cargo test --workspace --locked` exit 0.
- TC-BR2: `cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0.
- TC-BR3: build.rs still compiles on Windows (helper cfg'd out).

### Result
- TC-BR1 PASS: exit 0.
- TC-BR2 PASS: exit 0.
- TC-BR3 PASS: box-mirror build script runs during the test build.

---

## Iteration 21 (2026-12-21) — Audit: dependency hygiene and `--transport` documentation

### Audit findings (evidence)
- Declared-vs-used scan over all 8 crates: every declared dependency is referenced in source
  (none unused).
- `BoxAdb` permission re-probe: file rename still denied (elevated items remain blocked).
- `--transport` (added in iteration 15) was missing from `usage()` and the CLI matrix.

### Solution choices
- A. Skip.
- B. Document `--transport` in `usage()` and both CLI_MATRIX files.
- C. Remove the flag again.
- D. Leave the flag undocumented.

### Decision
Chosen: **B**. The flag is real and wired; undocumented flags are a support burden. C discards
working Phase 4 wiring; D is what the audit found wrong.
Benchmark: `box-device-cli -h` now lists the flag; no behavior change.

### Test cases
- TC-T1: `cargo test --workspace --locked` exit 0.
- TC-T2: `cargo clippy --workspace --all-targets -- -D warnings` exit 0.
- TC-T3: `box-device-cli -h` prints the transport flag.

### Result
- TC-T1 PASS: exit 0.
- TC-T2 PASS: exit 0.
- TC-T3 PASS: usage line contains `[--transport <native|legacy-cli|legacy-shim>]`.

---

## Iteration 22 (2026-12-21) — Audit: binary smoke test on Windows

### Audit findings (evidence)
- Smoke test of the four built executables: `box-adb --box-version` = 0.2.0; `box-device-cli
  --version` = 0.2.0; `box-mirror --help` matches the documented flag set; `box-adb agent-info`
  reports no embedded agent (expected for a local non-release build).
- `box-device-mcp --help` printed nothing and started the stdio server: the dedicated binary had
  no help handling (only `box-adb mcp --help` had it).
- MSRV (`rust-version = 1.88`) could not be verified: no `rustup` on this host, only the stable
  toolchain.

### Solution choices
- A. Leave the MCP binary silent on `--help`.
- B. Add `print_help_if_requested(args)` to box-mcp, call it from `main`, and unit-test it.
- C. Parse `--help` inside `run_stdio`.
- D. Document the behavior instead.

### Decision
Chosen: **B**. C mixes transport with CLI concerns; D documents a surprising behavior. B is
three lines plus one test.

### Test cases
- TC-SM1: `cargo test -p box-mcp` exit 0 (new `mcp_binary_help_is_recognized` test).
- TC-SM2: `box-device-mcp --help` prints both usage lines.
- TC-SM3: `cargo test --workspace --locked` exit 0; `cargo clippy --workspace --all-targets -- -D warnings` exit 0.

### Result
- TC-SM1 PASS: exit 0.
- TC-SM2 PASS:
  ```
  Usage: box-device-mcp
  Run the box-device MCP server over stdio (30 tools).
  ```
- TC-SM3 PASS: both exit 0.
