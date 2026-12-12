#!/usr/bin/env python3
"""bladerf-formats: record from a bladeRF with each sample format, with and without oversampling,
and say what the recorder measured: the rate the samples came at, samples dropped (by the radio,
by the queue), the peak level, and what it logged opening the board.

    ./check.py                                   every mode, the first bladeRF, 20 s each
    ./check.py --modes sc8,over --seconds 60     just these
    ./check.py --serial 946bb0a2 --center 462e6 --trunk-pro target/release/trunk-pro
    ./check.py --modes sc16 --stall 0.5          pause the recorder halfway: the board overruns, and
                                                 what's counted dropped shows the timestamps work
    ./check.py --modes soapy,soapy-fast          the board through SoapySDR (SoapyBladeRF), 10 and 61.44 MSPS
    ./check.py --radio b200='{"type": "usrp", "wireFormat": "sc12"}' --rate 30.72e6
                                                 another radio (a USRP here), measured the same way
    ./check.py --modes over-sc12 --threads       also each busy thread's CPU (user, kernel) and page faults
    ./check.py --modes over-sc12 --cpus 4-11     the recorder on these CPUs only: builds compared on the
                                                 same kind of core (a hybrid CPU's big or small ones)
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
    # The same board through SoapySDR (SoapyBladeRF): not in the default run.
    "soapy": (10e6, {"type": "soapy"}, False),
    "soapy-fast": (61.44e6, {"type": "soapy"}, False),
}


def board_versions(serial):
    """libbladeRF's, the board's firmware's and its FPGA image's versions, as bladeRF-cli says them."""
    dev = ["-d", f"*:serial={serial}"] if serial else []
    out = subprocess.run(["bladeRF-cli", *dev, "-e", "version; info"], capture_output=True, text=True, timeout=60)
    keep = ("libbladeRF", "Firmware", "FPGA version", "Board", "Serial", "USB speed")
    return [l.strip() for l in (out.stdout + out.stderr).splitlines() if l.strip().startswith(keep)]


def threads(pid):
    """Each thread of `pid`: its name, user and kernel CPU time (s) and minor page faults so far."""
    tick = os.sysconf("SC_CLK_TCK")
    out = {}
    for tid in os.listdir(f"/proc/{pid}/task"):
        try:
            stat = open(f"/proc/{pid}/task/{tid}/stat").read()
        except OSError:
            continue
        name, rest = stat[stat.index("(") + 1:stat.rindex(")")], stat[stat.rindex(")") + 2:].split()
        out[tid] = (name, int(rest[11]) / tick, int(rest[12]) / tick, int(rest[7]))
    return out


def thread_report(a, b):
    """The threads busy between snapshots `a` and `b` ((time, threads())): % of a core in user and
    kernel time, and minor page faults per second."""
    (ta, ra), (tb, rb) = a, b
    dt = tb - ta
    rows = []
    for tid, (name, user, system, faults) in rb.items():
        if tid in ra:
            _, u0, s0, f0 = ra[tid]
            rows.append((name, 100 * (user - u0) / dt, 100 * (system - s0) / dt, (faults - f0) / dt))
    return [r for r in sorted(rows, key=lambda r: -(r[1] + r[2])) if r[1] + r[2] >= 2]


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


async def watch(port, seconds, pid=None, stall=0, cpu=False):
    """Start recording, then the source's stats each tick over `seconds`, and any error. Counters come
    as rates per second (`samples`, `dropped`…), levels as they are (`peak`, `clipPct`). `cpu`: also
    the threads' CPU time from the third tick to the end (`threads`), for `thread_report`."""
    url = f"ws://127.0.0.1:{port}/api/ws"
    for _ in range(100):
        try:
            ws = await websockets.connect(url, max_size=None, open_timeout=2)
            break
        except OSError:
            await asyncio.sleep(0.2)
    else:
        return None, "the recorder didn't answer", []
    async with ws:
        await ws.send(json.dumps({"type": "start"}))
        ticks = []
        error = None
        snaps = []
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
                if cpu and len(ticks) == 3:
                    snaps.append((time.monotonic(), threads(pid)))
                if stall and len(ticks) == int(seconds / 2):
                    os.kill(pid, signal.SIGSTOP)
                    time.sleep(stall)
                    os.kill(pid, signal.SIGCONT)
        if snaps:
            snaps.append((time.monotonic(), threads(pid)))
        await ws.send(json.dumps({"type": "quit"}))
        return ticks, error, snaps


