#!/usr/bin/env python3
"""Makes the dashboard's `icons` folder from a FreeStyle Dash 3 skin.

Usage: tools/extract_fsd_icons.py <Skins/Default.xzp> <out dir>

Copy the folder it writes beside flux.xex. The pictures belong to their
authors, so they are not part of this project. Needs Pillow.
"""

import io
import struct
import sys
from pathlib import Path

from PIL import Image

# Those the cards use; see `core/src/card_art.rs`.
NAMES = [
    "About", "Dvd", "Emulators", "FSDPlugIn", "Favs", "FileManager", "Homebrew", "KaiBuddy", "Nand",
    "RecentlyPlayed", "Settings", "Skins", "System", "XBLA", "Xbox1", "Xbox360", "XlinkKai",
]
# The size on a selected card at 1280x720.
SIZE = (262, 297)
# The blank figure for a profile without an avatar, and how tall the dashboard
# draws it.
SILHOUETTE = "Images\\Interface\\Dash Artwork\\AvatarSilhouette.png"
SILHOUETTE_HEIGHT = 456
# The skin's colour set for each folder written.
SETS = {"": "Green", "grey": "LightGrey"}


def entries(data):
    """The files of an XUIZ package: name to contents."""
    if data[:4] != b"XUIZ":
        sys.exit("not an .xzp package")
    table, count = struct.unpack_from(">IH", data, 0x10)
    base = 0x16 + table
    at = 0x16
    found = {}
    for _ in range(count):
        size, offset, length = struct.unpack_from(">IIB", data, at)
        name = data[at + 9 : at + 9 + 2 * length].decode("utf-16-be")
        found[name] = data[base + offset : base + offset + size]
        at += 9 + 2 * length
    return found


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    files = entries(Path(sys.argv[1]).read_bytes())
    out = Path(sys.argv[2])
    if SILHOUETTE not in files:
        sys.exit(f"the skin has no {SILHOUETTE}")
    # Its outline only, in white: the theme colours it.
    alpha = Image.open(io.BytesIO(files[SILHOUETTE])).convert("RGBA").getchannel("A")
    alpha = alpha.crop(alpha.point(lambda a: 255 if a > 16 else 0).getbbox())
    width = round(alpha.width * SILHOUETTE_HEIGHT / alpha.height)
    figure = Image.new("RGBA", (width, SILHOUETTE_HEIGHT), "white")
    figure.putalpha(alpha.resize(figure.size, Image.LANCZOS))
    for folder, colour in SETS.items():
        (out / folder).mkdir(parents=True, exist_ok=True)
        figure.save(out / folder / "AvatarSilhouette.png", optimize=True)
        for name in NAMES:
            entry = f"Images\\Interface\\Content Tabs\\ContentTabData\\Visuals\\{colour}\\Icons\\{name}.png"
            if entry not in files:
                sys.exit(f"the skin has no {entry}")
            image = Image.open(io.BytesIO(files[entry])).convert("RGBA")
            image.resize(SIZE, Image.LANCZOS).save(out / folder / f"{name}.png", optimize=True)
    print(f"{(len(NAMES) + 1) * len(SETS)} pictures in {out}")


if __name__ == "__main__":
    main()
