# Roadmap Plan — `box-*` Android Remote (Phases 5–16)

Kế hoạch triển khai chi tiết các tính năng `scrcpy` & UX còn thiếu cho hệ sinh thái **`box-*`** (hỗ trợ cả **Pixel 5** và **Galaxy Z Fold 3**).

---

## Phase 5 — Dynamic Display, Rotation & Multi-Display (Fold 3 Support)

1. **Dynamic Screen Geometry**:
   - Trong `Server.java`: đọc kích thước thật của màn hình đang active qua `DisplayManagerGlobal.getDisplayInfo(displayId)` (thay cho hardcode `1080x2340` / `720x1560`).
   - Hỗ trợ `--max-size` (vd: `1024`, `1280`), `--bit-rate`, `--max-fps`, `--codec` (`h264` / `hevc` / `av1`), `--display-id`.
2. **Dynamic Rotation & Fold/Unfold Handling**:
   - Đăng ký `DisplayManager.DisplayListener` trong `Server.java`: khi `rotation` hoặc `logicalWidth/logicalHeight` đổi (xoay ngang/dọc hoặc gập/mở Galaxy Z Fold 3), dừng `MediaCodec` + `VirtualDisplay` cũ, dựng lại theo tỷ lệ mới, và phát `VideoPacket(is_config=true)` mới.
   - `box-mirror` tự cập nhật kích thước cửa sổ / tỷ lệ scale touch (`phys_w`, `phys_h`) theo `VideoPacket` mới nhất.
3. **New Virtual Display (`--new-display`)**:
   - Tạo `VirtualDisplay` độc lập (`DisplayManager.createVirtualDisplay`) và launch app chỉ định vào `displayId` đó (`am start --display <id>`).

---

## Phase 6 — Full Input, Scroll, Shortcuts & Stay-Awake

1. **Full Keyboard Mapping & Unicode Text**:
   - Map đầy đủ phím chữ/số/chức năng trên `box-mirror` (`A..Z`, `0..9`, `Arrow keys`, `Tab`, `Space`, `Esc`, `Cmd+A/C/X/Z` → Android `META_CTRL_ON`).
   - Với ký tự Unicode/tiếng Việt gõ trực tiếp: gom buffer hoặc dùng `SetClipboard(paste=true)` tự động.
2. **Mouse Scroll (`INJECT_SCROLL_EVENT`) & Multi-touch**:
   - Thêm `ControlMsg::InjectScroll { x, y, hscroll, vscroll }` (`0x0B`) trong `box-device-proto` + `MotionEvent.ACTION_SCROLL` (`InputDevice.SOURCE_MOUSE`) trong `Server.java`.
   - Hỗ trợ `Opt + Drag` để giả lập **Pinch-to-zoom** (2 `pointer_id` đối xứng).
3. **Keyboard Shortcuts trên cửa sổ `box-mirror`**:
   - `Opt + O`: Screen Off (`SetDisplayPower(Off)`) · `Opt + Shift + O`: Screen On
   - `Opt + H`: Home (`3`) · `Opt + B`: Back (`4`) · `Opt + S`: App Switcher (`187`)
   - `Opt + N`: Expand Notifications (`cmd statusbar expand-notifications`)
4. **Stay Awake (`--stay-awake`)**:
   - Lưu giá trị `settings get global stay_on_while_plugged_in`, đặt `stay_on_while_plugged_in = 7` trong lúc chạy, và khôi phục nguyên trạng khi thoát (`Shutdown` / `Ctrl+C`).

---

## Phase 7 — Audio Forwarding, 2-Way Clipboard & Recording

1. **Audio Forwarding (`box-audio`)**:
   - Device (`Server.java`): dùng `AudioRecord` / `AudioPlaybackCapture` (Android 10+) + `MediaCodec` (`audio/opus` hoặc raw PCM 48kHz stereo) stream qua socket `pixel5_remote_aud` với framing `P5AU`.
   - Host (`box-mirror`): decode Opus/PCM và phát qua `cpal` (CoreAudio trên macOS). Hỗ trợ `--no-audio` và `--audio-source=mic`.
