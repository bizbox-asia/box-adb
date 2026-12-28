# BoxLens UI: Giới thiệu & Tính năng chi tiết

[English](../BOXLENS.md) · **Tiếng Việt**

> **BoxLens UI** chuyển màn hình Android thành cây giao diện đa cửa sổ có cấu trúc đầy đủ thuộc tính, giúp script và AI agent đọc trạng thái, tìm nút theo ngữ nghĩa, thao tác và xác nhận kết quả.
>
> BoxLens là giao thức UI nhị phân riêng của box-adb, tách biệt hoàn toàn với `uiautomator` và `uiautomator2` của Android.

Tài liệu liên quan:
- [`USAGE.vi.md`](USAGE.vi.md): hướng dẫn sử dụng đầy đủ `box-adb`, `box-mirror`, MCP
- [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md): đối chiếu `adb` / `scrcpy` / `box-adb`
- [`MCP_TOOLS.md`](../MCP_TOOLS.md): toàn bộ 31 công cụ MCP
- [`FEATURES.vi.md`](FEATURES.vi.md): bảng tính năng & trạng thái

---

## 1. BoxLens UI là gì?

BoxLens UI cung cấp dữ liệu màn hình trực tiếp thông qua agent Rust trên thiết bị (`box-agent`):

- **Đọc toàn bộ cửa sổ cùng lúc**: Lấy cửa sổ ứng dụng chính cùng thanh trạng thái, thanh điều hướng, bàn phím IME, hộp thoại, thông báo và màn hình khoá trong một lần đọc.
- **Thuộc tính node đầy đủ**: Trả về toạ độ tâm, khung bao, resource `id`, `text`, `desc`, `class`, `enabled`, `scrollable`, `checked`, `editable`, `password`, các `actions` hỗ trợ và đường dẫn `path` trong cây.
- **Tìm theo ngữ nghĩa**: `find-text` / `box_ui_find` tìm theo chữ, mô tả, resource ID, class hoặc trạng thái mà không phụ thuộc toạ độ cứng.
- **Thao tác trực tiếp trên node**: Hỗ trợ `click`, `long-click`, `set-text`, `scroll`, `expand`/`collapse`, `check`/`uncheck`, `focus`, `copy`/`paste`/`cut` ngay trên node vừa tìm được.
- **Xác nhận ngay khi gọi**: `box_ui_act` chờ điều kiện chuyển đổi (`change`, `gone`, `appeared`, `package_change`) rồi mới trả kết quả.
- **Cache và truyền delta**: Snapshot được cache và truyền phần thay đổi (`UiDelta`), giữ độ trễ thấp khi kiểm tra lặp lại.
- **Che mật khẩu và PIN**: Field mật khẩu luôn trả `<password>`, nội dung PIN/keyguard không bao giờ lọt ra log, shared memory hay JSON gửi AI agent.
- **Đồng bộ trên mọi giao diện**: Dùng chung dữ liệu giữa CLI `box-adb device`, daemon nền, MCP server và UI mirror phía host.

### Quy trình 3 bước

| Bước | Khả năng |
| :--- | :--- |
| **Thấy** | Đọc cây UI đa cửa sổ kèm toạ độ từng node, cửa sổ sở hữu và trạng thái tương tác. |
| **Tìm** | Tìm node bằng văn bản hoặc selector tổ hợp (`text_contains`, `id_suffix`, `editable=true`, `clickable=true`). |
| **Làm** | Tap, nhấn giữ, nhập chữ, cuộn hoặc bật/tắt điều khiển, sau đó chờ xác nhận UI thay đổi. |

---

## 2. Tính năng chi tiết

### 2.1. Nhìn thấy toàn bộ màn hình nhiều cửa sổ

BoxLens trả về **tất cả cửa sổ đang hiển thị** kèm metadata:

- Loại cửa sổ: `application`, `input_method` (bàn phím), `system` (status bar, nav bar, notification shade, keyguard, dialog hệ thống), `accessibility_overlay`, `other`.
- Thuộc tính: `id`, `layer`, `active`, `focused`, `bounds=[left, top, right, bottom]`, `title`.

Lệnh `box-adb -s pixel5 device dump-ui --refresh` trên màn hình Home trả về:

```text
window id=19391 type=system layer=1 active=false focused=false bounds=[0, 0, 1080, 136] title=""
window id=19473 type=application layer=0 active=true focused=true bounds=[0, 0, 1080, 2340] title="Home"
clickable=false center=(216, 71) id=com.android.systemui:id/clock desc="2:01\u{202f}AM" text="2:01\u{202f}" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["select"] window=19391 path=0/2/0/0/0/0/0/0
clickable=true center=(943, 1901) id= desc="Chrome" text="Chrome" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["click", "long_click", "select", "focus"] window=19473 path=0/0/0/0/0/4/0/3
```

Các trường của mỗi node:

| Trường | Ý nghĩa |
| :--- | :--- |
| `center=(x, y)`, `bounds=[l, t, r, b]` | Tâm chạm và khung bao theo pixel vật lý của màn hình |
| `id` | Resource ID Android |
| `desc`, `text` | Content description và chữ hiển thị trên nút |
| `class` | Lớp view Android (`TextView`, `EditText`, `WebView`, `Button`, ...) |
| `enabled`, `scrollable`, `checked`, `editable`, `hint` | Trạng thái tương tác và gợi ý nhập liệu |
| `actions` | Danh sách thao tác hỗ trợ (`click`, `long_click`, `set_text`, `scroll_forward`, `check`, `focus`, ...) |
| `window`, `path` | ID cửa sổ sở hữu và vị trí trong cây (`0/0/0/...`) |

---

### 2.2. Tìm node theo văn bản và selector tổ hợp

Lệnh `find-text` / `tap-text` / `act-text` (và MCP `box_ui_find` / `box_ui_tap` / `box_ui_act`) nhận:

- **Chuỗi thường**: tìm không phân biệt hoa thường trong `text`, `desc` và `id` (ví dụ `box-adb -s pixel5 device find-text "Settings"`).
- **Selector tổ hợp**: nhiều điều kiện nối bằng `;` (tất cả điều kiện phải khớp):

| Điều kiện | Ý nghĩa |
| :--- | :--- |
| `id_suffix=<v>` | Resource ID kết thúc bằng `<v>` |
| `id_contains=<v>` | Resource ID chứa `<v>` |
| `text=<v>` | Khớp chính xác `text` bằng `<v>` |
| `text_contains=<v>` | `text` chứa `<v>` (không phân biệt hoa thường) |
| `desc_contains=<v>` | Content description chứa `<v>` |
| `class_contains=<v>` | Class chứa `<v>` (ví dụ `EditText`, `Button`, `android.webkit.WebView`) |
| `enabled=true\|false` | Trạng thái bật/tắt |
| `clickable=true\|false` | Có clickable hay không |
| `scrollable=true\|false` | Có cuộn được hay không |
| `checked=true\|false` | Trạng thái check |
| `editable=true\|false` | Có nhập liệu được hay không |
| `password=true\|false` | Có phải field mật khẩu hay không |

Ví dụ:

```sh
# Tìm ô tìm kiếm của Settings
box-adb -s pixel5 device find-text 'id_contains=search_action_bar'

# Tìm field đang nhập được
box-adb -s pixel5 device find-text 'editable=true'

# Tìm nút Allow đang bấm được
box-adb -s pixel5 device find-text 'clickable=true;text_contains=Allow'

# Tìm và chạm vào giữa node trong một lệnh
box-adb -s pixel5 device tap-text 'text_contains=Chrome'

# Tìm node rồi thực hiện action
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

**Các action hỗ trợ:** `click`, `long-click`, `set-text`, `scroll-forward`, `scroll-backward`, `show-on-screen`, `expand`, `collapse`, `dismiss`, `check`, `uncheck`, `select`, `focus`, `copy`, `paste`, `cut` (chấp nhận cả `-` và `_`, ví dụ `scroll-forward` = `scroll_forward`).

**Lưu ý thực tế:** Không có điều kiện `id=` chính xác; dùng `id_suffix=` hoặc `id_contains=`. Điều kiện không hợp lệ sẽ không khớp (`ok=false node=-`).

---

### 2.3. Lọc cây phân cấp & giới hạn an toàn

- Mỗi node mang `path` thể hiện vị trí trong cây (ví dụ `0/0/0/0/0/4/0/3`), giúp xác định quan hệ cha/con và cửa sổ chứa nó.
- Chỉ liệt kê node có ích: `clickable`, có `text`, có `desc`, `scrollable`, `editable` hoặc `checkable`. Các container trang trí bị lược bỏ để giữ phản hồi gọn nhẹ.
- Giới hạn an toàn: tối đa **32 cửa sổ** và **400 node** mỗi snapshot, tránh treo máy trên WebView nặng, game hoặc danh sách dài.
- `center` và `bounds` dùng pixel vật lý và tự cập nhật khi xoay màn hình.

---

### 2.4. Cache, delta và UI mirror phía host

BoxLens tránh quét lại màn hình khi giao diện không thay đổi:

- **Cache trên thiết bị**: Màn hình giữ nguyên sẽ trả ngay snapshot đã cache. Thay đổi cấu trúc cửa sổ tự làm mới cache; thay đổi nhanh nội dung được bù bằng TTL 1 giây và delta.
- **`dump-ui --refresh`**: Bỏ qua cache, buộc quét lại toàn bộ cây accessibility.
- **Delta theo lát cắt**: Chỉ truyền phần giữa thay đổi kèm `seq` và `base_seq`. Nếu `base_seq` đã cũ, hệ thống trả full snapshot để đồng bộ lại.
- **UI mirror trên host (daemon)**: Daemon giữ một bản mirror UI trong shared memory cho mỗi máy để đọc cục bộ cực nhanh.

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

Trả về `{seq, active_package, activity, transport, refresh_applied, windows, nodes}`.

Gọi tiếp với delta:

```json
{ "name": "box_ui_snapshot", "arguments": { "serial": "pixel5", "delta": true, "since": 1 } }
```

- Màn hình không đổi: `{ "unchanged": true, "node_count": 63, "base_seq": 1 }`.
- Màn hình đổi: `delta: {prefix, suffix, old_count, new_count}` cùng `nodes` chỉ gồm phần giữa thay đổi; ghép lại bằng `base[..prefix] + nodes + base[old_count-suffix..]`.
- `since` quá cũ: full list kèm `since_mismatch: true`.

---

### 2.5. Riêng tư: che mật khẩu và PIN

- Node mật khẩu luôn hiển thị `text="<password>"` trong `dump-ui` và ẩn hint.
- MCP snapshot cũng trả `<password>` cho field mật khẩu.
- UI mirror trên host che mật khẩu trước khi ghi ra shared memory quyền `0600` có CRC32.
- Khi nhập dở PIN trên keyguard: `dump-ui` hiển thị `<password>`, `find-text text_contains=<các số>` không khớp, và ô PIN của Android chỉ lộ ký tự che (ví dụ `••8`).
- `find-text password=true` giúp tìm đúng field mật khẩu mà không lộ giá trị.

---

### 2.6. Hiệu năng so với `uiautomator`

`uiautomator dump` của Android phải tạo tiến trình, xuất XML rồi đọc lại (thường tốn ~2 giây). BoxLens chạy sẵn trong `box-agent`. Đo trên Pixel 5 (2026-12-25, `scripts/bench-agent.sh`):

| Thao tác | Trung vị | Min - Max |
| :--- | ---: | ---: |
| RPC nền (`ui-mirror status`) | 0.73 ms | 0.66 - 1.19 ms |
| Đọc toàn bộ cây (`dump-ui --refresh`) | 31.36 ms | 28.58 - 33.36 ms |
| Đọc cache (`dump-ui`) | 6.48 ms | 6.06 - 7.72 ms |
| Tìm early-exit (`find-text clickable=true`) | 26.68 ms | 16.40 - 43.22 ms |
| Tìm sâu theo text | 22.07 ms | 17.62 - 36.24 ms |
| Tìm không thấy (worst case) | 22.75 ms | 15.19 - 35.93 ms |

Trong [`BENCHMARK.vi.md`](BENCHMARK.vi.md), đọc cây UI cache đạt `3.82 ms` so với `2,418.38 ms` của `uiautomator` trên Galaxy Z Fold 3 (nhanh hơn ~633x).

---

### 2.7. Thao tác một lần gọi kèm xác nhận (`box_ui_act`)

`box_ui_act` gộp tìm kiếm, thao tác, chờ và báo diff vào một lần gọi MCP:

| Tuỳ chọn | Ý nghĩa |
| :--- | :--- |
| selector (`id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled`) hoặc `x`+`y` | Node cần thao tác hoặc toạ độ trực tiếp |
| `action`: `tap` \| `long_press` \| `wait` | Hành động (mặc định `tap`) |
| `duration_ms` | Thời gian giữ cho `long_press` (mặc định 600 ms) |
| `expect`: `change` \| `gone` \| `appeared` \| `package_change` | Điều kiện chờ sau thao tác (mặc định `change`) |
| `expect_text` | Chuỗi mong đợi xuất hiện hoặc biến mất |
| `timeout_ms`, `poll_ms` | Thời gian chờ tối đa (mặc định 1500 ms) và chu kỳ poll (mặc định 100 ms) |
| `retries` | Đọc lại cây UI (`refresh=true`) và thao tác lại khi thất bại (`0..=5`, mặc định `0`) |
| `include_snapshot` | Kèm lại snapshot đầy đủ (mặc định false) |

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

Phản hồi gồm `action`, `expect`, `verified`, `polls`, `attempts`, `elapsed_ms`, `active_package`, `delta` (node thêm/xoá/đổi), `target` và `poll_error` nếu poll thất bại.

---

### 2.8. Các kịch bản giao diện Android đã kiểm chứng

| Loại màn hình | Kết quả |
| :--- | :--- |
| App thường (Settings) | Đọc được cây, tìm và thao tác node |
| WebView (`com.android.htmlviewer` + `android.webkit.WebView`) | Tìm thấy node WebView, tap được |
| Bàn phím (IME) | Thấy cửa sổ `input_method` song song với app |
| Dialog / share sheet | Đọc được dialog hệ thống |
| Permission dialog | Đọc được hộp thoại xin quyền của `permissioncontroller` |
| Xoay ngang/dọc | Bounds/center tự cập nhật theo kích thước mới (ví dụ `app=2204x1080`) |
| Đa cửa sổ / freeform | Thấy nhiều cửa sổ application cùng lúc (`app_heights=[1080, 2340]`) |
| Màn hình khoá có PIN (keyguard) | Dump bouncer `"Enter your PIN"`, `pinEntry` `<password>`, đủ keypad `key0`..`key9`; mở khoá bằng keypad hoặc keycode |

### 2.9. Tương đương giữa CLI, daemon và MCP

| Việc cần làm | CLI | MCP |
| :--- | :--- | :--- |
| Đọc toàn bộ cây UI | `box-adb -s <target> device dump-ui [--refresh]` | `box_ui_snapshot` (`refresh`, `delta`, `since`) |
| Tìm node | `box-adb -s <target> device find-text '<selector>'` | `box_ui_find` (`query`) |
| Cuộn tới khi thấy node | `box-adb -s <target> device scroll-to-find '<selector>' [--max-swipes N]` | `box_swipe` + `box_ui_find` |
| Tìm + chạm giữa node | `box-adb -s <target> device tap-text '<selector>'` | `box_ui_act` (selector, action `tap`) hoặc `box_ui_tap` |
| Chạy action trên node | `box-adb -s <target> device act-text '<selector>' <action> [text]` | `box_ui_act` (`action`, `duration_ms`, `expect`, ...) |
| Tap / vuốt / nhấn giữ / phím / gõ chữ | `tap`, `swipe`, `long-press`, `key`, `type` | `box_ui_tap`, `box_swipe`, `box_long_press`, `box_key`, `box_text` |
| Chụp màn hình | `box-adb -s <target> device screenshot [path] [max_size]` | `box_screenshot` |
| Bật/tắt/đánh thức màn hình | `box-adb -s <target> device screen <on\|off\|wake>` | `box_screen` |
| Xem mirror/cache trên daemon | `box-adb -s <target> device ui-mirror [status\|invalidate]` | - |

Ví dụ MCP snapshot + delta:

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5","delta":true,"since":1}}}' \
  | box-adb mcp
```

