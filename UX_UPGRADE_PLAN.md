# UX Upgrade Plan — Agent Fast Path

Mục tiêu phiên: **UX nhanh hơn 100x** cho người dùng thật của box-adb (AI agent điều khiển
điện thoại qua MCP + CLI), **tận dụng danh sách tính năng cũ** (30 MCP tool, CLI matrix
adb/scrcpy, roadmap scrcpy) và **không phá vỡ thiết kế** (additive, giữ nguyên mọi tên tool,
schema, binary và hành vi cũ).

## 1. Cách hiểu mục tiêu (đo được, không phải khẩu hiệu)

"UX" ở đây là **chi phí mà agent phải trả cho mỗi bước tương tác**:
- **M1 Round trips** — số lần gọi MCP / lệnh CLI cho một workflow chuẩn.
- **M2 Payload** — số byte JSON trả về cho agent (≈ token ≈ thời gian suy luận).
- **M3 Xử lý** — thời gian CPU phía host cho mỗi lần gọi (đo bằng test).
- **M4 Tương thích** — 0 thay đổi phá vỡ tool/cũ; test cũ vẫn xanh.
- **M5 Tận dụng tính năng cũ** + **M6 Công sức/rủi ro** (implementation size).

Điểm tổng (thang 100):
`35% Speed gain · 25% Measurability · 20% Compatibility · 10% Effort/risk · 10% Feature leverage`

Mục tiêu 100x được hiểu là **giảm chi phí M1×M2 cho workflow lặp lại** (agent loop), không
phải một phép đo duy nhất. Báo cáo sẽ nêu từng số đo trước/sau, không làm tròn lên thành 100x
nếu số đo không đạt.

## 2. Baseline đo được (device-free, hôm nay)

Fixture: 140 node sau khi `snapshot_nodes()` lọc (id/text/desc/clickable/center thực tế),
mô phỏng màn hình feed Android; đo bằng script JSON thuần (byte UTF-8).

| Dạng trả về | Byte | So với hiện tại |
| :--- | ---: | ---: |
| `box_ui_snapshot` hiện tại (pretty JSON) | 27,408 | 1.0× |
| Cùng dữ liệu, compact JSON | 16,888 | 1.62× |
| Compact tuple `[id,text,desc,clickable,cx,cy]` | 6,086 | 4.50× |
| `{"unchanged":true,"hash":...}` | 87 | 315× |
| Delta 2 node thay đổi | 136 | 201× |

Workflow chuẩn 10 lệnh (5 snapshot + 2 find + 3 action): **137,506 B** hiện tại.
Với compact + unchanged: ~6,710 B (**20.5×**). Đây là lý do các proposal cần vượt qua
"compact JSON" thuần nếu muốn đạt 100x.

Baseline test: `cargo test --workspace --locked` → exit 0, **104 passed, 13 ignored** (2026-12-22).

## 3. Quy trình: 4 agent → 8 proposal → chấm điểm → chọn 1

Bốn agent chạy song song với bốn lăng kính (round-trip elimination, payload compression,
latency/state reuse, CLI/feature integration), mỗi agent 2 proposal. Mọi proposal được chấm
cùng một rubric ở mục 1; quyết định ghi lại ở mục 5 kèm lý do.

## 4. Danh sách proposal (8)

Ký hiệu: `S` Speed gain · `M` Measurability · `C` Compatibility · `E` Effort/risk · `L` Feature leverage (0-5).

