# 変更履歴（Changelog）

[English](../CHANGELOG.md) · [Tiếng Việt](../vi/CHANGELOG.vi.md) · [简体中文](../zh-CN/CHANGELOG.cn.md) · [繁體中文](../zh-HK/CHANGELOG.hk.md) · [日本語](CHANGELOG.jp.md) · [Русский](../ru/CHANGELOG.ru.md)

---

## v0.2.3 (2026-12-29)

### 新機能
- **インプロセス USB ADB (`--direct-usb`)：** `box-mirror --direct-usb` が `nusb` 経由の RSA ハンドシェイク、ストリーム多重化、`shell,v2`、sync push、`localabstract:` フォワードを直接処理し、USB が使用中の場合はホスト ADB サーバーへフォールバックします。
- **分割 APK インストール (`install-multiple`)：** `box-adb device install-multiple` で複数 APK を 1 つの `pm` セッションにまとめてインストールします（`-r`, `-t`, `-d`, `-g`, `-l` 対応）。
- **ミラー表示・カメラ・音声・OTG/UHID：** `--list-displays`、`--display-id`、`--new-display`、`--video-source=camera`、`--audio-source=mic`、`--no-video`、`--otg`、`--keyboard`/`--mouse`/`--gamepad`（`sdk`/`uhid`/`aoa`）を追加。
- **ライフサイクル・ヘッドレスオプション：** `--start-app`、`--pause-on-exit`、`--power-off-on-close`、`--no-cleanup`、`--keep-active`、`--clipboard-autosync`、`--legacy-paste`、`--print-fps`、`--no-window`、Linux 向け `--v4l2-sink` を追加。
- **スクロール検索・リトライ・分岐：** `scroll-to-find`、`box_ui_act` の `retries`、`replay` の `when`/`else` 分岐を追加。
- **ネイティブ mDNS 検出：** `box-adb mdns services` と `box-adb mdns check` を追加。

### 改善
- 全ドキュメントおよび多言語 README を最新化・SEO 最適化し（9 crate、31 MCP ツール、v0.2.3 準拠）、書式のばらつきを整理。
- `test(compat)`: `otool` チェックを macOS 限定にし、Linux では `ldd`/`readelf` を使用するよう更新。

### 修正
- `build(box-mirror)`: `crates/box-mirror/build.rs` で VideoToolbox C シムのビルド条件を `CARGO_CFG_TARGET_OS == "macos"` に修正し、macOS から Windows・Linux へのクロスコンパイルに対応。

---

## v0.2.2 (2026-12-25)

### 新機能
- **Rust 製デバイスエージェントとクライアント：** UI 自動化は Rust の `box-agent`（`crates/box-device-agent`）と `box-client`/`box-proto` で実行され、Java 層は `app_process` ブートストラップ、`UiAutomation`、アクセシビリティノードのファサードのみを担当します。`box-adb device upgrade-agent` で同梱エージェントを配備し、`upgrade-agent --rollback` で前のバージョンを復元できます。同梱バンドルは ARM64 と x86_64 のライブラリを含み、`ro.product.cpu.abi` に応じて選択します。
- **BoxLens UI スナップショットとホスト側 UI ミラー：** 旧称「UI envelope v2」のオンデバイス UI プロトコルを **BoxLens**に改名し、`uiautomator` v2 との混同を避けました。ウィンドウのメタデータ（type、layer、bounds、active/focused、title）とより詳細なノード項目（class、enabled、editable、password、path、actions）を持つマルチウィンドウスナップショットを提供します。パスワード項目は CLI/MCP 出力とミラーで常に `<password>` に伏せられ、v1 スナップショットもデコード可能です。ホスト側ミラーはキャッシュ済みスナップショットを提供し、`UiDelta` 更新を適用し、アクセシビリティイベントで無効化します。`dump-ui --refresh` は完全再取得を強制します。
- **意味ベースの UI 操作と拡張セレクター：** `box-adb device act-text <query> <action> [text]` は `click`、`long-click`、`set-text`、`scroll-forward` などの `uiPerform` アクションを実行します。`find-text` は複合セレクター（`id_contains`、`id_suffix`、`text`、`text_contains`、`desc_contains`、`class_contains`、`enabled`、`clickable`、`scrollable`、`checked`、`editable`、`password`）に対応。
- **エージェント内のネイティブメディア：** H.264 動画エンコードは `AMediaCodec` + EGL がデフォルト、音声録音は `AAudio`、ウォームスクリーンショットは `AImageReader` + `VirtualDisplay` を使用。入力、クリップボード、画面電源、shell、フレームエンコードは Rust で実装されています。
- **ネイティブ ADB コマンドと MCP：** `tcpip`/`usb` 切り替え、`wait-for-*`、`get-state`/`get-serialno`/`get-devpath`、`exec-out`、`shell` の PTY フラグ（`-t`/`-T`/`-n`）をネイティブ対応。MCP には 1 回の呼び出しで操作する `box_ui_act` と繰り返しスナップショットの差分（全 31 ツール）を追加。

