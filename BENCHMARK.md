# Benchmark Hiệu năng `box-*` vs `adb` / `scrcpy`

- **Thiết bị đo:** Google Pixel 5 (`08101FDD4000BP`, `redfin`, Android 14) kết nối USB
- **Binary đo:** `/Users/vongthai/bin/box-device-mcp` (release) + `~/.config/box-remote/{classes.dex,libbox_device_agent.so}`
- **Cập nhật lần cuối:** 2026-12-20

---

## 1. Tổng hợp so sánh các đợt đo

| Tác vụ | Đợt 1: Legacy (`adb` / `scrcpy`) | Đợt 2: Sau #1–#4 (chưa cache MCP) | Đợt 3: Sau `with_cached_remote` (avg / min) | Hệ số tăng tốc (Đợt 3 vs Đợt 1) |
| :--- | :---: | :---: | :---: | :---: |
| **UI Snapshot** (`box_ui_snapshot`) | `3,035.4 ms` (`adb uiautomator`) | `43.49 ms` | **`9.14 ms`** (`min: 2.77 ms`) | **332.1x** (avg) / **1,095.8x** (min) |
| **Daemon Reconnect** (`127.0.0.1:27183`) | `4,170.9 ms` (`scrcpy 5.1` cold) | — | **`8.63 ms`** (`min: 1.87 ms`) | **483.3x** (avg) / **2,230.4x** (min) |
| **Screenshot 720p** (`box_screenshot`) | `1,004.8 ms` (`adb screencap -p`) | `50.30 ms` *(trước #2: `245.1 ms`)* | **`19.07 ms`** (`min: 15.50 ms`) | **52.7x** (avg) / **64.8x** (min) |
| **Shell `getprop`** (`box_shell`, in-RAM) | `370.7 ms` (`adb shell`) | `20.93 ms` | **`8.79 ms`** (`min: 2.45 ms`) | **42.2x** (avg) / **151.3x** (min) |
| **Shell `uname -m`** (`box_shell`, persistent `sh`) | `370.7 ms` (`adb shell`) | `34.25 ms` | **`16.69 ms`** (`min: 15.57 ms`) | **22.2x** (avg) |
| **Key Event** (`box_key`) | `417.2 ms` (`adb input`) | — | **`13.21 ms`** (`min: 4.12 ms`) | **31.6x** (avg) / **101.3x** (min) |

---

## 2. Chi tiết từng đợt Benchmark

### Đợt 1 — Baseline Legacy (`adb` CLI & `scrcpy 5.1`)
- `adb CLI shell`: **`370.7 ms/op`**
- `adb CLI input`: **`417.2 ms/op`**
- `adb CLI uiautomator`: **`3,035.4 ms/op`**
- `adb CLI screencap -p`: **`1,004.8 ms/op`**
- `scrcpy 5.1 cold ready`: **`4,170.9 ms`**

---

### Đợt 2 — Sau khi triển khai Đề xuất #1, #2, #3, #4 (trước tối ưu `REMOTE_CACHE` trong `box-device-mcp`)
Các thay đổi cốt lõi:
1. **#1 (`ExecShell` / `ShellOutput`)**: Fast-path `SystemProperties.get` cho `getprop`, fast-path `echo`, và persistent `/system/bin/sh` trong `Server.java`.
2. **#2 (Warm `GetFrame`)**: Giữ sẵn `ImageReader` `VirtualDisplay` (`ensureWarmFrameReader` 720p) trong `Server.java`, thay thế `takeScreenshot()` + nén ảnh 2.5MP.
3. **#3 (Persistent Daemon)**: Vòng lặp `while (true)` quanh `nativeAccept*` trong `runVideoLoop` và `runAudioLoop` của `Server.java` để reconnect không cần boot lại ART.
4. **#4 (`GetUiTreeBin` / `UiTreeBin`)**: Giao thức nhị phân `P5UI` + cache `sUiBinDirty` thay cho JSON string serialization.

Kết quả đo qua `box-device-mcp`:
- `box_shell getprop` (in-RAM): **`20.93 ms/op`** (`17.7x` vs `adb shell`)
- `box_shell uname -m` (persistent `sh`): **`34.25 ms/op`** (`10.8x` vs `adb shell`)
- `box_ui_snapshot` (`P5UI` binary): **`43.49 ms/op`** (`69.8x` vs `adb uiautomator`)
- `box_screenshot` (warm 720p JPEG): **`50.30 ms/op`** (`20.0x` vs `adb screencap -p`; giảm từ `245.1 ms`)

**Phân tích bottleneck:** Mỗi tool call trong `box-device-mcp` vẫn gọi `AdbClient::connect_default()` + `pick_serial()` (`host:devices-l`) + `ping(1)` trước khi dùng `REMOTE_CACHE`, tạo thêm ~20 ms overhead cố định trên mỗi lệnh.

---

### Đợt 3 — Sau tối ưu `with_cached_remote` trên `box-device-mcp`
Loại bỏ `AdbClient::connect_default()`, `list_devices()`, và `ping(1)` khi `REMOTE_CACHE` (`127.0.0.1:27183`) đã có kết nối sẵn.

| Tác vụ | Số mẫu (`n`) | Avg | Min | p50 | p95 |
| :--- | :---: | :---: | :---: | :---: | :---: |
| `box_shell getprop ro.product.model` (in-RAM) | 30 | **8.79 ms** | 2.45 ms | 13.10 ms | 14.49 ms |
| `box_shell uname -m` (persistent `/system/bin/sh`) | 30 | **16.69 ms** | 15.57 ms | 16.66 ms | 17.84 ms |
| `box_ui_snapshot` (`P5UI` binary) | 20 | **9.14 ms** | 2.77 ms | 12.85 ms | 16.68 ms |
| `box_screenshot` (warm 720p JPEG + `fs::write`) | 20 | **19.07 ms** | 15.50 ms | 17.24 ms | 31.67 ms |
| `box_key` (`KEYCODE_UNKNOWN=0`) | 20 | **13.21 ms** | 4.12 ms | 14.53 ms | 32.54 ms |
| Daemon reconnect + Ping (`127.0.0.1:27183`) | 20 | **8.63 ms** | 1.87 ms | 3.00 ms | — |

**Ghi chú kỹ thuật:**
- `set_nodelay(true)` đã bật ở cả `box-device-client` và `box-device-agent`.
- Ngưỡng `p50 ~ 13 ms` trên `box_shell` và `~17 ms` trên `box_screenshot` phản ánh RTT đồng bộ qua `adb forward` USB + thời gian nén JPEG 720p.

---

## 3. Kiểm chứng Test Suite sau build cuối

- `cargo test --workspace`: **29 passed, 0 failed, 8 ignored**
  - `box-adb`: 5 passed (6 ignored)
  - `box-device-agent`: 1 passed
  - `box-device-cli`: 2 passed
  - `box-device-client`: 1 passed
  - `box-device-mcp`: 3 passed (1 ignored)
  - `box-device-proto`: 6 passed
  - `box-mirror`: 8 passed (1 ignored)
  - `box-ui-tree`: 3 passed (1 ignored)
- `cargo test -p box-device-mcp -- --ignored`: **1 passed, 0 failed** (`t9_02_and_t10_03_mcp_fast_socket_and_get_frame_on_pixel5` chạy live trên Pixel 5).

## 4. Microbenchmark theo hàm trên macOS

Đo trên Intel Core i9-9980HK, macOS 15.8.3, Rust 1.100.0 và Apple Clang 17. Mỗi hàm chạy 7–8 phương án tính cả baseline. Đầu vào gồm PCM 128–1.024 mẫu có đủ dữ liệu, thiếu dữ liệu hoặc tràn bộ đệm 19.200 mẫu, thanh điều khiển rộng 501–1.768 px, luồng Annex-B tổng hợp 128 B–256 KiB cùng H.264 từ FFmpeg, và cây UI 8–400 node có chuỗi rỗng, ASCII và UTF-8.

Mỗi lượt bỏ 2 vòng làm nóng rồi lấy 15 mẫu theo thứ tự luân phiên. Mỗi mẫu là thời gian CPU của luồng chia số lần gọi. Với scanner, một lần đo là quét hết một buffer. Dữ liệu thô ghi p50, p10 và p90 của cả hai lượt. Bài PCM đặt một nửa số deque sát mép vòng đệm, cách mép 3 mẫu ở lượt đầu và 2 mẫu ở lượt hai. Việc chuẩn bị đầu vào và nạp lại deque nằm ngoài đoạn tính giờ.

```text
t = thời gian CPU của batch / số phép xử lý trong batch
speedup = p50(baseline) / p50(phương án)
điểm tổng hợp = exp(Σ ln(speedup) / số cặp bộ dữ liệu–lượt đo)
```

Chọn điểm tổng hợp cao nhất trong số các phương án qua đối chiếu đầu ra. Các kịch bản có trọng số bằng nhau. Cột ví dụ lấy trung bình nhân p50 của hai lượt cho cùng một đầu vào. Đơn vị bên dưới là **µs mỗi phép xử lý**.

| Hàm | Số phương án | Phương án giữ lại | Ví dụ p50 trước → sau | Điểm tổng hợp |
| --- | ---: | --- | ---: | ---: |
| `AudioRingBuffer::push_pcm` | 7 | Cắt phần đầu gói không thể giữ, bỏ mẫu cũ một lần, rồi thêm theo khối | 1.024 mẫu còn chỗ, 13,396 → 0,562 | **22,30×** |
| `AudioRingBuffer::pop_into` | 7 | Chép tối đa hai đoạn liên tục, điền im lặng, rồi bỏ phần đã đọc | 1.024 mẫu sẵn sàng, 6,014 → 0,611 | **11,40×** |
| `draw_quick_bar` | 7 | Tô các đoạn màu bằng công thức biên, sau đó nhân hàng mẫu | 582 px, 1.102,673 → 11,643 | **83,66×** |
| `find_start_code` | 8 | Tìm byte kết thúc `0x01` bằng `memchr` rồi kiểm tra prefix | Luồng H.264 FFmpeg, 4.318,989 → 1.081,667 | **5,27×** |
| `decode_ui_bin` | 7 | Đọc từ lát còn lại, lấy header cố định và giới hạn dự trữ theo độ dài | 256 node hỗn hợp, 511,098 → 476,882 | **1,16×** |

Với lô PCM có `n` mẫu, chỉ có `k = min(n, capacity)` mẫu mới có thể tồn tại, và số mẫu cũ cần bỏ là `max(queued + k − capacity, 0)`. Khi lấy mẫu, số phần tử sao chép là `min(requested, queued)`. Hàng đợi dung lượng 0 luôn cho im lặng.

Tại pixel `x`, vùng màu là `floor(4x / width)`. Vùng `i` bắt đầu ở `ceil(i × width / 4)`. Tính bốn đoạn một lần giúp bỏ phép chia và lấy dư trên từng pixel, trong khi số pixel phải ghi vẫn là `48 × width`.

Hai mã đầu Annex-B hợp lệ đều kết thúc bằng `0x01`. Sau khi tìm được byte này, hai byte 0 liền trước xác định mã 3 byte, và một byte 0 nữa nằm trong buffer xác định mã 4 byte. Bộ quét vẫn đi qua dữ liệu theo thứ tự, với số lần kiểm tra prefix phụ thuộc số byte `0x01` gặp phải.

Mỗi node UI có 17 byte cố định và ba độ dài chuỗi 2 byte. Số node có thể xuất hiện trong buffer bị chặn bởi `floor(bytes_remaining / 23)`. Decoder dùng giới hạn này khi dự trữ bộ nhớ và vẫn kiểm tra UTF-8 cùng độ dài theo thứ tự xuất hiện.

[Nhật ký đo](benchmarks/measurements-2026-12-20.md) và [dữ liệu CSV](benchmarks/measurements-2026-12-20.csv) lưu kết quả của tất cả phương án. Benchmark chạy lại so sánh baseline với đúng các hàm hiện hành.

```sh
cargo test --release --locked -p box-mirror -p box-device-proto \
  microbench -- --ignored --nocapture --test-threads=1

bench_dir="$(mktemp -d)"
ffmpeg -v error -f lavfi -i 'testsrc2=size=720x1280:rate=30' \
  -frames:v 45 -pix_fmt yuv420p -an -c:v libx264 -preset ultrafast \
  -threads 1 -tune zerolatency -f h264 "$bench_dir/input.h264"
xcrun clang -O3 -Wall -Wextra benchmarks/annexb.c \
  -framework VideoToolbox -framework CoreMedia -framework CoreVideo \
  -framework CoreFoundation -o "$bench_dir/annexb"
"$bench_dir/annexb" "$bench_dir/input.h264"
```

Sau khi tích hợp, benchmark lại cho p50 thấp hơn baseline ở cả 23 kịch bản. `cargo test --workspace --locked` ghi nhận 36 test qua và 11 test ở chế độ bỏ qua mặc định. VideoToolbox giải mã thành công một khung H.264 320 × 240 tạo ngoại tuyến. Hai test ADB đọc thông tin Pixel 5 cũng qua.

Các hệ số trên áp dụng cho từng hàm trên máy đo. Đường daemon trên Pixel 5 đóng socket trước khi trả lời ping trong lần kiểm tra này, nên chưa có p50/p95 đầu cuối mới để đối chiếu với các đợt trước.

### Phát hiện khi rà soát

- `ensure_remote_connected` có thể gán serial được yêu cầu cho một kết nối sẵn có trên cổng 27183 thuộc thiết bị khác. Cần đối chiếu chủ sở hữu ADB forward trước khi tái sử dụng kết nối. [Mã MCP](crates/box-device-mcp/src/main.rs#L75)
- `read_video_packet` và `read_audio_packet` cấp phát payload trước khi kiểm tra giới hạn trong protocol decoder, đồng thời sao chép payload qua hai bộ đệm trung gian. Có thể kiểm tra cỡ trước khi cấp phát và chuyển quyền sở hữu payload tới packet. Với payload `n` byte, mục tiêu bỏ hai lần sao chép tổng cộng `2n` byte mỗi packet. [Mã đọc media](crates/box-mirror/src/main.rs#L232)
- `vt_decoder_decode` dự trữ một khoảng cố định khi chuyển Annex-B sang AVCC. Dung lượng cần thiết phụ thuộc số NAL, theo `Σ(4 + số byte payload NAL)`. Cần tính kích thước trước hoặc tăng bộ đệm theo lượng thực cần ghi. [Mã chuyển Annex-B](crates/box-mirror/src/vt_decode.c#L172)
- `scale_for_max_size` hứa giữ cạnh dài trong `max_size`, nhưng nhánh co ảnh ép mỗi cạnh ít nhất 16 px. Với giới hạn dưới 16 px, kết quả vi phạm hợp đồng hiện ghi trong docstring. Cần chốt giới hạn nhỏ nhất theo codec và kiểm tra giống nhau giữa Rust và Java. [Mã scale](crates/box-device-proto/src/lib.rs#L625)

---

## 5. Đợt 4 — CLI Matrix đầy đủ & Tối ưu `box-adb` v0.2.0 (2026-12-20)

- **Thiết bị đo:** Google Pixel 5 (`08101FDD4000BP`, `redfin`, Android 14, USB) trên Intel macOS
- **Agent nhúng:** `agent-id=f0c97a7124d08cf87613c4c6`
- **Phương pháp:** Trung vị (median) 5–7 lần chạy wall-time sau 1–2 vòng làm nóng
- **Sàn OS đo được trên máy host:** `/usr/bin/true` = **`47.11 ms`** (`min: 36.40 ms`, `max: 50.03 ms`)

### 5.1. Toàn bộ CLI Matrix (`adb` | `scrcpy` | `box-adb` trước & sau tối ưu)

| Tác vụ (`CLI_MATRIX`) | `adb` gốc (ms) | `scrcpy` (ms) | `box-adb` monolith cũ (ms) | **`box-adb` mới: zero-fork daemon (ms)** | Nhanh hơn `adb` | Nhanh hơn `box-adb` cũ |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `CLI --version` / `--box-version` | 334.0 | ❌ crash\* | 134.0 | **2.54** *(min 1.82)* | **131.5×** | **52.8×** |
| `devices -l` / `devices` (RAM cache) | 384.8 | — | 148.8 | **2.78** *(min 2.29)* | **138.4×** | **53.5×** |
| `status` (model + ver + IP) | 433.2 | — | 250.3 | — *(standalone)* | **1.7×** | — |
| `dump-ui` | 4,074.3 | ❌ | 166.9 | **49.65** *(min 33.80; MCP: 16.70)* | **82.1×** *(MCP: 244×)* | **3.4×** |
| `find-text` | — | ❌ | 166.7 | — | — | — |
| `tap` (`InjectTouchFast`) | 383.7 | GUI | 150.5 | **3.80** *(min 2.70)* | **101.0×** | **39.6×** |
| `swipe (100ms)` | 497.1 | GUI | 266.0 | — *(standalone)* | **1.9×** | — |
| `key (0)` (`InjectKeyFast`) | 399.9 | GUI | 150.8 | **2.95** *(min 2.35)* | **135.6×** | **51.1×** |
| `clipboard get` | ❌ | Sync GUI | 150.3 | **16.57** *(min 16.33)* | — | **9.1×** |
| `screenshot` (agent trực tiếp) | 1,552.6 | ❌ | 249.3 | **135.77** *(min 117.80)* | **11.4×** | **1.8×** |
| `screenshot` (SHM 720p cache `seq`) | 1,552.6 | ❌ | 249.3 | **2.11** *(min 1.92, max 2.35)* | **735.8×** | **118.2×** |
| `apps` (`list -3`) | 406.2 | ❌ | 167.1 | — *(standalone)* | **2.4×** | — |
| `shell` (`getprop`) | 366.1 | ❌ | 150.2 | — *(standalone)* | **2.4×** | — |
| `logcat` (50 dòng) | 384.5 | ❌ | 182.9 | — *(standalone)* | **2.1×** | — |
| `ls /sdcard` | 367.0 | ❌ | 133.1 | — *(standalone)* | **2.8×** | — |
| `push` (100 KB) | 430.3 | Drag & drop | 149.8 | — *(standalone)* | **2.9×** | — |
| `pull` (100 KB) | 369.4 | ❌ | 146.6 | — *(standalone)* | **2.5×** | — |
| `forward --list` | 346.4 | Via `adb` | 103.4 | — *(standalone)* | **3.3×** | — |
| `reverse --list` | 351.8 | Via `adb` | 116.8 | — *(standalone)* | **3.0×** | — |
| `mirror --version` | — | ❌ crash\* | 114.1 | — | — | — |

*\*`/usr/local/bin/scrcpy` (Homebrew) crash ngay khi khởi chạy (`rc = -6`) do thiếu `/usr/local/opt/ffmpeg/lib/libavformat.61.dylib`, trong khi `box-adb` / `box-mirror` không phụ thuộc FFmpeg ngoài.*

### 5.2. So sánh 4 kiến trúc tối ưu (đo thực tế trên Pixel 5)

| Kiến trúc | Spawn floor (`--version`) | `devices` | `tap` | `dump-ui` | `screenshot` |
| :--- | ---: | ---: | ---: | ---: | ---: |
| Monolith `box-adb` (`4.5 MB`, 19 framework GUI/GPU) | 100.45 ms | 148.80 ms | 150.50 ms | 166.90 ms | 249.30 ms |
| **Bước 2:** Tách `box-mirror` (`2.7 MB`, 0 framework GUI/GPU) | 99.57 ms *(thin C: 49.95 ms)* | 100.74 ms | 150.04 ms | 150.07 ms | — |
| **Bước 1:** Zero-fork `eval "$(box-adb init zsh)"` + `box-adb daemon` | **2.54 ms** | **2.78 ms** | **3.80 ms** | **49.65 ms** | 135.77 ms (**2.11 ms** SHM) |
| Persistent `box-adb mcp` (JSON-RPC stdio, 0 fork) | — | **1.40 ms** | **15.47 ms** *(sync)* | **16.70 ms** | 116.62 ms |

### 5.3. Đặc tính binary & kiểm chứng sau tối ưu
- **Binary CLI độc lập (`target/release/box-adb`):** giảm từ **`4.5 MB` → `2.7 MB`** (đã nhúng sẵn Android ARM64 agent `classes.dex` + `libbox_device_agent.so`, bật `[profile.release]` `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`), **0 framework GUI/GPU/Audio** (`otool -L` chỉ còn `libSystem`, `libobjc`, `Foundation`, `IOKit`, `CoreFoundation`, `libiconv`).
- **Direct USB (`nusb v0.2.9`, `--direct-usb devices`):** phát hiện trực tiếp `pixel5 08101FDD4000BP DirectUsb vid=18d1 pid=4ee7 product=Pixel 5` không qua ADB server `127.0.0.1:5037`.
- **Test & Clippy:** `cargo test --workspace --locked` (**114 passed, 0 failed, 14 ignored = 128 tests**) và `cargo clippy --workspace --all-targets --locked` (**0 warning, 0 error** trên cả 8 crate).
