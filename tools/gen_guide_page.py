#!/usr/bin/env python3
"""Writes menu/src/trainer.xur, the trainer menu's page in the Guide.

    python3 tools/gen_guide_page.py

A page put together object by object is never drawn by the Guide; one loaded
from a scene file is. This writes such a file (XUI's binary format, version 8)
holding only Flux's own layout, placed where the Guide's settings pages have
their things. It names the Guide's classes and looks; nothing is copied from
the console's files.
"""
import os
import struct

ROWS = 11  # flux_menu::PAGE_ROWS
ROW = 28
# Stands for the checkbox's class, whose digits the module fills in.
CHECKBOX = "FluxCheck000000000"
# Where each property is in its class's mask.
ID, WIDTH, HEIGHT, POSITION, ANCHOR = 0, 1, 2, 3, 9
CLASS, VISUAL, NAV_SCENE, TEXT = 0, 1, 3, 10


def packed(value):
    if value < 0xF0:
        return bytes([value])
    if value < 0xF00:
        return bytes([0xF0 | value >> 8, value & 0xFF])
    return b"\xff" + struct.pack(">I", value)


class File:
    def __init__(self):
        self.strings, self.vectors, self.floats = [], [], []
        self.objects = self.values = self.arrays = self.depth = 0

    def index(self, table, item, first=0):
        if item not in table:
            table.append(item)
        return table.index(item) + first

    def value(self, item):
        if isinstance(item, str):
            return self.index(self.strings, item, 1) if item else 0
        if isinstance(item, float):
            return self.index(self.floats, item)
        if isinstance(item, tuple):
            return self.index(self.vectors, item)
        return item

    def object(self, depth, cls, levels, children=()):
        """`levels` has a dict of {bit: value} for each class it descends from."""
        self.objects += 1
        self.depth = max(self.depth, depth)
        count = sum(len(level) for level in levels)
        out = packed(self.value(cls)) + bytes([(1 if count else 0) | (2 if children else 0)])
        if count:
            self.arrays += 1
            self.values += count
            out += packed(count)
            for level in levels:
                out += packed(sum(1 << bit for bit in level))
                out += b"".join(packed(self.value(level[bit])) for bit in sorted(level))
        if children:
            out += packed(len(children))
            out += b"".join(self.object(depth + 1, *child) for child in children)
        return out

    def build(self, root):
        data = self.object(0, *root)
        text = b"".join(s.encode() + b"\0" for s in self.strings)
        sections = [
            (b"STRN", struct.pack(">IH", len(text), len(self.strings)) + text),
            (b"VECT", b"".join(struct.pack(">3f", x, y, 0) for x, y in self.vectors)),
            (b"FLOT", b"".join(struct.pack(">f", f) for f in self.floats)),
            (b"DATA", data),
        ]
        counts = [self.objects, self.values, self.arrays, 0, 0, 0, 0, 0, 0, 0, 0, self.depth]
        counts = b"".join(packed(n) for n in counts)
        at = 20 + len(counts) + 12 * len(sections)
        table = b""
        for tag, body in sections:
            table += tag + struct.pack(">II", at, len(body))
            at += len(body)
        head = b"XUIB" + struct.pack(">IIHIH", 8, 0, 0x000E, at, len(sections))
        return head + counts + table + b"".join(body for _, body in sections)


def element(name, width, height, x, y, **more):
    level = {ID: name, WIDTH: float(width), HEIGHT: float(height), POSITION: (float(x), float(y))}
    if "anchor" in more:
        level[ANCHOR] = more["anchor"]
    return level


def label(name, visual, box, text=""):
    control = {VISUAL: visual} if visual else {}
    if text:
        control[TEXT] = text
    return ("XuiLabel", [element(name, *box), control, {}])


def page():
    children = [
        # Behind the list, the white of the Guide's middle blade.
        ("XuiControl", [element("fluxPanel", 308, 373, 126, 50), {VISUAL: "HUD_Bladedark"}]),
        label("graphic_metapane", "RightPanelShader", (287, 350, 425, 61)),
        # B goes back through this button, which the Guide's pages keep off the screen.
        ("XuiBackButton", [element("btnB", 420, 40, 119, 613, anchor=0), {VISUAL: "legend_B", NAV_SCENE: "fluxTrainer", TEXT: "Back"}, {0: 0x5841}, {}]),
        # The hints under the panels. The look puts the letter on its button at this width.
        label("fluxSelect", "legend_A", (160, 40, 159, 415), "Select"),
        label("fluxBack", "legend_B", (160, 40, 229, 415), "Back"),
    ]
    for row in range(ROWS):
        control = {CLASS: CHECKBOX, VISUAL: "XuiCheckbox", TEXT: "Cheat"}
        children.append(("XuiCheckbox", [element(f"flux{row}", 287, ROW, 138, 62 + ROW * row), control, {}]))
    children.append(label("fluxAbout", "Label_BodyWhite", (249, 300, 443, 73)))
    children.append(label("labHeading", "Label_Head", (272, 26, 156, 36), "Trainer"))
    scene = (
        "HUDScene",
        [
            {ID: "fluxTrainer", WIDTH: 852.0, HEIGHT: 480.0},
            {},
            # The row with the highlight at first, and how it fades.
            {0: "flux0", 1: "FadeOut", 2: "FadeIn", 3: "FadeOut", 4: "FadeIn"},
            {0: "fluxTrainerScene", 1: "Select", 2: "Back"},
        ],
        children,
    )
    return ("XuiCanvas", [{WIDTH: 852.0, HEIGHT: 480.0}, {}], [scene])


if __name__ == "__main__":
    path = os.path.join(os.path.dirname(__file__), "..", "menu", "src", "trainer.xur")
    built = File().build(page())
    with open(path, "wb") as out:
        out.write(built)
    print(f"{len(built)} bytes")
