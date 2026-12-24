#!/usr/bin/env python3
"""Keyguard / PIN unlock checks for the box-adb agent (migration Phase 6).

Covers the keyguard cases that were previously blocked because a secure
keyguard needs the device credential:

    keyguard-dump   lock, wake and swipe up: the bouncer dump shows the PIN
                     prompt, keypad keys and the PIN field redacted as
                     ``<password>``
    pin-redaction   entering part of the PIN keeps the dump redacted and
                     find-text never matches the entered digits
    keypad-unlock   tapping the keypad nodes through act-text unlocks the device
    keycode-unlock  injecting the digit keycodes through the agent unlocks it

The PIN is never stored in the repository: pass ``--pin`` or set
``BOX_KEYGUARD_PIN``.

Usage:
    scripts/check-keyguard.py --serial SERIAL --pin PIN [--box-adb PATH]
                               [--adb PATH] [--json PATH]

Exit code is non-zero when any check fails.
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
DEFAULT_SERIALS = ["08101FDD4000BP"]

PIN_ENTRY_ID = "com.android.systemui:id/pinEntry"
MESSAGE_ID = "com.android.systemui:id/bouncer_message_area"


def run(cmd: list[str], env: dict[str, str], timeout: int = 120) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=timeout)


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

    def wakefulness(self) -> str:
        match = re.search(r"mWakefulness=(\w+)", self.shell("dumpsys power"))
        return match.group(1) if match else ""

    def dreaming_lockscreen(self) -> bool:
        return "mDreamingLockscreen=true" in self.shell("dumpsys window")

    def screen_size(self) -> tuple[int, int]:
        match = re.search(r"(\d+)x(\d+)", self.shell("wm size"))
        return (int(match.group(1)), int(match.group(2))) if match else (1080, 2340)

    def screen_focus(self) -> str:
        match = re.search(r"mCurrentFocus=.*", self.shell("dumpsys window"))
        return match.group(0) if match else ""

    def pin_line(self, dump: str) -> str:
        return next((line for line in dump.splitlines() if PIN_ENTRY_ID in line), "")

    def wait(self, predicate, timeout: float = 15.0, interval: float = 0.4) -> bool:
        deadline = time.time() + timeout
        while time.time() < deadline:
            if predicate():
                return True
            time.sleep(interval)
        return predicate()

    def record(self, name: str, ok: bool, detail: str) -> None:
        self.results.append({"check": name, "ok": ok, "detail": detail})
        print(f"  {'PASS' if ok else 'FAIL'} {name:<16} {detail}")

    # --- device flows -------------------------------------------------

    def swipe_to_bouncer(self) -> None:
        width, height = self.screen_size()
        self.box("swipe", str(width // 2), str(height * 77 // 100), str(width // 2), str(height * 21 // 100), "300")

    def wait_bouncer(self, timeout: float = 20.0) -> str:
        deadline = time.time() + timeout
        dump = ""
        swiped = False
        while time.time() < deadline:
            dump = self.dump()
            if PIN_ENTRY_ID in dump:
                return dump
            if not swiped:
                self.swipe_to_bouncer()
                swiped = True
            time.sleep(0.5)
        return dump

    def lock_and_show_bouncer(self) -> str:
        if self.wakefulness() == "Awake":
            self.box("key", "26")
            self.wait(lambda: self.wakefulness() != "Awake", timeout=8.0)
        if self.wakefulness() != "Awake":
            self.box("key", "26")
            self.wait(lambda: self.wakefulness() == "Awake", timeout=8.0)
        return self.wait_bouncer()

    def tap_digit(self, digit: str) -> subprocess.CompletedProcess:
        return self.box("act-text", f"id_suffix=:id/key{digit}", "click")

    def type_pin_keypad(self, pin: str) -> list[subprocess.CompletedProcess]:
        results = []
        for digit in pin:
            results.append(self.tap_digit(digit))
            time.sleep(0.35)
        return results

    def type_pin_keycodes(self, pin: str) -> list[subprocess.CompletedProcess]:
        # Android KEYCODE_0 is 7, so KEYCODE_d is 7 + int(d).
        results = []
        for digit in pin:
            results.append(self.box("key", str(7 + int(digit))))
            time.sleep(0.15)
        return results

    def unlocked(self) -> bool:
        if self.dreaming_lockscreen():
            return False
        dump = self.dump()
        return PIN_ENTRY_ID not in dump and MESSAGE_ID not in dump and "type=application" in dump

    def wait_unlocked(self, timeout: float = 20.0) -> bool:
        return self.wait(self.unlocked, timeout=timeout, interval=0.5)

    def ensure_unlocked(self, pin: str) -> tuple[bool, str]:
        if self.unlocked():
            return True, "already unlocked"
        if self.wakefulness() != "Awake":
            self.box("key", "26")
            self.wait(lambda: self.wakefulness() == "Awake", timeout=8.0)
        dump = self.wait_bouncer()
        if PIN_ENTRY_ID not in dump:
            return False, "bouncer did not appear"
        self.type_pin_keypad(pin)
        if self.wait_unlocked():
            return True, "unlocked with pin"
        return False, f"still locked focus={self.screen_focus()!r}"


def check_device(device: Device, pin: str) -> None:
    print(f"[{device.serial}] {device.model}")

    # Precondition: start from the unlocked home screen.
    ok, detail = device.ensure_unlocked(pin)
    if not ok:
        device.record("unlock-precondition", False, detail)
        return
    device.shell("input keyevent 3")
    time.sleep(1.0)

    # 1. Lock -> wake -> swipe up -> bouncer dump with redacted PIN field.
    dump = device.lock_and_show_bouncer()
    pin_line = device.pin_line(dump)
    message_line = next((line for line in dump.splitlines() if MESSAGE_ID in line), "")
    keypad_ok = all(f"com.android.systemui:id/key{digit}" in dump for digit in "0123456789")
    pin_redacted = 'text="<password>"' in pin_line
    dump_ok = (
        bool(pin_line)
        and pin_redacted
        and bool(message_line)
        and keypad_ok
        and pin not in dump
    )
    message = message_line.split("text=", 1)[-1][:32] if message_line else "-"
    device.record(
        "keyguard-dump",
        dump_ok,
        f"windows={sum(1 for l in dump.splitlines() if l.startswith('window '))} "
        f"nodes={dump.count('path=')} pin_redacted={pin_redacted} "
        f"keypad={keypad_ok} message={message}",
    )

    # 2. Partial PIN entry must not leak through dump-ui or find-text.
    half = len(pin) // 2 or 1
    partial_taps = device.type_pin_keypad(pin[:half])
    time.sleep(0.4)
    partial_dump = device.dump()
    partial_pin_line = device.pin_line(partial_dump)
    partial_find = device.find(f"text_contains={pin[:half]}")
    full_find = device.find(f"text_contains={pin}")
    password_find = device.find("password=true")
    partial_redacted = 'text="<password>"' in partial_pin_line
    redaction_ok = (
        all(r.returncode == 0 and "ok=true" in r.stdout for r in partial_taps)
        and bool(partial_pin_line)
        and partial_redacted
        and pin not in partial_dump
        and "tap=" not in partial_find
        and "tap=" not in full_find
        and PIN_ENTRY_ID in password_find
        and pin not in password_find
    )
    device.record(
        "pin-redaction",
        redaction_ok,
        f"entered={half} pin_dump_redacted={partial_redacted} "
        f"find_partial_matched={'tap=' in partial_find} "
        f"find_full_matched={'tap=' in full_find} "
        f"find_password_node={PIN_ENTRY_ID in password_find} "
        f"find_password_leaks={pin in password_find}",
    )

    # 3. Finish the PIN on the keypad -> device must unlock.
    remaining_taps = device.type_pin_keypad(pin[half:])
    keypad_unlocked = device.wait_unlocked()
    device.record(
        "keypad-unlock",
        keypad_unlocked
        and all(r.returncode == 0 and "ok=true" in r.stdout for r in remaining_taps),
        f"taps={len(partial_taps) + len(remaining_taps)} focus={device.screen_focus()!r}",
    )

    # 4. Lock again and unlock by injecting the digit keycodes through the agent.
    device.shell("input keyevent 3")
    time.sleep(1.0)
    dump = device.lock_and_show_bouncer()
    key_results = device.type_pin_keycodes(pin)
    keycode_unlocked = device.wait_unlocked()
    device.record(
        "keycode-unlock",
        PIN_ENTRY_ID in dump
        and keycode_unlocked
        and all(r.returncode == 0 for r in key_results),
        f"keys={len(key_results)} focus={device.screen_focus()!r}",
    )

    device.shell("input keyevent 3")
    time.sleep(0.5)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--serial", action="append", default=[])
    parser.add_argument("--pin", default=os.environ.get("BOX_KEYGUARD_PIN", ""))
    parser.add_argument("--box-adb", default=str(ROOT / "target/release/box-adb"))
    parser.add_argument("--adb", default=str(ADB))
    parser.add_argument("--json", default="")
    args = parser.parse_args()
    if not args.pin:
        parser.error("--pin or BOX_KEYGUARD_PIN is required")

    devices = []
    for serial in args.serial or DEFAULT_SERIALS:
        device = Device(serial, args.box_adb, args.adb)
        check_device(device, args.pin)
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
