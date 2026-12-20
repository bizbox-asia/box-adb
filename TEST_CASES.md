# Test Plan & Test Cases — Rust ADB và `box-*` (Phases 0–16)

Tài liệu này định nghĩa bộ test case chi tiết cho cả **4 Phase** (kèm **Phase 0** kiểm tra toolchain), phân tách rõ:
- **Unit / Mock Tests**: chạy offline trên macOS (`cargo test`), không cần cắm điện thoại.
- **On-Device E2E Tests**: chạy trên **Pixel 5 (`08101FDD4000BP`, Android 14, `aarch64`)** qua USB (`cargo test -- --ignored`).

---

## Phase 0 — Toolchain & Workspace Smoke Tests

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng (Pass Criteria) |
|---|---|---|---|---|
| `T0-01` | Smoke | Kiểm tra Rust targets | `rustup target list --installed` | Có cả `x86_64-apple-darwin` (host) và `aarch64-linux-android` (device) |
| `T0-02` | Build | Cross-compile `device-server` | `cargo build -p device-server --target aarch64-linux-android --release` | Tạo ra `libremote_server.so` chuẩn ELF ARM64 (`file` báo `ARM aarch64`), không lỗi linker |
| `T0-03` | Build | Build `android-shim` DEX | `javac` + `d8` trên `android-shim/` | Tạo ra `server-shim.dex` hợp lệ, không warning/error |
| `T0-04` | Unit | `proto` compile đa nền tảng | `cargo test -p proto` | Serialize/deserialize các enum & struct dùng chung khớp byte-for-byte giữa host và `aarch64` |

---

## Phase 1 — `adb-proto` (Pure-Rust ADB Transport qua `127.0.0.1:5037`)

### 1A. Unit Tests (Mock TCP Server — Offline)

| ID | Mô tả | Input / Kịch bản | Kết quả kỳ vọng |
|---|---|---|---|
| `T1-01` | Framing 4-hex-byte | Encode/decode các chuỗi rỗng `""`, `"host:devices"`, payload 65535 bytes, và input lỗi `"ZZZZ"` | Độ dài hex đúng (`000C`), round-trip khớp 100%; `"ZZZZ"` trả về `Err(ProtocolError)` không panic |
| `T1-02` | Parse `host:devices-l` | Chuỗi mẫu có `device`, `unauthorized`, `offline`, nhiều thiết bị | Parse đúng `serial`, `state`, `model`, `device` (`Pixel_5`, `redfin`) |
| `T1-03` | `sync:SEND` chunking | File giả lập 200 KB (> 64 KB/chunk) | Chia đúng các chunk `DATA` + `DONE(mtime)`, nhận `OKAY`; nếu server trả `FAIL`, trả về `Err` kèm message |
| `T1-04` | `exec-out` binary integrity | Stream chứa bytes `0x0A`, `0x0D 0x0A`, `0x00..0xFF` | Dữ liệu nhận được giữ nguyên từng byte, không bị biến đổi `\n` → `\r\n` |

### 1B. On-Device Integration Tests (Pixel 5)

| ID | Mô tả | Thao tác | Kết quả kỳ vọng |
|---|---|---|---|
| `T1-05` | Phát hiện thiết bị | Kết nối `127.0.0.1:5037`, gọi `list_devices()` | Thấy `08101FDD4000BP` ở trạng thái `Device` |
| `T1-06` | Thực thi `shell` | Chạy `getprop ro.product.device` | Trả về `"redfin\n"`, exit cleanly |
| `T1-07` | Push file + cache check | `sync:SEND` đẩy `server-shim.dex` và `libremote_server.so` vào `/data/local/tmp/`; chạy lần 2 | Lần 1 push đủ byte; lần 2 kiểm tra `STAT` size/mtime giống nhau → skip push |
| `T1-08` | Port forwarding | `host:forward:tcp:27183;localabstract:pixel5_remote_test` rồi `killforward` | Forward thành công, kết nối TCP vào `127.0.0.1:27183` được, cleanup sạch sau `killforward` |

---

## Phase 2 — `android-shim` + `device-server` (Control-Only Core)

### 2A. Unit Tests (`proto` Control Packets)

| ID | Mô tả | Input / Kịch bản | Kết quả kỳ vọng |
|---|---|---|---|
| `T2-01` | Encode/Decode Control Msg | `Ping`, `SetDisplayPower(Off/On)`, `SetClipboard("Mới bắt đầu Creator Studio Bizbox!", true)`, `InjectTouch`, `InjectKey` | Round-trip khớp 100%, giữ nguyên dấu tiếng Việt UTF-8 |
| `T2-02` | Fuzz / Malformed Packet | Packet cắt cụt, magic byte sai, hoặc `len > MAX_FRAME_SIZE` | Trả về `Err(InvalidFrame)`, server **không crash** |

### 2B. On-Device E2E Tests (Pixel 5)

| ID | Mô tả | Thao tác | Kết quả kỳ vọng |
|---|---|---|---|
| `T2-03` | Khởi chạy `app_process` + Ping | Chạy `server-shim.dex` + `libremote_server.so`, kết nối socket, gửi `Ping` | Nhận `Pong` trong `< 10ms` |
| `T2-04` | Tắt/Bật màn hình vật lý | Gửi `SetDisplayPower(Off)` → chờ 2s → kiểm tra `dumpsys power` / gửi `Ping` → gửi `SetDisplayPower(On)` | Màn hình vật lý tắt (`DisplayPower` OFF), `device-server` vẫn phản hồi `Pong`, bật lại bình thường |
| `T2-05` | Bơm UTF-8 tiếng Việt + Anh | Focus ô nhập bất kỳ, gửi `SetClipboard("Mới bắt đầu dùng Creator Studio Bizbox!", paste=true)` | Text trong `EditText` khớp **chính xác 100%** (`Creator Studio Bizbox` không thành `Bizbõ`, tiếng Việt đủ dấu) |
| `T2-06` | `InjectTouch` & `InjectKey` | Tap tọa độ nút, swipe dọc, gửi `KEYCODE_BACK` qua socket | UI phản hồi ngay lập tức, không spawn tiến trình `input` CLI |
| `T2-07` | Cleanup khi ngắt kết nối | Đóng socket client hoặc gửi `Shutdown` | Abstract socket đóng sạch, trạng thái màn hình được khôi phục |

---

## Phase 3 — `UiAutomation` Fast UI Tree & Selector Engine

### 3A. Unit Tests (`ui-engine`)

| ID | Mô tả | Input / Kịch bản | Kết quả kỳ vọng |
|---|---|---|---|
| `T3-01` | Selector matching | Cây `UiNode` mẫu từ Threads (`id`, `text`, `desc`, `clickable`) | `By::id`, `By::text_contains`, `By::desc` tìm đúng node; không khớp trả về `None` |
| `T3-02` | Tính tọa độ Tap an toàn | Node `bounds=[132,866][301,998]` với jitter ±15% | Mọi điểm sinh ra đều nằm chặt trong `[132..301, 866..998]` |
| `T3-03` | Cây UI lớn / node rỗng | Cây > 500 nodes hoặc node thiếu `bounds` | Không stack overflow (dùng iterative traversal), bỏ qua node không hợp lệ an toàn |

