# BoxLens UI — giới thiệu & tính năng chi tiết

[English](../BOXLENS.md) · **Tiếng Việt**

> **BoxLens UI** là “ống kính” của box-adb nhìn vào màn hình Android: biến mọi thứ đang hiển thị thành một cây giao diện có cấu trúc, nhiều cửa sổ, đầy đủ thuộc tính — để bạn và AI agent đọc trạng thái, tìm nút bằng ngôn ngữ tự nhiên, thao tác theo ngữ nghĩa và xác nhận kết quả.
>
> Thương hiệu: **BizBox BoxLens**. BoxLens là giao thức UI riêng của box-adb, hoàn toàn tách biệt với `uiautomator` / `uiautomator2` của Android.

Tài liệu liên quan:
- [`USAGE.vi.md`](USAGE.vi.md) — hướng dẫn sử dụng đầy đủ `box-adb`, `box-mirror`, MCP
- [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md) — đối chiếu `adb` / `scrcpy` / `box-adb`
- [`../MCP_TOOLS.md`](../MCP_TOOLS.md) — 31 công cụ MCP
- [`FEATURES.vi.md`](FEATURES.vi.md) — bảng tính năng & trạng thái

---

## 1. BoxLens UI là gì?

BoxLens UI là lớp “hiểu màn hình” của box-adb:

- **Một lần đọc, thấy cả màn hình:** không chỉ cửa sổ đang mở, mà cả thanh trạng thái, thanh điều hướng, bàn phím, hộp thoại, thông báo, màn hình khoá — tất cả cửa sổ đang hiển thị cùng lúc.
- **Có tên, có vị trí, có trạng thái:** từng nút/element có toạ độ tâm, khung bao, `id`, chữ, mô tả, class, bật/tắt, cuộn được không, đang check không, nhập được không, có phải field mật khẩu không, các action hỗ trợ, và đường dẫn trong cây.
- **Tìm bằng ngôn ngữ người:** `find-text` / `box_ui_find` tìm theo chữ, mô tả, id, class, trạng thái — không cần biết toạ độ.
- **Thao tác theo ngữ nghĩa:** click, long-click, set-text, scroll, expand/collapse, check/uncheck, focus, copy/paste/cut… ngay trên node vừa tìm được.
- **Xác nhận kết quả:** chờ UI đổi / xuất hiện / biến mất trước khi trả kết quả, thay vì thao tác xong rồi đoán.
- **Nhanh và tiết kiệm:** snapshot được cache, thay đổi được gửi dưới dạng delta; đọc lặp lại gần như tức thì.
- **Riêng tư:** field mật khẩu luôn bị che; PIN/keyguard không bị lộ.
- **Sẵn cho mọi mặt tiền:** CLI `box-adb device`, daemon zero-fork, MCP server cho AI agent, và mirror trên host.

### Ba khả năng cốt lõi

| Khả năng | Bạn làm được gì |
| :--- | :--- |
| **Thấy** | Đọc cây UI đa cửa sổ, biết chính xác từng node nằm đâu, thuộc cửa sổ nào, đang bật/tắt/check/nhập được hay không. |
| **Tìm** | Tìm node bằng text, desc, id, class, hoặc tổ hợp điều kiện (`text_contains`, `id_suffix`, `editable=true`, `clickable=true`, …). |
| **Làm** | Tap, long-press, nhập text, cuộn, chọn checkbox, focus, copy/paste… rồi chờ và xác nhận UI phản hồi. |

---

## 2. Tính năng chi tiết

### 2.1. Nhìn thấy toàn bộ màn hình nhiều cửa sổ

BoxLens trả về **tất cả cửa sổ đang hiển thị** kèm thông tin của từng cửa sổ:

- Loại cửa sổ: `application`, `input_method` (bàn phím), `system` (status bar / nav bar / notification shade / keyguard / dialog hệ thống), `accessibility_overlay`, `other`.
- `id`, `layer`, `active`, `focused`, `bounds=[left, top, right, bottom]`, `title`.

`box-adb -s pixel5 device dump-ui --refresh` trên màn hình Home trả về:

```text
window id=19391 type=system layer=1 active=false focused=false bounds=[0, 0, 1080, 136] title=""
window id=19473 type=application layer=0 active=true focused=true bounds=[0, 0, 1080, 2340] title="Home"
clickable=false center=(216, 71) id=com.android.systemui:id/clock desc="2:01\u{202f}AM" text="2:01\u{202f}" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["select"] window=19391 path=0/2/0/0/0/0/0/0
clickable=true center=(943, 1901) id= desc="Chrome" text="Chrome" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["click", "long_click", "select", "focus"] window=19473 path=0/0/0/0/0/4/0/3
```

Mỗi node cho biết:

| Thông tin | Qua đó bạn biết được |
| :--- | :--- |
| `center=(x, y)`, `bounds=[l, t, r, b]` | Chạm đúng vào đâu, phạm vi chiếm màn hình |
| `id` | Nút/element là gì (resource id Android) |
| `desc`, `text` | Người dùng đang thấy gì, chữ trên nút |
| `class` | Loại thành phần (`TextView`, `EditText`, `WebView`, `Button`, …) |
| `enabled`, `scrollable`, `checked`, `editable`, `hint` | Trạng thái tương tác của node |
| `actions` | Node hỗ trợ thao tác gì (`click`, `long_click`, `set_text`, `scroll_forward`, `check`, `focus`, …) |
| `window`, `path` | Thuộc cửa sổ nào, vị trí trong cây phân cấp (`0/0/0/...`) |

**Dùng để làm gì:** biết chắc màn hình đang ở đâu (Home, Settings, dialog, bàn phím, khoá máy, màn hình xoay ngang, cửa sổ nổi) trước khi thao tác.

---

### 2.2. Tìm node bằng ngôn ngữ người

Lệnh `find-text` / `tap-text` / `act-text` (và MCP `box_ui_find` / `box_ui_tap` / `box_ui_act`) nhận:

- **Chuỗi thường:** tìm không phân biệt hoa thường trong `text`, `desc`, `id`.
  Ví dụ: `box-adb -s pixel5 device find-text "Settings"`.
- **Selector tổ hợp** — nhiều điều kiện nối bằng `;`, tất cả phải đúng:

| Điều kiện | Ý nghĩa |
| :--- | :--- |
| `id_suffix=<v>` | resource id kết thúc bằng `<v>` |
| `id_contains=<v>` | resource id chứa `<v>` |
| `text=<v>` | text bằng đúng `<v>` |
| `text_contains=<v>` | text chứa `<v>` (không phân biệt hoa thường) |
| `desc_contains=<v>` | mô tả (content description) chứa `<v>` |
| `class_contains=<v>` | class chứa `<v>` (ví dụ `EditText`, `Button`, `android.webkit.WebView`) |
| `enabled=true\|false` | đang bật hay tắt |
| `clickable=true\|false` | có clickable không |
| `scrollable=true\|false` | có cuộn được không |
| `checked=true\|false` | đang check hay không |
| `editable=true\|false` | nhập liệu được không |
| `password=true\|false` | có phải field mật khẩu không |

Ví dụ:

```sh
# tìm ô tìm kiếm của Settings
box-adb -s pixel5 device find-text 'id_contains=search_action_bar'

# tìm field đang nhập được
box-adb -s pixel5 device find-text 'editable=true'

# tìm nút Allow đang bấm được
box-adb -s pixel5 device find-text 'clickable=true;text_contains=Allow'

# tìm rồi chạm luôn vào giữa node
box-adb -s pixel5 device tap-text 'text_contains=Chrome'

# tìm node rồi thực hiện action
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device act-text 'text_contains=Allow' click
box-adb -s pixel5 device act-text 'scrollable=true' scroll-forward
```

Kết quả mẫu:

```text
tap=(540, 1282) id="com.android.htmlviewer:id/webview" desc="" text="" clickable=true
no match for "zzz_no_such_node"
set_text ok=true node=text="Search settings" on 08101FDD4000BP
```

**Các action thao tác được:** `click`, `long-click`, `set-text`, `scroll-forward`, `scroll-backward`, `show-on-screen`, `expand`, `collapse`, `dismiss`, `check`, `uncheck`, `select`, `focus`, `copy`, `paste`, `cut` (chấp nhận cả `-` và `_`, ví dụ `scroll-forward` = `scroll_forward`).

