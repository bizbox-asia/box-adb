# Hướng dẫn sử dụng `box-adb`, `box-mirror` và MCP

[English](../USAGE.md) · **Tiếng Việt**

Hướng dẫn đầy đủ để dùng `box-adb`, `box-mirror` và MCP server của box-adb: cài đặt, chọn thiết bị, toàn bộ lệnh `box-adb device`, chiếu màn hình, ghi/phát lại thao tác và kết nối AI agent.

Tài liệu liên quan:
- [`BOXLENS.vi.md`](BOXLENS.vi.md): giới thiệu & tính năng chi tiết BoxLens UI ([English](../BOXLENS.md))
- [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md): bảng đối chiếu `adb` / `scrcpy` / `box-adb`
- [`MCP_TOOLS.md`](../MCP_TOOLS.md): tham chiếu 31 công cụ MCP (tự sinh từ source)
- [`FEATURES.vi.md`](FEATURES.vi.md): bảng tính năng & trạng thái
- [`CHANGELOG.vi.md`](CHANGELOG.vi.md): nhật ký thay đổi
- [`README.vi.md`](README.vi.md): giới thiệu & benchmark

---

## 1. Thành phần và kiến trúc

`box-adb` là một binary Rust đa năng; vai trò được chọn theo tên gọi hoặc lệnh đầu tiên:

| Cách gọi | Vai trò |
| :--- | :--- |
| `box-adb device <lệnh> ...` | CLI điều khiển thiết bị nhanh qua on-device agent |
| `box-adb <lệnh-adb> ...` | Tương thích Platform Tools `adb`, tự giải mã alias `-s <alias>` |
| `box-adb mcp` (hoặc binary tên `box-device-mcp`) | MCP server JSON-RPC 2.0 qua stdio cho AI agent |
| `box-adb mirror ...` (gọi `box-mirror`) | Cửa sổ chiếu màn hình + chuột/bàn phím + clipboard + âm thanh |
| `box-adb daemon start\|stop\|status` | Daemon host thường trú, zero-fork shell integration |
| `box-adb record ...` / `box-adb replay ...` | Ghi và phát lại thao tác |
| `box-adb init zsh\|bash\|powershell` | In hook shell để route lệnh `device` qua daemon |

```
AI agent / terminal
  └─ box-adb (host)
      ├─ box-client ── control socket ──► box-agent (Android: app_process + Rust JNI)
      │                                      ├─ UiAutomation / Accessibility tree (BoxLens)
      │                                      ├─ InputManager (touch/key/scroll/mouse), clipboard, display power
      │                                      ├─ NDK: AImageReader + VirtualDisplay, AMediaCodec H.264, AAudio
      │                                      └─ persistent /system/bin/sh
      ├─ Platform Tools adb ──► ADB server 127.0.0.1:5037 ──► thiết bị
      ├─ daemon nền (~/.config/box-adb/daemon.info)
      └─ box-mirror (GUI cửa sổ chiếu)
```

### Giao thức UI BoxLens

**BoxLens** là giao thức snapshot cây UI riêng của box-adb, do `box-agent` (Rust) phục vụ. Tên này tách hẳn khỏi `uiautomator` / `uiautomator2` của Android. Một snapshot BoxLens gồm metadata đa cửa sổ (type, layer, bounds, active/focused, title) và toàn bộ cây node (class, enabled, editable, password, path, actions). Host giữ một mirror BoxLens cho mỗi thiết bị, áp delta dạng splice (`UiDelta`) và invalidate theo sự kiện accessibility. Payload P5UI v1 cũ vẫn đọc được; marker/version của wire format là chi tiết nội bộ (`BOX_LENS_MARKER`, `BOX_LENS_WIRE_VERSION`).

### On-device agent (`box-agent`)
- Gồm `classes.dex` (bootstrap Java mỏng: `main`, `UiAutomation`, node facade `AccessibilityNodeInfo`) và thư viện native Rust.
- Bundle chứa **cả hai** thư viện: `libbox_agent.so` (ARM64) và `libbox_agent_x86_64.so` (emulator x86_64); agent chọn theo `getprop ro.product.cpu.abi`.
- `agent-id` là 24 ký tự hex = sha256 của `classes.dex` + `libbox_agent.so` (ARM64). Xem bằng `box-adb agent-info`.
- Khi gọi lệnh `device`, agent được tự copy vào `/data/local/tmp/box-adb-<agent-id>.dex` và `.so`; control socket là `box_adb_<agent-id>_ctrl`.
- Android chỉ cho **một** slot `UiAutomation` mỗi user. Agent mới sẽ tự bàn giao (stop) agent cũ trước khi chiếm slot; nếu slot đang bị process khác giữ, `ensure_ui_automation()` báo lỗi rõ ràng và tự thử kết nối lại mỗi 2 giây.
- Không có agent: một số lệnh UI (`dump-ui`, `find-text`) tự fallback sang `uiautomator dump` qua ADB (chậm hơn nhiều).

---

## 2. Cài đặt

### 2.1. Cài nhanh 1 lệnh

macOS / Linux:
```sh
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
```

Windows (PowerShell):
```powershell
irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
```

Installer tải bản release mới nhất, kiểm tra SHA-256, cài `box-adb` + `box-mirror`, cấu hình shell (`PATH`, `eval "$(box-adb init ...)"`, alias `adb` / `scrcpy`) và khởi chạy daemon.

### 2.2. Cài từ npm / npx (Node.js 18+)
```sh
npx -y @bizbox/box-adb --box-version
npx -y @bizbox/box-adb devices -l

# hoặc cài toàn cục
npm install -g @bizbox/box-adb
```
- Package chính `@bizbox/box-adb` tự chọn package platform phù hợp (`darwin-x64`, `darwin-arm64`, `linux-x64`, `win32-x64`), mỗi package chứa cả `box-adb` và `box-mirror`.
- Đặt `BOX_ADB_BIN` để ghi đè đường dẫn binary được chọn.
- Sau khi đã build release archive, stage package local bằng `node scripts/pack_npm.mjs` → `dist/npm/box-adb` và `dist/npm/box-adb-<platform>`.

