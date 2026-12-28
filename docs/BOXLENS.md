# BoxLens UI: Introduction & Features

**English** · [Tiếng Việt](vi/BOXLENS.vi.md)

> **BoxLens UI** turns the Android screen into a structured, multi-window UI tree with full node attributes so scripts and AI agents can inspect state, match elements semantically, act, and verify the result.
>
> BoxLens is box-adb's own binary UI protocol, separate from Android's `uiautomator` and `uiautomator2`.

Related docs:
- [`USAGE.md`](USAGE.md): complete guide for `box-adb`, `box-mirror`, and MCP
- [`CLI_MATRIX.md`](CLI_MATRIX.md): `adb` / `scrcpy` / `box-adb` comparison
- [`MCP_TOOLS.md`](MCP_TOOLS.md): all 31 MCP tools
- [`FEATURES.md`](FEATURES.md): feature checklist & status

---

## 1. What is BoxLens UI?

BoxLens UI exposes the live Android screen through the on-device Rust agent (`box-agent`):

- **Full multi-window visibility**: Captures the foreground app alongside the status bar, navigation bar, IME keyboard, dialogs, notifications, and lock screen in one read.
- **Rich node metadata**: Reports center coordinates, bounds, resource `id`, `text`, `desc`, `class`, `enabled`, `scrollable`, `checked`, `editable`, `password`, supported `actions`, and hierarchy `path`.
- **Semantic matching**: `find-text` / `box_ui_find` search by text, description, resource ID, class, or state without relying on fixed coordinates.
- **Direct node actions**: `click`, `long-click`, `set-text`, `scroll`, `expand`/`collapse`, `check`/`uncheck`, `focus`, `copy`/`paste`/`cut` run directly on the matched node.
- **Built-in verification**: `box_ui_act` waits for UI changes (`change`, `gone`, `appeared`, `package_change`) before returning.
- **Cached delta transport**: Snapshots are cached and transmitted as slice deltas (`UiDelta`), keeping repeated polls fast.
- **Password & PIN redaction**: Password fields always return `<password>`, and keyguard PIN entries are never exposed in logs, shared memory, or MCP responses.
- **Consistent across front ends**: Shared by the `box-adb device` CLI, resident daemon, MCP server, and host UI mirror.

### Core workflow

| Stage | Capability |
| :--- | :--- |
| **See** | Read a multi-window UI tree with each node's bounds, window ID, and interaction flags. |
| **Find** | Match nodes by plain text or composite selectors (`text_contains`, `id_suffix`, `editable=true`, `clickable=true`). |
| **Act** | Tap, long-press, enter text, scroll, or toggle controls, then verify the UI transition. |

---

## 2. Detailed Features

### 2.1. Multi-window screen capture

BoxLens returns **every visible window** with its metadata:

- Window types: `application`, `input_method` (keyboard), `system` (status bar, nav bar, notification shade, keyguard, system dialogs), `accessibility_overlay`, `other`.
- Attributes: `id`, `layer`, `active`, `focused`, `bounds=[left, top, right, bottom]`, `title`.

Running `box-adb -s pixel5 device dump-ui --refresh` on the Home screen outputs:

```text
window id=19391 type=system layer=1 active=false focused=false bounds=[0, 0, 1080, 136] title=""
window id=19473 type=application layer=0 active=true focused=true bounds=[0, 0, 1080, 2340] title="Home"
clickable=false center=(216, 71) id=com.android.systemui:id/clock desc="2:01\u{202f}AM" text="2:01\u{202f}" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["select"] window=19391 path=0/2/0/0/0/0/0/0
clickable=true center=(943, 1901) id= desc="Chrome" text="Chrome" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["click", "long_click", "select", "focus"] window=19473 path=0/0/0/0/0/4/0/3
```

Node fields:

| Field | Description |
| :--- | :--- |
| `center=(x, y)`, `bounds=[l, t, r, b]` | Tap target center and screen bounds in physical pixels |
| `id` | Android resource ID |
| `desc`, `text` | Content description and visible label |
| `class` | Android view class (`TextView`, `EditText`, `WebView`, `Button`, ...) |
| `enabled`, `scrollable`, `checked`, `editable`, `hint` | Current node state and input hint |
| `actions` | Supported accessibility actions (`click`, `long_click`, `set_text`, `scroll_forward`, `check`, `focus`, ...) |
| `window`, `path` | Owning window ID and position in the tree (`0/0/0/...`) |