### P3 - lean_ui: node rows gọn, MCP JSON compact, tap theo handle (agent: payload compression)
- **Ý tưởng:** bỏ key/whitespace lặp trong response UI; `format:"array"` trả `fields` + row `[id,text,desc,clickable,x,y]`; `box_ui_tap {node:N}` dùng lại snapshot vừa xem thay vì tìm lại trên máy; JSON-RPC dùng compact thay pretty (env `BOX_MCP_PRETTY_JSON=1` để quay lại).
- **Tận dụng:** `snapshot_nodes()` filter/thứ tự, `UiNodeBin`, `Rect::center/jittered_point`, `TAP_SEED`, `with_cached_remote*`, mock frame tests.
- **Đo được:** fixture 40 node; đếm byte từng format; test round-trip rows ↔ object; mock đếm frame khi `box_ui_tap {node:1}` (chỉ `InjectTouchFast`, không `FindUiNode`).
- **Điểm:** S4 M5 C4 E4 L4 → **85/100**. Giảm >60% token mọi response UI + bỏ 1 round trip mỗi tap; rủi ro chính là handle cũ trỏ sai node (cache thay mỗi snapshot + lỗi chỉ báo re-snapshot).

### P4 - snapshot_delta: prefix/suffix delta + unchanged short-circuit (agent: payload compression)
- **Ý tưởng:** snapshot lặp lại sau tap/scroll chỉ gửi phần giữa thay đổi, hoặc marker `{"unchanged":true,...}` ~140 B; `seq`/`since`; mismatch thì trả full.
- **Tận dụng:** `GetUiSnapshot`/`decode_ui_snapshot`, cache on-device `sCachedUiBin`/`sUiBinDirty` (Server.java:1012-1014, đã xác minh), `UiNodeBin: PartialEq`, `with_cached_remote_with_serial`.
- **Đo được:** chuỗi fixture 7 snapshot (đổi 1 node, lặp, thêm node đầu, 5 center, scroll); mock agent replay; tổng byte + reconstruct == ground truth; `since` sai trả full.
- **Điểm:** S4 M5 C5 E4 L5 → **91/100**. Opt-in hoàn toàn, mặc định không đổi; 95% byte trên chuỗi lặp; worst case scroll = 0% (không hồi quy).

### P5 - Warm Target Directory (agent: latency/state reuse)
- **Ý tưởng:** cache danh sách thiết bị + alias trong RAM (TTL 2 s, làm mới khi lỗi) thay vì `host:devices-l` + đọc `devices.conf` mỗi lần gọi tool; daemon dùng chung cơ chế.
- **Tận dụng:** `resolve_target`, `parse_devices_l`, `load_aliases_checked`, `watch_devices`, `DaemonState.devices_cache`, 19 call-site `pick_serial`.
- **Đo được:** mock ADB đếm `discovery_count` + delay 2 ms: 50 lần resolve, 50 request + 50 đọc file → 1 + 1; ~102 ms → ~2.5 ms.
- **Điểm:** S3 M5 C5 E4 L4 → **82/100**. RTT thật trên loopback chỉ 0.1-0.5 ms nên lợi ích tuyệt đối nhỏ; rủi ro stale sau replug được chặn bằng TTL + retry.

### P6 - One Exchange Per Tool Call (agent: latency/state reuse)
- **Ý tưởng:** gộp nhiều lệnh shell vào một lượt ghi/đọc trên socket agent (`exec_shell_many`), bỏ 2 phiên ADB cho `screen_size`, memo `physical_display_id`, gộp lock trong `box_ui_tap`.
- **Tận dụng:** `ControlMsg::ExecShell`, `send_pipelined`/`flush`, `with_cached_remote`, `checked_shell`, `screen_size`, `physical_display_id`, mock device.
- **Đo được:** mock đếm frame + timestamp: `box_device_status` 4 RTT → 1; gauge 10 lần gọi: 40 frame/~40 ms → 10 frame/~10 ms; `screen_size` 2 session → 1; display-id 2 dump → 1.
- **Điểm:** S4 M4 C5 E3 L4 → **82/100**. Lợi ích thật (1-6 ms/lần) nhưng vẫn là mili-giây, không phải bậc 100x về token.

## 5. Chấm điểm & quyết định

Bảng điểm cuối (0-5 mỗi tiêu chí, trọng số 35/25/20/10/10 → thang 100):

