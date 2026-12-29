#!/usr/bin/env python3
"""Bakes the list of games Get Games offers into core/assets/games.bin.

    python3 tools/gen_games.py [folder]
    python3 tools/gen_games.py --ids

Asks archive.org for what each item of the collection holds, or reads it from
`digital_part1.json`, `a_part1.json` and so on in `folder`. The file is raw
deflate of one line a file: the item, the size in bytes, the title id if it is
known and the name, with tabs between.

The title ids are in `title_ids.tsv`, so that a game's cover can be fetched
before the game is here to say what it is. They were matched by name with
XboxUnity's list and Microsoft's catalogue, and the unlike ones by hand. With
`--ids` they are put in the list there is, and the Archive is not asked.
"""

import json
import pathlib
import re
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
IDS = pathlib.Path(__file__).resolve().parent / "title_ids.tsv"


def title_ids():
    """The ids by the kind of game and its name."""
    rows = (line.split("\t") for line in IDS.read_text().splitlines())
    return {(kind, name): title_id for kind, title_id, name in rows}


def title_id(ids, item, name):
    """The id of the game in the file `name`, or nothing."""
    tags = r"( \([^()]*\))+$"
    file = name.removesuffix(".zip")
    head, dash, rest = re.sub(tags, "", file).partition(" - ")
    for article in ("The", "A", "An"):
        if head.endswith(f", {article}"):
            head = f"{article} {head[:-len(article) - 2]}"
            break
    kind = "disc"
    if item.startswith("digital"):
        found = re.search(tags, file)
        said = found[0] if found else ""
        kind = "arcade" if "(XBLA)" in said else "indie" if "(XBLIG)" in said else "disc" if "GOD)" in said else ""
    return ids.get((kind, head + dash + rest), "")


def bake(files):
    """Writes the list: `files` are of the item, the size and the name."""
    ids = title_ids()
    lines = [f"{item}\t{size}\t{title_id(ids, item, name)}\t{name}\n" for item, size, name in files]
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    packed = packer.compress("".join(lines).encode()) + packer.flush()
    OUT.write_bytes(packed)
    known = sum(line.split("\t")[2] != "" for line in lines)
    print(f"{len(lines)} files, {known} with a title id, {len(packed) // 1024} KB in {OUT}")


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
    if sys.argv[1:] == ["--ids"]:
        lines = zlib.decompress(OUT.read_bytes(), -15).decode().splitlines()
        fields = (line.split("\t") for line in lines)
        return bake([(line[0], line[1], line[-1]) for line in fields])
    folder = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
    files = []
    for item in ITEMS:
        found = []
        for file in metadata(item, folder).get("files", []):
            size = int(file.get("size", 0))
            if wanted(item, file, size):
                found.append((item, size, file["name"]))
        # An empty item is a failed answer, not a smaller collection.
        if not found:
            sys.exit(f"{item} listed nothing: games.bin is unchanged")
        print(f"{item}: {len(found)} files")
        files += sorted(found, key=lambda file: file[2])
    bake(files)


if __name__ == "__main__":
    main()
