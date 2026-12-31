#!/usr/bin/env python3
"""Bake the fonts and icons the dashboard embeds.

Writes core/assets/fonts.bin, core/assets/fonts_hd.bin (the same glyphs for a
1080p screen) and core/assets/icons.bin. Both hold 8-bit
coverage; the dashboard expands it to premultiplied white textures and tints
it with vertex colors. Needs Pillow and the Open Sans fonts.

Format of the font files (little endian):
    "FNT1", u16 atlas width, u16 atlas height, u16 face count
    per face: u8 weight, u8 logical size, i16 ascent, i16 line height, u16 glyphs
        per glyph: u32 codepoint, u16 x, u16 y, u8 w, u8 h, i8 xoff, i8 yoff,
                   u16 advance in 1/64 pixel
    atlas width * height coverage bytes
Format of icons.bin:
    "ICN1", u16 atlas width, u16 atlas height, u16 cell size, u16 count,
    coverage bytes
"""

import math
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "core" / "assets"
FONT_DIR = Path("/usr/share/fonts/open-sans")

LIGHT, REGULAR, SEMIBOLD, BOLD = 0, 1, 2, 3
WEIGHT_FILES = {LIGHT: "OpenSans-Light.ttf", REGULAR: "OpenSans-Regular.ttf", SEMIBOLD: "OpenSans-Semibold.ttf", BOLD: "OpenSans-Bold.ttf"}
FACES = [(LIGHT, 30), (LIGHT, 56), (REGULAR, 17), (REGULAR, 22), (SEMIBOLD, 17), (SEMIBOLD, 26), (SEMIBOLD, 44), (BOLD, 60)]
CHARS = [chr(c) for c in range(32, 127)] + [chr(c) for c in range(160, 256)] + list("–—‘’“”•…€™")
# Sizes the themes scale text to, baked so that it is not stretched. They
# follow FACES, whose order is that of `Face`.
BETWEEN = [(REGULAR, 19), (REGULAR, 24), (REGULAR, 27), (REGULAR, 29), (REGULAR, 33)]
# Name, texels to a logical pixel, atlas width.
FONTS = [("fonts.bin", 1.0, 1024), ("fonts_hd.bin", 1.5, 2048)]
ATLAS_HEIGHT = 4096


def bake_fonts(name, density, atlas_width):
    atlas = Image.new("L", (atlas_width, ATLAS_HEIGHT), 0)
    x, y, row = 1, 1, 0
    faces = []
    for weight, size in FACES + BETWEEN:
        font = ImageFont.truetype(str(FONT_DIR / WEIGHT_FILES[weight]), size * density)
        ascent, descent = font.getmetrics()
        glyphs = []
        for ch in CHARS:
            left, top, right, bottom = font.getbbox(ch, anchor="ls")
            width, height = max(right - left, 0), max(bottom - top, 0)
            if x + width + 1 > atlas_width:
                x, y, row = 1, y + row + 1, 0
            if y + height + 1 > ATLAS_HEIGHT:
                sys.exit("font atlas is full")
            if width and height:
                cell = Image.new("L", (width, height), 0)
                ImageDraw.Draw(cell).text((-left, -top), ch, font=font, fill=255, anchor="ls")
                atlas.paste(cell, (x, y))
            advance = round(font.getlength(ch) * 64)
            glyphs.append(struct.pack("<IHHBBbbH", ord(ch), x, y, width, height, left, top, advance))
            if width:
                x += width + 1
                row = max(row, height)
        faces.append(struct.pack("<BBhhH", weight, size, ascent, ascent + descent, len(glyphs)) + b"".join(glyphs))
    used = y + row + 2
    atlas = atlas.crop((0, 0, atlas_width, used))
    header = struct.pack("<4sHHH", b"FNT1", atlas_width, used, len(faces))
    (OUT / name).write_bytes(header + b"".join(faces) + atlas.tobytes())
    print(f"{name}: atlas {atlas_width}x{used}")


# Icons are drawn at SCALE times the cell size on a 100x100 design grid and
# reduced, which antialiases them.
CELL = 192
SCALE = 4
UNIT = CELL * SCALE / 100


