# Nhật ký thay đổi (Changelog)

[English](../CHANGELOG.md) · [Tiếng Việt](CHANGELOG.vi.md) · [简体中文](../zh-CN/CHANGELOG.cn.md) · [繁體中文](../zh-HK/CHANGELOG.hk.md) · [日本語](../ja/CHANGELOG.jp.md) · [Русский](../ru/CHANGELOG.ru.md)

---

## v0.2.3 (2026-12-29)

### Tính năng mới
- **ADB in-process qua USB (`--direct-usb`):** `box-mirror --direct-usb` chạy ADB server ngay trong tiến trình qua USB (`nusb`) với bắt tay RSA/ký token, ghép luồng đồng thời, `shell,v2`, sync push và forward `localabstract:`, tự động fallback về ADB server trên host nếu cổng USB đang bận.
- **Cài nhiều APK cùng lúc (`install-multiple`):** `box-adb device install-multiple` cài bộ split APK trong một phiên `pm` (`install-create`, `install-write`, `install-commit`) với đầy đủ cờ `-r`, `-t`, `-d`, `-g`, `-l`.
- **Chế độ màn hình, camera, âm thanh và OTG/UHID cho `box-mirror`:** Thêm `--list-displays`, `--display-id`, `--new-display`, `--video-source=camera` (`--camera-facing`, `--camera-size`), `--audio-source=mic`, `--no-video`, `--otg` (AOA HID) và `--keyboard`/`--mouse`/`--gamepad` (`sdk`, `uhid`, `aoa`, `disabled`).
- **Quản lý vòng đời & streaming không cửa sổ:** Thêm `--start-app` (tên package hoặc tìm theo tên `?name`, tiền tố `+` force-stop trước), `--pause-on-exit`, `--power-off-on-close`, `--no-cleanup`, `--keep-active`, `--clipboard-autosync` / `--no-clipboard-autosync`, `--legacy-paste`, `--print-fps`, `--no-window` và `--v4l2-sink` trên Linux.
- **Cuộn tìm UI, retry và rẽ nhánh:** Thêm `box-adb device scroll-to-find`, tuỳ chọn `retries` đọc lại cây UI cho `box_ui_act` và nhánh `when`/`else`/đọc lại UI mỗi lần retry trong `box-adb replay`.
- **Dò mDNS native:** Thêm `box-adb mdns services` và `box-adb mdns check`.

### Cải thiện
- Viết lại và chuẩn hoá toàn bộ tài liệu SEO & hướng dẫn trên [README.md](../../README.md), [README.vi.md](README.vi.md), [npm/box-adb/README.md](../../npm/box-adb/README.md), [BOXLENS.vi.md](BOXLENS.vi.md), [USAGE.vi.md](USAGE.vi.md), [CLI_MATRIX.vi.md](CLI_MATRIX.vi.md), [FEATURES.vi.md](FEATURES.vi.md), [DEVICES.md](../DEVICES.md), [CONTRIBUTING.vi.md](CONTRIBUTING.vi.md), [MCP_TOOLS.md](../MCP_TOOLS.md) và các bản README đa ngôn ngữ (`9 crate`, đồng bộ `v0.2.3`, đủ `31` công cụ MCP, loại bỏ các lỗi trình bày nhỏ).
- `test(compat)`: giới hạn bước kiểm tra `otool` trên macOS và dùng `ldd`/`readelf` trên Linux.

### Sửa lỗi
- `build(box-mirror)`: kiểm tra `CARGO_CFG_TARGET_OS == "macos"` khi biên dịch VideoToolbox C shim trong `crates/box-mirror/build.rs`, giúp cross-compile từ macOS sang Windows và Linux không bị lỗi target.

---

## v0.2.2 (2026-12-25)