def get(v, name):
    return next((x for k, x in (v or {}).items() if k.endswith("/" + name)), None)


def run(binary, mode, args, tmp):
    rate, extra, refused = MODES.get(mode, (10e6, {}, False))
    rate = args.rate or rate
    if args.expect_refused is not None:
        refused = mode in args.expect_refused
    folder = tempfile.mkdtemp(prefix=mode + "-", dir=tmp)
    if mode in args.radios:
        source = {"centerHz": args.center, "rateHz": rate, "gainDb": args.gain, **args.radios[mode]}
        rate = source["rateHz"]
        extra = args.radios[mode]
    elif extra.get("type") == "soapy":
        device = "driver=bladerf" + (f",serial={args.serial}" if args.serial else "")
        source = {"type": "soapy", "args": device, "centerHz": args.center, "rateHz": rate, "agc": False, "gainDb": args.gain}
    else:
        source = {"type": "bladerf", "serial": args.serial, "centerHz": args.center, "rateHz": rate, "gainDb": args.gain, **extra}
    config = {"sources": [source], "conventional": [{"shortName": "check", "channels": [{"freqHz": args.center + 1e6, "mode": "fm"}]}]}
    path = os.path.join(folder, "config.json")
    with open(path, "w") as f:
        json.dump(config, f)
    port = free_port()
    log = open(os.path.join(folder, "trunk-pro.log"), "w")
    pin = ["taskset", "-c", args.cpus] if args.cpus else []
    p = subprocess.Popen([*pin, binary, "serve", "--config", path, "--port", str(port), "--bind", "127.0.0.1", "--no-open"], stdout=log, stderr=subprocess.STDOUT)
    try:
        ticks, error, snaps = asyncio.run(watch(port, args.seconds, p.pid, args.stall, args.threads))
    finally:
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            p.terminate()
            p.wait(10)
        log.close()
    lines = open(os.path.join(folder, "trunk-pro.log")).read().splitlines()
    opened = [l for l in lines if any(k in l for k in ("bladeRF", "SoapySDR", "USRP", "UHD", "Source 1"))]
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
    if len(snaps) == 2:
        print("   threads (% of a core user + kernel, minor faults/s):", ", ".join(f"{n} {u:.0f}+{k:.0f}% {f:,.0f}" for n, u, k, f in thread_report(*snaps)))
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
    ap.add_argument("--modes", help="the modes to run (default: every bladeRF one; with --radio, those radios)")
    ap.add_argument("--radio", action="append", default=[], metavar="NAME=JSON", help="also a mode NAME: a source with these settings (JSON); centerHz, rateHz and gainDb default to --center, --rate (else 10 MSPS) and --gain")
    ap.add_argument("--stall", type=float, default=0, help="seconds to pause the recorder halfway (it overruns)")
    ap.add_argument("--expect-refused", type=lambda v: set(filter(None, v.split(","))), help="the modes this board should refuse (default: over-sc16,fast-sc16)")
    ap.add_argument("--rate", type=float, help="every mode at this rate (samples per second) instead of its own")
    ap.add_argument("--ticks", action="store_true", help="print the rate measured each second")
    ap.add_argument("--threads", action="store_true", help="print each busy thread's CPU time (user, kernel) and page faults")
    ap.add_argument("--cpus", help="run the recorder on these CPUs only (taskset -c), e.g. one kind of core")
    ap.add_argument("--fpga", help="an FPGA image to load into the board's RAM first (bladeRF-cli -l)")
    args = ap.parse_args()
    args.radios = {}
    for r in args.radio:
        name, _, settings = r.partition("=")
        args.radios[name] = json.loads(settings)
    if args.modes is None:
        args.modes = ",".join(args.radios) if args.radios else ",".join(m for m in MODES if not m.startswith("soapy"))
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