2. **2-Way Clipboard Sync**:
   - Lắng nghe `IClipboard.addPrimaryClipChangedListener` trên `Server.java` → gửi `ControlMsg::DeviceClipboard(String)` (`0x0C`) về `box-mirror` → cập nhật macOS clipboard qua `pbcopy` (có `sequence` chống loop vô hạn).
3. **Screen Recording (`--record <file.mp4>`)**:
   - Mux stream `P5VD` (H.264/HEVC) + `P5AU` (Opus/AAC) xuống file `.mp4`/`.mkv` mà không cần decode/re-encode lại.

---

## Phase 8 — Zero-Copy Metal Render, Drag-Drop & Camera Mirror

1. **Zero-Copy `wgpu` + Metal Render**:
   - Thay `minifb` + CPU `memcpy` trong `box-mirror` bằng `winit` + `wgpu` (Metal backend), bind trực tiếp `CVPixelBufferGetIOSurface` vào `MTLTexture` (`BGRA8Unorm`) → CPU < 2%.
2. **Drag & Drop APK / File**:
   - Kéo thả `.apk` vào cửa sổ `box-mirror` → `box-adb` `sync_send` + `pm install -r` qua `shell`.
   - Kéo thả ảnh/video/file khác → đẩy vào `/sdcard/Download/`.
3. **Camera Mirroring (`--video-source=camera`)**:
   - Dùng `CameraManager` (`Camera2` API) gắn `Surface` vào `MediaCodec` để stream camera trước/sau Android lên Mac.

---

## Phase 9 — MCP Socket Wiring & Host Parity Completion

1. **Nối `box-device-mcp` sang `box-device-client` (`6.32 ms` thay `2,468 ms`)**:
   - Bổ sung `find_ui_node`, `tap_fast`, `swipe_fast` vào `box-device-client`, parse JSON UI tree từ `Server.getUiTreeJson()` / `findUiNodeJson()`.
   - Cache kết nối `RemoteClient` (`127.0.0.1:27183`) trong `box-device-mcp` (tự khởi chạy `Server` control-only nếu chưa chạy, fallback sang `box-ui-tree` khi offline).
2. **Hoàn thiện Audio (`cpal` + `P5AU`), 2-Way Clipboard & Zero-Copy Metal**:
   - `box-mirror`: nối `cpal` CoreAudio output vào SPSC ring-buffer đọc từ socket `P5AU` (`27185`, `--no-audio`).
   - `Server.java` + `box-device-agent`: gắn `IOnPrimaryClipChangedListener` đẩy `DeviceClipboard` (`0x0D`) qua writer mutex về `pbcopy` (kèm `ClipboardLoopGuard`).
   - `vt_decode.c` + `box-mirror`: thay `minifb` + `memcpy` bằng `winit` + `wgpu` Metal bind trực tiếp `CVPixelBufferGetIOSurface` vào `MTLTexture`.
3. **Hoàn thiện `scrcpy` chuẩn còn thiếu**:
   - `--new-display` (VirtualDisplay độc lập + `setDisplayId` cho input + `am start --display`), `--video-source=camera`, Drag & Drop APK/File, và Multi-touch Pinch-to-zoom (`MAX_POINTERS = 10` trong `Server.java`).

---

## Phase 10 — Top Community Feature Requests (`Genymobile/scrcpy`)

1. **Mở rộng `box-device-proto` (`0x0F`–`0x12`)**:
   - `0x0F` `GetFrame { max_size, format, quality }` → `0x10` `FrameData { width, height, format, data }`
   - `0x11` `AudioConfig { direction, codec, sample_rate, channels }`
   - `0x12` `InjectMouse { action, buttons, x, y }`
2. **`#712` Custom Keyboard Mapping (Keymapper)**:
   - Profile `TOML`/`JSON` (`--keymap <path>`, `Opt+R` hot-reload) với tọa độ chuẩn hóa `[0.0..1.0]`: `Tap`, `Dpad` (WASD 8 hướng), `AimLook`, `Swipe`, `MacroScheduler` (60fps non-blocking) + bảng multi-pointer `MAX_POINTERS = 10` trong `Server.java`.