---

### 2.2. Plain-language and composite selectors

`find-text` / `tap-text` / `act-text` (and MCP `box_ui_find` / `box_ui_tap` / `box_ui_act`) accept:

- **Plain text**: case-insensitive substring search across `text`, `desc`, and `id` (e.g. `box-adb -s pixel5 device find-text "Settings"`).
- **Composite selectors**: clauses joined with `;` (all clauses must match):

| Clause | Meaning |
| :--- | :--- |
| `id_suffix=<v>` | Resource ID ends with `<v>` |
| `id_contains=<v>` | Resource ID contains `<v>` |
| `text=<v>` | Exact `text` match |
| `text_contains=<v>` | `text` contains `<v>` (case-insensitive) |
| `desc_contains=<v>` | Content description contains `<v>` |
| `class_contains=<v>` | Class contains `<v>` (e.g. `EditText`, `Button`, `android.webkit.WebView`) |
| `enabled=true\|false` | Enabled state |
| `clickable=true\|false` | Clickable flag |
| `scrollable=true\|false` | Scrollable flag |
| `checked=true\|false` | Checked state |
| `editable=true\|false` | Editable flag |
| `password=true\|false` | Password field flag |

Examples:

```sh
# Find the Settings search box
box-adb -s pixel5 device find-text 'id_contains=search_action_bar'

# Find an editable field
box-adb -s pixel5 device find-text 'editable=true'

# Find a clickable Allow button
box-adb -s pixel5 device find-text 'clickable=true;text_contains=Allow'

# Find and tap the center of a node in one command
box-adb -s pixel5 device tap-text 'text_contains=Chrome'

# Find a node and perform an action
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

**Note:** There is no exact `id=` clause; use `id_suffix=` or `id_contains=`. Unrecognized clauses never match (`ok=false node=-`).

---

### 2.3. Hierarchical pruning & safety bounds

- Every node carries a tree `path` (e.g. `0/0/0/0/0/4/0/3`) showing parent/child hierarchy and owning window.
- Only relevant nodes are returned: `clickable`, non-empty `text`, non-empty `desc`, `scrollable`, `editable`, or `checkable`. Purely decorative containers are pruned to keep payloads compact.
- Safety caps: up to **32 windows** and **400 nodes** per snapshot so complex WebViews, games, or long lists remain responsive.
- `center` and `bounds` use physical display pixels and update on rotation.

---

### 2.4. Cache, deltas, and the host UI mirror

BoxLens avoids walking unchanged screens repeatedly:

- **On-device cache**: Unchanged screens return the cached snapshot immediately. Window changes invalidate the cache automatically; rapid content updates are bounded by a 1-second TTL and deltas.
- **`dump-ui --refresh`**: Bypasses the cache for a fresh accessibility walk.
- **Slice deltas**: Only the modified middle of the node list is transferred with `seq` and `base_seq`. If `base_seq` is stale, a full snapshot is sent instead.
- **Host UI mirror (daemon)**: The host daemon keeps one shared-memory UI mirror per device for fast local reads.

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

Returns `{seq, active_package, activity, transport, refresh_applied, windows, nodes}`.

Follow up with a delta request:

```json
{ "name": "box_ui_snapshot", "arguments": { "serial": "pixel5", "delta": true, "since": 1 } }
```

- Unchanged screen: `{ "unchanged": true, "node_count": 63, "base_seq": 1 }`.
- Changed screen: `delta: {prefix, suffix, old_count, new_count}` plus `nodes` for the changed middle only; reconstruct as `base[..prefix] + nodes + base[old_count-suffix..]`.
- Stale `since`: full list with `since_mismatch: true`.

---

### 2.5. Privacy: password & PIN redaction

- Password nodes always print `text="<password>"` in `dump-ui` and hide hints.
- MCP snapshots also redact password fields to `<password>`.
- The host UI mirror redacts passwords before writing to `0600` shared memory (protected with CRC32).
- While typing a partial PIN on the keyguard: `dump-ui` shows `<password>`, `find-text text_contains=<digits>` does not match, and Android's PIN field exposes only masked dots (e.g. `••8`).
- `find-text password=true` locates password fields without exposing their values.

---

### 2.6. Performance vs `uiautomator`

Android's `uiautomator dump` spawns a process, serializes XML, and reads it back (typically ~2 seconds). BoxLens runs in-process inside `box-agent`. Measured on Pixel 5 (2026-12-25, `scripts/bench-agent.sh`):

| Operation | Median | Min - Max |
| :--- | ---: | ---: |
| Baseline RPC (`ui-mirror status`) | 0.73 ms | 0.66 - 1.19 ms |
| Full tree read (`dump-ui --refresh`) | 31.36 ms | 28.58 - 33.36 ms |
| Cached read (`dump-ui`) | 6.48 ms | 6.06 - 7.72 ms |
| Early-exit find (`find-text clickable=true`) | 26.68 ms | 16.40 - 43.22 ms |
| Deep text find | 22.07 ms | 17.62 - 36.24 ms |
| Missing-node find (worst case) | 22.75 ms | 15.19 - 35.93 ms |

In [`BENCHMARK.md`](BENCHMARK.md), a cached UI tree snapshot measured `3.82 ms` vs `2,418.38 ms` for `uiautomator` on Galaxy Z Fold 3 (~633x faster).

---

### 2.7. One-call action with verification (`box_ui_act`)

`box_ui_act` combines find, act, wait, and diff reporting into one MCP tool call:

| Option | Meaning |
| :--- | :--- |
| selector (`id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled`) or `x`+`y` | Target node or direct coordinates |
| `action`: `tap` \| `long_press` \| `wait` | Action to perform (default `tap`) |
| `duration_ms` | Hold duration for `long_press` (default 600 ms) |
| `expect`: `change` \| `gone` \| `appeared` \| `package_change` | Condition to poll after acting (default `change`) |
| `expect_text` | Text expected to appear or disappear |
| `timeout_ms`, `poll_ms` | Maximum wait (default 1500 ms) and poll interval (default 100 ms) |
| `retries` | Re-read UI tree (`refresh=true`) and re-act on failure (`0..=5`, default `0`) |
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

The response includes `action`, `expect`, `verified`, `polls`, `attempts`, `elapsed_ms`, `active_package`, `delta` (added/removed/changed nodes), `target`, and `poll_error` when polling fails.

---

### 2.8. Verified Android UI scenarios

| Screen type | Result |
| :--- | :--- |
| Standard app (Settings) | Tree read; nodes found and acted on |
| WebView (`com.android.htmlviewer` + `android.webkit.WebView`) | WebView node found and tapped |
| Keyboard (IME) | `input_method` window visible alongside the app |
| Dialog / share sheet | System dialog read |
| Permission dialog | `permissioncontroller` grant dialog read |
| Rotation | Bounds/center follow the new dimensions (e.g. `app=2204x1080`) |
| Multi-window / freeform | Multiple application windows at once (`app_heights=[1080, 2340]`) |
| PIN-secured keyguard | Bouncer dump `"Enter your PIN"`, `pinEntry` `<password>`, full keypad `key0`..`key9`; unlock via keypad or keycode |

### 2.9. CLI, daemon, and MCP parity

| Action | CLI | MCP |
| :--- | :--- | :--- |
| Read the full UI tree | `box-adb -s <target> device dump-ui [--refresh]` | `box_ui_snapshot` (`refresh`, `delta`, `since`) |
| Find a node | `box-adb -s <target> device find-text '<selector>'` | `box_ui_find` (`query`) |
| Scroll until a node appears | `box-adb -s <target> device scroll-to-find '<selector>' [--max-swipes N]` | `box_swipe` + `box_ui_find` |
| Find and tap a node's center | `box-adb -s <target> device tap-text '<selector>'` | `box_ui_act` (selector, action `tap`) or `box_ui_tap` |
| Run an action on a node | `box-adb -s <target> device act-text '<selector>' <action> [text]` | `box_ui_act` (`action`, `duration_ms`, `expect`, ...) |
| Tap / swipe / long-press / key / type | `tap`, `swipe`, `long-press`, `key`, `type` | `box_ui_tap`, `box_swipe`, `box_long_press`, `box_key`, `box_text` |
| Screenshot | `box-adb -s <target> device screenshot [path] [max_size]` | `box_screenshot` |
| Screen on/off/wake | `box-adb -s <target> device screen <on\|off\|wake>` | `box_screen` |
| Inspect the daemon mirror/cache | `box-adb -s <target> device ui-mirror [status\|invalidate]` | - |

MCP snapshot + delta example:

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5","delta":true,"since":1}}}' \
  | box-adb mcp
```