### 2.3. Cài thủ công / offline
- Tải archive cho hệ điều hành tại [GitHub Releases](https://github.com/bizbox-asia/box-adb/releases), giải nén cùng `LICENSE`, `NOTICE`, `README`.
- Trên Windows dùng `box-adb.exe` / `box-mirror.exe`.
- Có thể tạo symlink `adb`, `scrcpy`, `box-device-cli`, `box-device-mcp`, `box-mirror` trỏ tới `box-adb`; binary tự nhận chế độ theo tên file.
- Nếu Platform Tools `adb` không nằm trong `PATH`: đặt `BOX_ADB_ADB_PATH=/đường/dẫn/adb`.
- Nếu `box-mirror` không nằm cạnh `box-adb` hoặc không trong `PATH`: đặt `BOX_ADB_MIRROR_PATH`.

### 2.4. Build từ source (developer)
```sh
scripts/build-box-adb-release.sh
```
- Cần Android SDK (`ANDROID_HOME` / `ANDROID_SDK_ROOT`), Android NDK (mặc định `ndk/28.2.13676358`) và Rust toolchain.
- Script build agent cho `aarch64-linux-android` và `x86_64-linux-android`, biên dịch Java bootstrap → `classes.dex`, tính `agent-id`, nhúng vào binary, tạo package `dist/box-adb-<version>-<platform>.tar.gz` kèm `BUILD_INFO.txt` và file `.sha256`.
- Các target host hỗ trợ: `macos-universal`, `x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-gnu`.
- Sau khi có release archive, stage package npm bằng `node scripts/pack_npm.mjs` → `dist/npm/box-adb` và `dist/npm/box-adb-<platform>`. Publish các thư mục platform trước, rồi tới thư mục chính `box-adb`.

### 2.5. Yêu cầu thiết bị
- Android 9+ (agent được build với `min-api 28`).
- Bật **USB debugging** và chấp nhận hộp thoại RSA khi cắm lần đầu.
- Platform Tools `adb` cho các lệnh tương thích ADB: `box-adb device ...` dùng agent nhúng sẵn (không fork binary `adb`), nhưng vẫn cần ADB server đang chạy để mở forward tới agent.

---

## 3. Kiểm tra nhanh sau khi cài

```sh
box-adb --box-version
box-adb agent-info
box-adb devices -l
box-adb device devices
box-adb device status pixel5
box-adb -s pixel5 device dump-ui --refresh | head -5
```

Ví dụ output thật:
```text
$ box-adb --box-version
box-adb 0.2.3

$ box-adb agent-info
agent-id=e18484ae43747890412b6e00

$ box-adb device devices
pixel5	08101FDD4000BP	Device	model=Pixel_5	device=redfin
-	emulator-5554	Device	model=Android_SDK_built_for_x86_64	device=emulator64_x86_64

$ box-adb device status pixel5
Serial:  08101FDD4000BP
Device:  Pixel 5 (redfin) Android 14
Wi-Fi:   192.168.1.5
```

---

## 4. Chọn thiết bị, alias và kết nối

### 4.1. Alias thiết bị
Alias lưu tại `~/.config/box-adb/devices.conf` (`%USERPROFILE%` trên Windows):
```sh
box-adb device alias list
box-adb device alias set pixel5 08101FDD4000BP
box-adb device alias remove pixel5
```

Sau khi đặt alias, mọi lệnh đều dùng được `pixel5` thay cho serial:
```sh
box-adb -s pixel5 device status
box-adb device status pixel5
box-adb -s pixel5 shell getprop ro.product.model
```

### 4.2. Thứ tự chọn đích
1. `-s <target>`, `--serial <target>`, `--serial=<target>` (target = serial hoặc alias).
2. Biến môi trường `ANDROID_SERIAL=<target>`.
3. Tham số target đặt cuối lệnh của nhiều subcommand (`box-adb device status pixel5`).
4. `-d` (USB) / `-e` (TCP/IP).
5. Nếu chỉ có **đúng một** thiết bị online, có thể bỏ qua target hoàn toàn.
6. Nếu có nhiều thiết bị online và không chọn đích, lệnh báo lỗi liệt kê các serial hiện có.

Lưu ý: với lệnh chuyển chế độ (`tcpip` / `usb`), nếu có nhiều thiết bị phải chọn `-s` tường minh (tránh khởi động lại adbd nhầm máy).

### 4.3. Kết nối USB trực tiếp (không qua ADB server)
```sh
box-adb device --direct-usb devices
box-adb mirror --direct-usb
```
Liệt kê thiết bị USB ADB trực tiếp (`vid/pid/product`) không cần ADB server (`device --direct-usb` chỉ hỗ trợ `devices`; dùng `box-adb mirror --direct-usb` để chiếu màn hình trực tiếp qua USB).

### 4.4. ADB server tuỳ chọn
Hỗ trợ `-H <host>`, `-P <port>`, `-L <socket>` ngay trước lệnh `box-adb` (hoặc env `ANDROID_ADB_SERVER_ADDRESS`, `ANDROID_ADB_SERVER_PORT`, `ADB_SERVER_SOCKET`):
```sh
box-adb -H 192.168.1.2 -P 5037 devices
box-adb -L tcp:127.0.0.1:5038 devices
```
Chọn backend bằng `--transport native|legacy-cli` (áp dụng cho `devices` trong `box-adb device`, hoặc `BOX_ADB_TRANSPORT`). Cờ `-d` (USB) và `-e` (TCP/IP) dùng được cho `get-state`, `get-serialno`, `get-devpath`, `wait-for-*`, `shell` và `mirror`.

### 4.5. Kết nối không dây (Wi-Fi)
```sh
# Android 11+: ghép đôi bằng Wireless debugging (ip:port lấy từ điện thoại + mã 6 số)
box-adb device pair 192.168.1.5:37123 123456

# Kết nối / ngắt
box-adb device connect 192.168.1.5:5555
box-adb device disconnect 192.168.1.5:5555

# Chuyển adbd sang TCP (mặc định cổng 5555) rồi quay lại USB
box-adb device tcpip 5555 pixel5
box-adb device usb pixel5

# Dạng top-level tương thích adb
box-adb tcpip 5555
box-adb usb

# Dò thiết bị quảng bá qua mDNS (output tương thích adb)
box-adb mdns services
box-adb mdns check
```

---

## 5. Tham chiếu lệnh `box-adb device`

Cú pháp chung:
```sh
box-adb [-s <target>] device <lệnh> [tham số...] [target]
```
- `box-adb device <lệnh> -h` in usage của lệnh đó.
- `[target]` có thể đặt ở cuối (không dùng `-s`) hoặc chọn trước bằng `-s`.
- Kết nối agent được giữ trong tiến trình CLI; với shell integration (`eval "$(box-adb init zsh)"`), lệnh đi qua daemon thường trú và nhanh hơn nhiều.

### 5.1. Danh mục lệnh nhanh

| Nhóm | Lệnh |
| :--- | :--- |
| UI automation | `dump-ui`, `find-text`, `scroll-to-find`, `tap-text`, `act-text` |
| Nhập liệu | `tap`, `long-press`, `swipe`, `key`, `type`, `clipboard`, `screen` |
| Hình ảnh | `screenshot` (alias `screencap`) |
| Ứng dụng & shell | `apps`, `launch`, `force-stop` (alias `stop`), `install`, `install-multiple`, `uninstall`, `shell`, `logcat` |
| File & cổng | `ls`, `pull`, `push`, `forward`/`forwards`/`kill-forward`, `reverse`/`reverses`/`kill-reverse` |
| Thiết bị & kết nối | `devices`, `status`, `alias`, `pair`, `connect`, `disconnect`, `tcpip`, `usb` |
| Host queries | `get-state`, `get-serialno`, `get-devpath`, `wait-for-*`, `exec-out`, `mdns services\|check` |
| Agent & cache | `upgrade-agent [--rollback]`, `ui-mirror [status\|invalidate]` (daemon fast path) |

---

### 5.2. Đọc và thao tác cây UI

#### `dump-ui`: đọc cây UI có cấu trúc
```sh
box-adb -s pixel5 device dump-ui
box-adb -s pixel5 device dump-ui --refresh
```
- Mặc định agent dùng cache/snapshot nếu cây chưa đổi; `--refresh` buộc đọc lại toàn bộ accessibility tree.
- Chỉ in các node "có thể tương tác hoặc có thông tin": `clickable`, có `text`, có `desc`, `scrollable`, `editable` hoặc `checkable`.
- Mỗi cửa sổ in một dòng `window ...` trước, rồi tới các node của cửa sổ đó.

Ví dụ output:
```text
window id=19391 type=system layer=1 active=false focused=false bounds=[0, 0, 1080, 136] title=""
window id=19463 type=application layer=0 active=true focused=true bounds=[0, 0, 1080, 2340] title="Home"
clickable=false center=(216, 71) id=com.android.systemui:id/clock desc="2:01\u{202f}AM" text="2:01\u{202f}" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["select"] window=19391 path=0/2/0/0/0/0/0/0
clickable=true center=(943, 1901) id= desc="Chrome" text="Chrome" class=android.widget.TextView enabled=true scrollable=false checked=false hint="" actions=["click", "long_click", "select", "focus"] window=19473 path=0/0/0/0/0/4/0/3
```

Ý nghĩa các trường:
- **Window:** `id`, `type` (`application`, `input_method`, `system`, `accessibility_overlay`, `other`), `layer`, `active`, `focused`, `bounds=[left, top, right, bottom]`, `title`.
- **Node:** `clickable`, `center=(x, y)`, `id` (resource id), `desc` (content description), `text`, `class`, `enabled`, `scrollable`, `checked`, `hint`, `actions` (danh sách action bitmask), `window` (id cửa sổ), `path` (đường dẫn trong cây, ví dụ `0/0/0/0/0/4/0/3`).
- Node có `password=true` luôn hiển thị `text="<password>"` (và hint bị che) trong `dump-ui`; cờ password vẫn còn nguyên để nhận diện field.
- Toạ độ `center`/`bounds` là pixel vật lý của màn hình hiện tại (thay đổi theo xoay màn hình).

#### `find-text`: tìm node trực tiếp trên máy
```sh
box-adb -s pixel5 device find-text 'text_contains=Settings'
box-adb -s pixel5 device find-text 'id_contains=search_action_bar'
box-adb -s pixel5 device find-text 'editable=true'
box-adb -s pixel5 device find-text 'clickable=true;text_contains=Allow'
```
Output khi tìm thấy:
```text
tap=(540, 1282) id="com.android.htmlviewer:id/webview" desc="" text="" clickable=true
```
Output khi không có:
```text
no match for "zzz_no_such_node"
```

Selector interface:
- **Query thường** (không có dấu `=`): tìm chuỗi con không phân biệt hoa thường trong `text`, `desc` hoặc `id`.
- **Selector có khoá** (nhiều điều kiện nối bằng `;`, tất cả phải đúng):

| Khoá | Ý nghĩa |
| :--- | :--- |
| `id_suffix=<v>` | resource id kết thúc bằng `<v>` |
| `id_contains=<v>` | resource id chứa `<v>` |
| `text=<v>` | text bằng đúng `<v>` |
| `text_contains=<v>` | text chứa `<v>` (không phân biệt hoa thường) |
| `desc_contains=<v>` | content description chứa `<v>` (không phân biệt hoa thường) |
| `class_contains=<v>` | tên class Android chứa `<v>` (ví dụ `EditText`, `Button`, `android.webkit.WebView`) |
| `enabled=true\|false` | trạng thái enabled |
| `clickable=true\|false` | có clickable không |
| `scrollable=true\|false` | có scrollable không |
| `checked=true\|false` | trạng thái checked |
| `editable=true\|false` | có editable không |
| `password=true\|false` | có phải field mật khẩu không |

> Lưu ý: không có khoá `id=` chính xác; dùng `id_suffix=` hoặc `id_contains=`. Khoá không nhận diện được sẽ không match (ví dụ `act-text 'id=com.android.systemui:id/key8' click` trả `ok=false node=-`; dùng `id_suffix=:id/key8`).

#### `scroll-to-find`: tìm node ngoài màn hình bằng cách cuộn
```sh
box-adb -s pixel5 device scroll-to-find 'text_contains=About phone'
box-adb -s pixel5 device scroll-to-find 'id_suffix=save' --max-swipes 3 --direction up
box-adb -s pixel5 device scroll-to-find 'text_contains=Comment' --direction=right --duration 250
```
- Cú pháp: `box-adb device scroll-to-find <selector> [--max-swipes N] [--direction up|down|left|right] [--duration MS] [--settle-ms MS] [serial_or_alias]`.
- Đọc lại cây UI trực tiếp bằng `findUiNode` trước mỗi lần tìm và sau mỗi lần vuốt; dùng bounds của node scrollable lớn nhất (hoặc bounds nội dung nếu không có node scrollable) để tạo cử chỉ vuốt.
- `--direction` là hướng nội dung di chuyển: `down` (mặc định) vuốt ngón tay lên để hiện nội dung phía dưới; `up` vuốt xuống; `right`/`left` cuộn ngang.
- Mặc định: `--max-swipes 5`, `--direction down`, `--duration 300`, `--settle-ms 200`.
- Khi tìm thấy: `tap=(x, y) id="..." desc="..." text="..." clickable=true swipes=N on <serial>`.
- Không tìm thấy: thoát mã lỗi khác 0 với `no UI node matches "..." after N swipe(s)` (hoặc `(reached end after N swipe(s))` khi cây UI ngừng thay đổi).

#### `tap-text`: tìm và chạm giữa node trong một lệnh
```sh
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
box-adb -s pixel5 device tap-text 'text_contains=Chrome'
```
Output: `Tapped text="Chrome" at (943, 1901) on 08101FDD4000BP`.

#### `act-text`: chạy action ngữ nghĩa (`uiPerform`)
Cú pháp:
```sh
box-adb -s pixel5 device act-text <selector> <action> [text] [target]
```
Ví dụ:
```sh
box-adb -s pixel5 device act-text 'editable=true' set-text "wifi"
box-adb -s pixel5 device act-text 'text_contains=Allow' click
box-adb -s pixel5 device act-text 'id_suffix=:id/key8' click
box-adb -s pixel5 device act-text 'scrollable=true' scroll-forward
```
Output: `set_text ok=true node=text="Search settings" on 08101FDD4000BP`.

Các action hỗ trợ (chấp nhận cả `-` lẫn `_`, ví dụ `scroll-forward` = `scroll_forward`):
`click`, `long-click`, `set-text`, `scroll-forward`, `scroll-backward`, `show-on-screen`, `expand`, `collapse`, `dismiss`, `check`, `uncheck`, `select`, `focus`, `copy`, `paste`, `cut`.

- `set-text` nhận thêm tham số `text`; các action khác không cần.
- `ok=true` nghĩa là Android `AccessibilityNodeInfo.performAction` trả `true`.
- Node phải có action tương ứng (xem mảng `actions` trong `dump-ui`); nếu không, `ok=false`.

---

### 5.3. Nhập liệu và điều khiển

| Lệnh | Cú pháp | Ghi chú |
| :--- | :--- | :--- |
| Chạm | `box-adb -s <target> device tap <x> <y>` | In `Tapped (x, y) on <serial>` |
| Nhấn giữ | `box-adb -s <target> device long-press <x> <y> [duration_ms]` | Mặc định 600 ms |
| Vuốt | `box-adb -s <target> device swipe <x1> <y1> <x2> <y2> [duration_ms]` | Mặc định 300 ms |
| Gửi phím | `box-adb -s <target> device key <keycode>` | In `Sent keycode <n> on <serial>` |
| Gõ chữ | `box-adb -s <target> device type <text> [--clear] [--no-paste]` | UTF-8/tiếng Việt/emoji qua clipboard; `--clear` xoá nội dung trước khi gõ; `--no-paste` chỉ đặt clipboard |
| Clipboard | `box-adb -s <target> device clipboard get`<br>`box-adb -s <target> device clipboard set <text> [--paste]` | `--paste` dán ngay vào field đang focus |
| Màn hình | `box-adb -s <target> device screen <on\|off\|wake>` | `wake` = bật display + gửi `KEYCODE_WAKEUP` (224) |

Keycode Android thường dùng: `3` Home, `4` Back, `24`/`25` Volume +/- , `26` Power, `66` Enter, `67` Del, `82` Menu, `187` App switch, `223` Sleep, `224` Wakeup. Số `0`–`9` là `7`–`16` (`KEYCODE_0=7` … `KEYCODE_9=16`).

Ví dụ:
```sh
box-adb -s pixel5 device tap 540 1200
box-adb -s pixel5 device swipe 540 1800 540 500 300
box-adb -s pixel5 device key 4
box-adb -s pixel5 device type "Xin chào 👋" --clear
box-adb -s pixel5 device clipboard set "hello" --paste
box-adb -s pixel5 device screen off
box-adb -s pixel5 device screen wake
```

Ghi chú `screen`:
- `screen off` tắt display qua `SurfaceControl` (Android 14+) / API tương ứng. Nếu máy đang cắm sạc và bật "Stay awake" (`settings get global stay_on_while_plugged_in` khác 0, thường là `7`), Android sẽ bật lại màn hình hoặc giữ màn hình sáng.
- `screen on` chỉ đặt display power mode ON; nếu máy đang ngủ (`mWakefulness=Dozing`) có thể vẫn OFF. Dùng `screen wake` để đánh thức (bật display + `KEYCODE_WAKEUP`), sau đó mở khoá bằng PIN nếu máy có khoá màn hình.

#### Mở khoá keyguard bằng PIN (ví dụ)
Với keyguard có PIN, có thể bấm keypad bằng `act-text` hoặc inject keycode số:
```sh
# Đánh thức + vuốt lên để hiện bàn phím PIN
box-adb -s pixel5 device screen wake
box-adb -s pixel5 device swipe 540 1800 540 500 300

# Cách 1: bấm từng phím trên keypad (selector theo resource id)
box-adb -s pixel5 device act-text 'id_suffix=:id/key8' click

# Cách 2: gửi keycode số (KEYCODE_8 = 15; KEYCODE_0 = 7)
box-adb -s pixel5 device key 15
```
Script kiểm chứng đầy đủ luồng keyguard/PIN (không lưu PIN trong repo):
```sh
scripts/check-keyguard.py --serial 08101FDD4000BP --pin <PIN>
# hoặc: BOX_KEYGUARD_PIN=<PIN> scripts/check-keyguard.py --serial 08101FDD4000BP
```
Checks: `keyguard-dump` (bouncer + `pinEntry` `text="<password>"` + keypad), `pin-redaction`, `keypad-unlock`, `keycode-unlock`.

#### `screenshot` / `screencap`: chụp màn hình
```sh
box-adb -s pixel5 device screenshot out.jpg        # full, 1080x2340
box-adb -s pixel5 device screenshot preview.jpg 720 # warm 720p, 332x720
```
- `[save_path]` mặc định `screenshot.jpg`; `[max_size]` mặc định `0` = kích thước native.
- `max_size <= 720` dùng warm frame reader (`AImageReader` + `VirtualDisplay`) cho tốc độ nhanh; `max_size=0` dùng `UiAutomation.takeScreenshot()` (full) hoặc khung shared-memory nếu `box-mirror` đang chạy.
- Ghi atomic (file tạm cùng thư mục + rename); thử lại fast socket tối đa 3 lần (giới hạn 5 giây), rồi fallback `screencap -p` với cùng phép scale và JPEG q85. Khi lỗi, file đích bị xoá để không nhầm khung hình cũ là ảnh mới.
- Output: `Saved 1080x2340 screenshot -> out.jpg (225674 bytes)`.

---

### 5.4. Ứng dụng, shell và logcat

| Lệnh | Cú pháp | Ghi chú |
| :--- | :--- | :--- |
| Liệt kê app | `box-adb -s <target> device apps [filter]` | In mỗi package một dòng (app bên thứ ba) |
| Mở app | `box-adb -s <target> device launch <package>` | In `Launched <pkg> on <serial>` |
| Dừng app | `box-adb -s <target> device force-stop <package>` (alias `stop`) | Validate tên package |
| Cài APK | `box-adb -s <target> device install [-r\|-t\|-d\|-g\|-l] <apk_path>` | Mặc định `-r` (replace); `-g` cấp quyền, `-d` cho downgrade |
| Cài split APK | `box-adb -s <target> device install-multiple [-r\|-t\|-d\|-g\|-l] <apk_path>...` | Cài nhiều APK trong một `pm` session (`install-create`/`install-write`/`install-commit`; alias `install-multi-package`; truyền target qua `-s`) |
| Gỡ app | `box-adb -s <target> device uninstall [-k] <package> --yes` | Bắt buộc `--yes`; `-k` giữ dữ liệu |
| Shell | `box-adb -s <target> device shell [-t\|-T\|-n] <command...>` | `-t` PTY, `-T` tắt PTY, `-n` đóng stdin |
| Logcat | `box-adb -s <target> device logcat [filter] [-d] [-t N\|--lines N]` | Mặc định 50 dòng |

Ví dụ:
```sh
box-adb -s pixel5 device apps
box-adb -s pixel5 device apps browser
box-adb -s pixel5 device launch com.android.settings
box-adb -s pixel5 device force-stop com.android.settings
box-adb -s pixel5 device install -r -g app.apk
box-adb -s pixel5 device install-multiple base.apk split_config.arm64.apk
box-adb -s pixel5 device uninstall com.example.app --yes
box-adb -s pixel5 device shell -T -n 'getprop ro.product.model'
box-adb -s pixel5 device shell -n 'id'
box-adb -s pixel5 device logcat -d -t 50
box-adb -s pixel5 device logcat ActivityManager -d -t 20
```
> Mẹo: `device shell` dùng `shell,v2`; trong script không tương tác, thêm `-n` (đóng remote stdin) để lệnh kết thúc gọn và nhận đủ output. Với lệnh shell đơn giản, có thể dùng `box-adb -s <target> shell "<cmd>"` (pass-through Platform Tools) hoặc `box-adb -s <target> shell -T -n "<cmd>"`.

---

### 5.5. File và port

| Lệnh | Cú pháp | Ghi chú |
| :--- | :--- | :--- |
| Liệt kê thư mục | `box-adb -s <target> device ls [remote_path]` | Mặc định `/sdcard`; in `size mode name` |
| Pull | `box-adb -s <target> device pull <remote_path> [local_path]` | Tải file từ máy về host |
| Push | `box-adb -s <target> device push <local_path> <remote_path>` | In `Pushed <local> -> <remote> (N bytes)` |
| Forward | `box-adb -s <target> device forward [--no-rebind] <local> <remote>` | Ví dụ `tcp:9222 localabstract:chrome_devtools_remote` |
| List forward | `box-adb -s <target> device forward --list` hoặc `forwards` | |
| Xoá forward | `box-adb -s <target> device forward --remove <local>` hoặc `kill-forward <local>` | `--remove-all` để xoá hết |
| Reverse | `box-adb -s <target> device reverse [--no-rebind] <remote> <local>` | |
| List reverse | `box-adb -s <target> device reverse --list` hoặc `reverses` | |
| Xoá reverse | `box-adb -s <target> device reverse --remove <remote>` hoặc `kill-reverse <remote>` | `--remove-all` để xoá hết |

Ví dụ:
```sh
box-adb -s pixel5 device ls /sdcard/Download
box-adb -s pixel5 device pull /sdcard/Download/photo.jpg ./photo.jpg
box-adb -s pixel5 device push ./photo.jpg /sdcard/Download/photo.jpg
box-adb -s pixel5 device forward tcp:9222 localabstract:chrome_devtools_remote
box-adb -s pixel5 device forward --list
box-adb -s pixel5 device forward --remove tcp:9222
box-adb -s pixel5 device reverse tcp:8080 tcp:8080
box-adb -s pixel5 device reverse --list
box-adb -s pixel5 device reverse --remove tcp:8080
```

---

### 5.6. Quản lý agent

```sh
box-adb agent-info
box-adb device upgrade-agent pixel5
box-adb device upgrade-agent pixel5 --rollback
```
- `upgrade-agent`: dừng các agent control cũ, backup agent đang chạy (PID mới nhất) vào `/data/local/tmp/box-adb-rollback.dex` và `/data/local/tmp/box-adb-rollback.so`, triển khai agent nhúng trong binary và khởi động lại.
- `upgrade-agent --rollback`: khôi phục ảnh backup `/data/local/tmp/box-adb-rollback.{dex,so}` rồi khởi động agent. Cần đã chạy `upgrade-agent` ít nhất một lần trước đó.
- Output: `Agent <agent-id> ready on <serial>` / `Agent rolled back on <serial>`.

---

## 6. Daemon và shell integration (zero-fork)

`box-adb device ...` gọi trực tiếp vẫn nhanh (dùng agent trên máy), nhưng để đạt độ trễ ~1–12 ms với zero `fork+exec`/`dyld`, dùng daemon nền:
```sh
box-adb daemon start
box-adb daemon status
box-adb daemon stop

# Thêm vào ~/.zshrc / ~/.bashrc:
eval "$(box-adb init zsh)"    # hoặc bash / powershell
```

- Daemon giữ cache danh sách thiết bị trong RAM và các kết nối `RemoteClient` nóng tới từng máy.
- Thông tin daemon ghi tại `~/.config/box-adb/daemon.info` (dòng `<port> <token> <pid>`, quyền `0600`, port ngẫu nhiên bind trên `127.0.0.1`).
- Hook shell route các lệnh `device ...` và `--box-version` sang daemon qua TCP nội bộ; lệnh chuyển chế độ (`tcpip`/`usb`) vẫn chạy đường riêng.
- Nếu daemon chưa chạy, hook tự `box-adb daemon start`.

### UI mirror cache (chỉ có qua daemon)
Khi dùng shell hook, daemon giữ mirror snapshot UI per-device (đọc nhanh, áp delta):
```sh
eval "$(box-adb init zsh)"
box-adb -s pixel5 device dump-ui --refresh >/dev/null
box-adb -s pixel5 device ui-mirror status
# serial=08101FDD4000BP seq=4 nodes=63 windows=2 stale=false source=delta shm=/var/folders/.../box-adb-ui-08101FDD4000BP.bin

box-adb -s pixel5 device ui-mirror invalidate
# invalidated 08101FDD4000BP
```
- `status` hiển thị: `seq`, `nodes`, `windows`, `stale`, `source` (`full` hoặc `delta`), đường dẫn file shm.
- `invalidate` xoá cache, buộc lần đọc sau lấy lại toàn bộ.
- Lưu ý: `box-adb device ui-mirror ...` chỉ route được qua daemon fast path (đã `eval "$(box-adb init zsh)"`); gọi trực tiếp binary không qua hook sẽ báo `unknown device command "ui-mirror"`.
- File mirror nằm trong thư mục tạm hệ thống (`$TMPDIR/box-adb-ui-<serial>.bin` trên macOS), quyền `0600`, có CRC32 và redact password trước khi publish.

---

## 7. Ghi và phát lại thao tác (`record` / `replay`)

### 7.1. Ghi
```sh
box-adb record start                 # mặc định ~/.config/box-adb/actions.jsonl
box-adb record start --file demo.jsonl
box-adb record status
box-adb record show --last 10
box-adb record show --raw
box-adb record stop
box-adb record clear
```
- File ghi mặc định `~/.config/box-adb/actions.jsonl`; trạng thái bật/tắt ở `~/.config/box-adb/record.conf`.
- Biến môi trường `BOX_ADB_RECORD=1|0|<path>` ghi đè cho một lệnh.
- File ghi mới tạo với quyền `0600`; `record start` cũng siết quyền file đã tồn tại.
- Mỗi dòng JSONL tương ứng một bước `box-adb device ...`: `argv`, `ok`, `ms`, `target` (`id`, `text`, `desc`, `bounds`), và (nếu có) `when` / `else`, `retries`, `wait` / `expect`, `timeout_ms`, `poll_ms`, `settle_ms`, `adb_server`, `adb_serial`.

### 7.2. Phát lại
```sh
box-adb replay                      # file mặc định, mặc định --semantic
box-adb replay demo.jsonl --dry-run
box-adb replay demo.jsonl --semantic
box-adb replay demo.jsonl --exact
box-adb replay demo.jsonl --from 2 --to 5 --delay 300 --keep-going
box-adb replay demo.jsonl --json
```
- Mặc định **semantic**: với `tap`/`long-press`, tự tìm lại node UI theo danh tính tổ hợp (`id` + `text` + `desc`) thay vì dùng toạ độ cũ; fallback toạ độ nếu node đã biến mất.
- `--exact`: dùng lại toạ độ đã ghi.
- `--dry-run`: chỉ in các bước, không chạm thiết bị.
- `--keep-going`: tiếp tục khi một bước lỗi.
- `--from N` / `--to N`: chọn khoảng bước (1-based).
- `--delay MS`: sleep giữa các bước.
- `--quiet`, `--json`: ít output / summary dạng JSON.
- Guard `wait` / `expect`: bước có thể mang điều kiện UI JSON, ví dụ:
```json
{
  "argv": ["tap", "393", "702"],
  "wait": { "ui": { "id_suffix": "search_action_bar_title" } },
  "expect": { "ui": { "text_contains": "Search settings" } },
  "timeout_ms": 5000,
  "poll_ms": 150,
  "settle_ms": 150
}
```
  - `wait` poll trước mỗi lần thử; hết hạn thì **bỏ qua** action.
  - `expect` poll sau action; sai thì báo lỗi (và được thử lại nếu đặt `retries`).
  - Mỗi điều kiện có thể dùng `ui` (xuất hiện) và/hoặc `ui_absent` (biến mất) với selector gồm `id_suffix`, `text_contains`, `desc_contains`, `clickable` (hoặc tổ hợp `all`). Mặc định `timeout_ms=5000`, `poll_ms=150`, `settle_ms=150`.
- Rẽ nhánh `when` / `else` và `retries`: mỗi bước có thể chọn `argv` thay thế dựa trên lần đọc UI mới, và thử lại khi thực thi hoặc `expect` thất bại. Mỗi lần thử lại đều **đọc lại cây UI**, đánh giá lại `when` và `wait` trước khi thực hiện lại (không dùng toạ độ/trạng thái cũ):
```json
{
  "argv": ["tap-text", "id_suffix=login"],
  "when": { "ui": { "text_contains": "Sign in" } },
  "else": ["tap-text", "id_suffix=continue"],
  "retries": 2,
  "expect": { "ui_absent": { "text_contains": "Sign in" } }
}
```
  - Nếu `when` không khớp và không có `else`, bước đó được bỏ qua.
  - `retries` trong khoảng `0..=10` (mặc định `0`). Tóm tắt replay báo `branches_then`, `branches_else` và `retries`.

Ví dụ nhanh:
```sh
box-adb record start demo.jsonl
box-adb -s pixel5 device tap 540 1200
box-adb -s pixel5 device tap-text 'id_contains=search_action_bar'
box-adb record stop
box-adb record show demo.jsonl
box-adb replay demo.jsonl --dry-run
box-adb replay demo.jsonl --semantic
```

---

## 8. Các lệnh top-level tương thích `adb`

Mọi lệnh `adb` đều đi thẳng qua Platform Tools `adb`, giữ nguyên cú pháp/output/mã thoát, đồng thời giải mã alias `-s`:
```sh
box-adb devices -l
box-adb -s pixel5 shell getprop ro.product.model
box-adb -s pixel5 push ./app.apk /data/local/tmp/app.apk
box-adb -s pixel5 pull /sdcard/Download/photo.jpg ./photo.jpg
box-adb -s pixel5 logcat -d -t 20
```

Một số lệnh được implement native (không fork `adb`):
```sh
box-adb -s pixel5 get-state          # device
box-adb -s pixel5 get-serialno       # 08101FDD4000BP
box-adb -s pixel5 get-devpath        # ví dụ usb:339738624X
box-adb -s pixel5 exec-out screencap -p > out.png
box-adb wait-for-device
box-adb wait-for-recovery
box-adb -s pixel5 wait-for-usb-device
box-adb -s pixel5 wait-for-disconnect
box-adb -s pixel5 shell -T -n 'getprop ro.product.model'
box-adb -s pixel5 shell -t 'echo interactive'
box-adb mdns services
box-adb mdns check
```
- `mdns services` in `List of discovered mdns services` rồi tới các dòng `instance\tservice_type\tip:port` từ ADB server, khớp định dạng `adb mdns services`; `mdns check` kiểm tra mDNS daemon.
- `get-state`, `get-serialno`, `get-devpath`, `exec-out`, `mdns` và `wait-for-*` cũng chạy được dưới dạng `box-adb device <lệnh>`; `-s <target>` có thể đặt ngay trước `device` hoặc `mirror` (`box-adb -s pixel5 device status`, `box-adb -s pixel5 mirror`).
- `wait-for-[<transport>-]<state>`: `transport` = `any`, `usb`, `local`; `state` = `device`, `recovery`, `sideload`, `bootloader`, `rescue`, `disconnect` (có thể nối thêm command phía sau để chạy khi wait xong).
- `shell -t` (một lần chỉ xin PTY nếu stdin là terminal; hai lần `-t -t` ép PTY), `-T` tắt PTY, `-n` đóng stdin.
- Plain `box-adb shell "<cmd>"` (không có cờ PTY) đi qua Platform Tools `adb` như bình thường. Dùng `box-adb -s <target> shell -T -n "<cmd>"` khi script cần `shell,v2` native không PTY.

---

## 9. `box-mirror` / `box-adb mirror`

### 9.1. Chạy
```sh
box-adb mirror
box-adb mirror -s pixel5
box-adb mirror -s pixel5 -m 1280 --max-fps 30 --always-on-top --window-title "Pixel 5"
box-adb mirror -s pixel5 -Sw -t
box-adb mirror -s pixel5 --audio
box-adb mirror -s pixel5 -r out.h264
box-adb mirror -s pixel5 --keymap game.cfg
box-adb mirror -s pixel5 --list-displays
box-adb mirror -s pixel5 --display-id=2
box-adb mirror -s pixel5 --new-display=1920x1080/420
box-adb mirror -s pixel5 --video-source=camera --camera-facing=back --camera-size=1920x1080
box-adb mirror -s pixel5 --keyboard=uhid --mouse=uhid
box-adb mirror -s pixel5 --otg
box-adb mirror -s pixel5 --otg --gamepad=aoa
box-adb mirror -s pixel5 --audio-source=mic
box-adb mirror -s pixel5 --no-video --audio
box-adb mirror -s pixel5 --start-app=com.android.chrome
box-adb mirror -s pixel5 --start-app=?chrome
box-adb mirror -s pixel5 --keep-active
box-adb mirror -s pixel5 --pause-on-exit=if-error
box-adb mirror -s pixel5 --no-clipboard-autosync
box-adb mirror -s pixel5 --legacy-paste
box-adb mirror -s pixel5 --print-fps
box-adb mirror -s pixel5 --no-window -r out.h264
box-adb mirror -s pixel5 --v4l2-sink=/dev/video10

# Gọi trực tiếp binary box-mirror (cùng chức năng)
box-mirror -s pixel5 -m 1024
```
`box-adb mirror` tìm binary `box-mirror` cạnh `box-adb`, trong `PATH`, hoặc theo `BOX_ADB_MIRROR_PATH`.

### 9.2. Đầy đủ tham số

| Tham số | Ý nghĩa | Mặc định |
| :--- | :--- | :--- |
| `-s`, `--serial <target>` | Chọn thiết bị (serial/alias) | `ANDROID_SERIAL` / thiết bị duy nhất |
| `<target>` (cuối lệnh) | Chọn thiết bị không cần `-s` | - |
| `-d`, `--select-usb` | Chỉ chọn thiết bị USB | tắt |
| `-e`, `--select-tcpip` | Chỉ chọn thiết bị TCP/IP | tắt |
| `-S`, `--screen-off`, `--turn-screen-off` | Tắt màn hình khi bắt đầu chiếu | tắt |
| `-w`, `--stay-awake` | Giữ máy thức (đặt `stay_on_while_plugged_in=7`, tự restore khi thoát) | tắt |
| `-t`, `--show-touches` | Hiện chấm chạm (đặt `show_touches=1`, tự restore) | tắt |
| `--always-on-top` | Cửa sổ luôn nổi trên cùng | tắt |
| `--window-title <title>` | Tiêu đề cửa sổ | - |
| `--audio` | Bật thu âm thanh | tắt (audio **off** mặc định) |
| `--audio-source mic\|output` | Chọn nguồn thu audio; `mic` thu micro thiết bị (đồng thời bật audio), `output`/`playback` chưa hỗ trợ | `mic` |
| `--no-video` | Phiên chỉ audio: không có luồng video, cửa sổ điều khiển nhỏ (cần `--audio`) | tắt |
| `--start-app <name>` | Mở app khi phiên bắt đầu: tên package, hoặc `?name` để khớp tên app; tiền tố `+` force-stop app trước | - |
| `--pause-on-exit[=true\|false\|if-error]` | Chờ Enter sau khi phiên kết thúc (cờ trần = `true`) | `false` |
| `--power-off-on-close` | Tắt màn hình thiết bị khi đóng cửa sổ | tắt |
| `--no-cleanup` | Không khôi phục cài đặt thiết bị (stay-awake, show-touches, trạng thái màn hình) khi thoát | tắt |
| `--keep-active` | Giả lập thao tác người dùng mỗi 4 giây để màn hình không tự tắt (cần embedded agent) | tắt |
| `--clipboard-autosync`, `--no-clipboard-autosync` | Bật/tắt đồng bộ clipboard tự động (host → thiết bị trước khi paste, thiết bị → host khi đổi); cờ sau thắng | bật |
| `--legacy-paste` | Gõ nội dung clipboard host thành key event khi paste thay vì ghi clipboard thiết bị | tắt |
| `--print-fps` | In fps video đo được mỗi giây một lần | tắt |
| `--no-window` | Chạy không có cửa sổ (chỉ ghi hình / audio); kết thúc khi thiết bị mất kết nối hoặc Ctrl+C | tắt |
| `--v4l2-sink <path>` | Ghi màn hình mirror vào V4L2 loopback device (Linux) dạng YUYV cho video call / streaming | - |
| `--direct-usb` | Nói chuyện với thiết bị qua USB trực tiếp (ADB server in-process trên USB ADB interface); fallback về ADB server khi USB không dùng được | tắt |
| `--no-audio`, `--no-audio-playback` | Giữ tắt audio (ghi đè `--audio` trước đó) | tắt |
| `-m`, `--max-size <px>` | Kích thước cạnh dài tối đa của video | `1280` |
| `--max-fps <fps>` | Giới hạn FPS | - |
| `-r`, `--record <path>` | Ghi luồng video | - |
| `--keymap <path>` | Nạp file keymap tuỳ chỉnh | - |
| `--list-displays` | Liệt kê display của thiết bị (`List of displays:` + dòng `--display-id`) rồi thoát | - |
| `--display-id <id>` | Chiếu một display có sẵn theo id | `0` |
| `--new-display[=WIDTHxHEIGHT[/DPI]]` | Tạo và chiếu một virtual display riêng; bỏ trống kích thước/dpi để dùng kích thước/density của màn hình chính | - |
| `--video-source display\|camera` | Nguồn video: màn hình hoặc camera | `display` |
| `--camera-facing front\|back\|external` | Mặt camera khi dùng `--video-source=camera` | camera đầu tiên |
| `--camera-size <WIDTHxHEIGHT>` | Kích thước camera capture cố định | kích thước tốt nhất trong `--max-size` |
| `--otg` | Chế độ OTG qua USB dùng AOA HID (không cần adb, không có video); bàn phím và chuột mặc định `aoa` | tắt |
| `--keyboard sdk\|uhid\|aoa\|disabled` | Đường input bàn phím (`uhid` dùng `/dev/uhid` trên thiết bị, cần embedded agent; `aoa` cần `--otg`) | `sdk`, hoặc `aoa` khi có `--otg` |
| `--mouse sdk\|uhid\|aoa\|disabled` | Đường input chuột (cùng chế độ như bàn phím) | `sdk`, hoặc `aoa` khi có `--otg` |
| `--gamepad[=sdk\|uhid\|aoa\|disabled]` | Đường input gamepad; cờ trần hoặc `-G` để bật (UHID, hoặc AOA khi có `--otg`) | `disabled` |
| `-K`, `-M`, `-G` | Viết tắt cho `--keyboard`, `--mouse`, `--gamepad` không kèm giá trị | tắt |

Có thể ghép cờ ngắn: `-Swt` = `-S -w -t`; `-s<target>`, `-m1280`, `-rout.h264` cũng được nhận.

Chế độ OTG (`--otg`) bỏ hẳn adb và video: mở thiết bị USB được chọn, chuyển sang Android Open Accessory (AOA v2), đăng ký các HID device cần thiết (bàn phím, chuột, gamepad) và chuyển input từ một cửa sổ capture nhỏ. Ở chế độ OTG chỉ nhận mode `aoa` và `disabled`, đồng thời từ chối `--audio`, `--record`, `--list-displays`, tuỳ chọn display/camera và các cờ màn hình. Mode `aoa` ngoài `--otg` cũng bị từ chối. `--keyboard`/`--mouse`/`--gamepad` phải truyền giá trị tách rời hoặc dạng `=`.

Audio (`--audio`) truyền PCM stereo 48 kHz từ thiết bị. `--audio-source=mic` thu micro thiết bị (nguồn duy nhất agent hỗ trợ); `--audio-source=output`/`playback` (thu toàn bộ audio phát ra) bị từ chối vì cần `MediaProjection` mà agent không có. `--no-video --audio` chạy phiên chỉ audio với cửa sổ điều khiển nhỏ (quick bar + phím tắt, không có luồng video); các tuỳ chọn chỉ dành cho video (`--record`, cờ display/camera) bị từ chối trong chế độ này.

`--start-app` mở app khi phiên mirror đã sẵn sàng (trên màn hình chính): truyền tên package (`com.android.chrome`), hoặc `?name` để khớp tên app đã cài theo tiền tố, không phân biệt hoa thường (`?chrome`; cần embedded agent của box-adb). Tiền tố `+` force-stop app trước (`+?chrome`). Không dùng được cùng `--otg`.

`--pause-on-exit` chờ Enter khi cửa sổ đóng (hữu ích khi chạy từ terminal hay bị đóng ngay); `--pause-on-exit=if-error` chỉ dừng khi phiên lỗi. `--power-off-on-close` tắt màn hình thiết bị khi thoát, `--no-cleanup` bỏ qua việc khôi phục cài đặt thiết bị (stay-awake, show-touches, trạng thái màn hình), và `--keep-active` báo thao tác người dùng trên thiết bị mỗi 4 giây để màn hình không tự tắt trong lúc mirror.

Clipboard mặc định đồng bộ tự động: clipboard host được đẩy sang thiết bị trước khi paste, và thay đổi clipboard trên thiết bị được kéo về host. `--no-clipboard-autosync` tắt cả hai chiều (paste vẫn gửi phím PASTE cho clipboard hiện có trên thiết bị, và copy/cut không ghi đè clipboard host nữa). `--legacy-paste` gõ nội dung clipboard host thành chuỗi key event khi paste, dành cho thiết bị không nhận clipboard ghi bằng API.

`--no-window` chạy phiên không có cửa sổ: hữu ích khi ghi hình bằng `-r` hoặc khi chỉ truyền audio. Phiên chạy tới khi thiết bị mất kết nối hoặc Ctrl+C; `--print-fps`, `--keep-active` và đồng bộ clipboard vẫn hoạt động.

`--v4l2-sink` (chỉ Linux) ghi frame đã giải mã dạng YUYV vào V4L2 loopback device (`v4l2loopback`, ví dụ `/dev/video10`) để app video call hoặc streaming dùng màn hình điện thoại như webcam. Dùng được cùng hoặc không cùng `--no-window`, nhưng không kết hợp được với `--no-video` hay `--otg`.

`--direct-usb` chạy ADB server in-process trên USB ADB interface (`nusb` + CNXN/AUTH bằng `~/.android/adbkey`), để mirror chạy được mà không cần ADB server của Platform Tools: dừng server trước (`adb kill-server`) vì nó giữ USB interface. Không thể kết hợp với `-e`/`--select-tcpip`; khi không mở được thiết bị USB (ví dụ ADB server vẫn đang chạy), box-mirror cảnh báo và fallback về ADB server.

Các cờ `scrcpy` được nhận nhưng **chưa hỗ trợ** (in cảnh báo và bỏ qua): `--no-playback`, `-b`/`--video-bit-rate`/`--bit-rate`, `--port`, `--tcpip`, `--crop`, `--orientation` (và dạng `--flag=value`).

### 9.3. Ghi màn hình
- `-r <path>` ghi **raw Annex-B H.264 stream** (không phải MP4); nếu đặt đuôi khác `.h264` sẽ có cảnh báo.
- Có thể chuyển sang MP4 bằng ffmpeg, ví dụ:
```sh
box-adb mirror -s pixel5 -r capture.h264
ffmpeg -r 30 -i capture.h264 -c copy capture.mp4
```

### 9.4. Phím tắt điều khiển cửa sổ

Trên macOS dùng **Option** / **Cmd**; Linux & Windows dùng **Alt** / **Ctrl** (đóng cửa sổ bằng `Alt+F4` trên Windows/Linux).

| Thao tác | Phím |
| :--- | :--- |
| Tắt màn hình điện thoại | `Option/Alt+O` hoặc nút **Screen-Off** trên Quick Bar |
| Bật lại màn hình | `Option/Alt+Shift+O` |
| Home / Back / Đa nhiệm | `Option/Alt+H` / `B` / `S`, chuột giữa (Home), chuột phải (Back/đánh thức) |
| Nguồn / Tăng & giảm âm lượng | `Option/Alt+P` / `Up` / `Down` |
| Lưu ảnh chụp | Nút **Shot** trên Quick Bar (`screenshot.png`) |
| Mở / đóng thanh thông báo | `Option/Alt+N` / `Shift+N` |
| Clipboard | `Cmd/Ctrl+C` / `X` / `V` (hoặc `Option+V` trên macOS) |
| Chọn tất cả / Undo / Redo | `Cmd/Ctrl+A` / `Z` / `Shift+Z` |
| Phóng to / thu nhỏ (pinch) | `Ctrl+Drag` hoặc `Option/Alt+Drag` |
| Nạp lại file keymap | `Option/Alt+R` |
| Đóng cửa sổ | `Cmd+Q` / `Cmd+W` (macOS) · `Alt+F4` (Linux/Windows) |

### 9.5. Keymap tuỳ chỉnh
File keymap dạng dòng `khoá=giá trị` (phân cách bằng `,`):
```text
# toggle=phím bật/tắt keymap (mặc định `)
toggle=`
# tap=phím,nx,ny (toạ độ chuẩn hoá 0..1 theo màn hình)
tap=space,0.85,0.75
tap=e,0.5,0.9
# dpad=up,down,left,right,cx,cy,radius
dpad=w,s,a,d,0.2,0.75,0.12
```
- `#` bắt đầu comment; dòng trống bỏ qua.
- Toạ độ là tỉ lệ 0..1 của màn hình điện thoại; `radius` của dpad bị clamp trong `0.01..0.5`.
- Dùng `box-adb mirror -s pixel5 --keymap game.cfg`; bấm phím `toggle` để bật/tắt keymap.

