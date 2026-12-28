#!/usr/bin/env python3
"""Windows' icons by the clock (tray-recording.ico, tray-idle.ico, tray-trouble.ico), from icon.svg.

    python3 packaging/icons/tray.py

Needs rsvg-convert (librsvg). The app's tile without the margin around it, there being 16 pixels:
idle has a grey mark, trouble a red dot."""

import pathlib
import struct
import subprocess

HERE = pathlib.Path(__file__).resolve().parent
SIZES = [16, 20, 24, 32, 40, 48]
CROP = 'viewBox="96 96 832 832"'
DOT = '<circle cx="768" cy="256" r="150" fill="#ff5d52" stroke="#0d1117" stroke-width="40"/></svg>'


def png(svg: str, size: int) -> bytes:
    return subprocess.run(["rsvg-convert", "-w", str(size), "-h", str(size)], input=svg.encode(), check=True, capture_output=True).stdout


def swap(svg: str, old: str, new: str) -> str:
    assert old in svg, f"icon.svg has no {old}"
    return svg.replace(old, new)


tile = swap((HERE / "icon.svg").read_text(), 'viewBox="0 0 1024 1024"', CROP)
for name, svg in {
    "recording": tile,
    "idle": swap(tile, "#3fb6ff", "#8b96a3"),
    "trouble": swap(tile, "</svg>", DOT),
}.items():
    images = [png(svg, s) for s in SIZES]
    head, at = struct.pack("<HHH", 0, 1, len(images)), 6 + 16 * len(images)
    for size, data in zip(SIZES, images):
        head += struct.pack("<BBBBHHII", size, size, 0, 0, 1, 32, len(data), at)
        at += len(data)
    (HERE / f"tray-{name}.ico").write_bytes(head + b"".join(images))