---

### 2.10. Compatibility & deployment

- **No root, no APK install**: The BoxLens agent is pushed and started automatically on first `box-adb device ...` call, selecting ARM64 or x86_64 automatically.
- **Backward compatible**: Legacy P5UI v1 payloads still decode; new agents hand off the `UiAutomation` slot from older agents.
- **One-command upgrades**: `box-adb device upgrade-agent <target>`, or `box-adb device upgrade-agent <target> --rollback`.
- **Fallback**: Without an agent, `dump-ui` and `find-text` fall back to `uiautomator dump` over ADB.
- **Supported Android versions**: Tested on Android 12-15 (Pixel 5 Android 14, Galaxy Z Fold 3 Android 15, Android Emulator API 31 x86_64); agent `min-api` is Android 9 (API 28).

---

## 3. 5-Minute Walkthrough

### Step 1: Inspect the current screen
```sh
box-adb -s pixel5 device dump-ui --refresh
```

### Step 2: Open Settings and focus the search bar
```sh
box-adb -s pixel5 device launch com.android.settings
sleep 2
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
```

### Step 3: Enter text and verify the result
```sh
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device dump-ui --refresh | grep -i wifi
```

### Step 4: Verify a screen transition with one MCP call
```json
{ "name": "box_ui_act", "arguments": { "serial": "pixel5", "text_contains": "Wi-Fi", "action": "tap", "expect": "package_change" } }
```

