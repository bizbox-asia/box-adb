# 更新日志（Changelog）

[English](../CHANGELOG.md) · [Tiếng Việt](../vi/CHANGELOG.vi.md) · [简体中文](CHANGELOG.cn.md) · [繁體中文](../zh-HK/CHANGELOG.hk.md) · [日本語](../ja/CHANGELOG.jp.md) · [Русский](../ru/CHANGELOG.ru.md)

---

## v0.2.3 (2026-12-29)

### 新功能
- **进程内 USB ADB (`--direct-usb`)：** `box-mirror --direct-usb` 通过 `nusb` 在进程内直接运行 USB ADB，支持 RSA 握手签名、并发流复用、`shell,v2`、sync push 与 `localabstract:` 端口转发，并在 USB 接口被占用时自动回退到主机 ADB 服务器。
- **拆分 APK 安装 (`install-multiple`)：** `box-adb device install-multiple` 在单次 `pm` 会话中安装多个 APK，支持 `-r`、`-t`、`-d`、`-g`、`-l`。
- **投屏显示、相机、音频与 OTG/UHID 模式：** 新增 `--list-displays`、`--display-id`、`--new-display`、`--video-source=camera`、`--audio-source=mic`、`--no-video`、`--otg` 及 `--keyboard`/`--mouse`/`--gamepad`（`sdk`/`uhid`/`aoa`）。
- **投屏生命周期与无窗口模式：** 新增 `--start-app`、`--pause-on-exit`、`--power-off-on-close`、`--no-cleanup`、`--keep-active`、`--clipboard-autosync`、`--legacy-paste`、`--print-fps`、`--no-window` 与 Linux `--v4l2-sink`。
- **滚动查找、重试与分支：** 新增 `scroll-to-find`、`box_ui_act` 的 `retries` 参数以及 `box-adb replay` 的 `when`/`else` 分支。
- **原生 mDNS 发现：** 新增 `box-adb mdns services` 与 `box-adb mdns check`。

### 改进
- 重写并规范化仓库文档与各语言 README（更新为 9 个 crate、31 个 MCP 工具与 v0.2.3 示例，提升 SEO 与排版一致性）。
- `test(compat)`: 将 `otool` 检查限定在 macOS，Linux 改用 `ldd`/`readelf`。

### 修复
- `build(box-mirror)`: 在 `crates/box-mirror/build.rs` 中将 VideoToolbox C shim 的编译条件改为检查 `CARGO_CFG_TARGET_OS == "macos"`，修复从 macOS 交叉编译 Windows 与 Linux 目标时的报错。

---

## v0.2.2 (2026-12-25)

### 新功能
- **Rust 设备端 agent 与客户端：** UI 自动化现由 Rust 的 `box-agent`（`crates/box-device-agent`）与 `box-client`/`box-proto` 驱动；Java 层仅保留 `app_process` 启动器、`UiAutomation` 与无障碍节点门面。`box-adb device upgrade-agent` 部署内置 agent，`upgrade-agent --rollback` 恢复上一版本；内置包同时包含 ARM64 和 x86_64 库，并按 `ro.product.cpu.abi` 选择。
- **BoxLens UI 快照与主机端 UI mirror：** 设备端 UI 协议原称 "UI envelope v2"，现正式命名为 **BoxLens**，以避免与 `uiautomator` v2 混淆。提供多窗口快照，包含窗口元数据（type、layer、bounds、active/focused、title）以及更完整的节点字段（class、enabled、editable、password、path、actions）。CLI/MCP 输出与 mirror 中的密码字段一律脱敏为 `<password>`；仍兼容 v1 快照。主机 mirror 提供缓存快照、应用 `UiDelta` 增量，并在无障碍事件到达时失效；`dump-ui --refresh` 强制完整读取。
- **语义化 UI 操作与更多选择器：** `box-adb device act-text <query> <action> [text]` 执行 `uiPerform` 操作，如 `click`、`long-click`、`set-text`、`scroll-forward`；`find-text` 支持组合选择器（`id_contains`、`id_suffix`、`text`、`text_contains`、`desc_contains`、`class_contains`、`enabled`、`clickable`、`scrollable`、`checked`、`editable`、`password`）。
- **agent 原生媒体：** 默认使用 `AMediaCodec` + EGL 进行 H.264 视频编码，音频采集使用 `AAudio`，热截图使用 `AImageReader` + `VirtualDisplay`；输入、剪贴板、显示电源、shell 和帧编码均在 Rust 中实现。
- **原生 ADB 能力与 MCP：** 原生支持 `tcpip`/`usb` 切换、`wait-for-*`、`get-state`/`get-serialno`/`get-devpath`、`exec-out` 以及 `shell` 的 PTY 参数（`-t`/`-T`/`-n`）；MCP 新增一次调用的 `box_ui_act` 和重复快照增量（共 31 个工具）。