### 9.6. Dọn dẹp khi thoát
Khi đóng cửa sổ, `box-mirror` tự:
- khôi phục `stay_on_while_plugged_in` và `show_touches` về giá trị cũ;
- bật lại màn hình nếu đã tắt;
- xoá file shared-memory frame tạm (`$TMPDIR/box-adb-shm-<serial>.bin`, hoặc `/dev/shm` trên Linux nếu có);
- dừng legacy server nếu có.

---

## 10. MCP server (`box-adb mcp`)

### 10.1. Khởi chạy & đăng ký với AI agent

Server chạy qua stdio JSON-RPC 2.0:
```sh
box-adb mcp
# hoặc binary đặt tên box-device-mcp
box-device-mcp
```

Đăng ký với OpenCode (`~/.config/opencode/opencode.json` hoặc `opencode.jsonc`):
```json
{
  "mcp": {
    "box-adb": {
      "type": "local",
      "command": ["/path/to/box-adb", "mcp"],
      "enabled": true
    }
  }
}
```
Đăng ký với client dùng chuẩn `mcpServers` (Claude Desktop / Cursor / nhiều agent khác):
```json
{
  "mcpServers": {
    "box-adb": {
      "command": "/path/to/box-adb",
      "args": ["mcp"]
    }
  }
}
```
Trên Windows dùng `/path/to/box-adb.exe`.