### 3B. On-Device E2E Tests (Pixel 5)

| ID | Mô tả | Thao tác | Kết quả kỳ vọng |
|---|---|---|---|
| `T3-04` | Tốc độ `GetUiTree` | Gọi `GetUiTree` qua socket 10 lần liên tiếp | Độ trễ trung bình `< 100ms`/lần (nhanh hơn nhiều so với `adb shell uiautomator dump`) |
| `T3-05` | UI đang có video/animation | Mở feed Threads có `Video preview` đang chạy và gọi `GetUiTree` | Trả về cây node hợp lệ, **không** bị lỗi `could not get idle state` |
| `T3-06` | `wait_for` & `scroll_until` | Tìm phần tử nằm dưới màn hình với `max_swipes = 5` | Tự scroll cho tới khi thấy node hoặc dừng đúng giới hạn `max_swipes` |
| `T3-07` | Verify trước khi Post | Nhập text vào composer → gọi `GetUiTree` kiểm tra `EditText.text` | Chỉ cho phép tap `Post` khi `actual_text == expected_text` |

---

## Phase 4 — Video Stream & macOS Hardware Decode (`VideoToolbox` + `wgpu`)

### 4A. Unit / Codec Tests (Offline)

| ID | Mô tả | Input / Kịch bản | Kết quả kỳ vọng |
|---|---|---|---|
| `T4-01` | Video packet framing | Header (`width`, `height`, `pts`, `flags: CONFIG/KEYFRAME`, `len`) + NAL payload | Round-trip khớp 100% |
| `T4-02` | `VideoToolbox` H.264 decode | Nạp file fixture H.264 Annex-B (`SPS`/`PPS` + IDR + P-frames) vào decoder | Xuất ra `CVPixelBuffer` đúng kích thước (`1080x2340`), giải phóng bộ nhớ sạch (không leak) |

### 4B. On-Device E2E Tests (Pixel 5 + macOS Window)

| ID | Mô tả | Thao tác | Kết quả kỳ vọng |
|---|---|---|---|
| `T4-03` | First-frame latency | Khởi động video stream trên Pixel 5 (`VirtualDisplay` + `AMediaCodec`) | Nhận `SPS/PPS` + IDR keyframe đầu tiên và render lên cửa sổ macOS trong `< 500ms` |
| `T4-04` | Soak test 60 giây (Screen-Off) | Chạy mirror + `SetDisplayPower(Off)` liên tục 60s, vừa scroll vừa gõ | Không rớt socket, độ trễ end-to-end `< 80ms`, RAM host & device ổn định |
| `T4-05` | Xoay màn hình (Rotation) | Xoay Pixel 5 từ dọc (`1080x2340`) sang ngang (`2340x1080`) và ngược lại | `device-server` recreate `VirtualDisplay`/codec, decoder macOS tự reconfigure không crash |
| `T4-06` | Map chuột & bàn phím | Click, kéo chuột, gõ phím trên cửa sổ `winit`/`wgpu` | Tọa độ scale chính xác theo aspect ratio màn hình Pixel 5 và thực thi đúng trên máy |

---

## Phase 5 — Dynamic Display, Rotation & Multi-Display (Pixel 5 + Galaxy Z Fold 3)

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T5-01` | Unit | Tính tỷ lệ scale `--max-size` | Input `(1080, 2340)` với `max_size=1024`; Fold3 `(1768, 2208)` với `max_size=1280` | Giữ nguyên aspect ratio, width/height là bội số chẵn (chia hết cho 2/16 cho `MediaCodec`) |
| `T5-02` | E2E | Dynamic screen geometry | Chạy trên Pixel 5 (`1080x2340`) và Galaxy Z Fold 3 (`RFCRA0MGGGT`) | Tự đọc đúng `DisplayInfo` và scale tọa độ touch khớp 100% |
| `T5-03` | E2E | Dynamic rotation & Fold/Unfold | Xoay ngang/dọc hoặc gập/mở Z Fold 3 khi đang stream | Phát `VideoPacket(is_config=true)` mới, `VideoToolbox` tự reconfigure `< 300ms` không crash |
| `T5-04` | E2E | `--new-display` app mode | Khởi chạy `com.instagram.barcelona` trên virtual display riêng | App hiển thị trên cửa sổ mirror mà không làm đổi app trên màn hình chính |

---

## Phase 6 — Full Input, Scroll, Shortcuts & Stay-Awake

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T6-01` | Unit | `InjectScroll` & `MetaState` framing | Encode/decode `InjectScroll(x, y, h, v)` và `InjectKey` kèm `META_CTRL_ON` | Round-trip khớp 100% trong `box-device-proto` |
| `T6-02` | Unit | Shortcut dispatcher trên `box-mirror` | Giả lập tổ hợp `Opt+O`, `Opt+Shift+O`, `Opt+H`, `Opt+B`, `Opt+N` | Map đúng sang `SetDisplayPower` / `InjectKey` / statusbar command |
| `T6-03` | E2E | Mouse scroll trên Threads feed | Cuộn con lăn chuột trên cửa sổ `box-mirror` | Feed Threads cuộn mượt theo đúng hướng lên/xuống |
| `T6-04` | E2E | Full keyboard + `Cmd+A/C` | Gõ chữ, số, `Arrow`, `Tab`, `Cmd+A` trong `EditText` trên Pixel 5 | Ký tự và select-all hoạt động chính xác |
| `T6-05` | E2E | Stay Awake khôi phục trạng thái | Lưu `stay_on_while_plugged_in` ban đầu → chạy `box-mirror --stay-awake` → thoát | Trong lúc chạy giá trị là `7`; sau khi thoát khôi phục đúng giá trị ban đầu |

---

## Phase 7 — Audio Forwarding, 2-Way Clipboard & Recording

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T7-01` | Unit | `P5AU` audio packet framing | Encode/decode `AudioPacket(sample_rate, channels, pts_us, opus_bytes)` | Round-trip khớp 100%, không lỗi endianness |
| `T7-02` | Unit | Clipboard loop guard | Gửi cùng nội dung clipboard với `seq` giống nhau 2 lần | Bỏ qua duplicate `seq`, không gây vòng lặp copy-paste vô tận |
| `T7-03` | E2E | Audio playback capture | Phát video có tiếng trên Threads khi chạy `box-mirror` | Loa Mac phát âm thanh đồng bộ, độ trễ `< 120ms`, `--no-audio` tắt hoàn toàn audio socket |
| `T7-04` | E2E | 2-way clipboard Android → Mac | Copy 1 đoạn text tiếng Việt trên Pixel 5 | `pbpaste` trên macOS nhận đúng chuỗi UTF-8 đó trong `< 300ms` |
| `T7-05` | E2E | `--record output.mp4` | Ghi hình 10 giây rồi dừng | File `output.mp4` mở được bằng QuickTime/VLC/ffprobe với đúng stream H.264 + audio |

---

## Phase 8 — Zero-Copy Metal Render, Drag-Drop & Camera Mirror

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T8-01` | Unit | Metal `IOSurface` texture binding | Nạp `CVPixelBuffer` có `IOSurface` từ `VideoToolbox` vào `wgpu`/Metal | Không cần `memcpy` CPU, tạo `MTLTexture` thành công |
| `T8-02` | E2E | Soak test CPU render Zero-Copy | Stream 60 giây `720x1560` 30/60fps | CPU process `box-mirror` `< 3%`, bộ nhớ ổn định |
| `T8-03` | E2E | Drag & drop APK & media | Kéo thả file `.apk` và `.png` lên cửa sổ | `.apk` tự push + install; `.png` lưu vào `/sdcard/Download/` |
| `T8-04` | E2E | Camera mirroring (`--video-source=camera`) | Chọn camera sau trên Pixel 5 | Stream preview camera lên cửa sổ `box-mirror` mượt không crash |

