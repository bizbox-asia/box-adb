#!/usr/bin/env python3
"""End-to-end baseline benchmark for the box-agent UI paths (migration Phase 0).

The fast path is the zero-fork zsh integration: `box-adb` is a shell function
that writes the request straight to the resident daemon over a TCP fd. A plain
`subprocess` run bypasses it and measures process startup + USB instead, so the
whole measurement runs inside one `zsh` session after `eval "$(box-adb init zsh)"`.

Usage:
    scripts/bench-agent.sh [--serial SERIAL] [--ops N] [--json PATH]
                           [--box-adb PATH] [--adb PATH]

Defaults: Pixel 5 serial, per-case op counts, target/release/box-adb.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import shlex
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SERIAL = "08101FDD4000BP"

# (label, argv after `device`, default ops)
CASES = [
    ("rpc baseline (ui-mirror status)", ["ui-mirror", "status"], 30),
    ("full dump (--refresh)", ["dump-ui", "--refresh"], 5),
    ("cached dump (#1)", ["dump-ui"], 20),
    ("find early-exit (#2)", ["find-text", "clickable=true"], 20),
    ("find deep (text_contains)", ["find-text", "text_contains=Chrome"], 20),
    ("find miss (worst case)", ["find-text", "zzz_no_such_node"], 20),
]


def zsh_script(serial: str, cases: list[tuple[str, list[str], int]], bin_dir: Path) -> str:
    lines = [
        f"export PATH={shlex.quote(str(bin_dir))}:$PATH",
        'eval "$(box-adb init zsh)"',
        "zmodload zsh/datetime",
        f"S={shlex.quote(serial)}",
        "bench() {",
        "  local label=$1 n=$2; shift 2",
        '  box-adb -s $S device "$@" >/dev/null 2>&1',
        "  local i t0 t1",
        "  for ((i = 0; i < n; i++)); do",
        "    t0=$EPOCHREALTIME",
        '    box-adb -s $S device "$@" >/dev/null 2>&1',
        "    t1=$EPOCHREALTIME",
        '    print -r -- "SAMPLE|$label|$t0|$t1"',
        "  done",
        "}",
    ]
    for label, argv, ops in cases:
        quoted = " ".join(shlex.quote(arg) for arg in argv)
        lines.append(f"bench {shlex.quote(label)} {ops} {quoted}")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--serial", default=DEFAULT_SERIAL)
    parser.add_argument("--ops", type=int, default=0, help="scale every case's op count")
    parser.add_argument("--json", default="", help="write raw samples to this path")
    parser.add_argument("--box-adb", default=str(ROOT / "target/release/box-adb"))
    parser.add_argument(
        "--adb", default=str(ROOT / ".tools/scrcpy-macos-x86_64-v5.1/adb")
    )
    args = parser.parse_args()

    binary = Path(args.box_adb)
    if not binary.exists():
        print(f"missing box-adb binary: {binary}", file=sys.stderr)
        return 2
    env = dict(os.environ)
    env["BOX_ADB_ADB_PATH"] = args.adb

    # Make sure the daemon belongs to this binary, not an older debug build.
    subprocess.run(
        [str(binary), "daemon", "stop"],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

    cases = [(label, argv, args.ops or ops) for label, argv, ops in CASES]
    script = zsh_script(args.serial, cases, binary.parent)
    run = subprocess.run(
        ["zsh", "-c", script], env=env, capture_output=True, text=True
    )
    if run.returncode != 0:
        print(run.stderr, file=sys.stderr)
        return run.returncode or 1

    samples: dict[str, list[float]] = {}
    for line in run.stdout.splitlines():
        if not line.startswith("SAMPLE|"):
            continue
        _, label, start, end = line.split("|", 3)
        samples.setdefault(label, []).append((float(end) - float(start)) * 1000.0)

    results = []
    for label, argv, ops in cases:
        values = samples.get(label, [])
        if not values:
            continue
        result = {
            "label": label,
            "command": argv,
            "ops": len(values),
            "median_ms": round(statistics.median(values), 2),
            "min_ms": round(min(values), 2),
            "max_ms": round(max(values), 2),
            "samples_ms": [round(value, 2) for value in values],
        }
        results.append(result)
        print(
            f"{label:<34} median {result['median_ms']:8.2f} ms  "
            f"min {result['min_ms']:8.2f}  max {result['max_ms']:8.2f}  ({len(values)} ops)"
        )

    payload = {
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "host": platform.platform(),
        "serial": args.serial,
        "box_adb": str(binary),
        "cases": results,
    }
    if args.json:
        Path(args.json).write_text(json.dumps(payload, indent=2) + "\n")
        print(f"wrote {args.json}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
