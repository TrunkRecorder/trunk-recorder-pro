#!/usr/bin/env python3
"""bladerf-formats: record from a bladeRF with each sample format, with and without oversampling,
and say what the recorder measured: the rate the samples came at, samples dropped (by the radio,
by the queue), the peak level, and what it logged opening the board.

    ./check.py                                   every mode, the first bladeRF, 20 s each
    ./check.py --modes sc8,over --seconds 60     just these
    ./check.py --serial 946bb0a2 --center 462e6 --trunk-pro target/release/trunk-pro
    ./check.py --modes sc16 --stall 0.5          pause the recorder halfway: the board overruns, and
                                                 what's counted dropped shows the timestamps work
    ./check.py --fpga hostedxA4.rbf --expect-refused sc12,over-sc12
                                                 an older FPGA image, loaded into the board's RAM first
                                                 (not its flash: a power cycle undoes it)

Each mode runs `trunk-pro serve` on a config of its own in a temporary folder (one bladeRF source,
one FM channel), so nothing of the usual config, calls or data is touched. Needs the `websockets`
module (`pip install websockets`).
"""
import argparse
import asyncio
import json
import os
import signal
import socket
import subprocess
import sys
import tempfile
import time

import websockets

# name: (rate, source settings, refused before it opens)
MODES = {
    "sc16": (10e6, {}, False),
    "sc12": (10e6, {"wireFormat": "sc12"}, False),
    "sc8": (10e6, {"wireFormat": "sc8"}, False),
    "over": (122.88e6, {"oversample": True}, False),
    "over-sc12": (122.88e6, {"oversample": True, "wireFormat": "sc12"}, False),
    "over-sc8": (122.88e6, {"oversample": True, "wireFormat": "sc8"}, False),
    "over-sc16": (122.88e6, {"oversample": True, "wireFormat": "sc16"}, True),
    "fast-sc16": (122.88e6, {}, True),
}


def board_versions(serial):
    """libbladeRF's, the board's firmware's and its FPGA image's versions, as bladeRF-cli says them."""
    dev = ["-d", f"*:serial={serial}"] if serial else []
    out = subprocess.run(["bladeRF-cli", *dev, "-e", "version; info"], capture_output=True, text=True, timeout=60)
    keep = ("libbladeRF", "Firmware", "FPGA version", "Board", "Serial", "USB speed")
    return [l.strip() for l in (out.stdout + out.stderr).splitlines() if l.strip().startswith(keep)]


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


async def watch(port, seconds, pid=None, stall=0):
    """Start recording, then the source's stats each tick over `seconds`, and any error. Counters come
    as rates per second (`samples`, `dropped`…), levels as they are (`peak`, `clipPct`)."""
    url = f"ws://127.0.0.1:{port}/api/ws"
    for _ in range(100):
        try:
            ws = await websockets.connect(url, max_size=None, open_timeout=2)
            break
        except OSError:
            await asyncio.sleep(0.2)
    else:
        return None, None, "the recorder didn't answer"
    async with ws:
        await ws.send(json.dumps({"type": "start"}))
        ticks = []
        error = None
        t0 = time.monotonic()
        while time.monotonic() - t0 < seconds + 5:
            try:
                m = await asyncio.wait_for(ws.recv(), 1)
            except asyncio.TimeoutError:
                continue
            if isinstance(m, bytes):
                continue
            d = json.loads(m)
            if d.get("type") == "error":
                error = d.get("message")
                break
            if d.get("type") == "stats":
                v = {k: x for k, x in d.get("values", {}).items() if k.startswith("src/")}
                if not any(k.endswith("/samples") for k in v):
                    continue
                v["_t"] = time.monotonic()
                v["_problems"] = d.get("problems")
                if not ticks:
                    t0 = time.monotonic()
                ticks.append(v)
                if stall and len(ticks) == int(seconds / 2):
                    os.kill(pid, signal.SIGSTOP)
                    time.sleep(stall)
                    os.kill(pid, signal.SIGCONT)
        await ws.send(json.dumps({"type": "quit"}))
        return ticks, error


def get(v, name):
    return next((x for k, x in (v or {}).items() if k.endswith("/" + name)), None)


