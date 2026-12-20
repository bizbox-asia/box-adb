# `box-adb` — ADB viết lại bằng Rust

**ADB vừa được viết lại bằng Rust.** Và trước khi ai đó nói "benchmark không công bằng": đúng, một phần. `adb` CLI phải khởi động lại cho mỗi lệnh, còn `box-adb` giữ phiên nóng. Nhưng người dùng cuối đâu thấy sự công bằng đó — họ chỉ thấy chờ 3 giây hay 9 mili-giây. Lựa chọn là 9 mili-giây.

Nếu các con số dưới đây khó tin, mời đọc phần Ghi chú trước khi ném đá.

6 thao tác đo · 8 crate · 30 công cụ MCP · 2 thiết bị · 56 test qua

## Tóm tắt

- `box-adb` là ADB viết lại bằng Rust, dùng ADB Server sẵn có (`127.0.0.1:5037`) nên không phải thay daemon.
- Gộp shell, truyền file, quản lý app, forward/reverse, logcat, pair Wi-Fi và điều khiển UI vào một bộ công cụ.
- Cùng một lõi dùng cho thư viện Rust, CLI (`box-device-cli`), MCP (`box-device-mcp`) và gương màn hình (`box-mirror`).
- Chọn thiết bị bằng alias (`pixel5`, `zfold3`) hoặc serial.
- Hỗ trợ Google Pixel 5 (Android 14) và Samsung Galaxy Z Fold 3 (Android 15).

## Benchmark

Measured on Pixel 5 over USB. Lower is better. Speedup = baseline ÷ box-adb; the baseline is `adb`, or `scrcpy` for session reconnect.

| Task | adb | scrcpy | box-adb | Speedup |
| :--- | ---: | ---: | ---: | ---: |
| UI tree snapshot | 3,035.4 ms | — | 9.14 ms | 332.1× |
| Screenshot | 1,004.8 ms | — | 19.07 ms | 52.7× |
| Shell `getprop` | 370.7 ms | — | 8.79 ms | 42.2× |
| Shell `uname -m` | 370.7 ms | — | 16.69 ms | 22.2× |
| Key event | 417.2 ms | — | 13.21 ms | 31.6× |
| Session reconnect | — | 4,170.9 ms | 8.63 ms | 483.3× |

Nhanh hơn từ 22.2 lần đến 483.3 lần tuỳ thao tác.

Chi tiết các phép đo của box-adb:

| Task | Samples | Avg | Min | p50 | p95 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| Shell `getprop` | 30 | 8.79 ms | 2.45 ms | 13.10 ms | 14.49 ms |
| Shell `uname -m` | 30 | 16.69 ms | 15.57 ms | 16.66 ms | 17.84 ms |
| UI tree snapshot | 20 | 9.14 ms | 2.77 ms | 12.85 ms | 16.68 ms |
| Screenshot 720p | 20 | 19.07 ms | 15.50 ms | 17.24 ms | 31.67 ms |
| Key event | 20 | 13.21 ms | 4.12 ms | 14.53 ms | 32.54 ms |
| Session reconnect | 20 | 8.63 ms | 1.87 ms | 3.00 ms | — |

## So sánh tính năng

| Tính năng | adb | scrcpy | box-adb |
| :--- | :---: | :---: | :---: |
| Gương màn hình + chuột/phím | Không | Có | Có (`box-mirror`) |
| Đọc cây UI | Hạn chế (XML thô) | Không | Có |
| Tìm và tap theo node UI | Không | Không | Có |
| Gửi phím | Có | Có | Có |
| Vuốt / nhấn giữ | Có | Có | Có |
| Gõ chữ Unicode, tiếng Việt có dấu | Hạn chế | Có (clipboard) | Có |
| Chụp màn hình | Có | Không | Có |
| Quản lý app (cài / gỡ / mở / dừng) | Có | Không | Có |
| Truyền file hai chiều | Có | Hạn chế (kéo thả APK) | Có |
| Forward / Reverse cổng | Có | Qua adb | Có |
| Logcat | Có | Không | Có |
| Pair Wi-Fi | Có | Qua adb | Có |
| Alias thiết bị | Không | Không | Có |
| Điều khiển nhiều thiết bị | Có (serial) | Có (serial) | Có (alias hoặc serial) |
| API cho agent (MCP) | Không | Không | Có |

## Góc tranh cãi

- **"Benchmark không công bằng."** Đúng, một phần: đây là so sánh trải nghiệm chờ đợi, không phải so sánh từng byte trên dây. Cùng thiết bị, cùng thao tác, cùng người dùng cuối.
- **"Nhanh là nhờ Rust."** Không hẳn. Rust là ngôn ngữ được chọn, nhưng phần lớn thời gian tiết kiệm được đến từ việc giữ phiên kết nối, đọc UI một lần và chụp khung hình sẵn thay vì làm lại từ đầu mỗi lệnh.
- **"Vậy adb có bị thay thế?"** Không. `box-adb` vẫn nói chuyện với ADB Server có sẵn; đây là lớp điều khiển nhanh hơn ở trên, không phải cuộc cách mạng thay daemon.

## Tính năng cải thiện

- **Một lõi, ba cách dùng**: thư viện Rust, CLI và MCP dùng chung hành vi thay vì mỗi nơi một lệnh riêng.
- **Alias thiết bị**: `pixel5`, `zfold3` thay cho serial dài; đa thiết bị vẫn chọn được theo serial.
- **UI có cấu trúc**: đọc cây UI, tìm node, tap / swipe / nhấn giữ theo node thay vì đoán toạ độ.
- **Nhập chữ trực tiếp**: tiếng Việt có dấu, emoji và chữ hỗn hợp Anh–Việt không bị bàn phím Telex biến dạng.
- **Ảnh chụp nhanh**: 19.07 ms mỗi ảnh 720p.
- **File hai chiều**: push, pull và liệt kê thư mục.
- **Quản lý app**: cài, gỡ, mở và dừng app.
- **Phiên ADB gọn gàng**: forward/reverse tự dọn khi phiên kết thúc.
- **Logcat và pair Wi-Fi** ngay trong CLI và MCP.
- **Gương màn hình** kèm điều khiển trong `box-mirror`.
- **Theo dõi thiết bị**: danh sách tự cập nhật khi cắm hoặc rút thiết bị.

## Kiểm thử

- `cargo test --workspace --locked`: **56 qua, 0 hỏng, 14 bỏ qua** (các test bỏ qua cần thiết bị thật).
- Workspace có **8 crate**.

## Ghi chú

- Số liệu hiệu năng lấy từ `BENCHMARK.md`, đo ngày 2026-12-20 trên Pixel 5 (`08101FDD4000BP`, Android 14) kết nối USB.
- Cột `box-adb` gồm bộ công cụ `box-*` chạy trên lõi `box-adb` (`box-device-cli`, `box-device-mcp`, `box-device-agent`, `box-mirror`).
