# BoxLens UI — introduction & detailed features

**English** · [Tiếng Việt](vi/BOXLENS.vi.md)

> **BoxLens UI** is box-adb's lens into the Android screen: it turns everything currently displayed into a structured, multi-window UI tree with full attributes — so you and AI agents can read state, find buttons in plain language, act semantically and verify the result.
>
> Brand: **BizBox BoxLens**. BoxLens is box-adb's own UI protocol, completely separate from Android's `uiautomator` / `uiautomator2`.

Related docs:
- [`USAGE.md`](USAGE.md) — complete guide for `box-adb`, `box-mirror`, MCP
- [`CLI_MATRIX.md`](CLI_MATRIX.md) — `adb` / `scrcpy` / `box-adb` comparison
- [`MCP_TOOLS.md`](MCP_TOOLS.md) — all 31 MCP tools
- [`FEATURES.md`](FEATURES.md) — feature checklist & status

---

## 1. What is BoxLens UI?

BoxLens UI is box-adb's "understand the screen" layer:

- **One read, the whole screen:** not just the foreground app, but the status bar, navigation bar, keyboard/IME, dialogs, notifications and lock screen — every visible window at once.
- **Named, located, stateful:** every button/element reports its center, bounds, `id`, text, description, class, enabled state, scrollable/checked/editable flags, whether it is a password field, the supported actions, and its path in the hierarchy.
- **Find in human language:** `find-text` / `box_ui_find` search by text, description, id, class or state — no coordinates needed.
- **Act semantically:** click, long-click, set-text, scroll, expand/collapse, check/uncheck, focus, copy/paste/cut… directly on the matched node.
- **Verify the result:** wait for the UI to change / appear / disappear before returning, instead of acting and hoping.
- **Fast and lean:** snapshots are cached and changes travel as deltas; repeated reads are near-instant.
- **Private by design:** password fields are always masked; PIN/keyguard contents never leak.
- **Ready for every front end:** `box-adb device` CLI, zero-fork daemon, MCP server for AI agents, and the host mirror.

### The three core capabilities

| Capability | What you can do |
| :--- | :--- |
| **See** | Read a multi-window UI tree and know exactly where each node is, which window it belongs to, and whether it is enabled/checked/editable. |
| **Find** | Locate nodes by text, description, id, class or composite conditions (`text_contains`, `id_suffix`, `editable=true`, `clickable=true`, …). |
| **Act** | Tap, long-press, type text, scroll, toggle checkboxes, focus, copy/paste… then wait for and verify the UI response. |

---

## 2. Detailed features

### 2.1. See the whole multi-window screen

BoxLens returns **every visible window** with its metadata:

- Window kind: `application`, `input_method` (keyboard), `system` (status bar / nav bar / notification shade / keyguard / system dialogs), `accessibility_overlay`, `other`.
- `id`, `layer`, `active`, `focused`, `bounds=[left, top, right, bottom]`, `title`.

`box-adb -s pixel5 device dump-ui --refresh` on the Home screen:

```text
window id=19391 type=system layer=1 active=false focused=false bounds=[0, 0, 1080, 136] title=""
window id=19473 type=application layer=0 active=true focused=true bounds=[0, 0, 1080, 2340] title="Home"
clickable=false center=(216, 71) id=com.android.systemui:id/clock desc="2:01\u{202f}AM" text="2:01\u{202f}" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["select"] window=19391 path=0/2/0/0/0/0/0/0
clickable=true center=(943, 1901) id= desc="Chrome" text="Chrome" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["click", "long_click", "select", "focus"] window=19473 path=0/0/0/0/0/4/0/3
```

What each node tells you:

| Field | What it tells you |
| :--- | :--- |
| `center=(x, y)`, `bounds=[l, t, r, b]` | Where to tap and how much of the screen it covers |
| `id` | What the button/element is (Android resource id) |
| `desc`, `text` | What the user sees, the label on the button |
| `class` | Component kind (`TextView`, `EditText`, `WebView`, `Button`, …) |
| `enabled`, `scrollable`, `checked`, `editable`, `hint` | Interaction state of the node |
| `actions` | What the node supports (`click`, `long_click`, `set_text`, `scroll_forward`, `check`, `focus`, …) |
| `window`, `path` | Which window it belongs to and its position in the hierarchy (`0/0/0/...`) |

