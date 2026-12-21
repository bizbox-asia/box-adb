# Kế hoạch chuẩn hóa `box-*` workspace

Mục tiêu: chuẩn hóa **thư viện**, **tên gọi**, **build file** cho gọn, thêm **adapter cho adb cũ**, không đổi hành vi người dùng.

> [!NOTE]
> **Trạng thái (2026-12-21)**: Phase 1 (build file), Phase 2 (đổi tên crate), Phase 3 (chia module) và Phase 4 (adapter legacy) đã triển khai và push trong chuỗi commit trên `main`. Phase 5 (dọn dẹp tài liệu) đã cập nhật README/DEVICES/ROADMAP và đánh dấu `android-shim/` + `pixel5-remote.sh` là deprecated. Còn chờ:
> - Đổi tên **thư mục vật lý** của 4 crate cũ (`crates/box-device-proto` → `box-proto`, ...) bằng `git mv` trong phiên có quyền Administrator (workspace thuộc `BUILTIN\Administrators`, phiên hiện tại không có quyền Delete).
> - Xóa `android-shim/`, `pixel5-remote.sh` và feature `legacy-shim` sau bản phát hành kế tiếp.
>
> Nhật ký từng bước và bằng chứng test nằm trong [AUTONOMY_LOG.md](AUTONOMY_LOG.md).

## 1. Hiện trạng

| Vấn đề | Số liệu |
| :--- | :--- |
| File nguồn khổng lồ, không chia module | `box-device-mcp/src/main.rs` 2.100 dòng, `box-adb/src/lib.rs` 1.469, `box-mirror/src/main.rs` 1.402, `box-proto/src/lib.rs` 1.115 |
| Tên crate không nhất quán | `box-adb`, `box-ui`, `box-mirror` vs `box-device-{proto,client,agent,cli,mcp}` |
| Cargo.toml lặp | path dep khai báo lại ở 7 crate; external dep (`image`, `serde_json`, …) không gom chung |
| Thiếu metadata workspace | không có `license`, `authors`, `repository`, `rust-version`, `[workspace.lints]`, `[workspace.dependencies]`, profile release |
| Build phụ thuộc ngoài crate | `box-mirror`: `build.rs` + `src/vt_decode.c`; test module `#[path = "../../../benchmarks/mirror.rs"]` trỏ ra ngoài crate |
| Không có adapter adb cũ | code chỉ nói ADB protocol mới; `android-shim/Server.java` (shim cũ) và `pixel5-remote.sh` vẫn tồn tại nhưng không có lớp tương thích |

## 2. Chuẩn hóa tên gọi

### 2.1 Đề xuất: scheme rút gọn (khuyến nghị)

| Hiện tại | Đề xuất | Ghi chú |
| :--- | :--- | :--- |
| `box-adb` | `box-adb` | giữ nguyên, đây là tên sản phẩm |
| `box-proto` | `box-proto` | lib `box_proto` |
| `box-client` | `box-client` | lib `box_client` |
| `box-ui` | `box-ui` | lib `box_ui` |
| `box-agent` | `box-agent` | cdylib `libbox_agent.so` (đổi từ `libbox_agent.so`) |
| `box-device-cli` | `box-cli` | **binary vẫn tên `box-device-cli`** qua `[[bin]]` |
| `box-device-mcp` | `box-mcp` | **binary vẫn tên `box-device-mcp`** |
| `box-mirror` | `box-mirror` | giữ nguyên |

Nguyên tắc:
- Package = `box-<domain>`, lib = `box_<domain>`, không lặp chữ `device` bên trong crate đã có ngữ cảnh device.
- **Binary và tên MCP tool giữ nguyên** (`box-device-cli`, `box-device-mcp`, `box_*`) để không phá script, README và cấu hình agent. Chỉ đổi package/lib name.
- Alias tương thích: giữ symlink `libbox_agent.so → libbox_agent.so` trong release bundle 1 phiên bản.
- Thư mục: `crates/<package-name>/` trùng tên package.

### 2.2 Quy ước đặt tên bên trong

- Module: `snake_case`, theo vai trò (`client`, `sync`, `forward`, `logcat`, `legacy`), không theo tên máy (`pixel5`).
- Type: `AdbClient`, `AdbError`, `DeviceState`, `ShellOutput`; adapter: `AdbBackend`, `NativeBackend`, `LegacyCliBackend`, `LegacyShimBackend`.
- Không viết tắt mơ hồ (`mgr`, `svc`, `ops` → `manager`, `service`, `operations` hoặc tên cụ thể).

## 3. Build file ngắn gọn

### 3.1 Root `Cargo.toml` (đích)