**Lưu ý thực tế:** không có điều kiện `id=` chính xác — dùng `id_suffix=` hoặc `id_contains=`. Điều kiện không nhận diện được sẽ không match (`ok=false node=-`).

---

### 2.3. Cây UI sạch, có phân cấp

- Mỗi node có `path` phản ánh vị trí trong cây (ví dụ `0/0/0/0/0/4/0/3`), biết node nào là cha/con, thuộc cửa sổ nào.
- Chỉ liệt kê node “đáng chú ý”: `clickable`, có `text`, có `desc`, `scrollable`, `editable` hoặc `checkable`; các node trang trí/ẩn bị lược bớt để kết quả gọn.
- Giới hạn an toàn: tối đa **32 cửa sổ** và **400 node** mỗi snapshot; cửa sổ/node vượt quá bị cắt có kiểm soát, không làm treo máy.
- Toạ độ `center`/`bounds` là pixel vật lý của màn hình hiện tại, tự khớp khi xoay dọc/ngang.

**Dùng để làm gì:** vẫn đọc được cây nhanh trên app nhiều nút, game, bảng cài đặt dài, WebView hay màn hình xoay ngang.

---

### 2.4. Đọc lặp lại nhanh: cache, delta và UI mirror

BoxLens được thiết kế để hỏi cùng một màn hình nhiều lần mà không phải quét lại từ đầu:

- **Cache trên thiết bị:** màn hình chưa đổi thì lần đọc sau trả ngay snapshot cũ. Khi có sự kiện thay đổi cấu trúc cửa sổ, cache tự làm mới; nội dung thay đổi nhanh được bù bằng TTL ngắn (1 giây) và delta.
- **`dump-ui --refresh`:** buộc quét lại toàn bộ cây accessibility ngay lập tức, bỏ qua cache.
- **Delta giữa hai lần đọc:** chỉ truyền phần giữa thay đổi (thêm/bớt/đổi node), kèm `seq` và `base_seq`; nếu `seq` cũ không còn khớp, hệ thống tự trả full snapshot để đồng bộ lại, không áp một nửa delta.
- **UI mirror trên host (daemon):** daemon giữ một bản mirror UI cho từng thiết bị, phục vụ đọc nhanh và cập nhật liên tục.

Kiểm tra nhanh:

```sh
box-adb -s pixel5 device dump-ui --refresh >/dev/null
box-adb -s pixel5 device ui-mirror status
# serial=08101FDD4000BP seq=1 nodes=63 windows=2 stale=false source=full shm=/var/folders/.../box-adb-ui-08101FDD4000BP.bin

# Khi thanh thông báo bung ra
box-adb -s pixel5 device dump-ui >/dev/null
box-adb -s pixel5 device ui-mirror status
# serial=08101FDD4000BP seq=2 nodes=119 windows=1 stale=false source=full ...
# hoặc source=delta khi chỉ khác vài node

box-adb -s pixel5 device ui-mirror invalidate
# invalidated 08101FDD4000BP
```

Với MCP:

```json
{ "name": "box_ui_snapshot", "arguments": { "serial": "pixel5" } }
```

→ trả `{seq, active_package, activity, transport, refresh_applied, windows, nodes}`.

Gọi lại với delta:

```json
{ "name": "box_ui_snapshot", "arguments": { "serial": "pixel5", "delta": true, "since": 1 } }
```

- Màn hình không đổi → `{ "unchanged": true, "node_count": 63, "base_seq": 1 }`.
- Màn hình đổi → `delta: {prefix, suffix, old_count, new_count}` + `nodes` chỉ là phần giữa thay đổi; ghép lại bằng `base[..prefix] + nodes + base[old_count-suffix..]`.
- `since` quá cũ → trả full list kèm `since_mismatch: true`.

**Dùng để làm gì:** vòng lặp “thao tác → kiểm tra màn hình” của automation/AI agent nhanh hơn nhiều lần, không phải truyền lại cả cây mỗi lần.

---

### 2.5. Riêng tư: không lộ mật khẩu hay PIN

