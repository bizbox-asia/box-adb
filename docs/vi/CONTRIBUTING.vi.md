# Đóng góp cho box-adb

[English](../CONTRIBUTING.md) · **Tiếng Việt**

Cảm ơn bạn đã thử nghiệm **box-adb** và góp phần giúp công cụ nhanh và ổn định hơn trên macOS, Linux, Windows và các thiết bị Android. Chúng tôi hoan nghênh báo lỗi, phản hồi tương thích thiết bị, đề xuất tính năng, kết quả benchmark và Pull Request cho mã nguồn, tài liệu, trình cài đặt cũng như bản dịch.

---

## Các hình thức đóng góp

### 1. Báo lỗi & Tương thích thiết bị
Nếu gặp lỗi crash, treo hoặc kết quả sai lệch, vui lòng mở issue kèm theo:
- **Hệ điều hành & Kiến trúc:** ví dụ macOS (Intel / Apple Silicon), Linux (distro/kernel) hoặc Windows 11.
- **Phiên bản:** kết quả chạy `box-adb --box-version` và `adb version`.
- **Thiết bị Android:** tên máy, phiên bản Android (ví dụ Pixel 5 / Android 14, Galaxy Z Fold 3 / Android 15) và kiểu kết nối (USB hoặc Wi-Fi).
- **Cách tái hiện:** câu lệnh hoặc lời gọi MCP tool chính xác, kèm kết quả thực tế so với kỳ vọng.

### 2. Đề xuất tính năng & Benchmark
- Chia sẻ các tác vụ mà `adb` hoặc `scrcpy` vẫn còn chậm/bất tiện, hoặc các công cụ MCP mà AI agent của bạn đang cần.
- Nếu bạn chạy đối chiếu theo [`BENCHMARK.vi.md`](BENCHMARK.vi.md) trên dòng máy Android khác, hãy chia sẻ cấu hình máy và số đo qua issue.

### 3. Tài liệu, Trình cài đặt & Bản dịch
Chào đón các Pull Request cho:
- Sửa lỗi chính tả, bổ sung ví dụ hoặc cải thiện [`CLI_MATRIX.vi.md`](CLI_MATRIX.vi.md), [`install.sh`](../../install.sh) hoặc [`install.ps1`](../../install.ps1).
- Cập nhật hoặc bổ sung các file `README.<lang>.md`, đảm bảo giữ nguyên cờ lệnh, số phiên bản (`v0.2.3`), số lượng crate (`9 crate`) và số liệu benchmark đồng nhất với [`README.md`](../../README.md).
- Chạy lại `python3 scripts/gen-mcp-tools-doc.py` để đồng bộ [`MCP_TOOLS.md`](../MCP_TOOLS.md) mỗi khi thay đổi định nghĩa tool trong `crates/box-device-mcp/src/tool_definitions.rs`.

---

## Quy ước phát triển & Workspace

Clone kho mã nguồn và đảm bảo đã cài đặt Rust toolchain:

- **Toolchain:** Rust `1.88+` (`edition = "2024"`).
- **9 Crate trong workspace:** `box-adb` (`crates/box-adb`), `box-proto` (`crates/box-device-proto`), `box-client` (`crates/box-device-client`), `box-ui` (`crates/box-ui-tree`), `box-agent` (`crates/box-device-agent`), `box-cli` (`crates/box-device-cli`), `box-mirror` (`crates/box-mirror`), `box-mcp` (`crates/box-device-mcp`) và `box-media-probe` (`crates/box-media-probe`).
- **Lints:** `unsafe_op_in_unsafe_fn = "deny"` và `clippy::all = "warn"` (cấu hình trong [`Cargo.toml`](../../Cargo.toml)).

Chạy các bước kiểm tra sau trước khi mở PR:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

Giữ mỗi PR tập trung vào một mục tiêu rõ ràng, cập nhật [`CHANGELOG.md`](../CHANGELOG.md) / [`CHANGELOG.vi.md`](CHANGELOG.vi.md) khi có thay đổi hành vi người dùng, và kiểm thử lại trên thiết bị thật (qua ADB server `127.0.0.1:5037`) nếu liên quan đến giao tiếp thiết bị.

---

## Bảo mật & Giấy phép

- **Bảo mật:** Báo cáo lỗ hổng bảo mật riêng tư qua email `security@bizbox.asia`, không mở issue công khai.
- **Giấy phép:** Xem [`LICENSE`](../../LICENSE), [`LICENSE-LGPL-2.1`](../../LICENSE-LGPL-2.1) và [`NOTICE`](../../NOTICE) để biết chi tiết ghi nhận các thành phần.