---

### 2.10. Tương thích & triển khai

- **Không cần root, không cần cài APK**: Agent BoxLens được tự động đẩy lên thiết bị và khởi chạy ngay khi gọi `box-adb device ...`, tự chọn thư viện ARM64 hoặc x86_64.
- **Tương thích ngược**: Vẫn giải mã được payload P5UI v1 cũ; agent mới tự bàn giao slot `UiAutomation` từ agent cũ.
- **Nâng cấp 1 lệnh**: `box-adb device upgrade-agent <target>`, hoặc quay lui bằng `box-adb device upgrade-agent <target> --rollback`.
- **Fallback**: Khi chưa có agent, `dump-ui` và `find-text` tự chuyển về `uiautomator dump` qua ADB.
- **Phiên bản Android hỗ trợ**: Kiểm chứng trên Android 12-15 (Pixel 5 Android 14, Galaxy Z Fold 3 Android 15, Android Emulator API 31 x86_64); `min-api` của agent là Android 9 (API 28).

---

## 3. Thử nhanh trong 5 phút

### Bước 1: Xem màn hình hiện tại
```sh
box-adb -s pixel5 device dump-ui --refresh
```

### Bước 2: Mở Settings và tìm ô tìm kiếm
```sh
box-adb -s pixel5 device launch com.android.settings
sleep 2
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
```