**What it is for:** knowing exactly what is on screen (Home, Settings, dialog, keyboard, lock screen, landscape, floating window) before acting.

---

### 2.2. Find nodes in plain language

`find-text` / `tap-text` / `act-text` (and MCP `box_ui_find` / `box_ui_tap` / `box_ui_act`) accept:

- **Plain text:** case-insensitive substring search in `text`, `desc` and `id`.
  Example: `box-adb -s pixel5 device find-text "Settings"`.
- **Composite selectors** — clauses joined with `;`, all must match:

| Clause | Meaning |
| :--- | :--- |
| `id_suffix=<v>` | resource id ends with `<v>` |
| `id_contains=<v>` | resource id contains `<v>` |
| `text=<v>` | text equals `<v>` exactly |
| `text_contains=<v>` | text contains `<v>` (case-insensitive) |
| `desc_contains=<v>` | content description contains `<v>` |
| `class_contains=<v>` | class contains `<v>` (e.g. `EditText`, `Button`, `android.webkit.WebView`) |
| `enabled=true\|false` | enabled state |
| `clickable=true\|false` | clickable flag |
| `scrollable=true\|false` | scrollable flag |
| `checked=true\|false` | checked state |
| `editable=true\|false` | editable flag |
| `password=true\|false` | password field flag |

Examples:

```sh
# find the Settings search box
box-adb -s pixel5 device find-text 'id_contains=search_action_bar'

# find an editable field
box-adb -s pixel5 device find-text 'editable=true'

# find a clickable Allow button
box-adb -s pixel5 device find-text 'clickable=true;text_contains=Allow'

# find and tap the center of a node in one command
box-adb -s pixel5 device tap-text 'text_contains=Chrome'

# find a node and perform an action
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device act-text 'text_contains=Allow' click
box-adb -s pixel5 device act-text 'scrollable=true' scroll-forward
```

Sample output:

```text
tap=(540, 1282) id="com.android.htmlviewer:id/webview" desc="" text="" clickable=true
no match for "zzz_no_such_node"
set_text ok=true node=text="Search settings" on 08101FDD4000BP
```

**Supported actions:** `click`, `long-click`, `set-text`, `scroll-forward`, `scroll-backward`, `show-on-screen`, `expand`, `collapse`, `dismiss`, `check`, `uncheck`, `select`, `focus`, `copy`, `paste`, `cut` (both `-` and `_` are accepted, e.g. `scroll-forward` = `scroll_forward`).

**Practical note:** there is no exact `id=` clause — use `id_suffix=` or `id_contains=`. Unrecognized clauses never match (`ok=false node=-`).

---

### 2.3. A clean, hierarchical UI tree

- Every node has a `path` reflecting its position in the tree (e.g. `0/0/0/0/0/4/0/3`), so you know parent/child relationships and which window it belongs to.
- Only "interesting" nodes are listed: `clickable`, non-empty `text`, non-empty `desc`, `scrollable`, `editable` or `checkable`; decorative/hidden nodes are pruned to keep results small.
- Safety caps: at most **32 windows** and **400 nodes** per snapshot; excess windows/nodes are dropped in a controlled way and never hang the device.
- `center`/`bounds` are physical screen pixels and follow rotation.

**What it is for:** fast, readable trees on busy apps, games, long settings lists, WebViews and landscape layouts.

---

### 2.4. Fast repeated reads: cache, deltas and the host UI mirror

BoxLens is built to ask about the same screen repeatedly without walking it from scratch:

- **On-device cache:** if the screen has not changed, the next read returns the cached snapshot immediately. Window-structure changes invalidate the cache automatically; fast content changes are covered by a short 1-second TTL and deltas.
- **`dump-ui --refresh`:** forces an immediate full accessibility-tree read, bypassing the cache.
- **Deltas between reads:** only the changed middle is transferred (added/removed/changed nodes), tagged with `seq` and `base_seq`; if the base `seq` is stale, a full snapshot is returned so the reader resyncs instead of applying half a delta.
- **Host UI mirror (daemon):** the daemon keeps one UI mirror per device, serves fast cached reads and stays current.