| Hạng | # | Proposal | S | M | C | E | L | Tổng |
| ---: | :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| **1** | **P1** | **`box_ui_act` - find, act, wait, verify, diff trong 1 call** | **5** | **5** | **5** | **3** | **5** | **96** |
| 2 | P4 | `snapshot_delta` - prefix/suffix + unchanged | 4 | 5 | 5 | 4 | 5 | 91 |
| 3 | P3 | `lean_ui` - row gọn, JSON compact, tap handle | 4 | 5 | 4 | 4 | 4 | 85 |
| 4 | P5 | Warm target directory | 3 | 5 | 5 | 4 | 4 | 82 |
| 4 | P6 | One exchange per tool call | 4 | 4 | 5 | 3 | 4 | 82 |
| 6 | P7 | `features` capability map | 3 | 5 | 4 | 4 | 5 | 80 |
| 6 | P2 | `box_actions` - action script | 4 | 4 | 5 | 2 | 4 | 80 |
| 8 | P8 | `box_batch` / `box-adb script` | 4 | 4 | 4 | 3 | 4 | 78 |

**Quyết định: chọn P1 - `box_ui_act`.**

Lý do:
- Điểm cao nhất; tấn công cả hai trục UX cùng lúc: **4 MCP call → 1** và **payload −95%** (chỉ trả delta thay vì 2 cây UI đầy đủ).
- Tận dụng 5 tính năng cũ (snapshot, find, tap, long-press, selector, session pool) mà **không đổi tool/schema/hành vi nào đang có** - thêm tool mới, tách helper khỏi `box_ui_tap` nhưng giữ nguyên hành vi tap.
- Sửa đúng lỗi UX phổ biến nhất của agent: tap xong snapshot ngay khi UI chưa đổi → kết luận sai / tap đúp. Có `expect` + `verified` thay vì mù thời gian.
- P4 là á quân; phần thắng của nó (payload) được P1 hưởng một phần qua `node_delta`, nhưng P4 không giảm được round trip. P3/P5/P6/P7/P2/P8 thua vì lợi ích mili-giây, tăng bề mặt tool, hoặc không đo được trên host không có thiết bị.
- E=3 của P1 là rủi ro thật (poll predicate, lock scope, stale cache); kế hoạch xử lý ở mục 6.

## 6. Thiết kế phương án thắng

**`box_ui_act`** - tool MCP thứ 31, hoàn toàn additive (`crates/box-device-mcp/src/tools/ui.rs`,
`src/delta.rs`, `src/tool_definitions.rs`, `tools/mod.rs`).

Một call làm trọn chuỗi mà agent phải tự nối trước đây:

1. **1 snapshot** làm baseline (không gọi thêm `find_ui_node`/`get_ui_tree`: node được tìm ngay
   trong cây vừa nhận, hoặc dùng `x,y` nếu có).
2. **Hành động**: `tap` (`tap_fast`) hoặc `long_press` (`timed_swipe`), hoặc `wait` (không tác động).
3. **Poll có kiểm soát**: kiểm tra ngay sau hành động (không sleep trước), `refresh=true` ở lần
   đầu và mỗi 3 lần; dừng khi predicate `expect` đúng hoặc hết `timeout_ms` (mặc định 1500).
4. **Trả delta gọn** thay vì 2 cây đầy đủ: `{action, target, expect, verified, polls, elapsed_ms,
   active_package, delta}`; `delta` = `{counts, added, removed, moved}`, mỗi list cap 8, identity
   theo `(id,text,desc)`, bỏ field rỗng. `include_snapshot=true` mới trả cây đầy đủ.

`expect`: `change` (cây đổi) · `gone` (target/text biến mất) · `appeared` (text/selector xuất
hiện) · `package_change`. Khi fast path chết, một đường ADB one-shot (dump → act → dump) giữ
tính năng cho máy không có agent, có `transport:"adb"`.