3. **`#684` On-Demand Single Frame (`GetFrame`)**:
   - Chụp 1 frame JPEG/PNG/RGBA qua control socket không cần bật stream video 30fps (`ScreenCapture.captureDisplay` / `ImageReader` fallback), dùng cho cả `box_screenshot` (MCP) và `QuickAction::Screenshot`.
4. **`#776 / #5796` macOS Virtual Webcam & OBS Bridge (`--vcam`, `--syphon`)**:
   - Xuất `CVPixelBufferRef` / `IOSurfaceRef` zero-copy từ `vt_decode.c` sang `SyphonMetalServer` (OBS) và `CoreMediaIO` `CMIOExtension` (`BoxMirror Virtual Camera` cho Zoom/Meet/Chrome).
5. **`#3880 / #4208` Two-Way Audio & `#609` DeskDock Edge-Crossing**:
   - Audio duplex (`P5AU` downlink `27185` + uplink `27186` từ mic Mac với echo gate -> `AudioTrack` / optional virtual mic).
   - DeskDock (`--deskdock=left|right|top|bottom`): `CGEventTap` trên macOS chuyển mượt con trỏ chuột & bàn phím qua mép màn hình sang Android `SOURCE_MOUSE` (`InjectMouse`), kèm failsafe `Cmd+Opt+Esc`.

---

## Quy tắc tích hợp Runtime (Bắt buộc)

> [!IMPORTANT]
> Mọi tính năng mới (dù đã có ở `box-device-proto`, `box-device-agent`, `Server.java`, hay helper module) **chỉ được coi là hoàn thành** khi đã được nối đầy đủ vào **`box-mirror` runtime** (CLI flags + event loop + teardown cleanup) và có E2E test xác minh, không dừng ở tầng unit test rời rạc.

---

## Phase 11 — Hoàn tất `box-mirror` Runtime Wiring & File Manager (`FreeControl #157`)

1. **Nối đủ tính năng đang chờ vào `box-mirror` runtime**:
   - `--keymap <path>`: đọc `KeymapProfile`, gọi `KeymapState::on_key` trong `box-mirror` key loop, `Opt+R` reload, toggle nhả hết phím giữ.
   - `Opt + Left-Drag` Pinch-to-zoom: gọi `pinch_points` phát `InjectTouchFast` đồng thời cho `pointer_id` `1` & `2`.
   - Audio `cpal` playback (`27185`, `--no-audio`) + 2-way Clipboard (`IOnPrimaryClipChangedListener` → `DeviceClipboard` → `pbcopy` kèm `ClipboardLoopGuard`).
2. **File Manager 2 chiều (`box-adb` + `box-device-cli` + `box-device-mcp`)**:
   - Implement `sync_list` (`LIST` → `DENT`) và `sync_recv` (`RECV` → `DATA`/`DONE`) trong `box-adb`.
   - Mở lệnh `ls` / `pull` trong `box-device-cli` và tools `box_fs_list` / `box_fs_pull` trong `box-device-mcp`.


---

## Phase 12 — MCP & CLI Unicode/Vietnamese Text Input (`box_text` / `SetClipboard`)

> **Bối cảnh**: Tầng `Server.java` (`setClipboard`), `box-device-proto` (`ControlMsg::SetClipboard`), `box-device-agent`, và `box-device-client` (`set_clipboard`) đã hỗ trợ dán UTF-8 trực tiếp qua `IClipboard` + `KEYCODE_PASTE`. Tuy nhiên `box-device-mcp` và `box-device-cli` chưa expose tính năng này, buộc agent phải fallback sang `adb shell input text` (đi qua Gboard Vietnamese Telex gây biến dạng chữ tiếng Anh và phải toggle `input keyevent 204`).