Quick check:

```sh
box-adb -s pixel5 device dump-ui --refresh >/dev/null
box-adb -s pixel5 device ui-mirror status
# serial=08101FDD4000BP seq=1 nodes=63 windows=2 stale=false source=full shm=/var/folders/.../box-adb-ui-08101FDD4000BP.bin

# After the notification shade opens
box-adb -s pixel5 device dump-ui >/dev/null
box-adb -s pixel5 device ui-mirror status
# serial=08101FDD4000BP seq=2 nodes=119 windows=1 stale=false source=full ...
# or source=delta when only a few nodes changed

box-adb -s pixel5 device ui-mirror invalidate
# invalidated 08101FDD4000BP
```

With MCP:

```json
{ "name": "box_ui_snapshot", "arguments": { "serial": "pixel5" } }
```

→ returns `{seq, active_package, activity, transport, refresh_applied, windows, nodes}`.

Call again with a delta:

```json
{ "name": "box_ui_snapshot", "arguments": { "serial": "pixel5", "delta": true, "since": 1 } }
```

- Unchanged screen → `{ "unchanged": true, "node_count": 63, "base_seq": 1 }`.
- Changed screen → `delta: {prefix, suffix, old_count, new_count}` plus `nodes` for the changed middle only; reconstruct with `base[..prefix] + nodes + base[old_count-suffix..]`.
- Stale `since` → full list with `since_mismatch: true`.

**What it is for:** the automation/AI-agent loop of "act → check the screen" becomes many times faster because the full tree is not re-sent on every poll.

---

### 2.5. Privacy: no password or PIN leaks

- Password nodes always display `text="<password>"` in `dump-ui`; hints are hidden.
- MCP snapshots also return `<password>` for password fields.
- The host UI mirror redacts passwords before writing to shared memory; the mirror file is `0600` with CRC32 protection.
- While typing a partial PIN on the keyguard: `dump-ui` still shows `<password>`; `find-text text_contains=<digits entered>` does not match; Android's own PIN field only exposes its masked string (for example `••8`), never the full PIN.
- `find-text password=true` identifies a password field without revealing its contents.

**What it is for:** safe dumps of login screens, banking apps and phone lock screens — credentials never reach logs, mirror files or AI-agent JSON.

---

### 2.6. Faster than `uiautomator`

Android's `uiautomator dump` has to start a process, generate XML and read it back — typically around 2 seconds. BoxLens runs inside the on-device agent and talks to Android accessibility directly. Measured on Pixel 5 (2026-12-25, `scripts/bench-agent.sh`):

| Operation | Median | Min – Max |
| :--- | ---: | ---: |
| Baseline RPC (`ui-mirror status`) | 0.73 ms | 0.66 – 1.19 ms |
| Full tree read (`dump-ui --refresh`) | 31.36 ms | 28.58 – 33.36 ms |
| Cached read (`dump-ui`) | 6.48 ms | 6.06 – 7.72 ms |
| Early-exit find (`find-text clickable=true`) | 26.68 ms | 16.40 – 43.22 ms |
| Deep text find | 22.07 ms | 17.62 – 36.24 ms |
| Missing-node find (worst case) | 22.75 ms | 15.19 – 35.93 ms |

For reference, the published benchmark in [`BENCHMARK.md`](BENCHMARK.md) recorded a UI tree read at ~3.82 ms vs ~2,418 ms for `uiautomator` on the Galaxy Z Fold 3 (~633× faster in that case).

**What it is for:** interactions feel as smooth as tapping by hand, and AI agents can see → decide → act → verify in real time.

---

### 2.7. One-call action with built-in verification (`box_ui_act`)

The MCP tool `box_ui_act` bundles "find → act → wait → report" into one call:

| Option | Meaning |
| :--- | :--- |
| selector (`id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled`) or `x`+`y` | Target node or direct coordinates |
| `action`: `tap` \| `long_press` \| `wait` | Action, default `tap` |
| `duration_ms` | Hold duration for `long_press` (default 600 ms) |
| `expect`: `change` \| `gone` \| `appeared` \| `package_change` | Condition to wait for after the action, default `change` |
| `expect_text` | Text expected to appear/disappear |
| `timeout_ms`, `poll_ms` | Maximum wait (default 1500 ms) and poll interval (default 100 ms) |
| `include_snapshot` | Include the full snapshot in the reply (default false) |