---

## Phase 9 — MCP Socket Wiring, Audio/Clipboard/Metal Zero-Copy & Extended `scrcpy` Parity (`T9-01` – `T9-08`)

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T9-01` | Unit | `box-device-mcp` JSON UI tree + `RemoteClient` mock | Mock TCP server trả về JSON từ `GetUiTree` / `FindUiNode` (`bounds: [l,t,r,b]`) và nhận `InjectTouchFast` (`box_ui_tap`, `box_ui_snapshot`) | Parse đúng `UiNode`/`Rect`, `FindUiNode` early-exit match đúng node, `tap_fast` pipeline gửi `Down`+`Up` (`pointer_id=1`) kèm `Ping(0)` sync barrier, không panic với JSON rỗng `"[]"` |
| `T9-02` | E2E | `box-device-mcp` qua socket trên Pixel 5 | Kết nối `08101FDD4000BP`, gọi MCP `box_ui_snapshot` và `box_ui_tap` theo `text_contains`/`id_suffix` | Khởi chạy/tái sử dụng `Server` control-only (`27183`), `GetUiTree`/`FindUiNode` `< 100ms`, tap thực thi qua `InjectTouchFast` không spawn `uiautomator dump` hay `input tap` |
| `T9-03` | Unit | Audio ring-buffer (`P5AU`) + Clipboard loop guard | Nạp gói `AudioPacket(48000, 2, pts, pcm)` vào SPSC ring-buffer (test underrun + overflow drop); kiểm tra echo guard `DeviceClipboard(seq, text)` | Underrun xuất silence (`0`), queue vượt `150ms` tự drop frame cũ giữ độ trễ; duplicate `seq` hoặc text vừa `setClipboard` bị chặn không gây vòng lặp |
| `T9-04` | E2E | Audio playback (`cpal` + `P5AU`) & 2-way Clipboard | Phát video có tiếng trên Pixel 5 khi chạy `box-mirror`; copy chuỗi tiếng Việt `"Xin chào Pixel 5"` trên máy | Loa Mac phát âm thanh đồng bộ độ trễ `< 120ms` (`--no-audio` tắt hoàn toàn socket `27185`); `pbpaste` trên macOS nhận đúng chuỗi UTF-8 qua `addPrimaryClipChangedListener` -> `DeviceClipboard` -> `pbcopy` trong `< 300ms` |
| `T9-05` | Unit | Zero-copy `IOSurface` -> `MTLTexture` -> `wgpu` | Giải mã H.264 fixture qua `vt_decoder_decode`, lấy `IOSurfaceRef` và bind `MTLTexture` (`BGRA8Unorm`) vào `wgpu::Texture` | Không có `CVPixelBufferLockBaseAddress` hay `memcpy` CPU; `MTLTexture` có đúng `width x height`, `CVPixelBuffer` được retain/release sạch không leak |
| `T9-06` | E2E | Zero-copy Metal soak + Drag & Drop APK/File | Stream `720x1560` trong 60s trên `box-mirror`; kéo thả 1 file `.apk` và 1 file `.png` vào cửa sổ `winit` | CPU process `box-mirror` `< 3%`, RAM ổn định; `.apk` tự push + `pm install` thành công; `.png` lưu vào `/sdcard/Download/` và hiện trong Gallery |
| `T9-07` | Unit | Multi-touch state machine (`pointer_id` 1 & 2) | Chuỗi `InjectTouchFast` 2 ngón (`Down(1)`, `Down(2)`, `Move(1)`, `Move(2)`, `Up(2)`, `Up(1)`) + hàm tính tọa độ pinch | Sinh đúng thứ tự `ACTION_DOWN` -> `ACTION_POINTER_DOWN` -> `ACTION_MOVE` (kèm cả 2 pointer) -> `ACTION_POINTER_UP` -> `ACTION_UP`; tọa độ clamp chặt trong `[0..w, 0..h]` |
| `T9-08` | E2E | `--new-display`, `--video-source=camera` & Pinch-to-zoom | Chạy `--new-display=1080x2340/420 --start-app=com.instagram.barcelona`; chạy `--video-source=camera`; pinch trackpad/`Alt+Drag` trên Google Maps/Chrome | App mở độc lập trên virtual display và nhận input đúng `displayId`; camera sau stream H.264 mượt không crash; cử chỉ pinch phóng to/thu nhỏ bản đồ/trang web mượt mà |

---

## Phase 10 — Community Features (`#712`, `#684`, `#776/#5796`, `#3880/#4208`, `#609`)

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T10-01` | Unit | Keymapper profile & WASD multi-touch (`#712`) | Parse profile TOML/JSON (`Tap`, `Dpad` WASD, `Swipe`, `Macro`); giả lập nhấn đồng thời `W+D` + phím `Space` rồi `toggle_key` | Scale tọa độ khớp `(phys_w, phys_h)`; `W+D` sinh vector chéo `1/√2` trên `pointer_id=2`; `Space` dùng `pointer_id=10` độc lập; toggle-off phát đủ `TouchAction::Up` không kẹt phím |
| `T10-02` | Unit | `GetFrame`, `AudioConfig` & `InjectMouse` framing (`#684`, `#3880`, `#609`) | Encode/decode `ControlMsg::GetFrame(1080, Jpeg, 85)`, `FrameData`, `AudioConfig`, `InjectMouse(HoverMove, 0, x, y)`, cùng payload rỗng/oversized | Round-trip byte-for-byte trong `box-device-proto`; packet cắt cụt hoặc `len > MAX_FRAME_SIZE` trả về `Err(ProtoError)` không panic |
| `T10-03` | E2E | On-Demand `GetFrame` không stream video (`#684`) | Khởi chạy `Server.java` trên Pixel 5 (`08101FDD4000BP`) với `vidSocket=""`; test cả `SetDisplayPower(On)` và `SetDisplayPower(Off)` | `RemoteClient::get_frame(1080, Jpeg, 85)` & `box_screenshot` trả về ảnh JPEG hợp lệ (`FF D8 FF`) trong `< 80ms`, không mở `MediaCodec` video stream |
| `T10-04` | E2E | Multi-touch Keymapper & DeskDock edge-crossing (`#712`, `#609`) | Bật `--keymap wasd.toml --deskdock=right` trên Pixel 5; giữ `W+D` và nhấn nút bắn đồng thời; rê chuột chạm cạnh phải Mac sang Android rồi kéo ngược về | `MotionEvent` nhiều ngón (`ACTION_POINTER_DOWN`) không làm rớt D-pad; chuột Mac ẩn và hiện con trỏ chuột Android (`SOURCE_MOUSE`), gõ phím hoạt động trên Pixel 5, kéo qua cạnh trái trả lại Mac sạch sẽ (kể cả qua `Cmd+Opt+Esc`) |
| `T10-05` | E2E | Zero-copy Virtual Webcam & Syphon bridge (`#776`, `#5796`) | Chạy `box-mirror --vcam --syphon` stream 30 giây từ Pixel 5 (`--video-source=camera` hoặc màn hình) | `ffmpeg -f avfoundation -list_devices true` / QuickTime nhận `BoxMirror Virtual Camera` và OBS thấy nguồn Syphon `"box-mirror"`, xuất khung hình 30fps ổn định với CPU `box-mirror` `< 5%` |
| `T10-06` | E2E | Two-way Audio duplex & chống vọng (`#3880`, `#4208`) | Chạy `box-mirror --audio --mic-forward` trên Pixel 5; phát audio mẫu trên Pixel 5 đồng thời nói vào mic Mac trong 15 giây | Loa Mac phát âm thanh Android (`P5AU` downlink, trễ `< 120ms`); Pixel 5 nhận luồng `P5AU` uplink (`27186`) phát qua `AudioTrack` không gây vòng lặp hú/echo |

