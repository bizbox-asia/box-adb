# box-adb

**ADB, переписанный на Rust. До 823× быстрее.**

> Да, бенчмарк «нечестный». Как и ожидание 2.4 секунды ради одного дампа UI.

`Rust edition 2024` · `macOS · Linux · Windows + Android` · `9 crates` · `31 MCP tools` · `До 823x быстрее`

[English](../../README.md) · [Tiếng Việt](../vi/README.vi.md) · [简体中文](../zh-CN/README.zh-CN.md) · [繁體中文 (香港)](../zh-HK/README.zh-HK.md) · [日本語](../ja/README.ja.md) · [한국어](../ko/README.ko.md) · **Русский** · [Español](../es/README.es.md) · [Português](../pt-BR/README.pt-BR.md) · [Bahasa Indonesia](../id/README.id.md) · [Français](../fr/README.fr.md) · [Deutsch](../de/README.de.md) · [हिन्दी](../hi/README.hi.md) · [العربية](../ar/README.ar.md) · [ไทย](../th/README.th.md) · [Changelog](../CHANGELOG.md)

![box-adb: Мы переписали ADB на Rust. До 823x быстрее.](../../pr-images/box-adb-pr-1-benchmark_ru.png)

## Что такое box-adb?

`box-adb` представляет собой Rust-клиент ADB и набор инструментов для автоматизации Android. Он работает по стандартному протоколу ADB через запущенный ADB-сервер (`127.0.0.1:5037`) и встроенный агент BoxLens, и поставляется как Rust-библиотека, CLI, MCP-сервер для AI-агентов (31 инструмент) и зеркало экрана (`box-mirror`).

## Ключевые особенности

- **Одно ядро, три интерфейса**: библиотека, CLI и MCP-сервер разделяют единую логику вместо расходящихся команд.
- **Алиасы устройств**: используйте `pixel5` / `zfold3` вместо длинных серийных номеров (серийники также поддерживаются).
- **Структурированный UI (BoxLens)**: снимок многооконного дерева UI, поиск узла и точный тап / свайп / долгое нажатие без угадывания координат.
- **Прямой ввод текста**: вьетнамский с диакритикой, эмодзи и смешанный текст передаются напрямую в UTF-8 без искажений клавиатурой.
- **Мгновенные скриншоты**: 1.51 ms из кэша (14.97-67.78 ms вживую) для кадра 720p.
- **Двусторонний обмен файлами**: push, pull и просмотр каталогов.
- **Управление приложениями**: установка (включая split APK), удаление, запуск и принудительная остановка.
- **Аккуратные ADB-сессии**: `forward` и `reverse` пробросы автоматически очищаются при завершении сессии.
- **Logcat и Wi-Fi-сопряжение**: прямо из CLI и MCP-сервера.
- **Зеркало экрана**: с вводом, аудио, виртуальными дисплеями и OTG/UHID в `box-mirror`.
- **Мониторинг устройств**: список устройств обновляется автоматически при подключении и отключении телефонов.

## Бенчмарки

Замеры выполнены по USB на **Galaxy Z Fold 3 (Android 15)** и **Pixel 5 (Android 14)** 2026-12-21 (меньше значит лучше). Полные таблицы для одного и двух устройств: [`BENCHMARK.md`](../BENCHMARK.md) · [`BENCHMARK.vi.md`](../vi/BENCHMARK.vi.md).

| Задача | adb / scrcpy 5.1 | box-adb v0.2.0 | Ускорение |
| :--- | ---: | ---: | ---: |
| Скриншот 720p (Z Fold 3) | 1,243.35 ms | **1.51 ms** | **823.4×** |
| Снимок дерева UI (Z Fold 3) | 2,418.38 ms | **3.82 ms** | **633.1×** |
| Переподключение сессии (Pixel 5) | 783.75 ms *(scrcpy 5.1)* | **2.05 ms** | **382.3×** |
| Тап и ввод клавиш (Z Fold 3) | 173.45 ms | **1.17 ms** | **148.2×** |
| 2 телефона параллельно: скриншот | 1,187.30 ms | **10.53 ms** | **112.8×** |
| 2 телефона параллельно: 10-шаговый сценарий | 4,179.16 ms | **44.48 ms** | **94.0×** |

**До 823× быстрее** на одиночных операциях и **в 94× быстрее** при параллельной работе с двумя смартфонами (`4.18 s → 44.5 ms`).

Примечание: `adb` каждый раз тратит время на холодный старт процесса, а `box-adb` держит тёплую сессию. Именно эту разницу ощущает пользователь.

![Споры и детали: пользователь видит лаги.](../../pr-images/box-adb-pr-2-controversy_ru.png)