### 10.2. Giao thức & kiểm tra handshake

- JSON-RPC 2.0 qua stdio; hỗ trợ cả JSON mỗi dòng (newline-delimited) lẫn framing `Content-Length: <n>`.
- Method hỗ trợ: `initialize`, `ping`, `tools/list`, `tools/call` (các message không có `id` là notification, không trả lời).
- `initialize` trả `protocolVersion: "2024-11-05"`, `capabilities: {"tools": {}}`, `serverInfo: {"name":"box-device-mcp","version":"0.2.3"}`.
- `tools/call` trả `result.content[0].text` là JSON string; lỗi tool trả `isError: true` và text mô tả lỗi.

Handshake thử nhanh:
```sh
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | box-adb mcp
```
Output:
```json
{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"tools":{}},"protocolVersion":"2024-11-05","serverInfo":{"name":"box-device-mcp","version":"0.2.3"}}}
```

Gọi tool thật (ví dụ):
```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_device_status","arguments":{"serial":"pixel5"}}}' \
  | box-adb mcp
```
Kết quả (rút gọn phần text):
```json
{
  "android_version": "14",
  "device": "redfin",
  "model": "Pixel 5",
  "serial": "08101FDD4000BP",
  "transport": "fast_socket",
  "wifi_ip": "192.168.1.5"
}
```

