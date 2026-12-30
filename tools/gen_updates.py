#!/usr/bin/env python3
"""Bakes the Internet Archive's title updates into core/assets/updates.bin.

    python3 tools/gen_updates.py <folder>

They are the whole of the item of title updates, and the updates the digital
items hold, which are read from core/assets/games.bin (so run this after
gen_games.py). The item's listing and XboxUnity's list of titles are
downloaded to <folder>, which should be outside the repository, if they are not
there. No sign-in is needed.

A line is the item, the bytes, the title ids of the game it may be for and the
file's name. The ids are found by name, among title_ids.tsv, games.bin and
XboxUnity's titles; where names differ they are given in update_ids.tsv. An
update is checked against the game's title id once it is here, so an id too
many costs a wasted download and no more. One with no id is offered to a game
of the same name.
"""

import collections
import html
import json
import pathlib
import re
import sys
import zlib

sys.dont_write_bytecode = True
import gen_games
import gen_launchbox

ITEM = "title-updates"
ASSETS = pathlib.Path(__file__).resolve().parent.parent / "core" / "assets"
OUT = ASSETS / "updates.bin"
HAND = pathlib.Path(__file__).resolve().parent / "update_ids.tsv"
TAGS = r"( \([^()]*\))+$"
ROMAN = {"ii": "2", "iii": "3", "iv": "4", "v": "5", "vi": "6"}


def game_name(file):
    """What game the file `file` is an update of."""
    name = re.sub(TAGS, "", html.unescape(file).removesuffix(".zip"))
    return re.sub(r" - TU \d+$", "", name)


def key(name):
    """A name as it is compared, as `updates::key` has it."""
    parts = html.unescape(name).split(" - ")
    parts = [re.sub(r", (The|A|An)$", "", part) for part in parts]
    words = re.findall(r"[^\W_]+", " ".join(parts).lower().replace("&", " and "))
    return "".join(ROMAN.get(word, word) for word in words if word not in ("the", "a", "an"))


def is_update(file):
    return re.search(r" - TU \d+ \(|\(Title Update[^()]*\)", file) is not None


def known(folder):
    """The title ids by the names they go by."""
    ids = collections.defaultdict(set)
    for line in gen_games.IDS.read_text().splitlines():
        kind, title_id, name = line.split("\t")
        if kind != "indie":
            ids[key(name)].add(title_id)
    for line in zlib.decompress(gen_games.OUT.read_bytes(), -15).decode().splitlines():
        _, _, title_id, file = line.split("\t")
        # An add-on's id may be of something that is no game.
        if title_id and "(Addon)" not in file:
            ids[key(game_name(file))].add(title_id)
    for title_id, name in gen_launchbox.unity(folder).items():
        ids[key(name)].add(title_id)
    return ids


def listed(folder):
    """The update files: of the item, the size and the name."""
    kept = folder / f"{ITEM}.json"
    if not kept.exists():
        kept.write_text(json.dumps(gen_games.metadata(ITEM, None)))
    files = [(ITEM, int(file["size"]), file["name"]) for file in json.loads(kept.read_text()).get("files", []) if file.get("name", "").endswith(".zip") and int(file.get("size", 0)) > 0]
    # An empty item is a failed answer.
    if not files:
        sys.exit(f"{ITEM} listed nothing: updates.bin is unchanged")
    for line in zlib.decompress(gen_games.OUT.read_bytes(), -15).decode().splitlines():
        item, size, _, file = line.split("\t")
        if item.startswith("digital") and is_update(file):
            files.append((item, int(size), file))
    return sorted(files, key=lambda f: (key(game_name(f[2])), f[2], f[0]))


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    folder = pathlib.Path(sys.argv[1])
    folder.mkdir(parents=True, exist_ok=True)
    ids = known(folder)
    hand = dict(line.split("\t") for line in HAND.read_text().splitlines()) if HAND.exists() else {}
    lines, missed = [], set()
    for item, size, file in listed(folder):
        name = game_name(file)
        found = hand.get(name, ",".join(sorted(ids.get(key(name), ()))))
        if not found:
            missed.add(name)
        lines.append(f"{item}\t{size}\t{found}\t{file}\n")
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    packed = packer.compress("".join(lines).encode()) + packer.flush()
    OUT.write_bytes(packed)
    with_id = sum(line.split("\t")[2] != "" for line in lines)
    print(f"{len(lines)} updates, {with_id} with a title id, {len(packed) // 1024} KB in {OUT}")
    print(f"no id for {len(missed)} names: " + " | ".join(sorted(missed)))


if __name__ == "__main__":
    main()