### Bước 3: Nhập chữ và kiểm tra kết quả
```sh
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device dump-ui --refresh | grep -i wifi
```

### Bước 4: Xác nhận màn hình đổi bằng một lần gọi MCP
```json
{ "name": "box_ui_act", "arguments": { "serial": "pixel5", "text_contains": "Wi-Fi", "action": "tap", "expect": "package_change" } }
```

### Bước 5: Dọn dẹp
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
| Selector | Không có `id=` chính xác: dùng `id_suffix=` / `id_contains=`; nhiều điều kiện nối bằng `;` |
| Yêu cầu | Android 9+ (agent min-api 28), bật USB debugging, ADB server đang chạy |
| Slot `UiAutomation` | Chỉ một tiến trình giữ được mỗi user; agent tự bàn giao từ agent cũ, nếu process khác giữ sẽ báo lỗi rõ và tự thử lại mỗi 2 giây |
| `ui-mirror` | Chỉ có qua daemon fast path: cần `eval "$(box-adb init zsh)"` |
| `screen on` khi máy đang ngủ | Có thể vẫn OFF; dùng `box-adb device screen wake` để đánh thức |

---

## 5. Kết quả kiểm chứng (2026-12-25, Pixel 5 Android 14)

| Kiểm tra | Kết quả |
| :--- | :--- |
| Keyguard/PIN (`scripts/check-keyguard.py --pin ...`) | **4/4 PASS**: dump bouncer, redaction khi nhập dở, mở khoá bằng keypad, mở khoá bằng keycode |
| Parity (`scripts/check-device-parity.py`) | **5/5 PASS**: clipboard, tap, swipe, type, act-text |
| UI matrix (`scripts/ui-matrix.py`) | **7/7 PASS**: classic-app, webview, ime, dialog, permission-dialog, rotation, multi-window |
| MCP | **31 tool**; `box_ui_snapshot` trả `transport: "boxlens"` |
| Daemon UI mirror | 63 -> 119 -> 63 node, `source=full/full/delta` |
| Screenshot | full `1080x2340` (202,053 bytes) + warm 720p `332x720` (33,476 bytes) |
| Video NDK | `576x1280`, 50 frame / 4 s, `12.3 fps` (`13.1` theo PTS) |

---

## 6. Tài liệu liên quan
- [`USAGE.vi.md`](USAGE.vi.md): toàn bộ lệnh `box-adb`, `box-mirror`, MCP, record/replay, xử lý sự cố
- [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md): đối chiếu `adb` / `scrcpy` / `box-adb`
- [`MCP_TOOLS.md`](../MCP_TOOLS.md): danh sách 31 công cụ MCP
- [`FEATURES.vi.md`](FEATURES.vi.md): checklist tính năng
- [`CHANGELOG.vi.md`](CHANGELOG.vi.md): lịch sử thay đổi
