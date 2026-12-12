#!/usr/bin/env python3
"""format-cost: the CPU a replay takes per second of air, by the capture's sample format.

    ./run.py                                    target/release/trunk-pro, 61.44 MSPS, 2 s captures
    ./run.py --against OLD_BIN                  and another build, run by turns
    ./run.py --rate 122.88e6 --seconds 1 --runs 5 --cpus 0-3,12-15

One synthetic capture (noise and an FM carrier) is written as cu8, cs16 and cf32, and each is
replayed (`trunk-pro replay … --fm`, as fast as it goes) with one FM channel. The time measured is
the replay process's user and kernel CPU time, divided by the capture's seconds (1.0: a whole core
to keep up), and from that the MSPS one core keeps up with. Each figure is the median of --runs.
Needs numpy.
"""
import argparse
import os
import resource
import statistics
import subprocess
import sys
import tempfile

import numpy as np


def capture(folder, rate, seconds, center):
    """The capture in each format: noise at about −30 dBFS and an FM carrier 1 MHz up, at −10 dBFS."""
    n = int(rate * seconds)
    rng = np.random.default_rng(1)
    t = np.arange(n) / rate
    tone = 0.3 * np.exp(1j * (2 * np.pi * 1e6 * t + 5 * np.sin(2 * np.pi * 1000 * t)))
    iq = (tone + 0.03 * (rng.standard_normal(n) + 1j * rng.standard_normal(n))).astype(np.complex64)
    inter = np.empty(2 * n, np.float32)
    inter[0::2], inter[1::2] = iq.real, iq.imag
    paths = {}
    for fmt, data in (
        ("cu8", np.clip(np.round(inter * 127.5 + 127.5), 0, 255).astype(np.uint8)),
        ("cs16", np.clip(np.round(inter * 32768), -32768, 32767).astype("<i2")),
        ("cf32", inter.astype("<f4")),
    ):
        paths[fmt] = os.path.join(folder, f"capture.{fmt}")
        data.tofile(paths[fmt])
    return paths


def cpu_seconds(cmd):
    """The user and kernel CPU time `cmd` took."""
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--trunk-pro", default=os.path.join(os.path.dirname(__file__), "../../target/release/trunk-pro"))
    ap.add_argument("--against", help="another build, replayed by turns with --trunk-pro")
    ap.add_argument("--rate", type=float, default=61.44e6)
    ap.add_argument("--seconds", type=float, default=2)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--formats", default="cu8,cs16,cf32")
    ap.add_argument("--cpus", help="replay on these CPUs only (taskset -c), e.g. one kind of core")
    args = ap.parse_args()
    builds = {"build": os.path.abspath(args.trunk_pro)}
    if args.against:
        builds["against"] = os.path.abspath(args.against)
    center = 462e6
    pin = ["taskset", "-c", args.cpus] if args.cpus else []
    with tempfile.TemporaryDirectory(prefix="format-cost-") as folder:
        paths = capture(folder, args.rate, args.seconds, center)
        took = {(b, f): [] for b in builds for f in args.formats.split(",")}
        for _ in range(args.runs):
            for fmt in args.formats.split(","):
                for name, binary in builds.items():
                    out = tempfile.mkdtemp(dir=folder)
                    cmd = [*pin, binary, "replay", paths[fmt], "--center", str(center), "--rate", str(args.rate), "--fm", str(center + 1e6), "--out", out, "--quiet"]
                    took[(name, fmt)].append(cpu_seconds(cmd) / args.seconds)
    print(f"{args.rate / 1e6:g} MSPS, {args.seconds:g} s captures, median of {args.runs}: CPU seconds per second of air (range), MSPS one core keeps up with")
    for fmt in args.formats.split(","):
        row = [f"{fmt:5}"]
        for name in builds:
            v = took[(name, fmt)]
            m = statistics.median(v)
            row.append(f"{name} {m:.3f} ({min(v):.3f}–{max(v):.3f}) {args.rate / 1e6 / m:.0f} MSPS")
        if args.against:
            a, b = statistics.median(took[("build", fmt)]), statistics.median(took[("against", fmt)])
            row.append(f"{100 * (a - b) / b:+.1f}% CPU, {100 * (b / a - 1):+.1f}% MSPS")
        print("  ".join(row))
    return 0


if __name__ == "__main__":
    sys.exit(main())