- Node có cờ mật khẩu luôn hiển thị `text="<password>"` trong `dump-ui`; hint bị che.
- MCP snapshot cũng trả `<password>` cho field mật khẩu.
- UI mirror trên host che mật khẩu trước khi ghi ra shared memory; file mirror có quyền `0600` và CRC32.
- Khi nhập dở PIN trên keyguard: `dump-ui` vẫn chỉ thấy `<password>`; `find-text text_contains=<các số đã nhập>` không match; ô PIN của Android chỉ trả chuỗi che (ví dụ `••8`) chứ không trả PIN thật.
- `find-text password=true` dùng để xác định field mật khẩu, không để đọc nội dung.

**Dùng để làm gì:** an toàn khi dump màn hình đăng nhập, ngân hàng, màn hình khoá của điện thoại — mật khẩu không bị ghi ra log, file mirror hay JSON trả cho AI agent.

---

### 2.6. Nhanh hơn `uiautomator`

`uiautomator dump` của Android phải khởi động tiến trình và tạo XML rồi đọc lại — thường mất khoảng 2 giây. BoxLens chạy sẵn trong agent trên máy và giao tiếp trực tiếp với Android accessibility, nên đo trên Pixel 5 (2026-12-25, `scripts/bench-agent.sh`) cho:

| Thao tác | Trung vị | Min – Max |
| :--- | ---: | ---: |
| RPC nền (`ui-mirror status`) | 0.73 ms | 0.66 – 1.19 ms |
| Đọc toàn bộ cây (`dump-ui --refresh`) | 31.36 ms | 28.58 – 33.36 ms |
| Đọc cache (`dump-ui`) | 6.48 ms | 6.06 – 7.72 ms |
| Tìm early-exit (`find-text clickable=true`) | 26.68 ms | 16.40 – 43.22 ms |
| Tìm sâu theo text | 22.07 ms | 17.62 – 36.24 ms |
| Tìm không thấy (worst case) | 22.75 ms | 15.19 – 35.93 ms |

Tham khảo thêm: benchmark đã công bố trong [`BENCHMARK.vi.md`](BENCHMARK.vi.md) ghi nhận đọc cây UI ~3.82 ms so với ~2,418 ms của `uiautomator` trên Galaxy Z Fold 3 (nhanh hơn ~633 lần ở trường hợp đó).

**Dùng để làm gì:** automation mượt như bấm tay, AI agent có thể “nhìn → quyết định → thao tác → kiểm tra” trong thời gian thực.

---

### 2.7. Thao tác một lần gọi + tự xác nhận (`box_ui_act`)

MCP tool `box_ui_act` gom cả chuỗi “tìm → thao tác → chờ → trả kết quả” vào một lần gọi:

| Tuỳ chọn | Ý nghĩa |
| :--- | :--- |
| selector (`id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled`) hoặc `x`+`y` | Node cần thao tác hoặc toạ độ trực tiếp |
| `action`: `tap` \| `long_press` \| `wait` | Hành động, mặc định `tap` |
| `duration_ms` | Thời gian giữ cho `long_press` (mặc định 600 ms) |
| `expect`: `change` \| `gone` \| `appeared` \| `package_change` | Điều kiện chờ sau thao tác, mặc định `change` |
| `expect_text` | Chuỗi mong đợi xuất hiện/biến mất |
| `timeout_ms`, `poll_ms` | Thời gian chờ tối đa (mặc định 1500 ms) và chu kỳ poll (mặc định 100 ms) |
| `include_snapshot` | Có kèm lại snapshot đầy đủ hay không (mặc định không) |

Ví dụ:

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

Kết quả trả về gồm: `action`, `expect`, `verified` (điều kiện đã đúng chưa), `polls`, `elapsed_ms`, `active_package`, `delta` (node thêm/xoá/đổi), `target` (node đã chọn) và `poll_error` nếu có lỗi.

**Dùng để làm gì:** AI agent không cần tự viết vòng lặp chờ; một tool call vừa bấm vừa chờ vừa báo UI đã đổi đúng như mong đợi chưa.

---

### 2.8. Chạy được trên mọi loại giao diện Android

BoxLens đã được kiểm chứng trên:

| Loại màn hình | Kết quả |
| :--- | :--- |
| App thường (Settings) | Đọc được cây, tìm và thao tác node |
| WebView (`com.android.htmlviewer` + `android.webkit.WebView`) | Tìm thấy node WebView, tap được |
| Bàn phím (IME) | Thấy cả cửa sổ `input_method` cùng lúc với app |
| Dialog / share sheet | Đọc được dialog hệ thống |
| Permission dialog | Đọc được hộp thoại xin quyền của `permissioncontroller` |
| Xoay ngang/dọc | Bounds/center tự cập nhật theo kích thước mới (ví dụ `app=2204x1080`) |
| Đa cửa sổ / freeform | Thấy nhiều cửa sổ application cùng lúc (`app_heights=[1080, 2340]`) |
| Màn hình khoá có PIN (keyguard) | Dump bouncer `"Enter your PIN"`, `pinEntry` `<password>`, đủ keypad `key0`..`key9`; mở khoá được bằng keypad hoặc keycode |

### 2.9. Sẵn cho CLI, daemon và MCP

| Việc cần làm | CLI | MCP |
| :--- | :--- | :--- |
| Đọc toàn bộ cây UI | `box-adb -s <target> device dump-ui [--refresh]` | `box_ui_snapshot` (`refresh`, `delta`, `since`) |
| Tìm node | `box-adb -s <target> device find-text '<selector>'` | `box_ui_find` (`query`) |
| Tìm + chạm giữa node | `box-adb -s <target> device tap-text '<selector>'` | `box_ui_act` (selector, action `tap`) hoặc `box_ui_tap` |
| Chạy action trên node | `box-adb -s <target> device act-text '<selector>' <action> [text]` | `box_ui_act` (`action`, `duration_ms`, `expect`, …) |
| Tap / vuốt / nhấn giữ / phím / gõ chữ | `tap`, `swipe`, `long-press`, `key`, `type` | `box_ui_tap`, `box_swipe`, `box_long_press`, `box_key`, `box_text` |
| Chụp màn hình | `box-adb -s <target> device screenshot [path] [max_size]` | `box_screenshot` |
| Bật/tắt/đánh thức màn hình | `box-adb -s <target> device screen <on\|off\|wake>` | `box_screen` |
| Xem mirror/cache trên daemon | `box-adb -s <target> device ui-mirror [status\|invalidate]` | — |

Ví dụ MCP snapshot + delta:

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5","delta":true,"since":1}}}' \
  | box-adb mcp
```

**Dùng để làm gì:** cùng một nguồn dữ liệu UI cho người gõ lệnh, script CI và AI agent — không phải viết lại logic cho từng nơi.

---

### 2.10. Tương thích, ổn định và cài đặt gọn

- **Không cần root, không cần cài APK:** agent BoxLens được tự động đẩy lên điện thoại và khởi chạy khi chạy lệnh `box-adb device ...`; tự chọn đúng thư viện cho máy ARM64 hay emulator x86_64.
- **Tương thích ngược:** snapshot kiểu cũ (P5UI v1) vẫn đọc được; agent mới tự bàn giao slot `UiAutomation` từ agent cũ.
- **Nâng cấp 1 lệnh:** `box-adb device upgrade-agent <target>`; quay lui: `box-adb device upgrade-agent <target> --rollback`.
- **Fallback:** khi không có agent, `dump-ui` / `find-text` tự chuyển sang `uiautomator dump` qua ADB (chậm hơn, vẫn chạy).
- **Chạy tốt trên Android 12–15**, gồm Pixel 5 (Android 14), Galaxy Z Fold 3 (Android 15) và Android Emulator API 31 x86_64.

---

## 3. Kịch bản sử dụng nhanh (5 phút)

### Bước 1 — Xem màn hình đang có gì
```sh
box-adb -s pixel5 device dump-ui --refresh
```

### Bước 2 — Mở Settings và tìm ô tìm kiếm
```sh
box-adb -s pixel5 device launch com.android.settings
sleep 2
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
```

### Bước 3 — Nhập chữ vào ô đang focus và đọc kết quả
```sh
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device dump-ui --refresh | grep -i wifi
```

### Bước 4 — Xác nhận màn hình đổi bằng một lần gọi MCP
```json
{ "name": "box_ui_act", "arguments": { "serial": "pixel5", "text_contains": "Wi-Fi", "action": "tap", "expect": "package_change" } }
```

### Bước 5 — Dọn dẹp
```sh
box-adb -s pixel5 device force-stop com.android.settings
box-adb -s pixel5 device key 3
```

### Ví dụ keyguard/PIN
```sh
# Đánh thức + vuốt lên để hiện bàn phím PIN
box-adb -s pixel5 device screen wake
box-adb -s pixel5 device swipe 540 1800 540 500 300