class Pen:
    def __init__(self):
        self.image = Image.new("L", (CELL * SCALE, CELL * SCALE), 0)
        self.draw = ImageDraw.Draw(self.image)

    def box(self, box):
        return [v * UNIT for v in box]

    def rect(self, x0, y0, x1, y1, radius=0, fill=255):
        self.draw.rounded_rectangle(self.box((x0, y0, x1, y1)), radius * UNIT, fill=fill)

    def frame(self, x0, y0, x1, y1, width, radius=0, fill=255):
        self.draw.rounded_rectangle(self.box((x0, y0, x1, y1)), radius * UNIT, outline=fill, width=round(width * UNIT))

    def circle(self, cx, cy, r, fill=255):
        self.draw.ellipse(self.box((cx - r, cy - r, cx + r, cy + r)), fill=fill)

    def ring(self, cx, cy, r, width, fill=255):
        self.draw.ellipse(self.box((cx - r, cy - r, cx + r, cy + r)), outline=fill, width=round(width * UNIT))

    def poly(self, points, fill=255):
        self.draw.polygon([(x * UNIT, y * UNIT) for x, y in points], fill=fill)

    def line(self, points, width, fill=255):
        scaled = [(x * UNIT, y * UNIT) for x, y in points]
        self.draw.line(scaled, fill=fill, width=round(width * UNIT), joint="curve")
        for x, y in (points[0], points[-1]):
            self.circle(x, y, width / 2, fill)

    def arc(self, cx, cy, r, start, end, width, fill=255):
        self.draw.arc(self.box((cx - r, cy - r, cx + r, cy + r)), start, end, fill=fill, width=round(width * UNIT))

    def finish(self):
        return self.image.resize((CELL, CELL), Image.LANCZOS)


def disc(p):
    p.circle(50, 50, 40)
    # Two reflection wedges and the hub.
    for start in (200, 20):
        p.draw.pieslice(p.box((14, 14, 86, 86)), start, start + 28, fill=150)
    p.circle(50, 50, 15, 0)
    p.ring(50, 50, 11, 3.5)


def gamepad(p):
    p.rect(18, 28, 82, 62, 17)
    p.circle(23, 58, 17)
    p.circle(77, 58, 17)
    p.rect(27, 41, 45, 47, 1, 0)
    p.rect(33, 35, 39, 53, 1, 0)
    for dx, dy in ((0, -7), (7, 0), (0, 7), (-7, 0)):
        p.circle(66 + dx, 45 + dy, 3.6, 0)


def arcade(p):
    p.rect(14, 62, 86, 84, 8)
    p.rect(44, 36, 52, 66, 3)
    p.circle(48, 30, 15)
    p.circle(68, 73, 5.5, 0)
    p.circle(30, 73, 3.5, 0)
    p.circle(43, 25, 4, 120)


def classic(p):
    p.circle(50, 50, 34)
    p.ring(50, 50, 42, 3)
    p.line([(37, 37), (63, 63)], 10, 0)
    p.line([(63, 37), (37, 63)], 10, 0)


def homebrew(p):
    # A wrench across a screwdriver.
    p.line([(28, 72), (62, 38)], 12)
    p.circle(68, 32, 17)
    p.poly([(66, 34), (96, 20), (80, 4), (64, 24)], 0)
    p.circle(27, 73, 9)
    p.circle(27, 73, 3.5, 0)
    p.line([(26, 24), (50, 48)], 5.5)
    p.poly([(14, 16), (20, 10), (32, 22), (26, 28)])
    p.line([(56, 54), (76, 74)], 13)


def emulator(p):
    p.rect(26, 26, 74, 74, 8)
    p.rect(38, 38, 62, 62, 3, 0)
    p.rect(44, 44, 56, 56, 2)
    for t in (36, 50, 64):
        p.rect(t - 3, 12, t + 3, 27, 2)
        p.rect(t - 3, 73, t + 3, 88, 2)
        p.rect(12, t - 3, 27, t + 3, 2)
        p.rect(73, t - 3, 88, t + 3, 2)


def folder(p):
    p.rect(12, 22, 48, 40, 5)
    p.rect(12, 30, 88, 78, 7)
    p.rect(12, 40, 88, 43, 0, 110)


def file(p):
    p.poly([(26, 12), (60, 12), (76, 28), (76, 88), (26, 88)])
    p.poly([(60, 12), (60, 28), (76, 28)], 120)
    for y in (44, 56, 68):
        p.rect(36, y, 66, y + 5, 2, 0)