---

## Phase 11 — `box-mirror` Runtime Wiring & File Manager (`T11-01` – `T11-05`)

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T11-01` | Unit | `box-mirror` CLI `--keymap` & `Opt+Drag` pinch runtime | Parse `--keymap wasd.conf` vào `MirrorArgs`; giả lập `Alt + Left-Drag` theo delta | `MirrorArgs.keymap_path` nhận đúng đường dẫn; `Opt+Drag` phát đủ cặp `InjectTouchFast` (`pointer_id=1` & `2`) và `Up` khi thả chuột |
| `T11-02` | Unit | `box-adb` `sync:LIST` & `sync:RECV` (Mock TCP) | Mock server trả về `DENT` entries (`mode, size, mtime, name`) và `DATA` + `DONE` | Parse đúng danh sách file/thư mục; `sync_recv` ghép đủ byte đa chunk > 64 KiB, báo `Err` nếu gặp `FAIL` |
| `T11-03` | E2E | `sync_list` & `sync_recv` trên Pixel 5 | Gọi `sync_list("/data/local/tmp")` và `sync_recv("/data/local/tmp/classes.dex")` trên `08101FDD4000BP` | Thấy `classes.dex` & `libbox_device_agent.so`; file tải về khớp byte-for-byte với `target/android-shim/classes.dex` |
| `T11-04` | E2E | MCP `box_fs_list` & `box_fs_pull` | Gọi JSON-RPC `tools/call` `box_fs_list` & `box_fs_pull` trên Pixel 5 | Trả về JSON danh sách file và lưu file về máy Mac thành công |
| `T11-05` | E2E | `box-mirror` runtime wiring tổng hợp | Chạy `box-mirror` với `--keymap`, `--audio`, 2-way clipboard, và `Opt+Drag` pinch trên Pixel 5 | Keymap chạy thật trong cửa sổ, audio phát qua `cpal`, clipboard 2 chiều hoạt động không loop, thoát cửa sổ cleanup sạch |

---

## Phase 12 — MCP & CLI Unicode/Vietnamese Text Input (`T12-01` – `T12-06`)

| ID | Loại | Mô tả | Điều kiện / Input | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T12-01` | Unit | MCP `tools/list` & schema validation cho `box_text` | Gọi `tools/list` và `tools/call` `box_text` thiếu tham số `text` | `box_text` có mặt trong `tools/list` với `required: ["text"]`; thiếu `text` trả về JSON-RPC error sạch, không panic |
| `T12-02` | Unit | `box_text` dispatch `SetClipboard` (Mock TCP) | Gọi `box_text` với `text: "Mới bắt đầu dùng Creator Studio Bizbox!"`, mặc định `paste=true` | Mock server nhận đúng `ControlMsg::SetClipboard { text, paste: true }` khớp UTF-8 từng byte |
| `T12-03` | Unit | `box_text` với `clear_first=true` (Mock TCP) | Gọi `box_text` với `clear_first: true, text: "hello"` | Mock server nhận đúng thứ tự: `InjectKeyMeta(29, META_CTRL_ON)` → `InjectKeyFast(67)` → `SetClipboard("hello", true)` |
| `T12-04` | E2E | `box_text` tiếng Anh không bị biến dạng Telex trên Pixel 5 | Để Gboard ở chế độ **Vietnamese Telex**, focus ô nhập trên Pixel 5 (`08101FDD4000BP`), gọi `box_text` với `"Totally agree - Creator Studio Bizbox test!"` | `box_ui_snapshot` đọc `EditText.text` khớp **100%** (`test` không thành `tét`, `Bizbox` không thành `Bizbõ`), không cần `keyevent 204` |
| `T12-05` | E2E | `box_text` tiếng Việt có dấu + hỗn hợp + emoji | Focus ô nhập trên Pixel 5, gọi `box_text` với `"Mới bắt đầu dùng Creator Studio Bizbox! 🚀"` | `EditText.text` khớp **100%** cả dấu tiếng Việt, từ tiếng Anh và emoji; độ trễ `< 50ms` |
| `T12-06` | E2E | `box_text(clear_first=true)` & `box-device-cli type` | Ô nhập đang có `"old text"`, gọi `box_text(..., clear_first=true)` và thử `box-device-cli type "Xin chào Pixel 5"` | Nội dung cũ bị xóa sạch trước khi dán nội dung mới; `box-device-cli type` hoạt động tương tự từ terminal |

---

## Phase 13 — Kiểm thử hồi quy ADB, media và kích thước frame