### 改善
- 詳細な利用ガイドを追加：`docs/USAGE.md`（英語）と `docs/vi/USAGE.vi.md`（ベトナム語）。`box-adb`、`box-mirror`、MCP を網羅。BoxLens UI の紹介と機能一覧は `docs/BOXLENS.md` / `docs/vi/BOXLENS.vi.md`。
- `box-mirror` の音声キャプチャはデフォルトでオフになりました。有効にするには `--audio` を指定します（`--no-audio` / `--no-audio-playback` はオフのまま）。
- 検証用スクリプトを追加：`scripts/check-device-parity.py`、`scripts/ui-matrix.py`、`scripts/check-keyguard.py`、`scripts/bench-agent.sh`、`scripts/read-video-stream.py`、`scripts/box-emulator.sh`（軽量な AOSP API 31 x86_64 AVD）。
- 常駐エージェント接続、差分更新、zero-fork daemon により、繰り返しの UI 読み取りと操作を高速化。
- README（英語/ベトナム語）の冒頭にバッジ/クイックナビ付きヘッダーと簡潔な「Why box-adb?」セクションを追加。
- npm 配布：`@bizbox/box-adb` ランチャー + プラットフォームパッケージ（`@bizbox/box-adb-{darwin-x64,darwin-arm64,linux-x64,win32-x64}`）を `scripts/pack_npm.mjs` で生成。各プラットフォームパッケージに `box-adb` と `box-mirror` を同梱。

### 修正
- Android 12–15 の堅牢化：他のプロセスが `UiAutomation` を保持している場合や、`InputManagerGlobal`（Android 14 未満）などのオプション API がない場合でも、未処理の JNI 例外でエージェントが異常終了しなくなりました。`takeScreenshot()` の `Config#HARDWARE` ビットマップは `ARGB_8888` にコピーしてから処理します。
- 新しく配備されたエージェントは旧エージェントから唯一の `UiAutomation` スロットを引き継ぎます。`ensure_ui_automation()` は明確なエラーを返して自動再接続し、クライアントとエージェント起動のタイムアウトは低速な端末・エミュレーターに対応しました。
- Pixel 5（Android 14）で keyguard/PIN フローを検証：bouncer ダンプの `<password>` 伏せ字、キーパッドノードと注入キーコードによる解除、ロック/解除をまたいだキャッシュ/差分更新を確認。
- `box-adb device screenshot` はアトミック書き込みになり、一時的な空フレームを最大 5 秒リトライし、`screencap -p` にフォールバックします（高速パスと同じ整数スケーリング、現在の物理ディスプレイを対象）。キャプチャ失敗時は宛先を削除し、古いスクリーンショットが新しいものと誤認されないようにします。MCP の `box_screenshot` もアトミック書き込みし、キャプチャ失敗時に宛先を削除します。
- ターゲット解決は USB・mDNS・Wi-Fi `host:port` のシリアルを転送形態をまたいで照合し、オンラインのエントリを優先。トランスポートが不安定な alias のみフォールバックし（`-d`/`-e` を尊重）、stderr に警告します。