def gear(p):
    points = []
    teeth = 8
    for i in range(teeth):
        base = i * 2 * math.pi / teeth
        for angle, radius in ((-0.26, 30), (-0.15, 42), (0.15, 42), (0.26, 30)):
            points.append((50 + radius * math.cos(base + angle), 50 + radius * math.sin(base + angle)))
    p.poly(points)
    p.circle(50, 50, 31)
    p.circle(50, 50, 13, 0)


def info(p):
    p.circle(50, 50, 40)
    p.circle(50, 31, 7, 0)
    p.rect(44, 43, 56, 73, 3, 0)


def power(p):
    p.arc(50, 53, 34, -60, 240, 10)
    p.line([(50, 14), (50, 48)], 10)


def home(p):
    p.poly([(50, 12), (92, 50), (80, 50), (80, 84), (20, 84), (20, 50), (8, 50)])
    p.rect(42, 60, 58, 85, 2, 0)


def star(p):
    points = []
    for i in range(10):
        radius = 42 if i % 2 == 0 else 18
        angle = -math.pi / 2 + i * math.pi / 5
        points.append((50 + radius * math.cos(angle), 53 + radius * math.sin(angle)))
    p.poly(points)


def palette(p):
    p.circle(50, 50, 40)
    p.circle(64, 68, 11, 0)
    p.circle(88, 66, 9, 0)
    for x, y in ((30, 40), (47, 28), (68, 34), (31, 63)):
        p.circle(x, y, 7, 0)


def monitor(p):
    p.rect(10, 18, 90, 70, 7)
    p.rect(17, 25, 83, 63, 2, 0)
    p.rect(44, 68, 56, 80)
    p.rect(28, 78, 72, 85, 3)


def thermometer(p):
    p.rect(40, 10, 60, 70, 10)
    p.circle(50, 72, 18)
    p.rect(46, 18, 54, 70, 4, 0)
    p.circle(50, 72, 10, 0)
    p.rect(47, 40, 53, 72, 2)
    p.circle(50, 72, 7)
    for y in (24, 36, 48):
        p.rect(64, y, 76, y + 5, 2)


def hdd(p):
    p.rect(14, 24, 86, 76, 9)
    p.rect(22, 60, 78, 64, 2, 0)
    p.circle(70, 70, 3, 0)
    p.circle(30, 70, 3, 0)
    p.ring(44, 43, 12, 3, 0)


def usb(p):
    p.rect(32, 36, 68, 90, 8)
    p.rect(38, 10, 62, 38, 2)
    p.rect(43, 17, 48, 27, 0, 0)
    p.rect(52, 17, 57, 27, 0, 0)


def person(p):
    p.circle(50, 30, 18)
    p.rect(20, 54, 80, 110, 27)
    p.rect(0, 88, 100, 100, 0, 0)


def eject(p):
    p.poly([(50, 18), (86, 60), (14, 60)])
    p.rect(14, 68, 86, 82, 4)


def refresh(p):
    p.arc(50, 50, 33, 40, 330, 10)
    p.poly([(66, 14), (94, 30), (66, 44)])


def network(p):
    p.ring(50, 50, 39, 6)
    p.draw.ellipse(p.box((31, 11, 69, 89)), outline=255, width=round(5 * UNIT))
    p.line([(13, 50), (87, 50)], 5)
    p.line([(20, 29), (80, 29)], 4)
    p.line([(20, 71), (80, 71)], 4)


def clock(p):
    p.ring(50, 50, 40, 8)
    p.line([(50, 26), (50, 50), (67, 60)], 7)


def play(p):
    p.poly([(28, 16), (84, 50), (28, 84)])


def grid(p):
    for x in (14, 54):
        for y in (14, 54):
            p.rect(x, y, x + 32, y + 32, 6)


def trash(p):
    p.rect(22, 24, 78, 34, 3)
    p.rect(40, 14, 60, 26, 3)
    p.poly([(28, 38), (72, 38), (68, 88), (32, 88)])
    for x in (41, 50, 59):
        p.rect(x - 2, 47, x + 2, 78, 2, 0)


def glow(p):
    size = CELL * SCALE
    ramp = Image.radial_gradient("L").resize((size, size))
    # radial_gradient is 0 at the center and 255 at the corner distance of
    # its half width; invert and ease it.
    p.image = ramp.point(lambda v: round(255 * max(0.0, 1 - v / 128) ** 2))


