#!/usr/bin/env python3
"""Make a pretend set of drives for previews: invented games with just enough
of a header to be recognised, and covers for some of them."""

import math
import random
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

FONT = "/usr/share/fonts/open-sans/OpenSans-Bold.ttf"


def xex(title_id):
    data = bytearray(0x60)
    data[:4] = b"XEX2"
    data[0x14:0x20] = struct.pack(">III", 1, 0x00040006, 0x40)
    data[0x4C:0x50] = struct.pack(">I", title_id)
    return bytes(data)


def xbe(title, title_id):
    data = bytearray(0x300)
    data[:4] = b"XBEH"
    data[0x104:0x108] = struct.pack("<I", 0x10000)
    data[0x118:0x11C] = struct.pack("<I", 0x10180)
    data[0x188:0x18C] = struct.pack("<I", title_id)
    name = title.encode("utf-16-le")
    data[0x18C:0x18C + len(name)] = name
    return bytes(data)


def cover(path, title, seed):
    random.seed(seed)
    w, h = 300, 416
    top = [random.randint(20, 235) for _ in range(3)]
    bottom = [random.randint(0, 90) for _ in range(3)]
    image = Image.new("RGB", (w, h))
    draw = ImageDraw.Draw(image)
    for y in range(h):
        t = y / h
        draw.line([(0, y), (w, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
    for _ in range(9):
        x, y, r = random.randint(0, w), random.randint(40, h), random.randint(20, 120)
        colour = tuple(random.randint(60, 255) for _ in range(3))
        sides = random.choice([3, 4, 6, 40])
        turn = random.random() * math.tau
        points = [(x + r * math.cos(turn + i * math.tau / sides), y + r * math.sin(turn + i * math.tau / sides)) for i in range(sides)]
        draw.polygon(points, outline=colour, width=random.randint(2, 9))
    draw.rectangle([0, 0, w, 34], fill=(245, 245, 245))
    draw.text((w / 2, 17), "FLUX PREVIEW", font=ImageFont.truetype(FONT, 17), fill=(60, 60, 60), anchor="mm")
    font = ImageFont.truetype(FONT, 38)
    words = title.upper().split()
    for i, word in enumerate(words):
        draw.text((w / 2, 250 + i * 46), word, font=font, fill=(255, 255, 255), anchor="mm", stroke_width=2, stroke_fill=(0, 0, 0))
    image.save(path, quality=90)


GAMES = [
    "Amber Drift", "Basalt Keep", "Cinder Run", "Deep Signal", "Echo Harbor", "Frost Line", "Glass Orchard",
    "Hollow Crown", "Iron Tide", "Jade Circuit", "Kite Season", "Lunar Freight", "Mosaic Heist",
]
ARCADE = ["Pixel Ranch", "Orbit Golf", "Tiny Tactics"]
ORIGINALS = ["Rust Valley", "Sky Courier"]
HOMEBREW = ["XeXMenu Clone", "Save Tool", "Network Kit"]
EMULATORS = ["Eight Bit Box", "Sixteen Bit Box"]


def main():
    root = Path(sys.argv[1])
    seed = 0
    for drive, folder, names, covered in [
        ("hdd", "Games", GAMES, 0.85),
        ("hdd", "Arcade", ARCADE, 0.4),
        ("hdd", "Originals", ORIGINALS, 0.5),
        ("usb", "Homebrew", HOMEBREW, 0.0),
        ("usb", "Emulators", EMULATORS, 0.0),
    ]:
        for i, name in enumerate(names):
            seed += 1
            game = root / drive / folder / name
            game.mkdir(parents=True, exist_ok=True)
            if folder == "Originals":
                (game / "default.xbe").write_bytes(xbe(name, 0x4D530000 + seed))
            else:
                (game / "default.xex").write_bytes(xex(0x4D530000 + seed))
            if covered and (i % 7) / 7 < covered:
                cover(game / "cover.jpg", name, seed)


if __name__ == "__main__":
    main()
