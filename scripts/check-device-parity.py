#!/usr/bin/env python3
"""Device parity checks for the box-agent input/clipboard paths (migration Phase 2).

Runs the same checks on every attached device so Pixel 5 (Android 14) and
Fold 3 (Android 15) are compared with identical steps:

    clipboard  set/get roundtrip through the agent
    tap        tap the Settings search entry; the editable field must appear
    swipe      the Settings list must move after a swipe
    type       paste "battery" into the search field and find it again
    act-text   uiPerform set-text "wifi" on the field and find it again

Targets are discovered by id/attribute (not hardcoded app icons or English
labels), so the same script works across launchers, locales and IMEs.

Usage:
    scripts/check-device-parity.py [--serial SERIAL ...] [--box-adb PATH]

Exit code is non-zero when any check fails on any device.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ADB = ROOT / ".tools/scrcpy-macos-x86_64-v5.1/adb"
DEFAULT_SERIALS = ["08101FDD4000BP", "RFCRA0MGGGT"]

# Settings search entry, most specific first: Pixel title, Samsung field,
# then localized labels and a broad id fallback.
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


def run(cmd: list[str], env: dict[str, str], timeout: int = 60) -> subprocess.CompletedProcess:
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
        self.passed = 0
        self.failed = 0
        self.model = self.shell("getprop ro.product.model").strip()

    def shell(self, command: str) -> str:
        return run([self.adb, "-s", self.serial, "shell", command], self.env).stdout

    def box(self, *args: str) -> subprocess.CompletedProcess:
        return run([self.box_adb, "-s", self.serial, "device", *args], self.env, timeout=120)

    def dump(self) -> str:
        return self.box("dump-ui", "--refresh").stdout

    def find(self, selector: str) -> str:
        return self.box("find-text", selector).stdout.strip()

    def check(self, name: str, ok: bool, detail: str = "") -> None:
        if ok:
            self.passed += 1
            print(f"  PASS {name}")
        else:
            self.failed += 1
            print(f"  FAIL {name} {detail}")

    def clean(self) -> None:
        """Close the IME and Settings, then go home."""
        self.shell("input keyevent 4")
        self.shell("am force-stop com.android.settings")
        self.shell("am force-stop com.samsung.android.settings")
        self.shell("input keyevent 3")
        time.sleep(1.0)

    def settings(self) -> None:
        self.shell("am start -a android.settings.SETTINGS")
        time.sleep(2.0)

    def wait_find(self, selector: str, timeout: float = 15.0) -> str:
        """Poll find-text until it matches or the timeout expires."""
        deadline = time.time() + timeout
        result = ""
        while time.time() < deadline:
            result = self.find(selector)
            if "tap=" in result:
                return result
            time.sleep(0.5)
        return result

    def open_search(self) -> str:
        """Tap the Settings search entry; return the editable field match."""
        # Settings can take several seconds to draw on slow devices/emulators.
        deadline = time.time() + 30
        while time.time() < deadline:
            for selector in SEARCH_TARGETS:
                point = tap_point(self.find(selector))
                if not point:
                    continue
                self.box("tap", *point)
                return self.wait_find("editable=true", timeout=15.0)
            time.sleep(1.0)
        return self.find("editable=true")


def check_device(device: Device) -> None:
    print(f"[{device.serial}] {device.model}")

    # 1. clipboard roundtrip through the agent.
    token = f"box-parity-{int(time.time())}"
    device.box("clipboard", "set", token)
    got = device.box("clipboard", "get").stdout.strip()
    device.check("clipboard", token in got, f"got={got!r}")

    # 2. raw tap opens the Settings search field.
    device.clean()
    device.settings()
    field = device.open_search()
    device.check("tap", "tap=" in field, f"field={field!r}")

    # 3. swipe moves the Settings list (back to the main screen first).
    device.clean()
    device.settings()
    before = device.dump()
    size = re.search(r"(\d+)x(\d+)", device.shell("wm size"))
    width, height = (int(size.group(1)), int(size.group(2))) if size else (1080, 2340)
    device.box("swipe", str(width // 2), str(height * 6 // 10), str(width // 2), str(height * 3 // 10))
    time.sleep(1.0)
    after = device.dump()
    device.check(
        "swipe",
        before != after and bool(after),
        f"lines {len(before.splitlines())} -> {len(after.splitlines())}",
    )

    # 4. type: paste through the clipboard into the search field.
    # Clipboard/IME races are real on device, so allow one clean retry.
    typed_ok = False
    detail = ""
    for attempt in range(2):
        device.clean()
        device.settings()
        field = device.open_search()
        typed = device.box("type", "battery", "--clear")
        hit = device.wait_find("text_contains=battery", timeout=10.0)
        typed_ok = "tap=" in field and "tap=" in hit
        detail = (
            f"attempt={attempt + 1} field={field!r} "
            f"type={typed.stdout.strip()!r}/{typed.stderr.strip()!r} find={hit!r}"
        )
        if typed_ok:
            break
    device.check("type", typed_ok, detail)

    # 5. act-text: semantic uiPerform set-text on the same field.
    # The search field can accept the node before it accepts ACTION_SET_TEXT,
    # so allow one clean retry like the type check above.
    acted_ok = False
    detail = ""
    for attempt in range(2):
        device.clean()
        device.settings()
        field = device.open_search()
        acted = device.box("act-text", "editable=true", "set-text", "wifi")
        hit = device.wait_find("text_contains=wifi", timeout=10.0)
        acted_ok = (
            "tap=" in field
            and acted.returncode == 0
            and "ok=true" in acted.stdout
            and "tap=" in hit
        )
        detail = (
            f"attempt={attempt + 1} field={field!r} "
            f"{acted.stdout.strip()!r}/{acted.stderr.strip()!r} find={hit!r}"
        )
        if acted_ok:
            break
    device.check("act-text", acted_ok, detail)
    device.clean()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--serial", action="append", default=[])
    parser.add_argument("--box-adb", default=str(ROOT / "target/debug/box-adb"))
    parser.add_argument("--adb", default=str(ADB))
    args = parser.parse_args()

    devices = []
    for serial in args.serial or DEFAULT_SERIALS:
        device = Device(serial, args.box_adb, args.adb)
        check_device(device)
        devices.append(device)

    print()
    failed = 0
    for device in devices:
        print(f"{device.serial}: {device.passed} passed, {device.failed} failed")
        failed += device.failed
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