Example:

```json
{
  "name": "box_ui_act",
  "arguments": {
    "serial": "pixel5",
    "text_contains": "Allow",
    "action": "tap",
    "expect": "appeared",
    "expect_text": "Search settings",
    "timeout_ms": 3000
  }
}
```

The reply contains: `action`, `expect`, `verified` (whether the condition held), `polls`, `elapsed_ms`, `active_package`, `delta` (added/removed/changed nodes), `target` (matched node) and `poll_error` when polling failed.

**What it is for:** agents do not need to write their own wait loops; one tool call taps, waits and reports whether the UI changed as expected.

---

### 2.8. Works across Android UI types

BoxLens has been verified on:

| Screen type | Result |
| :--- | :--- |
| Classic app (Settings) | Tree read; nodes found and acted on |
| WebView (`com.android.htmlviewer` + `android.webkit.WebView`) | WebView node found and tapped |
| Keyboard (IME) | `input_method` window visible alongside the app |
| Dialog / share sheet | System dialog read |
| Permission dialog | `permissioncontroller` grant dialog read |
| Rotation | Bounds/center follow the new size (e.g. `app=2204x1080`) |
| Multi-window / freeform | Multiple application windows at once (`app_heights=[1080, 2340]`) |
| PIN-secured keyguard | Bouncer dump `"Enter your PIN"`, `pinEntry` `<password>`, full keypad `key0`..`key9`; unlock via keypad or keycode |

### 2.9. Available in the CLI, daemon and MCP

| What you want to do | CLI | MCP |
| :--- | :--- | :--- |
| Read the full UI tree | `box-adb -s <target> device dump-ui [--refresh]` | `box_ui_snapshot` (`refresh`, `delta`, `since`) |
| Find a node | `box-adb -s <target> device find-text '<selector>'` | `box_ui_find` (`query`) |
| Find and tap a node's center | `box-adb -s <target> device tap-text '<selector>'` | `box_ui_act` (selector, action `tap`) or `box_ui_tap` |
| Run an action on a node | `box-adb -s <target> device act-text '<selector>' <action> [text]` | `box_ui_act` (`action`, `duration_ms`, `expect`, …) |
| Tap / swipe / long-press / key / type | `tap`, `swipe`, `long-press`, `key`, `type` | `box_ui_tap`, `box_swipe`, `box_long_press`, `box_key`, `box_text` |
| Screenshot | `box-adb -s <target> device screenshot [path] [max_size]` | `box_screenshot` |
| Screen on/off/wake | `box-adb -s <target> device screen <on\|off\|wake>` | `box_screen` |
| Inspect the daemon mirror/cache | `box-adb -s <target> device ui-mirror [status\|invalidate]` | — |

MCP snapshot + delta example:

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5","delta":true,"since":1}}}' \
  | box-adb mcp
```

**What it is for:** one UI data source for humans typing commands, CI scripts and AI agents — no duplicated logic per front end.

---

### 2.10. Compatibility, stability and easy setup

- **No root, no APK install:** the BoxLens agent is pushed and started automatically when you run `box-adb device ...`, choosing the right library for ARM64 phones or x86_64 emulators.
- **Backward compatible:** legacy snapshots (P5UI v1) still decode; a new agent hands off the `UiAutomation` slot from older agents.
- **One-command upgrades:** `box-adb device upgrade-agent <target>`; rollback with `box-adb device upgrade-agent <target> --rollback`.
- **Fallback:** without an agent, `dump-ui` / `find-text` fall back to `uiautomator dump` over ADB (slower, still works).
- **Runs on Android 12–15**, including Pixel 5 (Android 14), Galaxy Z Fold 3 (Android 15) and the Android Emulator API 31 x86_64.

---

## 3. Five-minute walkthrough

### Step 1 — See what is on screen
```sh
box-adb -s pixel5 device dump-ui --refresh
```

### Step 2 — Open Settings and find the search box
```sh
box-adb -s pixel5 device launch com.android.settings
sleep 2
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
```

### Step 3 — Type into the focused field and read the result
```sh
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device dump-ui --refresh | grep -i wifi
```

### Step 4 — Verify a screen change with a single MCP call
```json
{ "name": "box_ui_act", "arguments": { "serial": "pixel5", "text_contains": "Wi-Fi", "action": "tap", "expect": "package_change" } }
```

### Step 5 — Clean up
```sh
box-adb -s pixel5 device force-stop com.android.settings
box-adb -s pixel5 device key 3
```

### Keyguard/PIN example
```sh
# Wake and swipe up to show the PIN keypad
box-adb -s pixel5 device screen wake
box-adb -s pixel5 device swipe 540 1800 540 500 300

