# 更新日誌（Changelog）

[English](../CHANGELOG.md) · [Tiếng Việt](../vi/CHANGELOG.vi.md) · [简体中文](../zh-CN/CHANGELOG.cn.md) · [繁體中文](CHANGELOG.hk.md) · [日本語](../ja/CHANGELOG.jp.md) · [Русский](../ru/CHANGELOG.ru.md)

---

## v0.2.3 (2026-12-29)

### 新功能
- **進程內 USB ADB (`--direct-usb`)：** `box-mirror --direct-usb` 透過 `nusb` 在進程內直接運行 USB ADB，支援 RSA 交握簽章、並行串流多工、`shell,v2`、sync push 與 `localabstract:` 連接埠轉發，並在 USB 介面被佔用時自動回退至主機 ADB 伺服器。
- **拆分 APK 安裝 (`install-multiple`)：** `box-adb device install-multiple` 在單次 `pm` 工作階段中安裝多個 APK，支援 `-r`、`-t`、`-d`、`-g`、`-l`。
- **投屏顯示、相機、音訊與 OTG/UHID 模式：** 新增 `--list-displays`、`--display-id`、`--new-display`、`--video-source=camera`、`--audio-source=mic`、`--no-video`、`--otg` 與 `--keyboard`/`--mouse`/`--gamepad`（`sdk`/`uhid`/`aoa`）。
- **投屏生命週期與無視窗模式：** 新增 `--start-app`、`--pause-on-exit`、`--power-off-on-close`、`--no-cleanup`、`--keep-active`、`--clipboard-autosync`、`--legacy-paste`、`--print-fps`、`--no-window` 與 Linux `--v4l2-sink`。
- **捲動尋找、重試與分支：** 新增 `scroll-to-find`、`box_ui_act` 的 `retries` 參數以及 `box-adb replay` 的 `when`/`else` 分支。
- **原生 mDNS 探索：** 新增 `box-adb mdns services` 與 `box-adb mdns check`。

### 改進
- 重寫並規範化倉庫文件與各語言 README（更新為 9 個 crate、31 個 MCP 工具與 v0.2.3 範例，提升 SEO 與排版一致性）。
- `test(compat)`: 將 `otool` 檢查限定於 macOS，Linux 改用 `ldd`/`readelf`。

### 修正
- `build(box-mirror)`: 在 `crates/box-mirror/build.rs` 中將 VideoToolbox C shim 的編譯條件改為檢查 `CARGO_CFG_TARGET_OS == "macos"`，修復從 macOS 交叉編譯 Windows 與 Linux 目標時的錯誤。

---

## v0.2.2 (2026-12-25)

### 新功能
- **Rust 裝置端 agent 與客戶端：** UI 自動化現在由 Rust 的 `box-agent`（`crates/box-device-agent`）與 `box-client`/`box-proto` 驅動；Java 層僅保留 `app_process` 啟動器、`UiAutomation` 與無障礙節點介面。`box-adb device upgrade-agent` 部署內建 agent，`upgrade-agent --rollback` 還原上一版本；內建套件同時包含 ARM64 與 x86_64 函式庫，並依 `ro.product.cpu.abi` 選擇。
- **BoxLens UI 快照與主機端 UI mirror：** 裝置端 UI 協定原稱「UI envelope v2」，現正式命名為 **BoxLens**，避免與 `uiautomator` v2 混淆。提供多視窗快照，包含視窗中繼資料（type、layer、bounds、active/focused、title）與更完整的節點欄位（class、enabled、editable、password、path、actions）。CLI/MCP 輸出與 mirror 中的密碼欄位一律遮蔽為 `<password>`；仍可解碼 v1 快照。主機 mirror 提供快取快照、套用 `UiDelta` 增量，並在無障礙事件發生時失效；`dump-ui --refresh` 強制完整重新讀取。
- **語意化 UI 操作與更多選擇器：** `box-adb device act-text <query> <action> [text]` 執行 `uiPerform` 操作，如 `click`、`long-click`、`set-text`、`scroll-forward`；`find-text` 支援組合選擇器（`id_contains`、`id_suffix`、`text`、`text_contains`、`desc_contains`、`class_contains`、`enabled`、`clickable`、`scrollable`、`checked`、`editable`、`password`）。
- **agent 內原生媒體：** 預設使用 `AMediaCodec` + EGL 進行 H.264 視訊編碼，音訊擷取使用 `AAudio`，熱截圖使用 `AImageReader` + `VirtualDisplay`；輸入、剪貼簿、顯示器電源、shell 與影格編碼皆在 Rust 實作。
- **原生 ADB 功能與 MCP：** 原生支援 `tcpip`/`usb` 切換、`wait-for-*`、`get-state`/`get-serialno`/`get-devpath`、`exec-out` 以及 `shell` 的 PTY 旗標（`-t`/`-T`/`-n`）；MCP 新增單次呼叫的 `box_ui_act` 與重複快照增量（共 31 個工具）。

### 改進
- 新增詳細使用指南：`docs/USAGE.md`（英文）與 `docs/vi/USAGE.vi.md`（越南文），涵蓋 `box-adb`、`box-mirror` 與 MCP；另附 BoxLens UI 介紹與功能清單：`docs/BOXLENS.md` / `docs/vi/BOXLENS.vi.md`。
- `box-mirror` 預設關閉音訊擷取；加上 `--audio` 開啟（`--no-audio` / `--no-audio-playback` 保持關閉）。
- 新增驗證腳本：`scripts/check-device-parity.py`、`scripts/ui-matrix.py`、`scripts/check-keyguard.py`、`scripts/bench-agent.sh`、`scripts/read-video-stream.py` 與 `scripts/box-emulator.sh`（輕量 AOSP API 31 x86_64 AVD）。
- 透過常駐 agent 連線、增量更新與 zero-fork daemon，加快重複的 UI 讀取與操作。
- README（英文/越南文）新增徽章/快速導覽標頭與精簡的「Why box-adb?」小節。
- npm 發佈：`@bizbox/box-adb` 啟動包 + 平台套件（`@bizbox/box-adb-{darwin-x64,darwin-arm64,linux-x64,win32-x64}`），由 `scripts/pack_npm.mjs` 產生；每個平台套件包含 `box-adb` 與 `box-mirror`。

