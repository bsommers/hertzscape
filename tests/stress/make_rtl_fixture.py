#!/usr/bin/env python3
"""T-01 fixture: a deterministic "recorded-style" rtl_tcp capture, plus an rtl_tcp replayer.

  make   write cu8 IQ (interleaved u8 I,Q; 127.5 = zero) with three tones and low noise.
         Tones sit on a 1 kHz grid and the length is a whole number of 2400-sample periods,
         so the file loops seamlessly. Output defaults to $TMPDIR (or /datanapps/claude-tmp):
         never commit the .cu8 file, only this generator.
  serve  replay a .cu8 file over TCP in the rtl_tcp protocol: 12-byte header "RTL0" + tuner
         type (u32 BE) + gain count (u32 BE), then the cu8 stream looped and paced at --rate
         samples/s. 5-byte client commands (opcode + u32 BE) are read and logged.
         Like a real dongle, it holds at most --buffer-s seconds of backlog; beyond that,
         samples are dropped and counted (a reader that cannot keep up loses data).
         Stats are written as JSON to --stats every second.

Pure standard library; same arguments -> byte-identical file.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import random
import socket
import struct
import sys
import threading
import time
from pathlib import Path

FS = 2_400_000
PERIOD = 2400  # samples; 1 kHz grid at 2.4 MS/s
# (offset Hz from center, amplitude in full-scale units)
TONES = [(100_000, 0.30), (-250_000, 0.10), (600_000, 0.05)]
NOISE_SIGMA = 0.02
NOISE_LEN = 65_537  # prime, so the noise pattern does not align with the tone period
SEED = 0x5EED


def default_dir() -> Path:
    return Path(os.environ.get("TMPDIR") or "/datanapps/claude-tmp")


def make(out: Path, seconds: float) -> Path:
    n = max(PERIOD, round(seconds * FS / PERIOD) * PERIOD)
    tone_i = [0.0] * PERIOD
    tone_q = [0.0] * PERIOD
    for f, a in TONES:
        for k in range(PERIOD):
            ph = 2 * math.pi * f * k / FS
            tone_i[k] += a * math.cos(ph)
            tone_q[k] += a * math.sin(ph)
    rng = random.Random(SEED)
    noise = [rng.gauss(0.0, NOISE_SIGMA) for _ in range(NOISE_LEN)]

    def u8(x: float) -> int:
        v = round(127.5 + 127.5 * x)
        return max(0, min(v, 255))

    out.parent.mkdir(parents=True, exist_ok=True)
    tmp = out.with_suffix(out.suffix + ".part")
    chunk = PERIOD * 100
    with open(tmp, "wb") as fh:
        for base in range(0, n, chunk):
            buf = bytearray(2 * min(chunk, n - base))
            j = 0
            for i in range(base, base + len(buf) // 2):
                k = i % PERIOD
                buf[j] = u8(tone_i[k] + noise[i % NOISE_LEN])
                buf[j + 1] = u8(tone_q[k] + noise[(i * 7 + 13) % NOISE_LEN])
                j += 2
            fh.write(buf)
    tmp.replace(out)
    return out


def serve(path: Path, port: int, rate: float, buffer_s: float, stats_path: Path | None, port_file: Path | None) -> None:
    data = path.read_bytes()
    if len(data) < 2 or len(data) % 2:
        sys.exit(f"bad fixture {path}")
    lsock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    lsock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    lsock.bind(("127.0.0.1", port))
    lsock.listen(1)
    if port_file:
        port_file.write_text(str(lsock.getsockname()[1]))
    st = {"connections": 0, "sent_bytes": 0, "dropped_samples": 0, "max_backlog_s": 0.0, "commands": [], "rate": rate}
    stop = threading.Event()

    def write_stats() -> None:
        if stats_path:
            tmp = stats_path.with_suffix(".tmp")
            tmp.write_text(json.dumps(st))
            tmp.replace(stats_path)

    def reader(conn: socket.socket) -> None:
        buf = b""
        while not stop.is_set():
            try:
                b = conn.recv(64)
            except OSError:
                return
            if not b:
                return
            buf += b
            while len(buf) >= 5:
                op, param = struct.unpack(">BI", buf[:5])
                buf = buf[5:]
                if len(st["commands"]) < 64:
                    st["commands"].append([op, param])

    while True:
        conn, _ = lsock.accept()
        st["connections"] += 1
        conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        conn.sendall(b"RTL0" + struct.pack(">II", 5, 29))  # R820T, 29 gain steps
        threading.Thread(target=reader, args=(conn,), daemon=True).start()
        bytes_per_s = rate * 2
        tick = 0.005
        t0 = time.monotonic()
        due = 0.0  # bytes the "dongle" has produced since t0
        pos = 0
        sent_this_conn = 0
        last_stats = 0.0
        try:
            while True:
                now = time.monotonic()
                due = (now - t0) * bytes_per_s
                backlog = due - sent_this_conn
                limit = buffer_s * bytes_per_s
                if backlog > limit:  # dongle buffer overflow: drop the oldest
                    drop = int(backlog - limit) & ~1
                    st["dropped_samples"] += drop // 2
                    sent_this_conn += drop
                    pos = (pos + drop) % len(data)
                    backlog -= drop
                st["max_backlog_s"] = max(st["max_backlog_s"], backlog / bytes_per_s)
                want = int(backlog) & ~1
                if want > 0:
                    want = min(want, 1 << 20)
                    end = pos + want
                    chunk = data[pos:end] if end <= len(data) else data[pos:] + data[: end - len(data)]
                    conn.sendall(chunk)
                    pos = end % len(data)
                    sent_this_conn += want
                    st["sent_bytes"] += want
                if now - last_stats >= 1.0:
                    last_stats = now
                    write_stats()
                time.sleep(tick)
        except (BrokenPipeError, ConnectionResetError, OSError):
            write_stats()
            conn.close()


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    m = sub.add_parser("make")
    m.add_argument("--seconds", type=float, default=4.0)
    m.add_argument("--out", type=Path, default=None)
    s = sub.add_parser("serve")
    s.add_argument("fixture", type=Path)
    s.add_argument("--port", type=int, default=0)
    s.add_argument("--port-file", type=Path)
    s.add_argument("--rate", type=float, default=FS)
    s.add_argument("--buffer-s", type=float, default=0.5)
    s.add_argument("--stats", type=Path)
    a = ap.parse_args()
    if a.cmd == "make":
        out = a.out or default_dir() / f"hertzscape-rtl-{FS}-{a.seconds:g}s.cu8"
        print(make(out, a.seconds))
    else:
        serve(a.fixture, a.port, a.rate, a.buffer_s, a.stats, a.port_file)


if __name__ == "__main__":
    main()
