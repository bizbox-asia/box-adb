<div align="center">

# box-adb

**ADB client viết bằng Rust, công cụ tự động hoá UI Android, chiếu màn hình và MCP server 31 công cụ chạy trên giao thức ADB và agent BoxLens.**

*Không khởi động lại tiến trình cho mỗi lệnh, đọc cây UI dưới 4 ms, nhập UTF-8 trực tiếp và tương thích sẵn cú pháp `adb` / `scrcpy` trên macOS, Linux và Windows.*

[![Rust](https://img.shields.io/badge/Rust-1.88%2B-000000?style=flat&logo=rust&logoColor=white)](../../Cargo.toml) [![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](../../LICENSE) [![MCP](https://img.shields.io/badge/MCP-31_tools-8A2BE2?style=flat)](#mcp-server) [![OS](https://img.shields.io/badge/OS-Win%20%7C%20macOS%20%7C%20Linux-lightgrey?style=flat)](#bắt-đầu-nhanh) [![Android](https://img.shields.io/badge/Android-9%2B-3DDC84?style=flat&logo=android&logoColor=white)](BOXLENS.vi.md) [![ADB](https://img.shields.io/badge/ADB-Protocol-00ADD8?style=flat)](CLI_MATRIX.vi.md) [![BoxLens](https://img.shields.io/badge/BoxLens-UI_protocol-FF6B35?style=flat)](BOXLENS.vi.md)

[Tổng quan](#tổng-quan) · [Benchmark](#benchmark) · [So sánh](#so-sánh-tính-năng) · [Bắt đầu nhanh](#bắt-đầu-nhanh) · [MCP server](#mcp-server) · [BoxLens UI](BOXLENS.vi.md) · [31 công cụ MCP](../MCP_TOOLS.md)

`Rust edition 2024` · `macOS · Linux · Windows + Android` · `9 crate` · `31 công cụ MCP` · `Nhanh hơn tới 823x`

[English](../../README.md) · **Tiếng Việt** · [简体中文](../zh-CN/README.zh-CN.md) · [繁體中文 (香港)](../zh-HK/README.zh-HK.md) · [日本語](../ja/README.ja.md) · [한국어](../ko/README.ko.md) · [Русский](../ru/README.ru.md) · [Español](../es/README.es.md) · [Português](../pt-BR/README.pt-BR.md) · [Bahasa Indonesia](../id/README.id.md) · [Français](../fr/README.fr.md) · [Deutsch](../de/README.de.md) · [हिन्दी](../hi/README.hi.md) · [العربية](../ar/README.ar.md) · [ไทย](../th/README.th.md) · [Changelog](CHANGELOG.vi.md)

</div>

![box-adb: Viết lại ADB bằng Rust, nhanh hơn tới 823 lần](../../pr-images/box-adb-pr-1-benchmark_vi.png)

---

## Tổng quan

`box-adb` là một binary Rust duy nhất để điều khiển thiết bị Android từ macOS, Linux và Windows. Công cụ giữ nguyên thói quen gõ lệnh `adb` và `scrcpy`, đồng thời thay thế việc gọi tiến trình rời rạc và kịch bản chạm theo toạ độ bằng daemon nền thường trú, agent Rust trên thiết bị và giao thức UI **BoxLens**.

![box-adb: 31 công cụ MCP điều khiển Android cho AI agent](../../pr-images/box-adb-pr-4-mcp-wide_vi.png)

### Khả năng chính

- **Đọc UI dưới 4 ms và chụp màn hình nhanh**: Daemon thường trú, socket giữ kết nối sẵn và chụp màn hình qua shared memory (`dump-ui`, `find-text`, `screenshot`), tự động fallback về `uiautomator` và `adb` khi máy chưa cài agent.
- **Giao thức UI đa cửa sổ BoxLens**: Đọc toàn bộ cửa sổ đang hiển thị (app, bàn phím IME, thanh trạng thái, hộp thoại, màn hình khoá) kèm thuộc tính node, che mật khẩu (`<password>`) và cache delta phía host.
- **Thao tác UI theo ngữ nghĩa và replay có kiểm tra**: `tap-text` và `act-text` tìm phần tử theo resource ID, chữ, mô tả, class hoặc trạng thái; `record` và `replay` tự phân giải lại mục tiêu với guard `wait` và `expect`.
- **Nhập tiếng Việt có dấu và emoji trực tiếp**: Bơm thẳng UTF-8 qua kênh clipboard/agent, không bị bàn phím Telex làm biến dạng chữ hay mất dấu.
- **Thay thế `adb` và `scrcpy` không đổi thói quen**: Giữ nguyên cú pháp và cờ của Platform Tools `adb` (`-s`, `-d`, `-e`, `tcpip`, `usb`, `mdns`, `wait-for-*`, `exec-out`, `install-multiple`), thêm alias thiết bị (`pixel5`, `zfold3`), truyền file hai chiều, forward/reverse cổng và logcat.
- **Chiếu màn hình đa nền tảng (`box-mirror`)**: Điều khiển chuột/phím, tuỳ chọn âm thanh (`--audio`), đồng bộ clipboard 2 chiều, quay H.264 (`-r`), màn hình ảo (`--new-display`), chiếu camera, OTG/UHID, V4L2 sink (Linux) và keymap tuỳ chỉnh trên macOS, Linux và Windows mà không cần cài FFmpeg ngoài.
- **Sẵn sàng cho AI agent (31 công cụ MCP)**: Server stdio JSON-RPC 2.0 (`box-adb mcp`) hỗ trợ định tuyến đa thiết bị qua `serial`, thao tác một lần gọi `box_ui_act`, snapshot delta và chế độ chỉ đọc `BOX_REMOTE_READ_ONLY_SHELL`.

Danh sách đầy đủ tính năng: [`FEATURES.vi.md`](FEATURES.vi.md) | [`FEATURES.md`](../FEATURES.md).

---

## Benchmark

Đo thực tế qua USB trên **Samsung Galaxy Z Fold 3 (Android 15)** và **Google Pixel 5 (Android 14)** ngày 2026-12-21 trên `box-adb v0.2.0` (thấp hơn là nhanh hơn). Bảng số liệu đơn máy và song song 2 máy: [`BENCHMARK.vi.md`](BENCHMARK.vi.md) | [`BENCHMARK.md`](../BENCHMARK.md).

| Thao tác | adb / scrcpy 5.1 | box-adb v0.2.0 | Tăng tốc |
| :--- | ---: | ---: | ---: |
| Chụp màn hình 720p (Z Fold 3) | 1,243.35 ms | **1.51 ms** | **823.4x** |
| Đọc cây UI (Z Fold 3) | 2,418.38 ms | **3.82 ms** | **633.1x** |
| Kết nối lại phiên (Pixel 5) | 783.75 ms *(scrcpy 5.1)* | **2.05 ms** | **382.3x** |
| Chạm & gửi phím (Z Fold 3) | 173.45 ms | **1.17 ms** | **148.2x** |
| Song song 2 máy: chụp màn hình | 1,187.30 ms | **10.53 ms** | **112.8x** |
| Song song 2 máy: trọn chuỗi 10 lệnh | 4,179.16 ms | **44.48 ms** | **94.0x** |

Ghi chú phương pháp đo: `adb` chịu chi phí khởi tạo tiến trình và `uiautomator dump` ở từng lệnh, trong khi `box-adb` duy trì daemon nền và socket kết nối sẵn tới agent trên thiết bị.

![Phân tích độ trễ và phương pháp đo benchmark](../../pr-images/box-adb-pr-2-controversy_vi.png)

---

## So sánh tính năng

![So sánh tính năng: adb vs scrcpy vs box-adb](../../pr-images/box-adb-pr-3-comparison_vi.png)

| Tính năng | adb | scrcpy | box-adb |
| :--- | :---: | :---: | :---: |
| Chiếu màn hình + chuột/phím | Không | Có | Có (`box-mirror`) |
| Cây UI đa cửa sổ có cấu trúc | Hạn chế (XML thô) | Không | Có (BoxLens) |
| Tìm và chạm theo node UI | Không | Không | Có |
| Gửi phím, vuốt & nhấn giữ | Có | Có | Có |
| Gõ Unicode, tiếng Việt & emoji | Hạn chế | Có (clipboard) | Có |
| Chụp màn hình nhanh | Có | Không | Có |
| Quản lý app (cài / split APK / mở / dừng) | Có | Hạn chế (cài APK) | Có |
| Truyền file hai chiều | Có | Hạn chế (kéo thả APK) | Có |
| Forward / Reverse cổng tự dọn dẹp | Có | Qua adb | Có |
| Logcat & Pair Wi-Fi | Có | Qua adb | Có |
| Alias thiết bị | Không | Không | Có |
| Điều khiển nhiều thiết bị | Có (serial) | Có (serial) | Có (alias hoặc serial) |
| API cho AI Agent (MCP) | Không | Không | Có (31 công cụ) |

---

## Bắt đầu nhanh

### 1. Cài đặt một lệnh (macOS, Linux và Windows)

Tự động tải bản phát hành mới nhất, kiểm tra mã SHA-256, cài `box-adb` và `box-mirror`, cấu hình shell (`PATH`, hook daemon và alias `adb`/`scrcpy` tuỳ chọn), rồi khởi chạy daemon nền.

**macOS & Linux:**
```sh
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
```

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
```

<details>
<summary>Tuỳ chọn cài đặt (chọn phiên bản, giữ alias adb/scrcpy gốc, cài offline, gỡ cài đặt)</summary>

```sh
# Chỉ định phiên bản hoặc bỏ qua bước thêm alias adb/scrcpy
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh -s -- --version v0.2.2 --no-aliases

# Cài offline từ gói release đã tải về
sh install.sh --from-file ./box-adb-0.2.2-macos-universal.tar.gz

# Gỡ cài đặt sạch sẽ
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh -s -- --uninstall
```

</details>

### 2. Cài qua npm / npx (Node.js 18+)

Không cần cài Rust toolchain. Các gói theo nền tảng đi kèm sẵn cả `box-adb` và `box-mirror`:

```sh
npx -y @bizbox/box-adb --box-version
npx -y @bizbox/box-adb devices -l

# Hoặc cài toàn cục
npm install -g @bizbox/box-adb
box-adb --box-version
```

Nền tảng hỗ trợ trên npm: macOS (`darwin-x64`, `darwin-arm64`), Linux (`linux-x64`) và Windows (`win32-x64`).

### 3. Để AI Agent tự cài đặt

Dán prompt sau vào Claude Code, OpenCode, Cursor, Codex hoặc Antigravity:

```text
Hãy tự cài đặt box-adb lên máy tôi và cấu hình MCP server:
1. Kiểm tra hệ điều hành và chạy trình cài đặt chính thức:
   - macOS / Linux: curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
   - Windows (PowerShell): irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
2. Kiểm tra lại bằng `box-adb --box-version` và liệt kê thiết bị Android đang kết nối (`box-adb devices -l`).
3. Đăng ký `box-adb mcp` (stdio) vào cấu hình MCP của AI agent đang dùng nếu chưa có, và kiểm tra bằng `echo '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | box-adb mcp`.
4. Báo lại phiên bản đã cài, danh sách thiết bị đang kết nối (hoặc nhắc bật USB Debugging nếu chưa thấy máy) và xác nhận MCP đã sẵn sàng.
```

### 4. Cài thủ công từ gói phát hành

Tải gói tương ứng từ [GitHub Releases](https://github.com/bizbox-asia/box-adb/releases). Mỗi bản phát hành gồm `box-adb` (`box-adb.exe` trên Windows) và `box-mirror` (`box-mirror.exe` trên Windows), với thư viện agent Android cho cả ARM64 và x86_64 được nhúng sẵn bên trong `box-adb`. Giải nén cùng `LICENSE` và `NOTICE`. Android SDK Platform Tools cung cấp ADB server (`127.0.0.1:5037`).

```sh
./box-adb devices -l
./box-adb --box-version
./box-adb device status pixel5
./box-adb mcp
./box-adb mirror --serial pixel5
```

Để chuyển đổi mượt mà, thêm `alias adb="box-adb"` và `alias scrcpy="box-adb mirror"` (hoặc tạo symlink `adb`, `scrcpy` trỏ tới `box-adb`). Đặt biến `BOX_ADB_ADB_PATH` nếu `adb` của Platform Tools nằm ngoài `PATH`. Alias thiết bị được lưu tại `~/.config/box-adb/devices.conf`.

Khi nâng cấp máy đang chạy agent cũ, đóng cửa sổ chiếu màn hình cũ rồi chạy `box-adb device upgrade-agent <serial_hoac_alias>` để bàn giao slot `UiAutomation` của Android.

### Các lệnh dùng hằng ngày

Khi điện thoại Android (Android 9+) đã bật USB debugging:

```sh
# Thiết bị và alias
box-adb device devices
box-adb device alias set pixel5 <DEVICE_SERIAL>
box-adb device status pixel5

# Ứng dụng, nhập liệu và kiểm tra UI
box-adb device apps
box-adb device launch com.android.settings pixel5
box-adb device type "Xin chào 👋" pixel5
box-adb device dump-ui pixel5
box-adb device find-text "Wi-Fi" pixel5
box-adb device tap-text 'text_contains=Wi-Fi' pixel5

# File và cài APK
box-adb device ls /sdcard/Download
box-adb device pull /sdcard/Download/photo.jpg
box-adb device install -r -g app.apk
box-adb device install-multiple base.apk split_config.arm64.apk
```

---

## MCP server

`box-adb mcp` chạy MCP server JSON-RPC 2.0 qua stdio với **31 công cụ** (chi tiết tham số tại [`MCP_TOOLS.md`](../MCP_TOOLS.md)). Mọi công cụ thao tác thiết bị đều nhận tham số tuỳ chọn `serial` (serial thật hoặc alias đã lưu). Đặt `BOX_REMOTE_READ_ONLY_SHELL=1` để tắt `box_shell` và `box_reverse_add`.

- **Thiết bị (5)**: `box_device_list`, `box_device_status`, `box_device_pair`, `box_device_connect`, `box_device_disconnect`
- **UI (8)**: `box_ui_snapshot`, `box_ui_find`, `box_ui_tap`, `box_ui_act`, `box_key`, `box_text`, `box_swipe`, `box_long_press`
- **Màn hình (2)**: `box_screenshot`, `box_screen`
- **Ứng dụng (5)**: `box_device_apps`, `box_device_launch`, `box_device_force_stop`, `box_app_install`, `box_app_uninstall`
- **File (3)**: `box_fs_list`, `box_fs_pull`, `box_fs_push`
- **Shell & hệ thống (5)**: `box_shell`, `box_shell_ro`, `box_intent`, `box_clipboard`, `box_logcat`
- **Cổng (3)**: `box_reverse_list`, `box_reverse_add`, `box_reverse_remove`

```sh
# Khởi chạy MCP server qua stdio
box-adb mcp
```

Hoặc cấu hình cho MCP client qua `npx`:

```json
{
  "mcpServers": {
    "box-adb": {
      "command": "npx",
      "args": ["-y", "@bizbox/box-adb", "mcp"]
    }
  }
}
```

---

## Kiến trúc Workspace

Kho mã nguồn tổ chức theo workspace Rust 2024 gồm 9 crate:

| Crate | Đường dẫn | Chức năng |
| :--- | :--- | :--- |
| `box-adb` | `crates/box-adb` | ADB client thuần Rust: shell v2, đồng bộ file, forward/reverse, logcat, pair Wi-Fi, cài APK, mDNS, theo dõi thiết bị, alias |
| `box-proto` | `crates/box-device-proto` | Giao thức nhị phân điều khiển và BoxLens dùng chung giữa host và agent |
| `box-client` | `crates/box-device-client` | Client phía host và quản lý vòng đời agent nhúng |
| `box-ui` | `crates/box-ui-tree` | Mô hình cây UI BoxLens, selector tổ hợp và bộ đọc XML dự phòng từ ADB |
| `box-agent` | `crates/box-device-agent` | Agent Android chạy trên máy (Rust JNI `cdylib` + bootstrap Java `app_process`) |
| `box-cli` | `crates/box-device-cli` | Binary CLI phía host (`box-adb`, `box-device-cli`), daemon thường trú và bộ ghi/phát lại |
| `box-mirror` | `crates/box-mirror` | Chiếu màn hình đa nền tảng kèm điều khiển, âm thanh, OTG/UHID, V4L2 sink và giải mã VideoToolbox/OpenH264 |
| `box-mcp` | `crates/box-device-mcp` | Binary MCP server (`box-device-mcp`) cung cấp 31 công cụ cho AI agent |
| `box-media-probe` | `crates/box-media-probe` | Công cụ kiểm tra media NDK trên Android (`AAudio` và `AMediaCodec`) |

---

## Kết hợp với a2a

[a2a](https://a2a.bizbox.asia) kết nối các máy chạy agent thành một mạng lưới. Cắm điện thoại vào máy chạy `box-adb mcp`, đưa máy đó vào mạng và agent ở node khác có thể điều khiển thiết bị qua bộ công cụ `box_*`:

```sh
curl -fsSL https://a2a.bizbox.asia/install.sh | sh
a2a init --name pixel5-mac --mode opencode --workspace .
a2a setup-mcp --target opencode
a2a serve --name pixel5-mac
```

Từ máy khác:

```sh
a2a send pixel5-mac "snapshot the UI and tap the Like button"
```

---

## Tài liệu

- [`BOXLENS.vi.md`](BOXLENS.vi.md): Giới thiệu giao thức BoxLens UI và tính năng chi tiết ([English](../BOXLENS.md))
- [`USAGE.vi.md`](USAGE.vi.md): Hướng dẫn sử dụng đầy đủ `box-adb`, `box-mirror`, record/replay và MCP ([English](../USAGE.md))
- [`MCP_TOOLS.md`](../MCP_TOOLS.md): Tài liệu tham chiếu tự sinh cho 31 công cụ MCP
- [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md): Bảng đối chiếu lệnh `adb` / `scrcpy` / `box-adb` và hướng dẫn chuyển đổi ([English](../CLI_MATRIX.md))
- [`FEATURES.vi.md`](FEATURES.vi.md): Bảng tính năng và trạng thái phát triển ([English](../FEATURES.md))
- [`BENCHMARK.vi.md`](BENCHMARK.vi.md): Kết quả đo hiệu năng đơn máy và song song 2 máy ([English](../BENCHMARK.md))
- [`DEVICES.md`](../DEVICES.md): Hướng dẫn cấu hình alias thiết bị và điều khiển đa máy
- [`CONTRIBUTING.vi.md`](CONTRIBUTING.vi.md): Quy ước phát triển, lint và hướng dẫn đóng góp ([English](../CONTRIBUTING.md))
- [`CHANGELOG.vi.md`](CHANGELOG.vi.md): Nhật ký thay đổi theo phiên bản ([English](../CHANGELOG.md))

---

## Giấy phép

`box-adb` thuộc bản quyền © Bizbox.asia và được phát hành theo [Apache License 2.0](../../LICENSE).

Bản phân phối tích hợp với Android SDK Platform Tools trên máy host. Thông tin ghi công các thành phần bên thứ ba (bao gồm AOSP ADB, libusb và OpenH264) được liệt kê trong [NOTICE](../../NOTICE).