### 改进
- 新增详细使用指南：`docs/USAGE.md`（英文）与 `docs/vi/USAGE.vi.md`（越南文），涵盖 `box-adb`、`box-mirror` 与 MCP；另附 BoxLens UI 介绍与功能清单：`docs/BOXLENS.md` / `docs/vi/BOXLENS.vi.md`。
- `box-mirror` 默认关闭音频采集；传入 `--audio` 开启（`--no-audio` / `--no-audio-playback` 保持关闭）。
- 新增验证脚本：`scripts/check-device-parity.py`、`scripts/ui-matrix.py`、`scripts/check-keyguard.py`、`scripts/bench-agent.sh`、`scripts/read-video-stream.py` 与 `scripts/box-emulator.sh`（轻量 AOSP API 31 x86_64 AVD）。
- 通过常驻 agent 连接、增量更新和 zero-fork daemon 加快重复 UI 读取与操作。
- README（英文/越南文）新增徽章/快速导航头部和精简的“Why box-adb?”小节。
- npm 分发：`@bizbox/box-adb` 启动包 + 平台包（`@bizbox/box-adb-{darwin-x64,darwin-arm64,linux-x64,win32-x64}`），由 `scripts/pack_npm.mjs` 生成；每个平台包包含 `box-adb` 与 `box-mirror`。

### 修复
- Android 12–15 加固：当其他进程占用 `UiAutomation` 或缺少可选 API（如 Android 14 之前的 `InputManagerGlobal`）时，未清除的 JNI 异常不再导致 agent 中止；`takeScreenshot()` 返回的 `Config#HARDWARE` 位图会先复制为 `ARGB_8888`。
- 新 agent 会接手旧 agent 占用的唯一 `UiAutomation` 槽位；`ensure_ui_automation()` 返回明确错误并自动重连；客户端和 agent 启动超时适配慢速设备与模拟器。
- 在 Pixel 5（Android 14）上验证 keyguard/PIN 流程：bouncer 输出 `<password>` 脱敏、通过键盘节点与注入数字键值解锁、锁屏/解锁期间缓存与增量更新正常。
- `box-adb device screenshot` 改为原子写入，对瞬时空帧重试（最多 5 秒）并回退到 `screencap -p`（与快路径相同的整数缩放、按当前物理显示）；采集失败时删除目标文件，避免把旧截图误认为新截图。MCP `box_screenshot` 同样原子写入并在采集失败时删除目标文件。
- 目标解析支持 USB、mDNS 和 Wi-Fi `host:port` 序列号跨传输形式匹配，优先在线条目；仅对传输易变的 alias 回退（遵守 `-d`/`-e`）并在 stderr 警告。

---

## v0.2.1 (2026-12-21)

### 新功能
- **设备端实时 UI 搜索：** `box-adb device find-text <query>` 现在通过 `findUiNodeJson` 读取当前无障碍树，而不再使用缓存快照；`tap-text <query>` 在一次 agent 连接中完成查找并点击节点中心。
- **带保护的 replay：** 录制的步骤可以携带 `wait` / `expect` 条件（含超时与轮询间隔）。`wait` 超时会跳过该操作；`expect` 失败只报告，不会重试操作。
- **Replay 指标：** replay 摘要现在报告轮询次数、等待时间以及 wait/expect 结果，支持文本和 `--json`。
- **全新的 UI dump：** `box-adb device dump-ui --refresh` 强制重新读取无障碍树。

### 改进
- 语义 replay 优先使用组合标识（id + 文本/描述），而不是 `android:id/title` 这类共享容器 id；仅当元素消失时才回退到坐标。
- `box-adb record show` 会打印每个步骤附带的 `wait` / `expect` guard。
- 运行时状态（别名、daemon 信息、录制、agent shim 文件）现存放于 `~/.config/box-adb`（Windows 为 `%USERPROFILE%`）。

### 修复
- 录制文件以 `0600` 权限创建，`record start` 在 Unix 上会收紧已有录制文件的权限。
- `box-device-mcp --help` 打印用法，而不是启动服务器。

---

## v0.2.0 (2026-12-21)

### 新功能
- **更轻量的统一工具集：** CLI 体积减少 40%（`2.7 MB`），安装更快、开箱即用。
- **可直接替换 `adb` 和 `scrcpy`：** 保留现有命令与工作流，并自动支持友好的设备别名，无需再记长 serial。
- **跨平台投屏：** 在 **macOS、Windows 和 Linux** 上完整投屏并支持音频，无需另装 FFmpeg。
- **单机与多机控制更快：** 日常操作和多台手机并行运行都有显著提升。
- **扩展 AI Agent 工具集：** MCP 工具从 25 个增至 **30 个**，新增无线配对、剪贴板和设备日志。
- **新文档与迁移指南：** 新增 `adb` / `scrcpy` / `box-adb` 命令对照表（[`CLI_MATRIX.md`](../CLI_MATRIX.md)）和双语 benchmark 表（[`BENCHMARK.md`](../BENCHMARK.md)）。

### 改进
- 截图、UI 树读取、触摸/按键输入和会话重连都有显著提速（见 [`BENCHMARK.md`](../BENCHMARK.md)）。
- 提升稳定性与安全性，并让旧版本设备升级更顺畅。
- 更新 `v0.2.0` 视觉素材以及 macOS、Linux、Windows 发布包。

---

## v0.1.0 (2026-12-20)

### 新功能
- **`box-adb` 首个预览版：** 在 CLI、AI Agent（MCP）和投屏中快速控制 Android。
- **智能 UI 控制与直接文本输入：** 结构化 UI 树、按节点 tap/swipe、原生 UTF-8 与越南语输入（无 IME 问题）以及快速截图。
- **设备、应用和文件管理：** 设备别名、实时插拔检测、双向文件传输、应用安装/启动/停止以及端口自动清理。
- **为 AI Agent 准备：** 初始 **25 个 MCP 工具**。
- **首批 macOS、Linux、Windows 构建与双语文档。**
