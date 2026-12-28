#!/usr/bin/env python3
"""Bakes the list of games Get Games offers into core/assets/games.bin.

    python3 tools/gen_games.py [folder]

Asks archive.org for what each item of the collection holds, or reads it from
`digital_part1.json`, `a_part1.json` and so on in `folder`. The file is raw
deflate of one line a file: the item, the size in bytes and the name, with tabs
between.
"""

import json
import pathlib
import sys
import urllib.request
import zlib

# The digital games, then the disc images, by their first letter.
ITEMS = [f"digital_part{n}" for n in range(1, 8)] + """
    numberssymbols a_part1 a_part2 b_part1 b_part2 c_part1 c_part2 d_part1 d_part2 d_part3 e f_part1
    f_part2 g h i j k l m_part1 m_part2 n_part1 n_part2 o p q r s_part1 s_part2 t_part1 t_part2 u v w
    x_part1 x_part2 y z""".split()
URL = "https://archive.org/metadata/microsoft_xbox360_{}"
OUT = pathlib.Path(__file__).resolve().parent.parent / "core" / "assets" / "games.bin"


def metadata(item, folder):
    if folder:
        return json.loads((folder / f"{item}.json").read_bytes())
    request = urllib.request.Request(URL.format(item), headers={"User-Agent": "flux-gen"})
    with urllib.request.urlopen(request, timeout=180) as answer:
        return json.load(answer)


def wanted(item, file, size):
    name = file.get("name", "")
    if size <= 0 or set(name) & set("\t\r\n/"):
        return False
    if name.endswith(".zip"):
        return True
    # A disc image or two were put up without the ending.
    return not item.startswith("digital") and file.get("source") == "original" and size > 1 << 30


def main():
    folder = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
    lines = []
    for item in ITEMS:
        found = []
        for file in metadata(item, folder).get("files", []):
            size = int(file.get("size", 0))
            if wanted(item, file, size):
                found.append(f"{item}\t{size}\t{file['name']}\n")
        # An empty item is a failed answer, not a smaller collection.
        if not found:
            sys.exit(f"{item} listed nothing: games.bin is unchanged")
        print(f"{item}: {len(found)} files")
        lines += sorted(found, key=lambda line: line.split("\t")[2])
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    packed = packer.compress("".join(lines).encode()) + packer.flush()
    OUT.write_bytes(packed)
    print(f"{len(lines)} files, {len(packed) // 1024} KB in {OUT}")


if __name__ == "__main__":
    main()