## Сравнение возможностей

![Сравнение возможностей: adb vs scrcpy vs box-adb](../../pr-images/box-adb-pr-3-comparison_ru.png)

| Возможность | adb | scrcpy | box-adb |
| :--- | :---: | :---: | :---: |
| Зеркало экрана + мышь/клавиатура | Нет | Да | Да (`box-mirror`) |
| Структурированное дерево UI | Ограниченно (сырой XML) | Нет | Да |
| Поиск и тап по узлу UI | Нет | Нет | Да |
| События клавиш | Да | Да | Да |
| Свайп / долгое нажатие | Да | Да | Да |
| Ввод Unicode и диакритики | Ограниченно | Да (буфер обмена) | Да |
| Скриншот | Да | Нет | Да |
| Управление приложениями | Да | Ограниченно (установка APK) | Да |
| Двусторонняя передача файлов | Да | Ограниченно (APK drag & drop) | Да |
| Port forward / reverse | Да | Через adb | Да |
| Logcat | Да | Нет | Да |
| Wi-Fi-сопряжение | Да | Через adb | Да |
| Алиасы устройств | Нет | Нет | Да |
| Мульти-девайс управление | Да (серийник) | Да (серийник) | Да (алиас или серийник) |
| Agent API (MCP) | Нет | Нет | Да |

## Структура проекта

| Crate | Назначение |
| :--- | :--- |
| `box-adb` | ADB-клиент поверх ADB-сервера: shell, файлы, forward/reverse, logcat, Wi-Fi-сопряжение, установка приложений, мониторинг, алиасы |
| `box-proto` | Протокол управления и BoxLens между хостом и агентом на устройстве |
| `box-client` | Хост-клиент для агента на устройстве |
| `box-ui` | Модель иерархии BoxLens UI, селекторы и парсинг дампов ADB UI |
| `box-agent` | Агент на Android-устройстве (JNI, cdylib) |
| `box-cli` | Хост-CLI для устройств, приложений, файлов, ввода текста и инспекции UI |
| `box-mirror` | Зеркало экрана с вводом, звуком и декодированием VideoToolbox / OpenH264 |
| `box-mcp` | MCP-сервер с 31 инструментом для AI-агентов |
| `box-media-probe` | Инструмент диагностики NDK-медиа на Android (`AAudio` / `AMediaCodec`) |

## Быстрый старт

### Установка одной командой (macOS, Linux и Windows)

Автоматически скачивает последний релиз, проверяет SHA-256, устанавливает `box-adb` + `box-mirror`, настраивает shell (`PATH`, ускорение демона, алиасы `adb`/`scrcpy`) и запускает демон:

**macOS & Linux:**
```sh
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
```

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
```

<details>
<summary>Опции установщика (фиксация версии, сохранение исходных adb/scrcpy, офлайн-архив, удаление)</summary>

```sh
# Зафиксировать версию или пропустить создание алиасов adb/scrcpy
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh -s -- --version v0.2.3 --no-aliases

# Офлайн-установка из скачанного архива
sh install.sh --from-file ./box-adb-0.2.3-macos-universal.tar.gz

# Полное удаление
curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh -s -- --uninstall
```

</details>

### Или поручите установку вашему AI-агенту

Скопируйте и вставьте этот промпт в Claude Code, OpenCode, Cursor, Codex или Antigravity:

```text
Install box-adb on my machine and wire up its MCP server:
1. Check my OS and run the official installer:
   - macOS / Linux: curl -fsSL https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.sh | sh
   - Windows (PowerShell): irm https://raw.githubusercontent.com/bizbox-asia/box-adb/main/install.ps1 | iex
2. Verify installation with `box-adb --box-version` and list connected Android devices (`box-adb devices -l`).
3. Register `box-adb mcp` (stdio) in my active AI agent / MCP config if not already configured, and test it with `echo '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | box-adb mcp`.
4. Report the installed version, connected devices (or remind me to enable USB Debugging if none are attached), and confirm MCP is ready.
```

### Повседневные команды

После установки (при включённой отладке по USB на телефоне Android):

```sh
# устройства и алиасы
box-adb device devices
box-adb device alias set pixel5 08101FDD4000BP
box-adb device status pixel5

# приложения и ввод
box-adb device apps
box-adb device launch com.instagram.barcelona pixel5
box-adb device type "Xin chào 👋" pixel5