---

## v0.2.1 (2026-12-21)

### 新機能
- **端末上のライブ UI 検索：** `box-adb device find-text <query>` はキャッシュされたスナップショットではなく、`findUiNodeJson` で現在のアクセシビリティツリーを読み取ります。`tap-text <query>` は 1 回の agent 接続でノードを探して中央をタップします。
- **ガード付きリプレイ：** 記録したステップに `wait` / `expect` 条件（タイムアウトとポーリング間隔）を持たせられます。`wait` がタイムアウトした場合はアクションを実行せず、`expect` が失敗した場合はアクションを再試行せずに報告します。
- **リプレイ指標：** リプレイ概要がポーリング回数、待機時間、wait/expect の結果をテキストと `--json` で報告します。
- **最新の UI ダンプ：** `box-adb device dump-ui --refresh` でアクセシビリティツリーを強制的に再取得します。

### 改善
- セマンティックリプレイは `android:id/title` のような共有コンテナ id より、複合アイデンティティ（id + テキスト/説明）を優先し、要素が見つからない場合のみ座標にフォールバックします。
- `box-adb record show` が各ステップの `wait` / `expect` ガードを表示します。
- ランタイム状態（エイリアス、daemon 情報、録画、agent shim ファイル）は `~/.config/box-adb`（Windows は `%USERPROFILE%`）に保存されます。

### 修正
- 録画ファイルは `0600` 権限で作成され、Unix では `record start` が既存の録画ファイルの権限を厳格化します。
- `box-device-mcp --help` はサーバーを起動せずに使い方を表示します。

---

## v0.2.0 (2026-12-21)

### 新機能
- **より軽量で統一されたツールキット：** CLI サイズを 40% 削減（`2.7 MB`）。セットアップが速く、すぐ使えます。
- **`adb` / `scrcpy` の置き換え：** 既存のコマンドとワークフローをそのまま使い、長い serial の代わりにデバイス別名を自動解決します。
- **クロスプラットフォーム画面ミラーリング：** **macOS、Windows、Linux** で音声付きの完全なミラーリング。外部 FFmpeg は不要です。
- **単一・複数端末の操作が高速化：** 日常操作も複数端末の並列実行も大幅に改善。
- **AI Agent ツールキットの拡張：** MCP ツールが 25 から **30** に増え、ワイヤレス設定、クリップボード、端末ログを追加。
- **新しいドキュメントと移行ガイド：** `adb` / `scrcpy` / `box-adb` のコマンド対応表（[`CLI_MATRIX.md`](../CLI_MATRIX.md)）とバイリンガル benchmark（[`BENCHMARK.md`](../BENCHMARK.md)）を追加。

### 改善
- スクリーンショット、UI ツリー取得、タッチ/キー入力、セッション再接続が大きく高速化（[`BENCHMARK.md`](../BENCHMARK.md) 参照）。
- 安定性・セキュリティを向上し、旧バージョンの端末のアップグレードを滑らかにしました。
- `v0.2.0` のビジュアルと macOS、Linux、Windows のリリースパッケージを更新。

---

## v0.1.0 (2026-12-20)

### 新機能
- **`box-adb` 初のプレビュー版：** CLI、AI Agent（MCP）、画面ミラーリングで Android を高速操作。
- **スマートな UI 操作と直接テキスト入力：** 構造化 UI ツリー、ノード単位の tap/swipe、IME 問題のないネイティブ UTF-8・ベトナム語入力、高速スクリーンショット。
- **端末・アプリ・ファイル管理：** デバイス別名、接続/切断のリアルタイム検出、双方向ファイル転送、アプリのインストール/起動/停止、ポートの自動クリーンアップ。
- **AI Agent 対応：** 初期 **25 MCP ツール**。
- **macOS、Linux、Windows の初回ビルドとバイリンガルドキュメント。**