Các ca dưới đây là đặc tả cho [bốn task triển khai Phase 13](ROADMAP_PLAN.md#phase-13--sửa-lỗi-sau-review-adb-media-và-kích-thước-frame). Mock dùng cổng thử nghiệm riêng. Ca live xác nhận trên thiết bị qua đường chạy thật.

| ID | Task | Loại | Thiết lập và thao tác | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T13-01` | `I13-01` | Mock MCP/ADB | Cache trống. Forward hiện tại thuộc A. A và B trả hai model khác nhau. Gọi `box_device_status` với serial B. | Kết quả mang model của B. Mock A ghi nhận 0 yêu cầu đọc thuộc lời gọi của B. |
| `T13-02` | `I13-01` | Mock MCP/ADB | Nạp cache cho A. Gọi status A thêm hai lần, sau đó gọi B rồi A. Ghi lại số lần khám phá ADB và serial nhận từng yêu cầu. | Hai lần cache hit cho A không mở kết nối khám phá ADB. Chuỗi model trả về khớp A, A, B, A. |
| `T13-03` | `I13-01` | Mock MCP/ADB | Ngắt kết nối cached của B. Thử lại khi B còn online, rồi thử khi B offline trong lúc A vẫn hoạt động. | Reconnect online trả dữ liệu B. Khi offline, trả lỗi gắn với B. Kết nối và forward của A vẫn dùng được. |
| `T13-04` | `I13-01` | E2E hai thiết bị | Nối Pixel 5 và Galaxy Z Fold 3. Dùng ADB đọc model theo từng serial làm đối chứng. Luân phiên gọi status MCP bằng hai serial. | Từng phản hồi khớp model của serial được yêu cầu. |
| `T13-05` | `I13-02` | Unit/Mock stream | Cho `P5AU` và `P5VD` đi qua các stream thử riêng. Mỗi stream chứa hai packet liên tiếp, trong đó có một payload rỗng. Chia header và payload thành nhiều lần đọc ngắn. | Cả hai packet khớp metadata, flags và payload byte-for-byte. Lần đọc packet đầu kết thúc đúng tại đầu packet kế tiếp. |
| `T13-06` | `I13-02` | Unit | Với cả hai định dạng, kiểm tra độ dài tối đa trong hàm xác thực, header sai magic, header thiếu, và payload thiếu. Reader đếm số lần đọc vào phần payload sau khi validator báo lỗi. | Giới hạn hợp lệ được chấp nhận. Header sai bị từ chối trước giai đoạn đọc hoặc cấp phát payload. Dữ liệu đọc dở trả lỗi EOF hoặc lỗi I/O tương ứng. |
| `T13-07` | `I13-02` | Benchmark | Dùng cùng packet hợp lệ trước/sau. Đo PCM 2 KiB và video 32/256 KiB qua reader trong bộ nhớ, rồi xác nhận lại framing qua loopback. Lấy 15 mẫu sau warmup. | Báo p50/p90 theo ns/packet và throughput theo MiB/s. Đường mới giữ một buffer payload và bỏ hai lần sao chép trung gian, tương ứng `2n` byte với payload `n` byte. |
| `T13-08` | `I13-03` | Unit C | Chuyển fixture H.264 hợp lệ có nhiều NAL và cả prefix 3/4 byte. Đối chiếu với AVCC đã biết đúng cho fixture. | Mỗi NAL có header độ dài big-endian 4 byte. Thứ tự và payload khớp từng byte. Số byte ghi đúng bằng dung lượng tính được. |
| `T13-09` | `I13-03` | Unit C | Kiểm tra helper tính dung lượng tại biên số học mà không cấp phát dữ liệu. Giả lập thất bại cấp phát riêng nếu dùng đường cấp phát động. | Báo lỗi trước khi ghi buffer. Cleanup giải phóng bộ nhớ đã giữ và decoder có thể xử lý frame hợp lệ kế tiếp. |
| `T13-10` | `I13-03` | Tích hợp macOS | Nạp SPS/PPS từ clip H.264 thử hợp lệ. Đưa lần lượt các access unit qua `VideoDecoder` hiện dùng trong mirror. | VideoToolbox xuất BGRA đúng kích thước. Frame hợp lệ tiếp theo vẫn giải mã được sau lần nhận input rỗng. |
| `T13-11` | `I13-04` | Unit Rust/Java | Chạy cùng vector cho ảnh dọc, ngang, vuông, kích thước lẻ và dữ liệu nguồn có cạnh bằng 0. Kiểm các giới hạn 0, 1, 15, 16, 720 và giới hạn bằng cạnh nguồn. | Rust/Java khớp kết quả cho cùng chế độ. Giá trị 0 giữ chế độ không giới hạn. Nguồn không hợp lệ trả lỗi. Kích thước ảnh đầu ra dương và tuân thủ giới hạn dương. |
| `T13-12` | `I13-04` | Unit video | Kiểm kích thước dọc và ngang với giới hạn sát ngưỡng căn hàng và kích thước tối thiểu của codec. | Cấu hình hợp lệ cho kích thước vừa căn hàng vừa nằm trong giới hạn. Cấu hình bất khả thi trả lỗi rõ ràng trước khi tạo encoder. |
| `T13-13` | `I13-04` | E2E `GetFrame` | Trên Pixel 5, yêu cầu JPEG, PNG và RGBA với giới hạn dương nhỏ, rồi lặp ở 720. Bao phủ đường warm và fallback theo định dạng hỗ trợ. | Header kích thước khớp chiều ảnh giải mã được hoặc khớp `4 × width × height` byte với RGBA. Cạnh dài không vượt giới hạn yêu cầu. |
| `T13-14` | `I13-04` | E2E mirror | Mở stream video với giới hạn 720 và 1280 trên Pixel 5 ở chế độ dọc/ngang. | Mirror mở và hiển thị frame. Kích thước header, decoder và kích thước thực của frame nhất quán. |

Khi triển khai xong một task, chạy `cargo test --workspace --locked` cùng các test theo mã tương ứng. Tính `MiB/s = (số byte payload / 2^20) / số giây mỗi packet` từ cùng cửa sổ đo với ns/packet. Ghi riêng trạng thái ca E2E phụ thuộc thiết bị khi daemon hoặc thiết bị chưa sẵn sàng.

---

## Phase 14 — Screenshot native, snapshot cửa sổ active và `box_text`

Kết quả phát hành 2026-12-20 được ghi theo từng ca. Workspace có 56 test qua, 14 test bỏ qua mặc định. Harness chạy 14 ca smoke/E2E trên mỗi thiết bị, kết quả lượt cuối đều qua. Khi chạy ca nhiều thiết bị, ghi serial, model, phiên bản Android, binary MCP, bản agent thực đang phục vụ, transport và kết quả quan sát được. [Roadmap triển khai](ROADMAP_PLAN.md)

| ID | Task | Loại | Thiết lập và thao tác | Kết quả kỳ vọng | Trạng thái |
|---|---|---|---|---|---|
| `T14-01` | `I14-01` | Unit/Mock | Kiểm schema và gọi `box_screenshot` qua mock với mặc định, 0 và 720. Bắt request `GetFrame`. | Schema mặc định 0. Request không truyền giới hạn hoặc truyền 0 đều gửi 0; giới hạn 720 đi qua nguyên vẹn. | Schema qua. Giá trị mặc định và 720 đi qua đường fast socket trong E2E. |
| `T14-02` | `I14-01` | E2E fast socket | Trên Pixel 5 và Fold 3, lấy kích thước màn hình hiện hành làm đối chứng. Chụp mặc định và `max_size=720` vào thư mục tạm. | Mặc định khớp kích thước màn hình, ví dụ 1080 × 2340 ở chế độ dọc mặc định. Ảnh 720p có cạnh dài không vượt 720. Metadata khớp ảnh giải mã được, transport là `fast_socket`. | Qua Pixel 5 (1080 × 2340, 332 × 720) và Fold 3 (840 × 2289, 264 × 720). |
| `T14-03` | `I14-02` | Unit/Mock Android | Dùng cây thử gồm node hiện/ẩn và hai root khác window hoặc package. Đổi active root mà chưa phát event cache. | Cây trả về chỉ có node hiện trong root active; thay window hoặc package làm mới cache. | Đã kiểm node ẩn và đổi root trong E2E T14-04. Chưa có unit Java riêng. |
| `T14-04` | `I14-02` | E2E | Mở app thử A có nhãn duy nhất, chuyển sang app B có nhãn khác. Gọi snapshot ở cả chế độ thường và `refresh=true`. | Kết quả chứa nhãn B, bỏ nhãn A và trả `active_package` đúng cho B khi agent hỗ trợ. | Qua cả hai máy với đường snapshot có refresh và cache. |
| `T14-05` | `I14-03` | Unit + smoke bản cài | Kiểm `tools/list` của source build và `~/bin/box-device-mcp`; đối chiếu manifest công cụ và schema `box_text`. | `box_text` xuất hiện và yêu cầu `text`; catalog bản cài khớp release. | Unit và catalog bản đã cài qua; 30 tool trong bản test. |
| `T14-06` | `I14-03` | E2E client | Reload MCP client, focus ô nhập app test có bộ gõ Telex. Gọi `box_text` với chuỗi Anh–Việt và emoji; đọc lại ô. | Chuỗi đọc lại khớp từng ký tự với đầu vào. Catalog của client xác nhận đang dùng bản release dự kiến. | Qua cả hai máy, so khớp chuỗi Unicode qua phiên client mới. Fixture không đổi cấu hình bộ gõ. |
| `T14-07` | `I14-01` | Mock fallback | Cho fast socket không khả dụng, mock ADB trả PNG hợp lệ. Gọi mặc định và gọi giới hạn 720 với đích `.jpg`. | Ảnh đầu ra là JPEG hợp lệ, metadata đủ `width`, `height`, `format` và `transport`. Mặc định giữ kích thước nguồn; trường hợp giới hạn có cạnh dài ≤ 720. | Unit fallback PNG → JPEG và giới hạn kích thước qua. |
| `T14-08` | `I14-01` | E2E fallback | Dùng phiên thử riêng không có agent control khả dụng, chụp trên Pixel 5 và Fold 3 với mặc định và giới hạn 720. So sánh kích thước giải mã được với metadata và với nhánh fast socket. | Transport ghi `screencap`. Kích thước và định dạng thực đều đáp ứng cùng hợp đồng đầu ra với fast socket. | Qua cả hai máy qua phiên ADB-only; định dạng JPEG và kích thước khớp đường socket. |
| `T14-09` | `I14-02` | Mock MCP/protocol | Dùng lần lượt agent mới có metadata/window và agent cũ chỉ trả node. Gọi snapshot mặc định và `refresh=true`. | Agent mới trả package từ active root và làm mới cây khi được yêu cầu. Với agent cũ, phản hồi chỉ rõ phần không khả dụng và giữ khả năng đọc danh sách node. | Unit round-trip và mock request refresh qua. Đường agent cũ chưa được dựng lại trong E2E. |

---

## Phase 15 — Kiểm thử các thao tác MCP

Catalog đã cài có đủ tool của phase. Validator, mock upload gián đoạn và các luồng live đã được kiểm tra. Hai máy trả đúng serial qua agent mới. Dùng app test riêng, ô nhập và tệp fixture để tránh sửa dữ liệu người dùng.

| ID | Task | Loại | Thiết lập và thao tác | Kết quả kỳ vọng | Trạng thái |
|---|---|---|---|---|---|
| `T15-01` | `I15-01` | Unit/Mock hai transport | Gửi keycode với Ctrl, Shift, Alt, Ctrl+Shift và modifier lạ. Bắt frame fast socket và yêu cầu trên ADB fallback. | Hai đường bảo toàn từng modifier hợp lệ hoặc báo tổ hợp không hỗ trợ. Modifier lạ bị từ chối trước khi gửi request. | Unit chọn modifier/fallback qua; hành vi chỉnh sửa đã kiểm trong T15-09 trên hai máy. |
| `T15-02` | `I15-02` | E2E hai transport | Trên Pixel/Fold, thử swipe theo tọa độ với hai thời lượng khác nhau, swipe theo hướng và long-press mở menu. Chạy fast socket và fallback riêng. | App test ghi được thời gian và điểm cuối theo yêu cầu. Hướng swipe dùng kích thước màn hình hiện tại; long-press mở menu. | Qua hai máy trên cả hai transport, gồm lần chạy bổ sung swipe theo hướng trên Fold 3. |
| `T15-03` | `I15-03` | Unit/Mock + E2E | Mở deep link vào activity thử, truyền extras chuỗi/số/boolean. Thử action ngoài tập cho phép, và component không tồn tại. | Activity đúng nhận extras đúng kiểu. Action không hợp lệ bị từ chối. Component vắng trả lỗi có thông tin thay vì phản hồi mở thành công. | Qua cả hai máy, gồm extras có kiểu và activity không tồn tại. |
| `T15-04` | `I15-04` | Mock + E2E chỉ đọc | Gọi `box_shell_ro` với lệnh đọc được cấp quyền và yêu cầu ghi fixture bị từ chối. Dùng mock đếm số request khi bị từ chối; thử lệnh đọc qua fast socket và fallback trên thiết bị. | Lệnh đọc trả kết quả đúng. Yêu cầu ngoài quyền bị từ chối trước dispatch. Ghi rõ phiên client có quyền gọi shell tổng quát hay chỉ shell đọc. | Qua cả hai máy trong phiên mặc định và phiên shell chỉ đọc. |
| `T15-05` | `I15-05` | Mock + E2E app thử | Chuẩn bị app foreground có một dữ liệu thử. Gọi force-stop, gọi clear-data chưa xác nhận rồi gọi lại với xác nhận. Mô phỏng lệnh đích trả lỗi. | Force-stop giữ dữ liệu. Yêu cầu clear chưa xác nhận không đổi dữ liệu. Clear đã xác nhận xóa đúng dữ liệu app thử. Lỗi đích phải hiện trong phản hồi. | Qua cả hai máy với dữ liệu thử, có xác nhận và từ chối khi thiếu xác nhận. |
| `T15-06` | `I15-06` | Mock + E2E | Lưu giá trị stay-awake đang có trên máy thử. Thử on/off/wake và đóng phiên sau khi bật stay-awake. Mock lỗi lệnh con riêng. | Hành vi màn hình được đối chiếu với trạng thái thiết bị. Thoát phiên khôi phục đúng giá trị ban đầu. Lỗi lệnh con được trả về. | Qua cả hai máy. Đọc lại stay-awake sau thoát đúng 7 trên Pixel 5 và 15 trên Fold 3. |
| `T15-07` | `I15-07` | Unit/Mock ADB | Kiểm đường dẫn hợp lệ và đường dẫn ngoài vùng đích. Dùng fixture đúng 64 MiB và ngay trên ngưỡng; ghi số byte đọc và phiên sync đã mở. | Chấp nhận giới hạn đúng. Từ chối file quá cỡ trước khi nạp toàn bộ hoặc mở upload. Đường dẫn không hợp lệ bị chặn trước khi ghi. | Unit giới hạn trước khi đọc qua; vượt 64 MiB bị từ chối ở cả hai ca live. |
| `T15-08` | `I15-08` | E2E hai thiết bị | Trên Pixel/Fold, set văn bản UTF-8 thử, get lại, rồi thử paste vào app test. Kiểm riêng clipboard rỗng và lỗi đọc của agent. | Get/paste khớp chuỗi đã set. Clipboard rỗng trả kết quả rỗng hợp lệ; lỗi đọc trả lỗi riêng. | Qua cả hai máy với clipboard rỗng, đọc/ghi và paste UTF-8. |
| `T15-09` | `I15-01` | E2E hai transport | Trong app editor thử nghiệm, thực hiện select-all/copy/paste và một tổ hợp có Shift trên fast socket lẫn fallback ADB. | Nội dung và selection cuối khớp hành vi mong đợi ở từng transport; tổ hợp không hỗ trợ có phản hồi rõ ràng. | Qua Pixel 5 và Fold 3 với Ctrl+Shift và Ctrl+A/C/V trên socket và ADB. |
| `T15-10` | `I15-07` | E2E sync | Push file fixture vào thư mục thử rồi pull để đối chiếu. Trong một phiên thử riêng, gây gián đoạn truyền và kiểm trạng thái tệp đích. | File hoàn chỉnh khớp từng byte. Phiên gián đoạn báo lỗi và phản hồi không mô tả file là đã truyền đủ. | Qua trên cả hai máy với 409.600 byte. Gián đoạn được xác minh bằng mock ADB thay vì rút USB. |
| `T15-11` | `I15-09` | Smoke deploy/E2E | So catalog binary, catalog của MCP client sau reload và bản agent trên đĩa ở mỗi máy; xác nhận daemon đang phục vụ rồi gọi thao tác đọc hỗ trợ trên từng serial. | Cả hai phiên dùng đúng bản dự kiến, catalog có công cụ Phase 15 và kết quả đến từ đúng thiết bị. Ghi riêng binary host, tệp agent, daemon và trạng thái smoke. | Qua trên cả hai serial với bản cài 30 tool và giao thức snapshot mới. Chưa kiểm tra phiên OpenCode đã mở. |

---

### Chạy E2E Phase 14–15

Build fixture bằng `tests/phase14-15/build-fixture.sh`. Sau khi deploy agent và host MCP, dùng Python có Pillow để chạy `tests/phase14-15/run.py --serial <serial> --output <tệp-json>`. Harness mở phiên MCP mới, cài app test riêng, kiểm tra kết quả qua app và dọn app/file thử khi kết thúc. Nó khởi động thêm một tiến trình với `BOX_REMOTE_ADB_ONLY=1` để xác minh fallback mà không sửa forward của daemon. `BOX_REMOTE_READ_ONLY_SHELL=1` bỏ tool shell tổng quát khỏi phiên đó và vẫn giữ tool shell chỉ đọc.

[Log JSON Pixel 5](target/phase14-15/pixel5-final.json) · [Log JSON Fold 3](target/phase14-15/fold3-final.json) · [Swipe theo hướng trên Fold 3](target/phase14-15/fold3-direction.json) · [Log workspace test](target/phase14-15/final-workspace.log)

---

## Phase 16 — Kiểm thử quản lý thiết bị và ADB

Dùng mock ADB và listener riêng cho test tự động. Ca E2E dùng Pixel 5 và Galaxy Z Fold 3 hoặc thiết bị thử được chỉ định. Đối chiếu kết quả theo serial và giữ log cleanup khi phiên bị ngắt.

| ID | Task | Loại | Thiết lập và thao tác | Kết quả kỳ vọng |
|---|---|---|---|---|
| `T16-01` | `I16-01` | Unit/Mock | Mock danh sách gồm online, offline, unauthorized và alias trùng; thử serial trực tiếp, alias và yêu cầu thiếu đích khi có hai máy online. | Danh sách giữ đúng trạng thái từng serial. Alias hợp lệ phân giải đúng. Lỗi alias trùng, trạng thái không sẵn sàng và lựa chọn mơ hồ được phân biệt. |
| `T16-02` | `I16-01` | E2E CLI/MCP | Nối hai thiết bị; so danh sách CLI và MCP với ADB. Gọi status theo serial rồi theo alias; thử một thao tác fixture khi bỏ đích. | Hai giao diện khớp danh sách ADB và trả đúng model từng đích. Thao tác thay đổi trạng thái thiếu đích bị chặn khi có hai lựa chọn. |
| `T16-03` | `I16-02` | Mock watcher | Phát chuỗi online → offline → mất kết nối → online, xen một thiết bị vẫn online. Hủy subscription. | Event giữ đúng serial. Cache chỉ mất hiệu lực cho thiết bị bị ảnh hưởng. Hủy giải phóng reader và socket. |
| `T16-04` | `I16-02` | E2E USB/Wi-Fi | Trên máy thử, pair/connect Wi-Fi rồi disconnect theo đích; kiểm watcher khi ngắt và cắm lại USB. Giữ máy thứ hai online. | Theo dõi đúng thay đổi transport và online/offline. Reconnect vẫn chọn đúng thiết bị; máy thứ hai tiếp tục dùng được. |
| `T16-05` | `I16-03` | Mock ownership | Tạo forward của phiên A trước khi mở phiên B. Thử mở đồng thời CLI/MCP/mirror, mô phỏng một cổng đã có chủ. | Forward của mỗi phiên và mỗi kênh dữ liệu đều đến đúng đích. Phiên mới không ghi đè forward cũ. Đóng B không làm mất forward của A. |
| `T16-06` | `I16-03` | Mock startup/cleanup | Mô phỏng lỗi sau khi có forward nhưng trước khi daemon sẵn sàng, rồi thử lại. | Forward do phiên lỗi tạo được dọn; trạng thái phiên ngoài phạm vi vẫn giữ nguyên. Lần thử sau khởi động sạch. |
| `T16-07` | `I16-03` | E2E đồng thời | Mở mirror và gọi MCP/CLI trên cùng thiết bị, đồng thời giữ một phiên ở thiết bị còn lại. Đóng từng phiên theo hai thứ tự. | Phiên còn lại tiếp tục nhận phản hồi hoặc frame. Sau khi đóng hết, forward của các phiên thử được dọn đúng chủ sở hữu. |
| `T16-08` | `I16-04` | Unit/Mock shell | Mock ba trường hợp lệnh trả 0, lệnh trả khác 0 và stream legacy thiếu exit status. Xen dữ liệu stdout/stderr riêng. | Kết quả giữ riêng các stream, báo exit code đúng. Legacy ghi rõ mã thoát chưa biết. |
| `T16-09` | `I16-04` | E2E shell + lỗi transport | Chạy lệnh thử in hai stream, sau đó lệnh thử trả mã thoát khác 0. Mock mất kết nối sau khi gửi thao tác thay đổi fixture. | CLI/MCP phản ánh đúng stdout/stderr/exit code. Khi mất kết nối, gọi một lần và báo kết quả chưa xác định. |
| `T16-10` | `I16-05` | Mock package | Mock cài/cập nhật/gỡ thành công và lỗi; thử yêu cầu gỡ thiếu xác nhận. | Chuyển đúng serial và chế độ. Lỗi package có ngữ cảnh. Yêu cầu gỡ thiếu xác nhận không chạy lệnh. |
| `T16-11` | `I16-05` | E2E APK thử | Cài fixture APK, tạo dữ liệu thử, cập nhật bằng bản tương thích rồi gỡ có xác nhận. | Package và phiên bản khớp ở mỗi bước. Cập nhật giữ dữ liệu thử theo chế độ mặc định. Sau gỡ, package không còn. |
| `T16-12` | `I16-06` | Mock stream | Dùng reader nhiều log, consumer chậm và thiết bị disconnect. Hủy stream giữa chừng. | Hàng đợi trong giới hạn đã công bố, báo phần log thiếu nếu xảy ra. Hủy đóng reader và không tồn worker chờ vô hạn. |
| `T16-13` | `I16-06` | E2E logcat | Ghi tag fixture khác nhau từ hai app thử trên hai máy; mở stream có lọc rồi dừng một phiên. | Mỗi stream chỉ trả log theo serial/bộ lọc. Phiên còn lại tiếp tục; phiên dừng đóng socket. |
| `T16-14` | `I16-07` | Mock reverse | Mock tạo/list/xóa reverse trên hai serial, gồm một mapping đã tồn tại ngoài phiên. | Mapping thử gắn đúng serial. Cleanup không xóa mapping ngoài phiên và vẫn chạy khi phiên trả lỗi. |
| `T16-15` | `I16-07` | E2E loopback | Mở dịch vụ thử trên loopback host. Kết nối từ app thử qua reverse theo từng serial, sau đó đóng phiên một máy. | Request nhận đúng dịch vụ. Cleanup chỉ gỡ mapping của máy đã đóng; mapping trên máy còn lại vẫn phục vụ. |
| `T16-16` | `I16-08` | Smoke executable | Giải nén release, chạy trợ giúp và phiên bản của `device`, MCP initialize và lệnh mirror theo nền tảng. | Một executable khởi động đúng chế độ. MCP chỉ ghi JSON-RPC ra stdout. |
| `T16-17` | `I16-08` | Tương thích Box | Gọi binary qua tên CLI và MCP cũ. Dùng alias đã lưu và so kết quả với lệnh con mới. | Cú pháp cũ, tên server MCP và file alias tiếp tục hoạt động. |
| `T16-18` | `I16-09` | Test adapter | Dùng ADB giả để kiểm tra đối số có khoảng trắng, stdin, stdout nhị phân, stderr và mã thoát. Trỏ adapter về chính executable. | Bảo toàn đối số và kết quả. Vòng lặp bị chặn, lệnh được gọi đúng một lần. |
| `T16-19` | `I16-09` | E2E ADB | So `devices -l`, `version` và `-s SERIAL shell` qua Platform Tools và qua `box-adb`. | Trạng thái, đầu ra và mã thoát khớp theo từng serial. |
| `T16-20` | `I16-10` | Kiểm tra artifact | Kiểm checksum archive, định danh pair, class Java và symbol JNI. Chạy ngoài repo với HOME thử nghiệm. | Chỉ có một executable sản phẩm. DEX và JNI nhúng cùng build, không cần chép agent trên host. |
| `T16-21` | `I16-10` | Phiên bản và ownership | Tạo phiên mới khi forward hoặc daemon bản cũ đang tồn tại. Đóng MCP và kiểm cổng thử, chạy lại ngoài CWD build. | Agent mới dùng endpoint riêng. Forward cũ còn nguyên. Forward mới dọn khi phiên kết thúc. |
| `T16-22` | `I16-11` | Pixel 5 cài sạch | Dùng archive giải nén, HOME rỗng và endpoint agent mới. Nhập văn bản UTF-8 vào fixture rồi kiểm MCP fast socket. | Văn bản chính xác, đúng serial và payload mới. |
| `T16-23` | `I16-11` | Pixel 5 nâng cấp | Làm ấm bản legacy, giữ file alias và agent host cũ. Chạy `device upgrade-agent` theo alias, nhập qua launcher cũ và đọc snapshot fixture bằng MCP mới. | Alias, file legacy và forward ngoài phiên còn nguyên. Agent nhúng giữ phiên UiAutomation và trả đúng cây UI của fixture. |
| `T16-24` | `I16-11` | Fold 3 cài sạch | Lặp `T16-22` với serial Fold 3. | Kết quả và fast socket thuộc Fold 3. |
| `T16-25` | `I16-11` | Fold 3 nâng cấp | Lặp `T16-23` với serial Fold 3. | Alias, file cũ và transport Fold 3 được xác minh. |

### Kết quả bản `0.2.0`

| Test | Kết quả |
| --- | --- |
| `T16-16` | PASS trên archive macOS Universal. Version `0.2.0`, MCP initialize trả JSON-RPC với tên server tương thích, mirror in đúng trợ giúp. Linux x86-64 chạy CLI và MCP thành công trong Debian. |
| `T16-17` | PASS test launcher cũ. Installer trong HOME tạm tạo đúng link. E2E nâng cấp gọi qua `box-device-cli` và alias cũ. |
| `T16-18` | PASS test với ADB giả. Bảo toàn đối số có khoảng trắng, stdin, stdout nhị phân, stderr và exit code 73. Phát hiện alias trỏ vòng lại executable. |
| `T16-19` | PASS đối chiếu stdout, stderr và exit code với Platform Tools trên Pixel 5. Shell thử trả mã 7 được giữ nguyên. |
| `T16-20` | PASS checksum archive macOS Universal, Linux x86-64, Windows x86-64 và từng file trong gói. Agent ID `0155e77e4addf6737be011f5` khớp ở cả ba nền tảng. macOS chạy ngoài repo với HOME trống. Windows được kiểm tra cấu trúc PE và DLL import. |
| `T16-21` | PASS mock forward `tcp:0` và test nhận diện daemon. Pixel 5 giữ forward đã có, dùng endpoint nhúng riêng và dọn forward thử khi MCP kết thúc. |
| `T16-22` | PASS Pixel 5 Android 14. Cài sạch từ archive cuối, nhập UTF-8 và đọc snapshot đúng fixture qua `fast_socket`. |
| `T16-23` | PASS Pixel 5 Android 14. Bàn giao UiAutomation theo alias, launcher CLI cũ nhập đúng UTF-8 và MCP mới đọc đúng snapshot. Ba file legacy host giữ nguyên từng byte. |
| `T16-24` | Hoãn theo phạm vi nghiệm thu Pixel 5. |
| `T16-25` | Hoãn theo phạm vi nghiệm thu Pixel 5. |

Lệnh tái chạy nhận binary giải nén, serial thực và APK fixture. Dùng `--case upgrade` để đối chiếu với bản legacy.

```sh
bash tests/phase14-15/build-fixture.sh
python3 tests/phase16/run-release.py --binary /path/to/box-adb \
  --serial SERIAL --apk target/phase14-15/fixture/fixture.apk --case clean
```