# Read the bouncer: "Enter your PIN", pinEntry text="<password>", keypad key0..key9
box-adb -s pixel5 device dump-ui --refresh

# Tap keypad keys (for example key8 six times)
box-adb -s pixel5 device act-text 'id_suffix=:id/key8' click

# Or verify the whole keyguard/PIN flow automatically (PIN passed with --pin)
scripts/check-keyguard.py --serial 08101FDD4000BP --pin <PIN>
```

---

## 4. Limits & practical notes

| Item | Limit / behavior |
| :--- | :--- |
| Windows per snapshot | Up to 32 |
| Nodes per snapshot | Up to 400 |
| Nodes listed in `dump-ui` | `clickable`, non-empty `text`, non-empty `desc`, `scrollable`, `editable`, `checkable` |
| Nodes in MCP `box_ui_snapshot` | Nodes with `clickable` or non-empty `text`/`desc` |
| Password fields | `text="<password>"` in `dump-ui` / MCP snapshots; the mirror redacts before writing |
| Selector | No exact `id=` clause — use `id_suffix=` / `id_contains=`; join clauses with `;` |
| Requirements | Android 9+ (agent min-api 28), USB debugging enabled, running ADB server |
| `UiAutomation` slot | Only one process holds it per user; the agent hands off from older agents and reports a clear error while retrying every 2 s |
| `ui-mirror` | Daemon fast path only: requires `eval "$(box-adb init zsh)"` |
| `screen on` while sleeping | May stay OFF; use `box-adb device screen wake` to wake |

---

## 5. Verification results (2026-12-25, Pixel 5 Android 14, agent `e763c3451f7d8e2760e7015b`)

| Check | Result |
| :--- | :--- |
| Keyguard/PIN (`scripts/check-keyguard.py --pin ...`) | **4/4 PASS** — bouncer dump, redaction on partial PIN, unlock via keypad, unlock via keycode |
| Parity (`scripts/check-device-parity.py`) | **5/5 PASS** — clipboard, tap, swipe, type, act-text |
| UI matrix (`scripts/ui-matrix.py`) | **7/7 PASS** — classic-app, webview, ime, dialog, permission-dialog, rotation, multi-window |
| MCP | **31 tools**; `box_ui_snapshot` returns `transport: "boxlens"` |
| Daemon UI mirror | 63 → 119 → 63 nodes, `source=full/full/delta` |
| Screenshot | full `1080x2340` (202,053 bytes) + warm 720p `332x720` (33,476 bytes) |
| Video NDK | `576x1280`, 50 frames / 4 s, `12.3 fps` (`13.1` by PTS) |
| Local build | `dist/box-adb-0.2.1-macos-x86_64.tar.gz` sha256 `4511d651166b558175335fad44b6366b134af8570ae847e5422289037600ea15` |

---

## 6. Related docs
- [`USAGE.md`](USAGE.md) — every `box-adb`, `box-mirror`, MCP command, record/replay, troubleshooting
- [`CLI_MATRIX.md`](CLI_MATRIX.md) — `adb` / `scrcpy` / `box-adb` comparison
- [`MCP_TOOLS.md`](MCP_TOOLS.md) — all 31 MCP tools
- [`FEATURES.md`](FEATURES.md) — feature checklist
- [`CHANGELOG.md`](CHANGELOG.md) — release history