### Step 5: Clean up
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

## 4. Limits & Practical Notes

| Item | Limit / behavior |
| :--- | :--- |
| Windows per snapshot | Up to 32 |
| Nodes per snapshot | Up to 400 |
| Nodes listed in `dump-ui` | `clickable`, non-empty `text`, non-empty `desc`, `scrollable`, `editable`, `checkable` |
| Nodes in MCP `box_ui_snapshot` | Nodes with `clickable` or non-empty `text`/`desc` |
| Password fields | `text="<password>"` in `dump-ui` / MCP snapshots; the mirror redacts before writing |
| Selector | No exact `id=` clause: use `id_suffix=` / `id_contains=`; join clauses with `;` |
| Requirements | Android 9+ (agent min-api 28), USB debugging enabled, running ADB server |
| `UiAutomation` slot | Only one process holds it per user; the agent hands off from older agents and reports a clear error while retrying every 2 s |
| `ui-mirror` | Daemon fast path only: requires `eval "$(box-adb init zsh)"` |
| `screen on` while sleeping | May stay OFF; use `box-adb device screen wake` to wake |

---

## 5. Verification Results (2026-12-25, Pixel 5 Android 14)

| Check | Result |
| :--- | :--- |
| Keyguard/PIN (`scripts/check-keyguard.py --pin ...`) | **4/4 PASS**: bouncer dump, redaction on partial PIN, unlock via keypad, unlock via keycode |
| Parity (`scripts/check-device-parity.py`) | **5/5 PASS**: clipboard, tap, swipe, type, act-text |
| UI matrix (`scripts/ui-matrix.py`) | **7/7 PASS**: classic-app, webview, ime, dialog, permission-dialog, rotation, multi-window |
| MCP | **31 tools**; `box_ui_snapshot` returns `transport: "boxlens"` |
| Daemon UI mirror | 63 -> 119 -> 63 nodes, `source=full/full/delta` |
| Screenshot | full `1080x2340` (202,053 bytes) + warm 720p `332x720` (33,476 bytes) |
| Video NDK | `576x1280`, 50 frames / 4 s, `12.3 fps` (`13.1` by PTS) |

---

## 6. Related Docs
- [`USAGE.md`](USAGE.md): every `box-adb`, `box-mirror`, MCP command, record/replay, troubleshooting
- [`CLI_MATRIX.md`](CLI_MATRIX.md): `adb` / `scrcpy` / `box-adb` comparison
- [`MCP_TOOLS.md`](MCP_TOOLS.md): all 31 MCP tools
- [`FEATURES.md`](FEATURES.md): feature checklist
- [`CHANGELOG.md`](CHANGELOG.md): release history
