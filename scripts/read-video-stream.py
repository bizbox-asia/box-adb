#!/usr/bin/env python3
"""Read box-agent H.264 video packets from a forwarded TCP port and report FPS.

The agent streams `P5VD | width (2) | height (2) | pts_us (8) | flags (1) |
len (4) | payload` packets over the video abstract socket. Forward that socket
with `adb forward tcp:PORT localabstract:<vid-socket>` and run this script to
compare the Java loop with the NDK encoder (`BOX_VIDEO_NDK=1`).

Usage:
    scripts/read-video-stream.py --port 45679 --seconds 6
"""

from __future__ import annotations

import argparse
import socket
import statistics
import struct
import time

MAGIC = b"P5VD"
HEADER = 21


def read_exact(sock: socket.socket, size: int) -> bytes:
    data = b""
    while len(data) < size:
        chunk = sock.recv(size - len(data))
        if not chunk:
            raise EOFError
        data += chunk
    return data


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--seconds", type=float, default=6.0)
    parser.add_argument("--label", default="stream")
    args = parser.parse_args()

    sock = socket.create_connection(("127.0.0.1", args.port), timeout=5)
    sock.settimeout(1.5)
    start = time.monotonic()
    deadline = start + args.seconds

    frames = 0
    config = 0
    keyframes = 0
    payload_bytes = 0
    pts: list[int] = []
    arrivals: list[float] = []
    size = (0, 0)

    while time.monotonic() < deadline:
        try:
            header = read_exact(sock, HEADER)
            if header[:4] != MAGIC:
                print(f"{args.label}: bad magic {header[:4]!r}")
                break
            width, height, pts_us, flags, length = struct.unpack(">HHQBI", header[4:])
            read_exact(sock, length)
        except socket.timeout:
            # Codecs may stay silent for a while; the overall deadline wins.
            continue
        except EOFError:
            break
        size = (width, height)
        frames += 1
        payload_bytes += length
        config += 1 if flags & 1 else 0
        keyframes += 1 if flags & 2 else 0
        pts.append(pts_us)
        arrivals.append(time.monotonic() - start)

    elapsed = max(arrivals[-1] if arrivals else 0.0, 1e-9)
    fps_wall = frames / elapsed if frames else 0.0
    fps_pts = (
        (frames - 1) * 1_000_000.0 / (pts[-1] - pts[0])
        if frames > 1 and pts[-1] > pts[0]
        else 0.0
    )
    gaps = [
        (arrivals[i] - arrivals[i - 1]) * 1000.0 for i in range(1, len(arrivals))
    ]
    p95_gap = statistics.quantiles(gaps, n=20)[18] if len(gaps) >= 20 else 0.0
    print(
        f"{args.label}: size={size[0]}x{size[1]} frames={frames} config={config} "
        f"key={keyframes} bytes={payload_bytes} fps_wall={fps_wall:.1f} "
        f"fps_pts={fps_pts:.1f} gap_med={statistics.median(gaps) if gaps else 0:.1f}ms "
        f"gap_p95={p95_gap:.1f}ms"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