```toml
[workspace]
resolver = "2"
members = ["crates/*"]

[workspace.package]
version = "0.1.0"
edition = "2024"
license = "Apache-2.0"
authors = ["Bizbox Asia"]
repository = "https://git.helium.vn/bizbox/box-adb"
rust-version = "1.85"

[workspace.dependencies]
# nội bộ
box-adb    = { path = "crates/box-adb" }
box-proto  = { path = "crates/box-proto" }
box-client = { path = "crates/box-client" }
box-ui     = { path = "crates/box-ui" }
# bên ngoài
ctrlc = { version = "3", features = ["termination"] }
image = { version = "0.25.10", default-features = false, features = ["jpeg", "png"] }
serde_json = "1"
shlex = "1"
cc = "1.2"
jni = "0.21"
minifb = "0.27"
cpal = "0.15"

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

[workspace.lints.clippy]
all = "warn"

[profile.release]
lto = true
codegen-units = 1
strip = true
```

> `license = "Apache-2.0"` chỉ đặt nếu bạn xác nhận code box-adb cũng dùng Apache-2.0. Nếu chưa, bỏ dòng này (hiện repo chỉ có license của third-party).

### 3.2 Mỗi crate Cargo.toml (ví dụ `crates/box-mcp/Cargo.toml`)

Trước: 14 dòng, lặp 4 path dep + 4 external dep.
Sau:

```toml
[package]
name = "box-mcp"
version.workspace = true
edition.workspace = true
lints.workspace = true

[[bin]]
name = "box-device-mcp"
path = "src/main.rs"

[dependencies]
box-adb = { workspace = true }
box-client = { workspace = true }
box-proto = { workspace = true }
box-ui = { workspace = true }
ctrlc = { workspace = true }
image = { workspace = true }
serde_json = { workspace = true }
shlex = { workspace = true }
```

### 3.3 `box-mirror` build

- Đổi `build.rs` thành khai báo có điều kiện rõ ràng trong Cargo.toml:
  `links = "vt_decode"`, `build = "build.rs"`, chỉ build C khi `target_os = "macos"`.
- Chuyển `src/vt_decode.c` → `native/vt_decode.c` (hoặc `src/macos/vt_decode.c`), khai báo header nếu có.
- Bỏ `#[path = "../../../benchmarks/mirror.rs"]`: chuyển benchmark vào `crates/box-mirror/benches/mirror.rs` với `[[bench]] name = "mirror" harness = false`, hoặc `benches/` dùng chung ở root nếu cần nhiều crate.
- Tách `build.rs` (12 dòng) thành hàm `link_videotoolbox()` cho dễ đọc; giữ nguyên output `cargo:`.

## 4. Thư viện gọn gàng (chia module)

Nguyên tắc: **di chuyển code thuần túy** trước (không sửa logic), mỗi bước `cargo test` xanh.

```
crates/box-adb/src/
  lib.rs            # pub use + tài liệu
  error.rs          # AdbError
  transport.rs      # TCP smart-socket, framing, hex length
  client.rs         # AdbClient::new, devices, host commands
  shell.rs          # shell, shell_v2, exec fallback
  sync.rs           # push/pull/ls (SYNC protocol)
  forward.rs        # forward/reverse
  logcat.rs
  wireless.rs       # pair/connect
  apps.rs           # install/uninstall
  watch.rs          # device watcher
  legacy/
    mod.rs          # trait AdbBackend
    cli.rs          # adapter gọi binary adb cũ
    shim.rs         # adapter nói chuyện Server.java cũ

crates/box-proto/src/
  lib.rs consts.rs msg.rs codec.rs framing.rs

crates/box-mcp/src/
  main.rs           # stdio/transport loop
  tools/{devices,ui,screen,apps,fs,shell,ports}.rs
  operations.rs     # giữ hoặc tách ops/

crates/box-mirror/src/
  main.rs ui.rs video.rs input.rs audio.rs keymap.rs
```

Mục tiêu: mọi file < 400 dòng, `lib.rs` < 100 dòng (chỉ re-export).

## 5. Adapter adb cũ

### 5.1 Lý do
`android-shim/Server.java` + `pixel5-remote.sh` là đường chạy cũ (shim Java trên device qua adb forward). Hiện không còn lớp nào nói chuyện được với nó, và cũng không có fallback khi máy chỉ có `adb` platform-tools.

### 5.2 Thiết kế