def run(binary, mode, args, tmp):
    rate, extra, refused = MODES[mode]
    rate = args.rate or rate
    if args.expect_refused is not None:
        refused = mode in args.expect_refused
    folder = tempfile.mkdtemp(prefix=mode + "-", dir=tmp)
    source = {"type": "bladerf", "serial": args.serial, "centerHz": args.center, "rateHz": rate, "gainDb": args.gain, **extra}
    config = {"sources": [source], "conventional": [{"shortName": "check", "channels": [{"freqHz": args.center + 1e6, "mode": "fm"}]}]}
    path = os.path.join(folder, "config.json")
    with open(path, "w") as f:
        json.dump(config, f)
    port = free_port()
    log = open(os.path.join(folder, "trunk-pro.log"), "w")
    p = subprocess.Popen([binary, "serve", "--config", path, "--port", str(port), "--bind", "127.0.0.1", "--no-open"], stdout=log, stderr=subprocess.STDOUT)
    try:
        ticks, error = asyncio.run(watch(port, args.seconds, p.pid, args.stall))
    finally:
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            p.terminate()
            p.wait(10)
        log.close()
    lines = open(os.path.join(folder, "trunk-pro.log")).read().splitlines()
    opened = [l for l in lines if "bladeRF" in l]
    print(f"== {mode}: {rate / 1e6:g} MSPS {json.dumps(extra)}")
    # (The first ticks' rates may cover the start; the rest are whole seconds.)
    ticks = ticks[1:]
    radio = [p["what"]["error"] for t in ticks for p in t.get("_problems") or [] if p.get("what", {}).get("kind") == "radioError"]
    if radio and not any(get(t, "samples") for t in ticks):
        error = radio[-1]
    if error or not ticks:
        verdict = "as expected" if refused else "UNEXPECTED"
        print(f"   refused ({verdict}): {error or 'no samples'}")
        for l in opened[-3:]:
            print("   log:", l[-300:])
        return refused
    ramp = 0
    while ramp < len(ticks) - 2 and (get(ticks[ramp], "samples") or 0) < 0.9 * rate:
        ramp += 1
    ticks = ticks[ramp:]
    spans = [b["_t"] - a["_t"] for a, b in zip(ticks, ticks[1:])]
    dt = sum(spans)
    rates = [get(t, "samples") or 0 for t in ticks]
    measured = sum(rates) / len(rates)
    dropped = {k: round(sum((get(t, k) or 0) * s for t, s in zip(ticks[1:], spans))) for k in ("dropped", "dropped/driver", "dropped/queue", "dropped/unreported")}
    peaks = [get(t, "peak") for t in ticks if get(t, "peak") is not None]
    clips = [get(t, "clipPct") or 0 for t in ticks]
    clipped = ", ".join(f"{c}% in second {n + 2}" for n, c in enumerate(clips) if c)
    started = f", after {ramp + 1} s starting" if ramp else ""
    print(f"   {measured / 1e6:.3f} MSPS measured (min {min(rates) / 1e6:.3f}) over {dt:.0f} s{started} ({100 * measured / rate:.2f}%), dropped {dropped}, peak {max(peaks, default=None)} dBFS, clipping {clipped or 'none'}")
    if args.ticks:
        print("   each second (MSPS):", " ".join(f"{r / 1e6:.3f}" for r in rates))
    last = ticks[-1]
    if last.get("_problems"):
        print("   problems:", json.dumps(last["_problems"])[:300])
    for l in opened[:2]:
        print("   log:", l[-300:])
    return not refused


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--trunk-pro", default=os.path.join(os.path.dirname(__file__), "../../target/release/trunk-pro"))
    ap.add_argument("--serial", default="")
    ap.add_argument("--center", type=float, default=462e6)
    ap.add_argument("--gain", type=float, default=30)
    ap.add_argument("--seconds", type=float, default=20)
    ap.add_argument("--modes", default=",".join(MODES))
    ap.add_argument("--stall", type=float, default=0, help="seconds to pause the recorder halfway (it overruns)")
    ap.add_argument("--expect-refused", type=lambda v: set(filter(None, v.split(","))), help="the modes this board should refuse (default: over-sc16,fast-sc16)")
    ap.add_argument("--rate", type=float, help="every mode at this rate (samples per second) instead of its own")
    ap.add_argument("--ticks", action="store_true", help="print the rate measured each second")
    ap.add_argument("--fpga", help="an FPGA image to load into the board's RAM first (bladeRF-cli -l)")
    args = ap.parse_args()
    if args.fpga:
        dev = ["-d", f"*:serial={args.serial}"] if args.serial else []
        subprocess.run(["bladeRF-cli", *dev, "-l", args.fpga], check=True, timeout=120)
    for line in board_versions(args.serial):
        print("#", line)
    ok = True
    with tempfile.TemporaryDirectory(prefix="bladerf-formats-") as tmp:
        for mode in args.modes.split(","):
            ok &= run(os.path.abspath(args.trunk_pro), mode.strip(), args, tmp)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