### Tính năng mới
- **Agent thiết bị và client bằng Rust:** tự động hoá UI nay chạy qua `box-agent` bằng Rust (`crates/box-device-agent`) cùng `box-client`/`box-proto`; lớp Java chỉ còn bootstrap `app_process` mỏng cho `UiAutomation` và node accessibility. `box-adb device upgrade-agent` triển khai agent đóng gói sẵn và `upgrade-agent --rollback` khôi phục bản trước; gói chứa cả thư viện ARM64 và x86_64, tự chọn theo `ro.product.cpu.abi`.
- **Snapshot UI BoxLens và UI mirror phía host:** giao thức UI trên thiết bị trước đây gọi là "UI envelope v2" nay là **BoxLens**, tên riêng của BizBox để tránh nhầm với `uiautomator` v2. Snapshot đa cửa sổ kèm metadata cửa sổ (type, layer, bounds, active/focused, title) và trường node đầy đủ hơn (class, enabled, editable, password, path, actions). Trường mật khẩu luôn bị che thành `<password>` trong output CLI/MCP và mirror; snapshot v1 vẫn đọc được. Mirror phía host phục vụ snapshot cache, áp delta `UiDelta` và invalidate theo sự kiện accessibility; `dump-ui --refresh` buộc đọc lại toàn bộ.
- **Thao tác UI theo ngữ nghĩa và selector mở rộng:** `box-adb device act-text <query> <action> [text]` thực hiện các action `uiPerform` như `click`, `long-click`, `set-text`, `scroll-forward`; `find-text` nhận selector tổ hợp (`id_contains`, `id_suffix`, `text`, `text_contains`, `desc_contains`, `class_contains`, `enabled`, `clickable`, `scrollable`, `checked`, `editable`, `password`).
- **Media native trong agent:** mã hoá video H.264 qua `AMediaCodec` + EGL là mặc định, thu âm dùng `AAudio`, ảnh chụp nhanh (warm) dùng `AImageReader` + `VirtualDisplay`; input, clipboard, display power, shell và mã hoá frame chạy trong Rust.
- **Đầy đủ lệnh ADB native và MCP:** chuyển `tcpip`/`usb`, `wait-for-*`, `get-state`/`get-serialno`/`get-devpath`, `exec-out` và cờ PTY (`-t`/`-T`/`-n`) cho `shell`; MCP thêm `box_ui_act` một lần gọi và delta cho snapshot lặp lại (31 công cụ).

### Cải thiện
- Hướng dẫn sử dụng chi tiết mới: `docs/USAGE.md` (tiếng Anh) và `docs/vi/USAGE.vi.md` (tiếng Việt) cho `box-adb`, `box-mirror` và MCP; kèm phần giới thiệu và danh sách tính năng BoxLens UI trong `docs/BOXLENS.md` / `docs/vi/BOXLENS.vi.md`.
- `box-mirror` mặc định tắt thu âm; thêm `--audio` để bật (`--no-audio` / `--no-audio-playback` giữ tắt).
- Bộ script kiểm chứng mới: `scripts/check-device-parity.py`, `scripts/ui-matrix.py`, `scripts/check-keyguard.py`, `scripts/bench-agent.sh`, `scripts/read-video-stream.py` và `scripts/box-emulator.sh` (AVD AOSP API 31 x86_64 nhẹ).
- Đọc UI và thao tác lặp lại nhanh hơn nhờ kết nối agent thường trú, delta update và daemon zero-fork.
- README (EN/VI) mở đầu với header dạng badge + điều hướng nhanh và mục “Vì sao box-adb?” ngắn gọn.
- Phân phối npm: package chính `@bizbox/box-adb` + các package platform (`@bizbox/box-adb-{darwin-x64,darwin-arm64,linux-x64,win32-x64}`) được stage bằng `scripts/pack_npm.mjs`; mỗi package platform chứa cả `box-adb` và `box-mirror`.

### Sửa lỗi
- Tăng độ ổn định Android 12–15: pending exception JNI không còn làm agent abort khi process khác giữ `UiAutomation` hoặc thiếu API tuỳ chọn như `InputManagerGlobal` (trước Android 14); bitmap `Config#HARDWARE` từ `takeScreenshot()` được copy sang `ARGB_8888`.
- Agent mới tự bàn giao slot `UiAutomation` duy nhất từ agent cũ; `ensure_ui_automation()` báo lỗi rõ ràng và tự kết nối lại; timeout khởi động agent/client đủ cho thiết bị và emulator chậm.
- Luồng keyguard/PIN đã kiểm chứng trên Pixel 5 (Android 14): dump bouncer với redaction `<password>`, mở khoá bằng node keypad và bằng keycode số, cache/delta cập nhật đúng khi khoá/mở khoá.
- `box-adb device screenshot` ghi atomic, thử lại khung hình rỗng tạm thời (tối đa 5 giây) và fallback `screencap -p` với cùng phép scale số nguyên và chụp đúng display; khi lỗi sẽ xoá file đích để không nhầm khung hình cũ là ảnh mới. MCP `box_screenshot` cũng ghi atomic và xoá file đích khi capture lỗi.
- Target resolution khớp serial USB, mDNS và Wi-Fi `host:port` khi đổi transport, ưu tiên entry đang online, chỉ fallback cho alias có serial transport-unstable (tôn trọng `-d`/`-e`) và cảnh báo ra stderr.