Kiểm tra số tool:
```sh
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize"}' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' | box-adb mcp
```
`tools/list` hiện trả 31 tool.

### 10.3. Chọn thiết bị & chế độ an toàn

- Mọi tool thiết bị nhận tham số `serial` (serial hoặc alias trong `devices.conf`). Nếu chỉ có 1 thiết bị online có thể bỏ qua; nếu nhiều thiết bị mà thiếu `serial`, tool báo lỗi liệt kê các serial đang kết nối.
- Biến môi trường:
  - `BOX_REMOTE_READ_ONLY_SHELL=1`: loại `box_shell` và `box_reverse_add` khỏi `tools/list` và từ chối gọi chúng; vẫn giữ `box_shell_ro` (whitelist chỉ đọc).
  - `BOX_REMOTE_ADB_ONLY=1`: buộc các đường dùng agent (`box_screen`, session MCP) fallback sang ADB thường (dùng để test không cần fast agent).
- `box_shell_ro` chỉ cho phép các lệnh đọc an toàn: `getprop`, `wm size`, `wm density`, `uname ...`, `dumpsys account`, `dumpsys window [displays|windows|policy|tokens|animator|lastanr]`, `pm list packages ...`, `settings get global|secure|system <key>`, `pidof <pkg>`, `pgrep <name>`, `content query --uri content://...`. Không cho phép shell meta (`;`, `|`, `&`, `>`, `<`, `$`, backtick, newline).
- `box_fs_push` chỉ cho phép ghi vào `/sdcard/` hoặc `/data/local/tmp/` (không có `..`).
- `box_app_uninstall` yêu cầu `confirm: true`; `box_device_force_stop` yêu cầu `confirm: true` khi xoá dữ liệu (`clear_data: true`) hoặc khi dừng app đang foreground.

