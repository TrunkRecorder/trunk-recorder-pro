#!/usr/bin/env python3
"""Make the DMG window's two built files, after editing background.svg or the layout below.

    python3 -m venv /tmp/dmg && /tmp/dmg/bin/pip install ds_store==1.3.4 mac_alias==2.2.4
    /tmp/dmg/bin/python packaging/macos/dmg/make.py      # on a Mac, with rsvg-convert (brew install librsvg)

    background.tiff   background.svg at 1x and 2x (Retina)
    DS_Store          what Finder reads: window size, icon places, and which picture is behind them

Both are in git, so a release build needs neither Finder nor these packages: package.sh copies them in.
"""
import os
import subprocess
import tempfile

from ds_store import DSStore
from mac_alias import Alias

# As package.sh names them. The background is found by volume name and path.
VOLUME = "Trunk Recorder Pro"
BACKGROUND = ".background.tiff"
# Finder points, on background.svg's canvas; icons by their middle.
SIZE = (660, 420)
TITLE_BAR = 28
ICON = 112
ICONS = {
    "Trunk Recorder Pro.app": (170, 164),
    "Applications": (490, 164),
    BACKGROUND: (330, 640),  # out of view, for a Finder set to show hidden files
}

here = os.path.dirname(os.path.abspath(__file__))
tiff = os.path.join(here, "background.tiff")
store = os.path.join(here, "DS_Store")


def run(*cmd):
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)


def render(tmp):
    tiffs = []
    for scale in (1, 2):
        png, page = os.path.join(tmp, f"{scale}x.png"), os.path.join(tmp, f"{scale}x.tiff")
        run("rsvg-convert", "-w", str(SIZE[0] * scale), "-h", str(SIZE[1] * scale), "-o", png, os.path.join(here, "background.svg"))
        # The 2x page says 144 dpi: that makes it the same size in points, for Retina.
        dpi = str(72 * scale)
        run("sips", "-s", "format", "tiff", "-s", "dpiWidth", dpi, "-s", "dpiHeight", dpi, png, "--out", page)
        tiffs.append(page)
    # (Not -cathidpicheck: on macOS 27 it writes both pages as 72 dpi.)
    run("tiffutil", "-cat", *tiffs, "-out", tiff)
    info = subprocess.run(["tiffutil", "-info", tiff], check=True, capture_output=True, text=True).stdout
    if "Resolution: 144, 144" not in info:
        raise SystemExit("The 2x page isn't 144 dpi: Finder would show it at twice the size.")


def background_alias(tmp):
    """An alias to the background on a mounted volume of the DMG's name, as Finder would write it."""
    mount = f"/Volumes/{VOLUME}"
    if os.path.exists(mount):
        raise SystemExit(f"Eject {mount} first: the volume made here needs its name.")
    src = os.path.join(tmp, "src")
    os.mkdir(src)
    run("cp", tiff, os.path.join(src, BACKGROUND))
    dmg = os.path.join(tmp, "layout.dmg")
    run("hdiutil", "create", "-volname", VOLUME, "-srcfolder", src, "-fs", "HFS+", "-format", "UDZO", dmg)
    run("hdiutil", "attach", "-nobrowse", "-readonly", dmg)
    try:
        return Alias.for_file(os.path.join(mount, BACKGROUND)).to_bytes()
    finally:
        run("hdiutil", "detach", mount)


def layout(alias):
    if os.path.exists(store):
        os.remove(store)
    with DSStore.open(store, "w+") as d:
        d["."]["vSrn"] = ("long", 1)
        d["."]["bwsp"] = {
            "WindowBounds": "{{200, 200}, {%d, %d}}" % (SIZE[0], SIZE[1] + TITLE_BAR),
            "ContainerShowSidebar": False,
            "PreviewPaneVisibility": False,
            "ShowPathbar": False,
            "ShowSidebar": False,
            "ShowStatusBar": False,
            "ShowTabView": False,
            "ShowToolbar": False,
            "SidebarWidth": 180,
        }
        d["."]["icvp"] = {
            "viewOptionsVersion": 1,
            "backgroundType": 2,
            "backgroundImageAlias": alias,
            "backgroundColorRed": 1.0,
            "backgroundColorGreen": 1.0,
            "backgroundColorBlue": 1.0,
            "arrangeBy": "none",
            "gridOffsetX": 0.0,
            "gridOffsetY": 0.0,
            "gridSpacing": 100.0,
            "iconSize": float(ICON),
            "textSize": 13.0,
            "labelOnBottom": True,
            "showIconPreview": True,
            "showItemInfo": False,
            "scrollPositionX": 0.0,
            "scrollPositionY": 0.0,
        }
        d["."]["icvl"] = (b"type", b"icnv")
        for name, at in ICONS.items():
            d[name]["Iloc"] = at


with tempfile.TemporaryDirectory() as tmp:
    render(tmp)
    layout(background_alias(tmp))
print(f"wrote {tiff}\nwrote {store}")
