#!/usr/bin/env python3
"""UI verification matrix for the box-adb agent (migration Phase 6).

Runs six device-driven scenarios on every attached device and checks the
envelope-v2 dump each one produces:

    classic-app    Settings (classic View hierarchy)
    webview        com.android.htmlviewer hosting a local HTML page
    ime            Settings search with the keyboard window
    dialog         system share sheet
    split-screen   two app windows with reduced bounds
    rotation       landscape lock swaps the window bounds

Keyguard and accessibility overlays need manual steps (device credential /
overlay app) and are reported as NOT RUN.

Usage:
    scripts/ui-matrix.py [--serial SERIAL ...] [--box-adb PATH] [--json PATH]

Exit code is non-zero when any scenario fails on any device.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ADB = ROOT / ".tools/scrcpy-macos-x86_64-v5.1/adb"
DEFAULT_SERIALS = ["08101FDD4000BP", "RFCRA0MGGGT"]

SEARCH_TARGETS = [
    "id_contains=search_action_bar_title",
    "desc_contains=Tìm chế độ cài đặt",
    "desc_contains=Search settings",
    "desc_contains=Tìm kiếm cài đặt",
    "id_contains=search_src_text",
    "text_contains=Search settings",
    "text_contains=Tìm kiếm",
    "desc_contains=Search",
    "id_contains=search",
]


def run(cmd: list[str], env: dict[str, str], timeout: int = 120) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=timeout)


def tap_point(found: str) -> tuple[str, str] | None:
    match = re.search(r"tap=\((\d+), (\d+)\)", found)
    return (match.group(1), match.group(2)) if match else None


class Device:
    def __init__(self, serial: str, box_adb: str, adb: str) -> None:
        self.serial = serial
        self.box_adb = box_adb
        self.adb = adb
        self.env = dict(os.environ)
        self.env["BOX_ADB_ADB_PATH"] = adb
        self.model = self.shell("getprop ro.product.model").strip()
        self.results: list[dict] = []

    def shell(self, command: str) -> str:
        return run([self.adb, "-s", self.serial, "shell", command], self.env).stdout

    def box(self, *args: str) -> subprocess.CompletedProcess:
        return run([self.box_adb, "-s", self.serial, "device", *args], self.env)

    def dump(self) -> str:
        return self.box("dump-ui", "--refresh").stdout

    def find(self, selector: str) -> str:
        return self.box("find-text", selector).stdout.strip()

    def focus(self) -> str:
        match = re.search(r"mCurrentFocus=.*", self.shell("dumpsys window"))
        return match.group(0) if match else ""

    def home(self) -> None:
        self.shell("input keyevent 3")
        time.sleep(1.0)

    def screen_size(self) -> tuple[int, int]:
        match = re.search(r"(\d+)x(\d+)", self.shell("wm size"))
        return (int(match.group(1)), int(match.group(2))) if match else (1080, 2340)

    def wait_dump(self, predicate, timeout: float = 20.0) -> str:
        """Poll dump-ui until the predicate matches or the timeout expires."""
        deadline = time.time() + timeout
        dump = ""
        while time.time() < deadline:
            dump = self.dump()
            if predicate(dump):
                return dump
            time.sleep(0.5)
        return dump

    def wait_search_entry(self, timeout: float = 20.0) -> tuple[str, str] | None:
        """Wait for the Settings search entry to appear; return (selector, point)."""
        deadline = time.time() + timeout
        while time.time() < deadline:
            for selector in SEARCH_TARGETS:
                point = tap_point(self.find(selector))
                if point:
                    return (selector, point)
            time.sleep(1.0)
        return None

    def record(self, name: str, ok: bool, detail: str) -> None:
        self.results.append({"scenario": name, "ok": ok, "detail": detail})
        print(f"  {'PASS' if ok else 'FAIL'} {name:<14} {detail}")


def nodes(dump: str) -> int:
    return dump.count("path=")


def reset_screen(device: Device) -> None:
    """Dismiss dialogs/IME and stop the settings stack so scenarios start clean."""
    device.shell("input keyevent 4")
    for package in (
        "com.android.settings",
        "com.samsung.android.settings",
        "com.google.android.settings.intelligence",
    ):
        device.shell(f"am force-stop {package}")
    device.shell("input keyevent 3")
    time.sleep(1.0)


def scenario_classic(device: Device) -> tuple[bool, str]:
    reset_screen(device)
    device.shell("am start -a android.settings.SETTINGS")
    dump = device.wait_dump(lambda d: "type=application" in d)
    return ("type=application" in dump and nodes(dump) >= 10, f"nodes={nodes(dump)}")


def scenario_webview(device: Device) -> tuple[bool, str]:
    device.home()
    device.shell("am force-stop com.android.htmlviewer")
    # A data: URL works even when WebView blocks file:// access (Android 12 AOSP).
    page = (
        "data:text/html,<h1>MATRIX-HEADING</h1>"
        "<a href=%23x>MATRIX-LINK</a><button>MATRIX-BUTTON</button>"
    )
    device.shell(
        "am start -n com.android.htmlviewer/.HTMLViewerActivity "
        f"-a android.intent.action.VIEW -d '{page}' -t text/html"
    )
    dump = device.wait_dump(lambda d: "webview" in d.lower(), timeout=20.0)
    line = next((line for line in dump.splitlines() if "webview" in line.lower()), "")
    return ("webview" in dump.lower(), line[:110])


def scenario_ime(device: Device) -> tuple[bool, str]:
    reset_screen(device)
    # Emulator AVDs have a hardware keyboard; still show the soft IME.
    device.shell("settings put secure show_ime_with_hard_keyboard 1")
    device.shell("am start -a android.settings.SETTINGS")
    entry = device.wait_search_entry()
    if entry:
        device.box("tap", *entry[1])
        device.wait_dump(lambda d: "editable=true" in d or "search_src_text" in d, timeout=15.0)
    # Tapping the entry does not always show the keyboard; focus the field.
    field = tap_point(device.find("editable=true"))
    if field:
        device.box("tap", *field)
        time.sleep(1.5)
    dump = device.wait_dump(lambda d: "type=input_method" in d, timeout=15.0)
    device.shell("input keyevent 4")
    windows = sum(1 for line in dump.splitlines() if line.startswith("window "))
    return ("type=input_method" in dump, f"windows={windows}")


def scenario_dialog(device: Device) -> tuple[bool, str]:
    device.home()
    device.shell("am start -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT matrix")
    dump = device.wait_dump(
        lambda d: any(key in d.lower() for key in ("chooser", "resolver", "share", "chia sẻ")),
        timeout=15.0,
    )
    focus = device.focus()
    lowered = dump.lower()
    ok = any(key in focus.lower() for key in ("chooser", "resolver", "share")) or "share" in lowered or "chia sẻ" in lowered
    device.shell("input keyevent 4")
    return (ok, focus[:110])


def scenario_multi_window(device: Device) -> tuple[bool, str]:
    # Split-screen could not be entered through `am start --windowingMode 3`
    # on the tested builds (display stayed fullscreen), so the matrix uses a
    # freeform window: two application windows, one reduced.
    reset_screen(device)
    device.shell("settings put global enable_freeform_support 1")
    device.shell("settings put global force_resizable_activities 1")
    device.home()
    device.shell("am start --windowingMode 5 -a android.settings.SETTINGS")
    # Freeform starts fullscreen on AOSP: wait for the freeform task, then
    # resize it. Freeform defaults can be tiny (One UI gave a 66 px window).
    task = ""
    root_task = ""
    deadline = time.time() + 20
    while time.time() < deadline and not task:
        activities = device.shell("dumpsys activity activities")
        root_match = re.search(r"RootTask #(\d+): type=standard mode=freeform", activities)
        task_match = re.search(r"Task\{[^}]*#(\d+)[^}]*mode=freeform", activities)
        if root_match and task_match:
            root_task = root_match.group(1)
            task = task_match.group(1)
        else:
            time.sleep(1)
    width, height = device.screen_size()
    if task:
        device.shell(
            f"am task resize {task} "
            f"{width // 10} {height // 6} {width * 9 // 10} {height * 2 // 3}"
        )
    def app_heights(dump: str) -> list[int]:
        return [
            int(match.group(4)) - int(match.group(2))
            for match in re.finditer(
                r"type=application.*?bounds=\[(\d+), (\d+), (\d+), (\d+)\]", dump
            )
        ]

    dump = device.wait_dump(
        lambda d: len(app_heights(d)) >= 2
        and any(height * 0.2 < h < height * 0.7 for h in app_heights(d)),
        timeout=20.0,
    )
    heights = app_heights(dump)
    ok = len(heights) >= 2 and any(height * 0.2 < h < height * 0.7 for h in heights)
    detail = f"app_heights={heights} screen={height}"
    device.shell("am force-stop com.android.settings")
    device.shell("input keyevent 3")
    # A leftover freeform root task masks the rotation scenario on later runs.
    if root_task:
        device.shell(f"am stack remove {root_task}")
    device.shell("settings put global enable_freeform_support 0")
    device.shell("settings put global force_resizable_activities 0")
    return (ok, detail)


def scenario_rotation(device: Device) -> tuple[bool, str]:
    reset_screen(device)
    device.shell("am start -a android.settings.SETTINGS")
    device.wait_dump(lambda d: "type=application" in d, timeout=15.0)
    device.shell("settings put system accelerometer_rotation 0")
    device.shell("settings put system user_rotation 1")
    dump = device.wait_dump(
        lambda d: any(
            int(m.group(3)) - int(m.group(1)) > int(m.group(4)) - int(m.group(2))
            for m in re.finditer(r"type=application.*?bounds=\[(\d+), (\d+), (\d+), (\d+)\]", d)
        ),
        timeout=30.0,
    )
    bounds = [
        (int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4)))
        for m in re.finditer(r"type=application.*?bounds=\[(\d+), (\d+), (\d+), (\d+)\]", dump)
    ]
    # The largest app window must be landscape; a floating task may stay portrait.
    largest = max(bounds, key=lambda b: (b[2] - b[0]) * (b[3] - b[1])) if bounds else None
    ok = bool(largest) and (largest[2] - largest[0]) > (largest[3] - largest[1])
    detail = f"app={largest[2] - largest[0]}x{largest[3] - largest[1]}" if largest else "no application window"
    device.shell("settings put system user_rotation 0")
    time.sleep(1)
    return (ok, detail)


def scenario_permission_dialog(device: Device) -> tuple[bool, str]:
    """Revoke CAMERA, launch the camera app and expect the system grant dialog."""
    reset_screen(device)
    listed = device.shell("pm list packages")
    package = next(
        (
            candidate
            for candidate in (
                "com.google.android.GoogleCamera",
                "com.sec.android.app.camera",
                "com.android.camera2",
            )
            if f"package:{candidate}" in listed
        ),
        "",
    )
    if not package:
        return (False, "no camera package")
    device.shell(f"pm revoke {package} android.permission.CAMERA")
    device.shell("am start -a android.media.action.STILL_IMAGE_CAMERA")
    time.sleep(3)
    dump = device.dump()
    ok = "permissioncontroller" in dump.lower()
    title = next(
        (line for line in dump.splitlines() if "permission_message" in line),
        "",
    )
    device.shell("input keyevent 4")
    device.shell(f"pm grant {package} android.permission.CAMERA")
    device.shell(f"am force-stop {package}")
    device.home()
    return (ok, title[:110] or "no permissioncontroller window")


SCENARIOS = [
    ("classic-app", scenario_classic),
    ("webview", scenario_webview),
    ("ime", scenario_ime),
    ("dialog", scenario_dialog),
    ("permission-dialog", scenario_permission_dialog),
    # Rotation before multi-window: a leftover freeform task keeps floating
    # bounds and would mask the rotation check.
    ("rotation", scenario_rotation),
    ("multi-window", scenario_multi_window),
]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--serial", action="append", default=[])
    parser.add_argument("--box-adb", default=str(ROOT / "target/release/box-adb"))
    parser.add_argument("--adb", default=str(ADB))
    parser.add_argument("--json", default="")
    parser.add_argument("--only", default="", help="run one scenario by name")
    parser.add_argument(
        "--skip", default="", help="comma-separated scenarios to skip (e.g. permission-dialog)"
    )
    args = parser.parse_args()
    skip = {name for name in args.skip.split(",") if name}

    devices = []
    for serial in args.serial or DEFAULT_SERIALS:
        device = Device(serial, args.box_adb, args.adb)
        print(f"[{serial}] {device.model}")
        for name, scenario in SCENARIOS:
            if args.only and name != args.only:
                continue
            if name in skip:
                print(f"  SKIP {name}")
                continue
            try:
                ok, detail = scenario(device)
            except Exception as error:  # noqa: BLE001 - report, do not abort the matrix
                ok, detail = False, f"exception: {error}"
            device.record(name, ok, detail)
        device.home()
        devices.append(device)

    print()
    failed = 0
    for device in devices:
        bad = sum(1 for result in device.results if not result["ok"])
        print(f"{device.serial}: {len(device.results) - bad} passed, {bad} failed")
        failed += bad
    if args.json:
        Path(args.json).write_text(
            json.dumps(
                [
                    {"serial": device.serial, "results": device.results}
                    for device in devices
                ],
                indent=2,
            )
            + "\n"
        )
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