1. **Thêm tool `box_text` vào `box-device-mcp`** (`crates/box-device-mcp/src/main.rs`):
   - Khai báo trong `tool_definitions()` với schema:
     - `text` (`string`, required): chuỗi UTF-8 bất kỳ (tiếng Việt có dấu, tiếng Anh, hỗn hợp Anh–Việt, emoji, dấu câu).
     - `paste` (`boolean`, optional, mặc định `true`): ghi vào clipboard và gửi `KEYCODE_PASTE` (`279`) vào ô đang focus.
     - `clear_first` (`boolean`, optional, mặc định `false`): gửi `InjectKeyMeta(KEYCODE_A=29, META_CTRL_ON)` + `InjectKeyFast(KEYCODE_DEL=67)` trước khi dán để thay thế nội dung cũ.
     - `serial` (`string`, optional).
   - Handler gọi `RemoteClient::set_clipboard(&text, paste)` qua control socket (`127.0.0.1:27183`), không spawn `adb shell input text` và không đi qua Gboard Telex.
2. **Mở lệnh `type` trong `box-device-cli`** (`crates/box-device-cli/src/main.rs`):
   - Thêm subcommand `type <text> [--no-paste] [--clear] [serial_or_alias]` gọi `RemoteClient::set_clipboard`.
3. **Build, cài đặt & cập nhật Skill**:
   - Build `cargo build --release -p box-device-mcp -p box-device-cli` và cập nhật binary MCP đang dùng.
   - Cập nhật `box-adb-remote` / `threads-adb-engagement` ưu tiên `box_text` cho mọi thao tác nhập liệu.

---

## Phase 13 — Sửa lỗi sau review ADB, media và kích thước frame