### 修正
- Android 12–15 強化：當其他程序佔用 `UiAutomation` 或缺少可選 API（例如 Android 14 之前的 `InputManagerGlobal`）時，未清除的 JNI 例外不再導致 agent 中止；`takeScreenshot()` 回傳的 `Config#HARDWARE` 點陣圖會先複製為 `ARGB_8888`。
- 新 agent 會接手舊 agent 佔用的唯一 `UiAutomation` 槽位；`ensure_ui_automation()` 回傳明確錯誤並自動重新連線；客戶端與 agent 啟動逾時已針對慢速裝置與模擬器調高。
- 已在 Pixel 5（Android 14）驗證 keyguard/PIN 流程：bouncer 輸出 `<password>` 遮蔽、透過鍵盤節點與注入數字鍵碼解鎖、鎖定/解鎖期間的快取與增量更新正常。
- `box-adb device screenshot` 改為原子寫入，對瞬時空影格重試（最多 5 秒）並回退到 `screencap -p`（與快速路徑相同的整數縮放、依目前實體顯示器）；擷取失敗時刪除目標檔，避免把舊截圖誤認為新截圖。MCP `box_screenshot` 同樣原子寫入並在擷取失敗時刪除目標檔。
- 目標解析支援 USB、mDNS 與 Wi-Fi `host:port` 序號跨傳輸形式匹配，優先線上項目；僅對傳輸易變的 alias 回退（遵守 `-d`/`-e`）並在 stderr 警告。

---

## v0.2.1 (2026-12-21)

### 新功能
- **裝置端即時 UI 搜尋：** `box-adb device find-text <query>` 現在透過 `findUiNodeJson` 讀取目前的無障礙樹，而不再使用快取快照；`tap-text <query>` 在一次 agent 連線中完成尋找並點擊節點中心。
- **受保護的 replay：** 錄製的步驟可以帶 `wait` / `expect` 條件（含逾時與輪詢間隔）。`wait` 逾時會略過該操作；`expect` 失敗只會回報，不會重試操作。
- **Replay 指標：** replay 摘要現在回報輪詢次數、等待時間與 wait/expect 結果，支援文字與 `--json`。
- **全新的 UI dump：** `box-adb device dump-ui --refresh` 強制重新讀取無障礙樹。

### 改進
- 語意 replay 優先使用組合識別（id + 文字/描述），而不是 `android:id/title` 這類共用容器 id；只有在元素消失時才回退到座標。
- `box-adb record show` 會列印每個步驟附帶的 `wait` / `expect` guard。
- 執行階段狀態（別名、daemon 資訊、錄製、agent shim 檔案）現存於 `~/.config/box-adb`（Windows 為 `%USERPROFILE%`）。

### 修正
- 錄製檔案以 `0600` 權限建立，`record start` 在 Unix 上會收緊既有錄製檔案的權限。
- `box-device-mcp --help` 會列印用法，而不是啟動伺服器。

---

## v0.2.0 (2026-12-21)

### 新功能
- **更輕量的統一工具集：** CLI 體積減少 40%（`2.7 MB`），安裝更快、開箱即用。
- **可直接取代 `adb` 和 `scrcpy`：** 保留現有指令與工作流程，並自動支援友善的裝置別名，無需再記長 serial。
- **跨平台螢幕鏡像：** 在 **macOS、Windows 和 Linux** 上完整鏡像並支援音訊，無需另裝 FFmpeg。
- **單機與多機控制更快：** 日常操作和多台手機並行執行都有明顯提升。
- **擴充 AI Agent 工具集：** MCP 工具由 25 個增至 **30 個**，新增無線配對、剪貼簿與裝置日誌。
- **新文件與遷移指南：** 新增 `adb` / `scrcpy` / `box-adb` 指令對照表（[`CLI_MATRIX.md`](../CLI_MATRIX.md)）與雙語 benchmark 表（[`BENCHMARK.md`](../BENCHMARK.md)）。

### 改進
- 截圖、UI 樹讀取、觸控/按鍵輸入與連線重連都有明顯加速（見 [`BENCHMARK.md`](../BENCHMARK.md)）。
- 提升穩定性與安全性，並讓舊版本裝置升級更順暢。
- 更新 `v0.2.0` 視覺素材以及 macOS、Linux、Windows 發佈包。

---

## v0.1.0 (2026-12-20)

### 新功能
- **`box-adb` 首個預覽版：** 在 CLI、AI Agent（MCP）與螢幕鏡像中快速控制 Android。
- **智慧 UI 控制與直接文字輸入：** 結構化 UI 樹、按節點 tap/swipe、原生 UTF-8 與越南語輸入（無 IME 問題）以及快速截圖。
- **裝置、應用與檔案管理：** 裝置別名、即時插拔偵測、雙向檔案傳輸、應用安裝/啟動/停止以及連接埠自動清理。
- **為 AI Agent 準備：** 初始 **25 個 MCP 工具**。
- **首批 macOS、Linux、Windows 版本與雙語文件。**
