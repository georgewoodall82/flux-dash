#!/usr/bin/env python3
"""Bakes what the Marketplace says of each game into core/assets/store.bin.

    python3 tools/gen_store.py [cache folder]

Asks Microsoft's catalogue about every title id in core/assets/games.bin, so
that the store can sort, group and recommend games at once on the console. Run
it again after gen_games.py. With a cache folder, what has been answered before
is not asked again.

The file is raw deflate of one line a game, with tabs between: the title id,
the rating out of five in hundredths, how many gave it, the day it came out,
its genres (commas between), developer, publisher, how many screenshots it has
and whether it has a background picture.
"""

import concurrent.futures
import html
import json
import pathlib
import re
import sys
import urllib.request
import zlib

ASSETS = pathlib.Path(__file__).resolve().parent.parent / "core" / "assets"
GAMES = ASSETS / "games.bin"
OUT = ASSETS / "store.bin"
URL = (
    "http://marketplace-xb.xboxlive.com/marketplacecatalog/v1/product/en-US/66acd000-77fe-1000-9115-d802{}"
    "?bodytypes=1.3&detailview=detaillevel5&pagenum=1&pagesize=1&stores=1&tiers=2.3&offerfilter=1"
    "&producttypes=1.5.18.19.20.21.22.23.30.34.37.46.47.61"
)
# Categories that say nothing of what a game is like.
NOT_GENRES = {"Game Genres", "Xbox LIVE Games", "Other", "Classics", "Xbox LIVE Marketplace", "Xbox 360 Games", "Games"}


def ids():
    lines = zlib.decompress(GAMES.read_bytes(), -15).decode().splitlines()
    return sorted({line.split("\t", 3)[2].lower() for line in lines} - {""})


def element(xml, name):
    found = re.search(rf"<{name}>([^<]*)</{name}>", xml)
    return " ".join(html.unescape(found[1]).split()) if found else ""


def read(xml):
    """What the catalogue's answer says, or None if it has no such game."""
    if not element(xml, "fullTitle"):
        return None
    genres = []
    for block in xml.split("<category>")[1:]:
        block = block.split("</category>")[0]
        name = element(block, "categoryName")
        if element(block, "parentCategoryId") and name and name not in NOT_GENRES and "Xbox" not in name and name not in genres:
            genres.append(name)
    pictures = set(re.findall(r"<fileUrl>[^<]*/(screenlg\d+|background)\.jpg</fileUrl>", xml))
    return [
        round(float(element(xml, "userRating") or 0) * 100),
        int(element(xml, "numberOfRatings") or 0),
        element(xml, "globalOriginalReleaseDate")[:10],
        ",".join(genres),
        element(xml, "developerName"),
        element(xml, "publisherName"),
        sum(name != "background" for name in pictures),
        int("background" in pictures),
    ]


def ask(title_id, cache):
    kept = cache / f"{title_id}.json" if cache else None
    if kept and kept.exists():
        return title_id, json.loads(kept.read_text())
    request = urllib.request.Request(URL.format(title_id), headers={"User-Agent": "flux-gen"})
    for attempt in range(4):
        try:
            with urllib.request.urlopen(request, timeout=30) as answer:
                found = read(answer.read().decode("utf-8", "replace"))
            break
        except Exception as error:
            if attempt == 3:
                print(f"{title_id}: {error}", file=sys.stderr)
                return title_id, None
    if kept:
        kept.write_text(json.dumps(found))
    return title_id, found


def main():
    cache = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
    if cache:
        cache.mkdir(parents=True, exist_ok=True)
    wanted = ids()
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        found = list(pool.map(lambda title_id: ask(title_id, cache), wanted))
    lines = []
    for title_id, fields in found:
        if fields:
            said = "\t".join(str(field).replace("\t", " ") for field in fields)
            lines.append(f"{title_id.upper()}\t{said}\n")
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    packed = packer.compress("".join(lines).encode()) + packer.flush()
    OUT.write_bytes(packed)
    print(f"{len(lines)} of {len(wanted)} games, {len(packed) // 1024} KB in {OUT}")


if __name__ == "__main__":
    main()