# файлы и UI
box-adb device ls /sdcard/Download
box-adb device pull /sdcard/Download/photo.jpg
box-adb device install app.apk
box-adb device dump-ui pixel5
box-adb device find-text "Threads" pixel5
```

### Ручная установка из архива

Скачайте архив для вашей ОС с [GitHub Releases](https://github.com/bizbox-asia/box-adb/releases). Каждый архив содержит `box-adb` (`box-adb.exe` для Windows) со встроенными Android ARM64 и x86_64 агентами, а также `box-mirror` (`box-mirror.exe` для Windows). Распакуйте их вместе с файлами лицензий. ADB-сервер предоставляется Platform Tools.

```sh
./box-adb devices -l
./box-adb --box-version
./box-adb device status pixel5
./box-adb mcp
./box-adb mirror --serial pixel5
```

На Windows используйте `box-adb.exe`. Зеркало экрана работает на macOS (VideoToolbox), Windows и Linux (статический OpenH264). Команды ADB сохраняют синтаксис, вывод и коды возврата Platform Tools, а `-s <alias>` / `ANDROID_SERIAL=<alias>` автоматически разрешают сохранённые алиасы. Для бесшовного перехода добавьте `alias adb="box-adb"` и `alias scrcpy="box-adb mirror"` (или создайте симлинки). Если официальный `adb` находится вне `PATH`, задайте `BOX_ADB_ADB_PATH`. Сохранённые алиасы хранятся в `~/.config/box-adb/devices.conf`.

При обновлении устройства со старым Box-агентом закройте окно старого зеркала и выполните `box-adb device upgrade-agent SERIAL_OR_ALIAS`, чтобы передать сессию автоматизации Android UI на выбранном устройстве.

## MCP-сервер

MCP-сервер предоставляет **31 инструмент**:

- **Устройства** (5): `box_device_list`, `box_device_status`, `box_device_pair`, `box_device_connect`, `box_device_disconnect`
- **UI** (8): `box_ui_snapshot`, `box_ui_find`, `box_ui_tap`, `box_ui_act`, `box_key`, `box_text`, `box_swipe`, `box_long_press`
- **Экран** (2): `box_screenshot`, `box_screen`
- **Приложения** (5): `box_device_apps`, `box_device_launch`, `box_device_force_stop`, `box_app_install`, `box_app_uninstall`
- **Файлы** (3): `box_fs_list`, `box_fs_pull`, `box_fs_push`
- **Shell и система** (5): `box_shell`, `box_shell_ro`, `box_intent`, `box_clipboard`, `box_logcat`
- **Порты** (3): `box_reverse_list`, `box_reverse_add`, `box_reverse_remove`

```sh
# Запуск MCP-сервера через stdio
box-adb mcp
```

## Использование с a2a

[a2a](https://a2a.bizbox.asia) объединяет все машины с вашими агентами в единую mesh-сеть. Подключите телефон к Mac с запущенным `box-device-mcp`, добавьте машину в сеть, и агент на любом другом узле сможет управлять телефоном через инструменты `box_*`.

```sh
curl -fsSL https://a2a.bizbox.asia/install.sh | sh
a2a init --name pixel5-mac --mode opencode --workspace .
a2a setup-mcp --target opencode
a2a serve --name pixel5-mac
```

С другой машины:

```sh
a2a send pixel5-mac "snapshot the UI and tap the Like button"
```

Документация: [a2a.bizbox.asia](https://a2a.bizbox.asia)

## Документация

- [`BOXLENS.md`](../BOXLENS.md): введение и подробный разбор BoxLens UI ([Tiếng Việt](../vi/BOXLENS.vi.md))
- [`USAGE.md`](../USAGE.md): полное руководство по `box-adb`, `box-mirror` и MCP ([Tiếng Việt](../vi/USAGE.vi.md))
- [`MCP_TOOLS.md`](../MCP_TOOLS.md): справочник по 31 инструменту MCP
- [`FEATURES.md`](../FEATURES.md): список возможностей и статус ([Tiếng Việt](../vi/FEATURES.vi.md))
- [`CHANGELOG.md`](../CHANGELOG.md): история релизов ([Tiếng Việt](../vi/CHANGELOG.vi.md))
- [`CLI_MATRIX.md`](../CLI_MATRIX.md): матрица CLI `adb` | `scrcpy` | `box-adb`, поддержка ОС и руководство по миграции ([Tiếng Việt](../vi/CLI_MATRIX.vi.md))
- [`BENCHMARK.md`](../BENCHMARK.md): двуязычные результаты бенчмарков ([Tiếng Việt](../vi/BENCHMARK.vi.md))

## Лицензия

Авторские права на `box-adb` принадлежат © Bizbox.asia.

В релизе используются Android SDK Platform Tools, установленные на хосте. К этому отдельно получаемому дистрибутиву применяются условия лицензий AOSP ADB и libusb. Сведения об атрибуции компонентов приведены в [NOTICE](../../NOTICE).