Không đổi tool/schema/hành vi cũ. `box_ui_tap` vẫn y nguyên hành vi (chỉ tách helper `selector`).
Gương CLI `box-adb device act` **không** nằm trong lượt này: lõi poll sống trong crate MCP, CLI
đã có `find-text` + `tap`, và nhân đôi vòng poll sang crate khác là rủi ro không đo được trên host
này - ghi lại như follow-up.

## 7. Bằng chứng benchmark trước/sau

Chạy trên mock ADB + mock agent có script đổi cây UI ngay sau tap (không cần thiết bị), fixture
sinh tự động, mỗi reply trễ 5 ms. Lệnh:
`cargo test -p box-mcp --lib -- --nocapture t16_`

| Cây | Sequence thủ công (snapshot→find→tap→snapshot) | `box_ui_act` | Payload |
| :--- | :--- | :--- | ---: |
| 41 node | 4 call · 6 frame · **17,140 B** · 33.6 ms | 1 call · 5 frame · **1,231 B** · 27.1 ms | **13.9×** |
| 121 node | 4 call · 6 frame · **50,068 B** · 33.7 ms | 1 call · 5 frame · **1,231 B** · 30.2 ms | **40.7×** |
| 301 node | 4 call · 6 frame · **126,499 B** · 36.3 ms | 1 call · 5 frame · **1,231 B** · 31.5 ms | **102.8×** |

- **Call 4 → 1** (−75%) và **frame thiết bị 6 → 5** ở mọi kích thước cây; reply của `act` có kích
  thước **hằng số** (chỉ delta), nên tỉ lệ tăng tuyến tính theo số node. Ở 301 node, **100× là
  số đo thật (102.8×)**, không còn là ngoại suy.
- Payload baseline ~414 B/node (pretty JSON của `snapshot_nodes`); con số này khớp probe độc lập
  ở mục 2 (27.4 KB cho 140 node).
- Thời gian xử lý host không tăng dù có thêm vòng poll (27-31 ms vs 33-36 ms): poll đầu tiên chạy
  ngay, không sleep.

### 7.1 Follow-up P4 đo được: repeat-snapshot short-circuit

`box_ui_snapshot` nhận `delta:true` + `since:<seq>`: trả `{unchanged:true}` hoặc phần giữa thay
đổi kèm `{prefix,suffix,old_count,new_count}`. Đo trên cây **300 node** (`snapshot_delta_benchmark_measures_the_repeat_short_circuit`):

| Trường hợp | Byte | So với full |
| :--- | ---: | ---: |
| Full snapshot | 27,892 | 1.0× |
| Không đổi (unchanged) | **129** | **216×** |
| Đổi 1 node | **269** | **104×** |

Hai con số 100× và 216× là kết quả đo trực tiếp, không ngoại suy.

**Kiểm chứng hồi quy (2026-12-22):**
- `cargo test --workspace --locked` → exit 0, **113 passed, 13 ignored** (baseline 104; +9 test mới).
- `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
- `cargo test --workspace --all-features` → exit 0.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` → exit 0.
- `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` → exit 0.

Test mới: `delta_summarizes_added_removed_moved_and_caps_lists`,
`delta_changed_ignores_invisible_nodes`, `t16_01_act_taps_waits_and_returns_only_a_delta`,
`t16_02_act_times_out_without_change_and_can_include_the_tree`,
`t16_03_act_beats_the_manual_sequence_on_calls_frames_and_bytes`,
`t16_04_act_is_routed_and_validated_through_jsonrpc`,
`snapshot_delta_round_trips_prefix_and_suffix`,
`snapshot_reply_returns_unchanged_then_only_the_changed_middle`,
`snapshot_delta_benchmark_measures_the_repeat_short_circuit`.

**Follow-up:** P3 (`lean_ui`, hạng 3) là phần còn lại - row gọn/JSON compact cho các tool không
thuộc UI. P4 đã được triển khai ở mục 7.1 vì nó là cách đo trực tiếp mục tiêu 100× cho snapshot
lặp lại, và nó opt-in nên không đổi hành vi mặc định.