### 10.4. Danh sách 31 công cụ

#### Devices (5)
| Tool | Tham số chính | Ví dụ `arguments` |
| :--- | :--- | :--- |
| `box_device_list` | - | `{}` |
| `box_device_status` | `serial` | `{"serial":"pixel5"}` |
| `box_device_pair` | `addr`*, `pairing_code`* | `{"addr":"192.168.1.5:37123","pairing_code":"123456"}` |
| `box_device_connect` | `addr`* | `{"addr":"192.168.1.5:5555"}` |
| `box_device_disconnect` | `addr`* | `{"addr":"192.168.1.5:5555"}` |

#### UI (8)
| Tool | Tham số chính | Ví dụ `arguments` |
| :--- | :--- | :--- |
| `box_ui_snapshot` | `serial`, `refresh=false`, `delta=false`, `since` | `{"serial":"pixel5"}`<br>`{"serial":"pixel5","refresh":true}`<br>`{"serial":"pixel5","delta":true,"since":1}` |
| `box_ui_find` | `query`*, `serial` | `{"query":"text_contains=Settings","serial":"pixel5"}` |
| `box_ui_tap` | `id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled` hoặc `x`+`y`; `serial` | `{"text_contains":"Search","serial":"pixel5"}`<br>`{"x":540,"y":1200,"serial":"pixel5"}` |
| `box_ui_act` | selector hoặc `x`+`y`; `action` = `tap\|long_press\|wait` (mặc định `tap`), `duration_ms=600`, `expect` = `change\|gone\|appeared\|package_change` (mặc định `change`), `expect_text`, `timeout_ms=1500`, `poll_ms=100`, `retries=0`, `include_snapshot=false`, `serial` | `{"text_contains":"Allow","action":"tap","expect":"appeared","expect_text":"Allow","serial":"pixel5"}`<br>`{"text_contains":"Like","expect":"gone","retries":1,"serial":"pixel5"}` |
| `box_key` | `keycode`*, `modifiers` (`ctrl`/`shift`/`alt`/`meta`), `metastate`, `serial` | `{"keycode":4,"serial":"pixel5"}`<br>`{"keycode":29,"modifiers":["ctrl"],"serial":"pixel5"}` |
| `box_text` | `text`*, `paste=true`, `clear_first=false`, `serial` | `{"text":"Xin chào 👋","serial":"pixel5"}` |
| `box_swipe` | `direction` (`up\|down\|left\|right`) hoặc `from`+`to` ({x,y}); `duration_ms=300`; `serial` | `{"direction":"up","serial":"pixel5"}`<br>`{"from":{"x":540,"y":1800},"to":{"x":540,"y":600},"duration_ms":300,"serial":"pixel5"}` |
| `box_long_press` | `x`*, `y`*, `duration_ms=600`, `serial` | `{"x":540,"y":1200,"duration_ms":600,"serial":"pixel5"}` |