def bokeh(p):
    p.circle(50, 50, 44, 90)
    p.ring(50, 50, 44, 5, 255)
    p.image = p.image.filter(ImageFilter.GaussianBlur(UNIT * 0.8))


def rings(p):
    for r, level in ((46, 255), (34, 160), (22, 220), (10, 120)):
        p.ring(50, 50, r, 3.5, level)


def tray_disc(p):
    p.circle(50, 50, 40)
    # Two pairs of slits through to whatever is behind, and the hole.
    for start, sweep in ((222, 23), (200, 5), (42, 23), (20, 5)):
        p.draw.pieslice(p.box((8, 8, 92, 92)), start, start + sweep, fill=0)
    p.circle(50, 50, 11, 0)


def ring(p):
    p.ring(50, 50, 46, 7)


def target(p):
    p.ring(50, 50, 46, 9)
    p.circle(50, 50, 22)
    p.circle(50, 50, 9, 0)


def dot(p):
    p.circle(50, 50, 46)


def silhouette(p):
    """A standing figure, for where the console's avatar will be."""
    # Head, neck and a shaggy mop.
    p.circle(50, 17, 11)
    p.poly([
        (50, 1), (58, 3), (63, 8), (65, 15), (64.5, 21), (68, 27), (62.5, 25.5), (62, 30), (57, 24),
        (43, 24), (38, 30), (37.5, 25.5), (32, 27), (35.5, 21), (35, 15), (37, 8), (42, 3),
    ])
    p.rect(47, 24, 53, 33, 1)
    # Body and arms.
    p.poly([(41, 31), (59, 31), (62, 36), (57, 47), (56, 56), (44, 56), (43, 47), (38, 36)])
    for shoulder, elbow, hand in (((40, 34), (36, 47), (34.5, 60)), ((60, 34), (64, 47), (65.5, 60))):
        p.line([shoulder, elbow], 5)
        p.line([elbow, hand], 4.2)
        p.circle(hand[0], hand[1] + 1.5, 2.9)
    # Legs and shoes.
    p.poly([(44, 54), (51, 54), (48, 74), (46.5, 91), (39, 91), (42, 72)])
    p.poly([(49, 54), (56, 54), (58, 72), (61, 91), (53.5, 91), (52, 74)])
    p.draw.ellipse(p.box((33, 89, 48, 97)), fill=255)
    p.draw.ellipse(p.box((52, 89, 67, 97)), fill=255)


def orb_mark(p):
    # Two tapering strokes crossing on a sphere.
    p.poly([(14, 18), (26, 10), (54, 40), (88, 80), (76, 90), (44, 58)])
    p.poly([(86, 18), (74, 10), (46, 40), (12, 80), (24, 90), (56, 58)])
    p.poly([(36, 30), (50, 46), (64, 30), (50, 22)], 0)


def cheat(p):
    # A bolt.
    p.poly([(58, 6), (20, 56), (46, 56), (36, 94), (80, 40), (53, 40), (68, 6)])


ICONS = [
    disc, gamepad, arcade, classic, homebrew, emulator,
    folder, file, gear, info, power, home,
    star, palette, monitor, thermometer, hdd, usb,
    person, eject, refresh, network, clock, play,
    grid, trash, glow, bokeh, rings,
    tray_disc, ring, target, dot, silhouette, orb_mark, cheat,
]


def bake_icons():
    columns = 6
    rows = math.ceil(len(ICONS) / columns)
    atlas = Image.new("L", (columns * CELL, rows * CELL), 0)
    for index, icon in enumerate(ICONS):
        pen = Pen()
        icon(pen)
        atlas.paste(pen.finish(), ((index % columns) * CELL, (index // columns) * CELL))
    header = struct.pack("<4sHHHH", b"ICN1", atlas.width, atlas.height, CELL, len(ICONS))
    (OUT / "icons.bin").write_bytes(header + atlas.tobytes())
    if "--preview" in sys.argv:
        atlas.save(ROOT / "preview" / "out" / "icons.png")
    print(f"icons.bin: atlas {atlas.width}x{atlas.height}, {len(ICONS)} icons")


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    for font in FONTS:
        bake_fonts(*font)
    bake_icons()