```rust
// box-adb/src/legacy/mod.rs
pub trait AdbBackend {
    fn devices(&mut self) -> Result<Vec<DeviceInfo>, AdbError>;
    fn shell(&mut self, serial: &str, cmd: &str) -> Result<ShellOutput, AdbError>;
    fn forward(&mut self, serial: &str, local: u16, remote: &str) -> Result<u16, AdbError>;
    fn reverse(&mut self, serial: &str, remote: &str, local: u16) -> Result<(), AdbError>;
}
```

Hai impl, đều **feature-gated**:

| Adapter | Feature | Làm gì | Khi nào dùng |
| :--- | :--- | :--- | :--- |
| `LegacyCliBackend` | `legacy-cli` | spawn `adb` binary (`adb -s <serial> shell …`), parse stdout | máy chỉ có platform-tools, hoặc cần so sánh hành vi |
| `LegacyShimBackend` | `legacy-shim` | adb forward tới app `Server.java` cũ, speak protocol `pixel5_remote_*` | test hồi quy với shim cũ trước khi bỏ |

`NativeBackend` = `AdbClient` hiện tại, là mặc định.

Chọn backend: mặc định native; chỉ legacy khi có cờ `--transport legacy-cli|legacy-shim` hoặc `BOX_ADB_TRANSPORT`. Không tự fallback ngầm (dễ che lỗi), trừ khi thêm cờ `--fallback`.

### 5.3 Tương thích & lộ trình bỏ
- Giữ `pixel5-remote.sh` và `android-shim/` trong 1 phiên bản, đánh dấu deprecated trong README/DEVICES.md.
- Test hồi quy: script `tests/legacy/` giả lập `adb` bằng shell script để test `LegacyCliBackend` không cần device.
- Sau 1 release: xóa `android-shim/`, `pixel5-remote.sh`, feature `legacy-shim`; giữ `legacy-cli` nếu còn nhu cầu.

## 6. Kế hoạch thực thi theo phase

| Phase | Nội dung | Kiểm chứng | Tiêu chí xong |
| :--- | :--- | :--- | :--- |
| 0. Baseline | Ghi số đo hiện tại: test, bench, kích thước binary | `cargo test --workspace --locked`, `cargo build --release` | Lưu baseline vào `BENCHMARK.md` |
| 1. Build files | Root workspace metadata/deps/lints/profile; rút gọn 8 Cargo.toml | `cargo metadata`, `cargo check --workspace` | Không đổi binary name, test xanh |
| 2. Đổi tên crate | Bảng mục 2.1, sửa import toàn workspace, `[[bin]]` giữ tên cũ | `cargo check`, `cargo test`, `grep -r box_proto` = 0 | Tên mới, binary cũ không đổi |
| 3. Chia module | `box-adb` → 10 module; `box-proto` → 5; `box-mcp` → tools/*; `box-mirror` → video/input/ui | `cargo test` sau từng module | Mọi file < 400 dòng, `lib.rs` < 100 |
| 4. Adapter legacy | Trait `AdbBackend` + 2 impl + feature flag + fake-adb test | `cargo test --features legacy-cli`, `legacy-shim` | Adapter chạy được không cần device thật |
| 5. Dọn dẹp | Cập nhật README/DEVICES/ROADMAP, xóa shim cũ theo lộ trình, release note | `grep` tài liệu cũ, `cargo build --locked` | Tài liệu khớp code, không còn dead reference |

Thứ tự bắt buộc: 1 → 2 → 3 → 4 → 5 (mỗi phase là một PR/commit riêng, dễ revert).

## 7. Rủi ro & giảm thiểu

| Rủi ro | Giảm thiểu |
| :--- | :--- |
| Đổi tên crate làm vỡ MCP config/script | Giữ nguyên `[[bin]]` name, MCP tool name, symlink `libbox_agent.so` |
| Chia module làm lệch logic | Thuần move code, từng commit nhỏ, test xanh sau mỗi bước |
| `lto` + `codegen-units=1` tăng thời gian build | Đo trước/sau; để `lto = "thin"` nếu cần |
| Adapter legacy nói chuyện sai protocol shim cũ | Test với `adb` giả lập + shim thật trên Pixel 5 |
| Profile release đổi hành vi (strip) | Giữ file debug symbol riêng nếu cần crash report |

## 8. Tiêu chí hoàn thành tổng thể

- 8 crates, tên theo một scheme, mỗi Cargo.toml ≤ 15 dòng.
- Không file nguồn nào > 400 dòng; `lib.rs` chỉ re-export.
- `cargo test --workspace --locked` xanh, số test không giảm.
- Binary `box-device-cli`, `box-device-mcp`, `box-mirror` giữ nguyên tên và hành vi.
- Có adapter legacy dùng được, feature-gated, có test.
- Tài liệu (README, DEVICES, ROADMAP) khớp tên mới.