Ghi chú `box_ui_snapshot`:
- Trả `{seq, active_package, activity, transport, refresh_applied, windows, nodes}`; `transport` là `boxlens` khi đi đường agent BoxLens (`legacy_socket` hoặc `adb` khi fallback).
- Node trong snapshot: `{id, text, desc, clickable, center}` (password text đã redact thành `<password>`).
- `delta: true` với `since: <seq trước>`: nếu không đổi trả `{unchanged: true, node_count, base_seq}`; nếu đổi trả `delta: {prefix, suffix, old_count, new_count}` + `nodes` là phần giữa thay đổi, ghép lại bằng `base[..prefix] + nodes + base[old_count-suffix..]`. `since` cũ không còn khớp trả full list kèm `since_mismatch: true`.

Ghi chú `box_ui_act`:
- Tìm node trong snapshot hiện tại (hoặc dùng toạ độ), thực hiện tap/long-press/wait, poll tới khi predicate `expect` đúng rồi trả delta gọn thay vì cả cây.
- Kết quả gồm `action`, `expect`, `verified`, `polls`, `attempts`, `elapsed_ms`, `active_package`, `delta`, `target` (nếu chọn theo selector), `nodes` (nếu `include_snapshot: true`), `poll_error` (nếu có).
- `timeout_ms` trong khoảng `1..=10000`, `poll_ms` trong `20..=1000` và không vượt `timeout_ms`.
- `retries` (`0..=5`, mặc định `0`) thử lại khi không tìm thấy selector hoặc chưa xác minh được `expect`. Trước mỗi lần thử lại, `box_ui_act` đọc **snapshot UI mới** (`refresh=true`), tìm lại selector và thao tác theo toạ độ mới.
- Nếu `action` != `wait` phải có selector hoặc toạ độ `(x, y)`.

Ghi chú `box_ui_tap`:
- Selector JSON hỗ trợ: `id_suffix`, `id_contains`, `text_contains`, `desc_contains`, `class_contains`, `enabled`; nhiều field = AND.
- Trả `{"tapped":[x,y]}`.

#### Screen (2)
| Tool | Tham số chính | Ví dụ `arguments` |
| :--- | :--- | :--- |
| `box_screenshot` | `save_path` (đuôi `.jpg`, `.jpeg`, `.png`; mặc định `$TMPDIR/box-screenshot.jpg`), `max_size=0`, `serial` | `{"save_path":"/tmp/screen.jpg","max_size":720,"serial":"pixel5"}` |
| `box_screen` | `state` (`on\|off\|wake`), `stay_awake`, `unlock=false`, `serial` | `{"state":"wake","serial":"pixel5"}`<br>`{"state":"wake","unlock":true,"serial":"pixel5"}` |

> `unlock: true` gọi `wm dismiss-keyguard`, chỉ bỏ được keyguard không bảo mật. Với PIN bảo mật, dùng `box_key` (KEYCODE_0=7 … KEYCODE_9=16) hoặc `box_ui_act`/`box_ui_tap` trên keypad PIN.

`box_screenshot` trả `{saved, width, height, bytes, format, transport}`.