---

## v0.2.1 (2026-12-21)

### Tính năng mới
- **Tìm UI trực tiếp trên máy:** `box-adb device find-text <query>` đọc cây accessibility hiện tại qua `findUiNodeJson` thay vì snapshot cache; `tap-text <query>` tìm node và tap tâm trong cùng một kết nối agent.
- **Replay có guard:** step đã ghi có thể mang điều kiện `wait` / `expect` với timeout và chu kỳ poll. `wait` hết hạn thì bỏ qua action; `expect` sai được báo lỗi mà không chạy lại action.
- **Số liệu replay:** summary báo số poll, thời gian chờ và kết quả wait/expect, cả dạng text lẫn `--json`.
- **Dump UI mới:** `box-adb device dump-ui --refresh` buộc đọc lại cây accessibility.

### Cải thiện
- Replay semantic ưu tiên danh tính tổ hợp (id + text/desc) thay vì id container dùng chung như `android:id/title`; chỉ fallback toạ độ khi phần tử đã mất.
- `box-adb record show` in cả guard `wait` / `expect` của từng step.
- Trạng thái runtime (alias, thông tin daemon, bản ghi, file shim của agent) nay nằm ở `~/.config/box-adb` (`%USERPROFILE%` trên Windows).

### Sửa lỗi
- File ghi thao tác được tạo với quyền `0600`; `record start` siết quyền của file ghi sẵn có trên Unix.
- `box-device-mcp --help` in hướng dẫn thay vì khởi động server.

---

## v0.2.0 (2026-12-21)

### Tính năng mới
- **Một bộ công cụ hợp nhất, gọn nhẹ hơn:** Giảm 40% dung lượng CLI (`2.7 MB`), dễ cài đặt và chạy ngay không cần cấu hình rườm rà.
- **Thay thế trực tiếp `adb` và `scrcpy`:** Giữ nguyên thói quen gõ lệnh quen thuộc, hỗ trợ dùng tên ngắn (alias) cho thiết bị thay vì nhớ mã serial dài.
- **Chiếu màn hình đa nền tảng:** Hỗ trợ đầy đủ **macOS, Windows và Linux** kèm âm thanh, không cần cài thêm FFmpeg ngoài.
- **Điều khiển song song nhiều máy mượt hơn:** Tối ưu tốc độ phản hồi cho cả thao tác đơn máy lẫn chạy đồng thời nhiều điện thoại cùng lúc.
- **Mở rộng bộ công cụ cho AI Agent:** Nâng từ 25 lên **30 công cụ MCP**, bổ sung kết nối Wi-Fi, đọc clipboard và xem log thiết bị.
- **Bổ sung tài liệu & bảng so sánh:** Thêm bảng đối chiếu lệnh `adb` / `scrcpy` / `box-adb` ([`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md)) và bảng kết quả benchmark song ngữ ([`BENCHMARK.vi.md`](BENCHMARK.vi.md)).

### Cải thiện
- Tăng tốc mạnh cho chụp màn hình, đọc cây UI, chạm/gửi phím và kết nối lại phiên (chi tiết tại [`BENCHMARK.vi.md`](BENCHMARK.vi.md)).
- Nâng cao độ ổn định, bảo mật và khả năng nâng cấp mượt hơn cho thiết bị đã cài bản cũ.
- Cập nhật bộ ảnh giới thiệu mới cho bản `v0.2.0` và bản đóng gói cho macOS, Linux, Windows.

---

## v0.1.0 (2026-12-20)

### Tính năng mới
- **Phiên bản thử nghiệm đầu tiên của `box-adb`:** Bộ công cụ điều khiển Android nhanh hơn qua CLI, MCP cho AI Agent và chiếu màn hình.
- **Điều khiển giao diện & nhập chữ thông minh:** Đọc cây UI có cấu trúc, tìm và thao tác theo nút, gõ trực tiếp tiếng Việt có dấu / Unicode không bị lỗi dấu và chụp màn hình nhanh.
- **Quản lý thiết bị, ứng dụng và tệp tin:** Đặt tên ngắn cho thiết bị, theo dõi cắm/rút máy tự động, truyền file hai chiều, cài/gỡ/mở/dừng ứng dụng và quản lý cổng kết nối.
- **Tích hợp AI Agent:** Hỗ trợ sẵn **25 công cụ MCP**.
- **Phát hành bản dựng đầu tiên** cho macOS, Linux, Windows và tài liệu song ngữ Anh / Việt.