Bốn task dưới đây chuyển các phát hiện trong [BENCHMARK.md](BENCHMARK.md#phát-hiện-khi-rà-soát) thành thay đổi có thể kiểm tra độc lập. Các mã kiểm thử nằm trong [TEST_CASES.md](TEST_CASES.md#phase-13--kiểm-thử-hồi-quy-adb-media-và-kích-thước-frame).

- [x] **I13-01 — Ràng buộc kết nối MCP với đúng thiết bị** · P1
  - Sửa `ensure_remote_connected` và `with_cached_remote` trong `box-device-mcp`. Khi kết nối mới hoặc reconnect, xác minh ADB forward khớp serial và socket đích hoặc tạo forward riêng cho serial đó. Chỉ đưa kết nối vào cache sau khi xác minh và ping thành công.
  - Giữ đường dùng cache cho cùng serial. Khi đổi serial, xử lý trường hợp forward đang thuộc thiết bị khác, phiên cũ mất kết nối hoặc thiết bị đích offline. Dọn đúng forward thuộc phiên khi cần.
  - Hoàn thành khi yêu cầu luân phiên giữa hai serial luôn đến đúng thiết bị và lựa chọn thiết bị offline trả lỗi rõ ràng. Kiểm thử `T13-01` đến `T13-04`.

- [x] **I13-02 — Đọc gói video/audio trực tiếp vào payload của packet** · P1
  - Sửa `read_video_packet` và `read_audio_packet` trong `box-mirror`. Dùng chung logic đọc header với `box-device-proto` nếu phù hợp. Xác thực magic và độ dài trước khi cấp phát hoặc đọc payload.
  - Đưa buffer payload đã đọc thẳng vào `VideoPacket` hoặc `AudioPacket`. Bỏ hai lần sao chép payload hiện tại, tương đương mục tiêu `2 × số byte payload` mỗi packet. Giữ framing và metadata trên dây.
  - Hoàn thành khi đường đọc đang dùng trong mirror nhận đủ packet liên tiếp, trả lỗi đúng khi header hoặc payload thiếu và có số đo trước/sau cùng fixture. Kiểm thử `T13-05` đến `T13-07`.

- [x] **I13-03 — Tính dung lượng AVCC theo dữ liệu thực** · P1
  - Sửa `vt_decoder_decode` trong `vt_decode.c`. Tính và kiểm tra dung lượng theo `Σ(4 + số byte payload NAL)` hoặc mở rộng buffer có kiểm tra kích thước trước mỗi lần ghi. Xử lý lỗi tính kích thước hoặc cấp phát qua đường báo lỗi của decoder.
  - Giữ thứ tự NAL, độ dài big-endian và đường giải mã VideoToolbox dùng trong mirror. Đối chiếu byte AVCC với fixture hợp lệ và chạy giải mã nhiều access unit qua decoder thực.
  - Hoàn thành khi kích thước tính được khớp số byte đã ghi, các đường lỗi trả về sạch và video mẫu giải mã được. Kiểm thử `T13-08` đến `T13-10`.

- [x] **I13-04 — Đồng bộ hợp đồng giới hạn kích thước frame giữa Rust và Android** · P2
  - Chốt hợp đồng trong `scale_for_max_size` và `scaleToMax`. Giữ `0` là không giới hạn. Với ảnh tĩnh, cạnh dài phải nằm trong giới hạn dương và cả hai cạnh có ít nhất 1 px. Với video, báo lỗi cấu hình rõ ràng nếu giới hạn không đáp ứng kích thước tối thiểu hoặc yêu cầu căn hàng của codec.
  - Áp dụng đúng hợp đồng ở các đường gọi thực tế. Bao phủ JPEG, PNG và RGBA trong `GetFrame`, gồm đường warm và fallback khi hỗ trợ định dạng. Dùng cùng bộ vector cho Rust và Java, với phép nhân tỉ lệ đủ rộng để tránh tràn.
  - Hoàn thành khi kích thước metadata khớp ảnh hoặc frame thực, các giới hạn biên có kết quả giống nhau giữa hai phía và các cấu hình video hiện dùng tiếp tục chạy. Kiểm thử `T13-11` đến `T13-14`.

Ưu tiên giao `I13-01`, `I13-02` và `I13-03` trước `I13-04`. Các task có thể triển khai độc lập. Ghi kết quả test mock, smoke test thiết bị và benchmark media khi nghiệm thu.

---

## Phase 14 — Screenshot native, snapshot cửa sổ active và `box_text`

**Phát hành 2026-12-20** — Đã build release, cập nhật `~/bin/box-device-mcp`, và xác minh bản đã cài khớp binary release. Catalog công bố 30 tool trong workspace hiện tại. DEX và thư viện agent đã cài trên Pixel 5 và Galaxy Z Fold 3, đối chiếu theo nội dung và xác nhận daemon mới qua giao thức snapshot. E2E chạy từ các phiên MCP mới dùng binary đã cài. Chưa xác minh reload các phiên OpenCode đã mở trước đợt phát hành.

- [x] **I14-01 — Đồng nhất screenshot native và fallback** · P1
  - Hai đường trả kích thước và định dạng khớp ảnh thực. Fallback dùng ADB có stdout riêng và chọn đúng physical display khi biết ID. Hợp đồng `max_size=0` giữ nguyên kích thước nguồn.
  - **Đã deploy và E2E qua trên cả hai máy** — Pixel 5 chụp 1080 × 2340 và 332 × 720. Fold 3 chụp 840 × 2289 và 264 × 720. Kết quả mỗi cặp giống nhau giữa fast socket và ADB. Đã xác thực JPEG và metadata. Ca `T14-02`, `T14-07`, `T14-08`.

- [x] **I14-02 — Hoàn tất metadata và làm mới snapshot cửa sổ active** · P1
  - Agent gửi `active_package` từ root đã dùng để tạo cây. `refresh=true` buộc dựng lại cây trên agent mới. MCP trả `transport` và `refresh_applied`; với agent cũ vẫn đọc node khi có thể và để metadata không khả dụng ở `null`.
  - **Đã deploy và E2E qua trên cả hai máy** — Chuyển Android Settings → app fixture, kiểm package, node hiển thị, node ẩn và nhánh cache/refresh. Đã kiểm round-trip giao thức snapshot trong mock. Ca `T14-03`, `T14-04`, `T14-09`.

- [x] **I14-03 — Xác nhận reload và nhập Unicode qua MCP client** · P2
  - Binary đã cài công bố `box_text`. Hai phiên E2E mới dùng cấu hình binary đã phát hành, nhập rồi đọc lại chuỗi Anh–Việt và ký hiệu Unicode trong ô nhập của app thử.
  - **E2E qua Pixel 5 và Fold 3** — Chuỗi khớp từng ký tự. Đã đối chiếu đường dẫn trong cấu hình OpenCode. Trạng thái các phiên OpenCode đã mở vẫn chưa xác minh. Ca `T14-05`, `T14-06`.

---

## Phase 15 — Hoàn tất các thao tác MCP trước đây phải dùng ADB thô

**Kết quả phát hành** — 14 ca smoke/E2E qua trên mỗi thiết bị trong lượt cuối, gồm các ca Phase 14 và 15. Bằng chứng chi tiết ghi trong [TEST_CASES.md](TEST_CASES.md). Dấu check xác nhận nghiệm thu theo phạm vi và kết quả ghi trong bảng.

| Task | Mã đã triển khai và deploy | Kết quả Pixel 5 / Fold 3 |
|---|---|---|
| [x] `I15-01` · **Tổ hợp phím** · P1 | Giữ modifier trên socket và dịch đúng sang tổ hợp ADB. Tổ hợp ADB không hỗ trợ trả lỗi rõ ràng. | Cả hai qua Ctrl+Shift và Ctrl+A/C/V trên fast socket và ADB. `T15-01`, `T15-09`. |
| [x] `I15-02` · **Swipe và long-press** · P1 | Lập lịch các event theo thời lượng và tính tọa độ swipe theo kích thước Android hiện hành; fallback giữ cùng tham số. | Cả hai qua swipe 230/410 ms, swipe theo hướng và long-press mở menu trên hai transport. Pixel 5 đo 237/411 và 238/420 ms; Fold 3 đo 230/418 và 235/410 ms. `T15-02`. |
| [x] `I15-03` · **Intent/deep link** · P1 | Thêm extras có kiểu và dùng trạng thái thoát thực của ADB; chỉ trả thành công khi Android xác nhận launch. | Cả hai mở đúng activity, nhận extras chuỗi/số/boolean và báo lỗi activity không tồn tại. `T15-03`. |
| [x] `I15-04` · **Shell chỉ đọc** · P2 | Xác thực lệnh đọc trước khi dispatch. `BOX_REMOTE_READ_ONLY_SHELL=1` ẩn và từ chối `box_shell` trong phiên chỉ đọc. | Cả hai đọc được qua socket và ADB v2, từ chối thao tác ngoài quyền và từ chối shell tổng quát ở phiên chỉ đọc. `T15-04`. |
| [x] `I15-05` · **Force-stop và clear data** · P2 | Yêu cầu `confirm=true` khi dừng app foreground hoặc xóa dữ liệu. Dùng exit code và trạng thái package để xác nhận. | Cả hai xác nhận force-stop giữ dữ liệu, clear thiếu xác nhận bị chặn và clear đã xác nhận xóa đúng dữ liệu app thử. `T15-05`. |
| [x] `I15-06` · **Nguồn màn hình và stay-awake** · P1 | Chọn đúng màn hình vật lý đang active, giữ lỗi thao tác và kiểm trạng thái SurfaceFlinger. Lưu/khôi phục stay-awake theo phiên MCP. | Cả hai qua wake và off/on. Sau khi kết thúc, đối chiếu lại thấy Pixel 5 trở về `7`, Fold 3 về `15`. `T15-06`. |
| [x] `I15-07` · **Push file** · P2 | Kiểm kích thước trước khi nạp, phát hiện file thay đổi kích thước khi đọc và kiểm kích thước đích sau SYNC. | Cả hai push/pull 409.600 byte khớp hoàn toàn và từ chối quá 64 MiB. Mock ADB ngắt sau chunk đầu trả lỗi. `T15-07`, `T15-10`. |
| [x] `I15-08` · **Clipboard theo yêu cầu** · P2 | Phân biệt clipboard rỗng với lỗi đọc do agent trả về; giữ set/get/paste qua socket. | Cả hai đọc clipboard rỗng, ghi và đọc lại UTF-8, rồi paste đúng chuỗi vào ô nhập thử. `T15-08`. |
| [x] `I15-09` · **Nghiệm thu bản phát hành MCP và Android agent** · P1 | Đối chiếu binary đã cài, DEX/.so theo byte và giao thức agent đang phục vụ. | Bản host công bố 30 tool. Agent Pixel 5 Android 14 và Fold 3 Android 15 trả status đúng serial qua fast socket. Phiên E2E mới đã xác nhận bản cài; các phiên OpenCode cũ chưa được kiểm tra. `T15-11`. |

Việc nạp API quản lý màn hình trên Android 14+ tham chiếu cách tải `DisplayControl` của scrcpy. [DisplayControl upstream](https://github.com/Genymobile/scrcpy/blob/master/server/src/main/java/com/genymobile/scrcpy/wrappers/DisplayControl.java)

---

## Phase 16 — Hoàn thiện ADB và phát hành một executable `box-adb`

**Nền hiện có** — `box-adb` đã có devices, shell/exec-out, forward/list/kill, pair/connect Wi-Fi và sync stat/send/list/recv. CLI đã có devices, alias và pair/connect. Pool MCP đã ràng buộc session theo serial trong mã nguồn. Các hạng mục mở rộng bên dưới đang chờ triển khai, chưa có bản deploy hoặc E2E tương ứng.

- [x] **I16-01 — Danh sách thiết bị và chọn đích thống nhất** · P1
  - Mở danh sách thiết bị và alias qua MCP, dùng cùng cách phân giải serial/alias với CLI. Trả serial, model, state và thông tin transport khi có.
  - Giữ tự chọn khi chỉ có một thiết bị online. Khi có nhiều thiết bị, yêu cầu chọn rõ đích trước thao tác tác động đến thiết bị. Phân biệt serial không tồn tại, offline, unauthorized và alias trùng. Kiểm thử `T16-01`, `T16-02`.

- [x] **I16-02 — Theo dõi USB/Wi-Fi và vòng đời kết nối** · P1
  - Thêm theo dõi hiện diện thiết bị và đóng subscription khi client dừng. Dùng trạng thái để vô hiệu cache sau unplug, offline hoặc đổi transport.
  - Nối pair/connect đã có qua MCP và thêm disconnect theo đích cho kết nối Wi-Fi. Giữ lựa chọn serial khi reconnect; khóa pairing chỉ dùng cho lần gọi hiện tại. Kiểm thử `T16-03`, `T16-04`.

- [x] **I16-03 — Forward và vòng đời daemon dùng chung cho MCP, CLI, mirror** · P1
  - Thay việc phụ thuộc cổng cố định ở CLI/mirror bằng quản lý forward theo thiết bị, channel và quyền sở hữu. Cấp cổng từ ADB hoặc cơ chế không ghi đè forward thuộc phiên khác; xác minh đích trước khi dùng.
  - Dọn tài nguyên do phiên tạo khi startup lỗi, reconnect hoặc thoát. Để việc chạy mirror và MCP đồng thời trên cùng máy không tự dừng daemon của phiên còn lại. Kiểm thử `T16-05` đến `T16-07`.

- [x] **I16-04 — Kết quả shell có stdout, stderr và exit code** · P1
  - Bổ sung API kết quả có cấu trúc qua shell protocol hỗ trợ exit status. Với đường legacy chỉ có output, ghi rõ exit code không xác định. Giữ `exec_out` bảo toàn byte cho luồng nhị phân.
  - Nối kết quả vào các thao tác cần xác nhận thành công. Trường hợp mất kết nối sau khi gửi thao tác thay đổi trạng thái phải báo trạng thái chưa biết trước khi cân nhắc thử lại. Kiểm thử `T16-08`, `T16-09`.

- [x] **I16-05 — Vòng đời ứng dụng qua ADB** · P2
  - Bổ sung API riêng để cài, cập nhật và gỡ APK qua ADB trên serial chỉ định. Hiện `list_apps`, `launch_app` và thao tác đẩy file đã có.
  - Trả trạng thái cài đặt thực, giữ dữ liệu khi cập nhật theo chế độ mặc định được hỗ trợ và xác nhận rõ yêu cầu gỡ. Dùng APK thử nghiệm riêng để nghiệm thu. Kiểm thử `T16-10`, `T16-11`.

- [x] **I16-06 — Logcat dạng stream có thể dừng** · P2
  - Bổ sung API mở, lọc, đọc và dừng log theo serial. Giới hạn hàng đợi khi consumer chậm và thông báo gián đoạn khi mất thiết bị.
  - Giải phóng kết nối khi hủy hoặc disconnect; xác minh log từ hai thiết bị giữ đúng nguồn. Kiểm thử `T16-12`, `T16-13`.

- [x] **I16-07 — Reverse port theo quyền sở hữu** · P2
  - Thêm tạo/liệt kê/xóa reverse theo serial cho nhu cầu kết nối từ app thử nghiệm về dịch vụ trên host. Áp dụng cùng quy tắc nhận diện đích và cleanup của `I16-03`.
  - Chỉ xóa reverse thuộc phiên, kể cả khi có lỗi hoặc khi một trong hai thiết bị mất kết nối. Kiểm thử `T16-14`, `T16-15`.

- [x] **I16-08 — Một executable `box-adb` cho mỗi nền tảng** · P0
  - Dành lệnh cấp cao nhất cho cú pháp ADB. Tính năng Box chạy qua `device`, `mcp` và `mirror` (macOS). Tên CLI và MCP cũ có đường tương thích. Kiểm thử `T16-16`, `T16-17`.
- [x] **I16-09 — Adapter tương thích Platform Tools** · P0
  - Chuyển tiếp nguyên đối số, stream và mã thoát tới ADB chính thức. Phát hiện đường dẫn vòng lặp. Platform Tools tiếp tục quản lý ADB server. Kiểm thử `T16-18`, `T16-19`.
- [x] **I16-10 — Nhúng cặp Android agent cùng bản build** · P0
  - Build DEX và ARM64 JNI trước host. CLI, MCP và mirror sử dụng chung payload, định danh phiên bản theo nội dung và tránh chiếm forward của phiên khác. Kiểm thử `T16-20`, `T16-21`.
  - `box-adb device upgrade-agent <serial_or_alias>` bàn giao UiAutomation trên đúng thiết bị đích. Mirror nhúng chạy trong phiên riêng, dành UiAutomation cho control agent.
- [x] **I16-11 — Đóng gói release và nghiệm thu trên Pixel 5** · P0
  - Kiểm thử cài sạch và nâng cấp từ executable trong archive. Xác minh alias còn nguyên, đúng agent mới và hành vi ADB cũ. Pixel 5 đã nghiệm thu theo phạm vi xác nhận. Hai ca Galaxy Z Fold 3 giữ trong danh sách kiểm thử. `T16-22` đến `T16-25`.

### Kết quả release một executable

| Task | Kết quả `0.2.0` |
| --- | --- |
| `I16-08` | PASS trên executable macOS Universal. Xác minh `device --version`, MCP initialize, mirror help và đường dẫn tương thích do installer tạo trong HOME thử nghiệm. Linux x86-64 qua smoke test CLI và MCP trong Debian. Windows đã build và kiểm tra PE x86-64, checksum và các DLL import. |
| `I16-09` | PASS test adapter với stdin, stdout nhị phân, stderr, exit code và chặn vòng lặp. Đối chiếu với Platform Tools qua `version`, `devices -l` và `-s SERIAL shell` trên lần chạy Pixel 5. |
| `I16-10` | PASS DEX/JNI ARM64 nhúng với ID `0155e77e4addf6737be011f5` trên macOS, Linux và Windows. Pixel 5 nhận đúng hai payload, kiểm tra quyền file và checksum. Forward thử được dọn, forward có sẵn giữ nguyên. |
| `I16-11` | PASS cài sạch và nâng cấp từ archive macOS Universal đã kiểm checksum, trên Pixel 5 Android 14. Cả hai ca xác nhận văn bản UTF-8, snapshot fixture và `fast_socket`. Nâng cấp giữ nguyên ba file legacy trên host thử. Fold 3 hoãn theo phạm vi xác nhận. |

Workspace `cargo test --locked --workspace --no-fail-fast` đạt **62 pass, 0 fail, 14 ignored**. Build release dùng [script đóng gói](scripts/build-box-adb-release.sh). Các mục `I16-01` đến `I16-07` giữ nguyên kết quả lịch sử. macOS ký ad-hoc. Các bản build và kết quả hiện lưu cục bộ.

Ma trận này ghi nhận các archive Phase 16 đã được kiểm tra. Refactor tiếp theo đưa `box-mirror` thành executable cùng gói với `box-adb` và có phạm vi nghiệm thu riêng.