#### Apps (5)
| Tool | Tham số chính | Ví dụ `arguments` |
| :--- | :--- | :--- |
| `box_device_apps` | `filter`, `serial` | `{"filter":"browser","serial":"pixel5"}` |
| `box_device_launch` | `package`*, `serial` | `{"package":"com.android.settings","serial":"pixel5"}` |
| `box_device_force_stop` | `package`*, `clear_data=false`, `confirm=false`, `serial` | `{"package":"com.android.settings","serial":"pixel5"}`<br>`{"package":"com.example.app","clear_data":true,"confirm":true,"serial":"pixel5"}` |
| `box_app_install` | `local_path`*, `keep_data=true`, `serial` | `{"local_path":"/tmp/app.apk","serial":"pixel5"}` |
| `box_app_uninstall` | `package`*, `keep_data=false`, `confirm=false` (phải `true`), `serial` | `{"package":"com.example.app","confirm":true,"serial":"pixel5"}` |

#### Files (3)
| Tool | Tham số chính | Ví dụ `arguments` |
| :--- | :--- | :--- |
| `box_fs_list` | `path`*, `serial` | `{"path":"/sdcard/Download","serial":"pixel5"}` |
| `box_fs_pull` | `remote_path`*, `save_path`*, `serial` | `{"remote_path":"/sdcard/Download/a.jpg","save_path":"./a.jpg","serial":"pixel5"}` |
| `box_fs_push` | `local_path`*, `remote_path`* (`/sdcard/` hoặc `/data/local/tmp/`), `serial` | `{"local_path":"./a.jpg","remote_path":"/sdcard/Download/a.jpg","serial":"pixel5"}` |

#### Shell & system (5)
| Tool | Tham số chính | Ví dụ `arguments` |
| :--- | :--- | :--- |
| `box_shell` | `cmd`*, `serial` | `{"cmd":"getprop ro.product.model","serial":"pixel5"}` |
| `box_shell_ro` | `cmd`* (whitelist chỉ đọc), `serial` | `{"cmd":"dumpsys window displays","serial":"pixel5"}` |
| `box_intent` | `action` (mặc định `android.intent.action.VIEW`, cho phép `VIEW`/`MAIN`/`SEND`), `data`, `extras`, `package`, `component`, `serial` | `{"action":"android.intent.action.VIEW","data":"https://example.com","serial":"pixel5"}` |
| `box_clipboard` | `get=false`, `set`, `paste=false`, `serial` | `{"get":true,"serial":"pixel5"}`<br>`{"set":"hello","paste":false,"serial":"pixel5"}` |
| `box_logcat` | `filter`, `lines=50`, `timeout_ms=400`, `serial` | `{"lines":50,"filter":"ActivityManager","serial":"pixel5"}` |

#### Ports (3)
| Tool | Tham số chính | Ví dụ `arguments` |
| :--- | :--- | :--- |
| `box_reverse_list` | `serial` | `{"serial":"pixel5"}` |
| `box_reverse_add` | `remote`*, `local`*, `serial` | `{"remote":"tcp:8080","local":"tcp:8080","serial":"pixel5"}` |
| `box_reverse_remove` | `remote`*, `serial` | `{"remote":"tcp:8080","serial":"pixel5"}` |

### 10.5. Ví dụ luồng MCP hoàn chỉnh

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"box_device_list","arguments":{}}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"box_ui_find","arguments":{"query":"editable=true","serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5"}}}' \
  '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"box_ui_snapshot","arguments":{"serial":"pixel5","delta":true,"since":1}}}' \
  | box-adb mcp
```
Lưu ý: `since` phải là `seq` của lần gọi `box_ui_snapshot` trước đó (ví dụ trên giả sử lần đầu trả `seq=1`).

---

## 11. Biến môi trường & file trạng thái

### 11.1. Biến môi trường

| Biến | Ý nghĩa |
| :--- | :--- |
| `BOX_ADB_ADB_PATH` | Đường dẫn binary Platform Tools `adb` (khi không nằm trong `PATH`) |
| `BOX_ADB_MIRROR_PATH` | Đường dẫn binary `box-mirror` |
| `BOX_ADB_TRANSPORT` | `native` (mặc định) hoặc `legacy-cli` |
| `ANDROID_SERIAL` | Target mặc định (serial/alias) cho CLI và box-mirror |
| `ANDROID_ADB_SERVER_ADDRESS`, `ANDROID_ADB_SERVER_PORT`, `ADB_SERVER_SOCKET` | Chọn ADB server |
| `BOX_ADB_RECORD` | `1` / `0` / `<path>`: bật/tắt/đổi file ghi thao tác cho một lệnh |
| `BOX_REMOTE_READ_ONLY_SHELL` | Đặt bất kỳ giá trị → MCP loại `box_shell` & `box_reverse_add` |
| `BOX_REMOTE_ADB_ONLY` | Đặt bất kỳ giá trị → MCP bỏ qua fast agent, dùng ADB thường |
| `BOX_ADB_AGENT_DIR` | Thư mục agent khi build (dev) |
| `BOX_KEYGUARD_PIN` | PIN cho `scripts/check-keyguard.py` (không bắt buộc; có thể dùng `--pin`) |

### 11.2. File & thư mục

| Đường dẫn | Nội dung |
| :--- | :--- |
| `~/.config/box-adb/devices.conf` | Danh sách alias (name<TAB>serial) |
| `~/.config/box-adb/daemon.info` | Thông tin daemon `<port> <token> <pid>`, mode `0600` |
| `~/.config/box-adb/actions.jsonl` | File ghi thao tác mặc định |
| `~/.config/box-adb/record.conf` | Trạng thái đang ghi |
| `$TMPDIR/box-adb-ui-<serial>.bin` | Shared-memory UI mirror trên host (0600, CRC32, redacted) |
| `$TMPDIR/box-adb-shm-<serial>.bin` | Frame đã decode được cache từ box-mirror (`/dev/shm` trên Linux nếu có) |
| `/data/local/tmp/box-adb-<agent-id>.dex` | Java bootstrap trên thiết bị |
| `/data/local/tmp/box-adb-<agent-id>.so` | Thư viện native Rust trên thiết bị |
| `/data/local/tmp/box-adb-rollback.{dex,so}` | Ảnh agent trước đó để rollback |

---

## 12. Xử lý sự cố thường gặp

| Hiện tượng | Cách xử lý |
| :--- | :--- |
| `No device` / `0 devices` | Kiểm tra cáp, bật USB debugging, chấp nhận hộp thoại RSA, chạy `adb devices` hoặc `box-adb devices -l` |
| Nhiều máy → lỗi ambiguous | Thêm `-s <serial\|alias>`; xem `box-adb device devices` |
| `UI automation is not connected (another process may hold the UiAutomation slot)` | Có agent cũ / `uiautomator` đang giữ slot. Agent tự retry mỗi 2 s; chạy `box-adb device upgrade-agent <target>` để bàn giao slot từ agent cũ |
| Agent mới khởi động nhưng không có UI tree | Kiểm tra `box-adb agent-info`, `box-adb device devices`, `adb -s <serial> shell ps -A \| grep boxagent`; thử `box-adb device upgrade-agent <target>` để deploy lại agent |
| `unknown device command "ui-mirror"` | Cần chạy qua daemon fast path: `eval "$(box-adb init zsh)"` rồi gọi `ui-mirror` |
| `screen off` không tắt màn hình | Máy đang cắm sạc + `stay_on_while_plugged_in=7`: tạm `adb shell settings put global stay_on_while_plugged_in 0` (nhớ restore) hoặc dùng `key 26` để ngủ |
| `screen on` không bật sáng từ trạng thái ngủ | Dùng `box-adb device screen wake` (bật display + KEYCODE_WAKEUP) |
| Máy có PIN/keyguard đang khoá | Dùng keypad/PIN: `scripts/check-keyguard.py --serial <serial> --pin <PIN>` hoặc `act-text 'id_suffix=:id/key8' click`/`device key <keycode>` |
| `box-adb mcp` không thấy tool | Kiểm tra handshake `printf '{"jsonrpc":"2.0","id":1,"method":"initialize"}\n' \| box-adb mcp`; đảm bảo client MCP trỏ đúng đường dẫn binary (`.exe` trên Windows) |
| `box-adb mcp --help` | In usage; server thật chạy bằng `box-adb mcp` (không tham số) |
| `upgrade-agent --rollback` báo không có rollback image | Chưa chạy `upgrade-agent` lần nào trước đó; chạy `box-adb device upgrade-agent <target>` trước |

### Kiểm tra nhanh toàn bộ
```sh
box-adb --box-version
box-adb agent-info
box-adb device devices
python3 scripts/check-device-parity.py --serial <serial> --box-adb target/release/box-adb
python3 scripts/ui-matrix.py --serial <serial> --box-adb target/release/box-adb
scripts/check-keyguard.py --serial <serial> --pin <PIN>
```

---

## 13. Tham khảo thêm
- Bảng đối chiếu lệnh `adb` / `scrcpy` / `box-adb`: [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md)
- Toàn bộ tham số 31 tool MCP: [`../MCP_TOOLS.md`](../MCP_TOOLS.md)
- Feature checklist: [`FEATURES.vi.md`](FEATURES.vi.md)
- Lịch sử thay đổi: [`CHANGELOG.vi.md`](CHANGELOG.vi.md)
- Giới thiệu & benchmark: [`README.vi.md`](README.vi.md), [`BENCHMARK.vi.md`](BENCHMARK.vi.md)