# Đọc bouncer: thấy "Enter your PIN", pinEntry text="<password>", keypad key0..key9
box-adb -s pixel5 device dump-ui --refresh

# Bấm từng phím trên keypad (ví dụ 6 lần key8)
box-adb -s pixel5 device act-text 'id_suffix=:id/key8' click

# Hoặc kiểm tra tự động toàn bộ luồng keyguard/PIN bằng script (PIN truyền qua --pin)
scripts/check-keyguard.py --serial 08101FDD4000BP --pin <PIN>
```

---

## 4. Giới hạn & lưu ý thực tế

| Mục | Giới hạn / hành vi |
| :--- | :--- |
| Số cửa sổ mỗi snapshot | Tối đa 32 |
| Số node mỗi snapshot | Tối đa 400 |
| Node được liệt kê trong `dump-ui` | `clickable`, có `text`, có `desc`, `scrollable`, `editable`, `checkable` |
| Node trong MCP `box_ui_snapshot` | Node có `clickable` hoặc `text`/`desc` không rỗng |
| Field mật khẩu | `text="<password>"` trong `dump-ui` / MCP snapshot; mirror che trước khi ghi |
| Selector | Không có `id=` chính xác — dùng `id_suffix=` / `id_contains=`; nhiều điều kiện nối bằng `;` |
| Yêu cầu | Android 9+ (agent min-api 28), bật USB debugging, ADB server đang chạy |
| Slot `UiAutomation` | Chỉ một tiến trình giữ được mỗi user; agent tự bàn giao từ agent cũ, nếu process khác giữ sẽ báo lỗi rõ và tự thử lại mỗi 2 giây |
| `ui-mirror` | Chỉ có qua daemon fast path: cần `eval "$(box-adb init zsh)"` |
| `screen on` khi máy đang ngủ | Có thể vẫn OFF; dùng `box-adb device screen wake` để đánh thức |

---

## 5. Kết quả kiểm chứng (2026-12-25, Pixel 5 Android 14, agent `e763c3451f7d8e2760e7015b`)

| Kiểm tra | Kết quả |
| :--- | :--- |
| Keyguard/PIN (`scripts/check-keyguard.py --pin ...`) | **4/4 PASS** — dump bouncer, redaction khi nhập dở, mở khoá bằng keypad, mở khoá bằng keycode |
| Parity (`scripts/check-device-parity.py`) | **5/5 PASS** — clipboard, tap, swipe, type, act-text |
| UI matrix (`scripts/ui-matrix.py`) | **7/7 PASS** — classic-app, webview, ime, dialog, permission-dialog, rotation, multi-window |
| MCP | **31 tool**; `box_ui_snapshot` trả `transport: "boxlens"` |
| Daemon UI mirror | 63 → 119 → 63 node, `source=full/full/delta` |
| Screenshot | full `1080x2340` (202,053 bytes) + warm 720p `332x720` (33,476 bytes) |
| Video NDK | `576x1280`, 50 frame / 4 s, `12.3 fps` (`13.1` theo PTS) |
| Build local | `dist/box-adb-0.2.1-macos-x86_64.tar.gz` sha256 `4511d651166b558175335fad44b6366b134af8570ae847e5422289037600ea15` |

---

## 6. Tài liệu liên quan
- [`USAGE.vi.md`](USAGE.vi.md) — toàn bộ lệnh `box-adb`, `box-mirror`, MCP, record/replay, xử lý sự cố
- [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md) — đối chiếu `adb` / `scrcpy` / `box-adb`
- [`../MCP_TOOLS.md`](../MCP_TOOLS.md) — danh sách 31 công cụ MCP
- [`FEATURES.vi.md`](FEATURES.vi.md) — checklist tính năng
- [`CHANGELOG.vi.md`](CHANGELOG.vi.md) — lịch sử thay đổi
