#!/usr/bin/env python3
"""Writes core/assets/launchbox.bin: what the LaunchBox games database has of
each Xbox 360 game, by title id and by name. Flux shows it where Microsoft has
nothing.

    python3 tools/gen_launchbox.py <folder>

tools/launchbox_ids.tsv links every title id to LaunchBox's number for the game:
the title id, the number (empty when none is the game) and a name, with tabs
between. A link there is kept, so a wrong one can be put right by hand. A title
id not yet in it, or with no number, is matched by name and written there.

Metadata.zip (about 115 MB) and XboxUnity's list of titles are downloaded into
the folder if they are not there. Run it with a folder outside the repository,
and after `games.bin` changes."""

import collections
import json
import pathlib
import re
import sys
import unicodedata
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
import zlib

URL = "https://gamesdb.launchbox-app.com/Metadata.zip"
UNITY = "https://xboxunity.net/Resources/Lib/TitleList.php?page={}&count=10000&search=&sort=0&direction=1&category=0&filter=0"
LINKS = pathlib.Path(__file__).resolve().parent / "launchbox_ids.tsv"
# The id every indie game's header has: it names no one game.
SHARED = {"584E07D2"}
# Numbers as names write them either way.
ROMAN = {roman: str(n) for n, roman in enumerate("ii iii iv v vi vii viii ix x xi xii xiii xiv xv".split(), 2)}
# Whose game it is, which one list says and another does not.
BRANDS = [["tom", "clancys"], ["sid", "meiers"], ["peter", "jacksons"], ["disney", "pixar"], ["disneypixar"], ["disneys"], ["disney"], ["marvels"], ["dreamworks"], ["nickelodeon"]]
EDITION = re.compile(r"\b(game of year( edition)?|goty( edition)?|(platinum|classics)( hits)?|(complete|ultimate|limited|collectors|special|standard|premium|legendary|gold|xbox 360) edition|xbox 360)\b")
ASSETS = pathlib.Path(__file__).resolve().parent.parent / "core" / "assets"
GAMES = ASSETS / "games.bin"
OUT = ASSETS / "launchbox.bin"
# Whose copy to take a picture of, the first there is. The rest come after.
REGIONS = ["North America", "United States", "World", "", "Europe", "United Kingdom", "Australia"]
# LaunchBox's genres by the names Microsoft's catalogue has for them.
GENRES = {
    "Action": "Action & Adventure", "Adventure": "Action & Adventure", "Beat 'em Up": "Fighting",
    "Board Game": "Card & Board", "Casino": "Card & Board", "Education": "Educational",
    "Fighting": "Fighting", "Flight Simulator": "Racing & Flying", "Music": "Music", "Party": "Family",
    "Platform": "Platformer", "Puzzle": "Puzzle & Trivia", "Quiz": "Puzzle & Trivia",
    "Racing": "Racing & Flying", "Role-Playing": "Role Playing", "Shooter": "Shooter",
    "Sports": "Sports & Recreation", "Strategy": "Strategy & Simulation",
}
SHOTS = 4
# A picture's file: its own name, at times with a word before it. JPEGs alone,
# as the others can be very large.
PICTURE = re.compile(r"(\w+_)?[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}\.jpg")


def key(name):
    """The name as Flux compares it (`shop::key`)."""
    return "".join(c for c in name.replace("&", " and ") if c.isalnum()).lower()


def words(name):
    """A name's words, without what one list writes and another does not."""
    name = unicodedata.normalize("NFKD", re.sub(r"[™®©℠]", " ", name))
    name = "".join(c for c in name if not unicodedata.combining(c)).lower()
    name = re.sub(r"\([^()]*\)|\[[^\[\]]*\]", " ", name).replace("&", " and ").replace("'", "").replace("’", "")
    found = [ROMAN.get(word, word) for word in re.findall(r"[^\W_]+", name) if word not in ("the", "a", "an")]
    for brand in BRANDS:
        if found[:len(brand)] == brand and len(found) > len(brand):
            return found[len(brand):]
    return found


def forms(name):
    """The ways a name is compared, the surest first."""
    found = words(name)
    trimmed = EDITION.sub(" ", " ".join(found)).split()
    return [key(name), "".join(found), "".join(trimmed), " ".join(sorted(trimmed))]


def listed():
    """The games of Flux's list: each title id's names, and all the names."""
    ids, names = collections.defaultdict(list), []
    for row in zlib.decompress(GAMES.read_bytes(), -15).decode().splitlines():
        title, name = row.split("\t", 3)[2:]
        if "(Addon)" in name:
            continue
        base = re.sub(r"( \([^()]*\))+$", "", name.removesuffix(".zip")).split(" ~ ")[0]
        head, dash, rest = base.partition(" - ")
        for article in ("The", "A", "An"):
            if head.endswith(f", {article}"):
                head = f"{article} {head[:-len(article) - 2]}"
                break
        full = head + dash + rest
        names.append(full)
        if title and full not in ids[title.upper()]:
            ids[title.upper()].append(full)
    return ids, names


def fetch(url, wait):
    request = urllib.request.Request(url, headers={"User-Agent": "flux-gen"})
    with urllib.request.urlopen(request, timeout=wait) as answer:
        return answer.read()


def unity(folder):
    """XboxUnity's name for every Xbox 360 and arcade title it knows."""
    kept = folder / "unity.json"
    if not kept.exists():
        items, page, pages = [], 0, 1
        while page < pages:
            answer = json.loads(fetch(UNITY.format(page), 60))
            items += answer["Items"]
            page, pages = page + 1, answer["Pages"]
        kept.write_text(json.dumps(items))
    return {item["TitleID"].upper(): item["Name"] for item in json.loads(kept.read_text()) if item["TitleType"] in ("360", "XBLA")}


def ratings(game):
    return int(game.get("CommunityRatingCount") or 0)


def matcher(games, others):
    """Finds the game a name means, as how sure it is and its number."""
    own = [collections.defaultdict(set) for _ in forms("")]
    other = [collections.defaultdict(set) for _ in forms("")]
    names = [(own, number, game.get("Name") or "") for number, game in games.items()]
    names += [(other, number, name) for number, name in others if number in games]
    for index, number, name in names:
        for sureness, form in enumerate(forms(name)):
            if form:
                index[sureness][form].add(number)

    def find(name):
        for sureness, form in enumerate(forms(name)):
            hit = own[sureness].get(form) or other[sureness].get(form)
            if hit:
                return sureness, max(hit, key=lambda number: (ratings(games[number]), -int(number)))
        return None

    return find


def link(games, find, titles, disc):
    """Every title id's LaunchBox number, keeping what is linked already."""
    links = {}
    if LINKS.exists():
        for row in LINKS.read_text().splitlines():
            title, number, name = row.split("\t", 2)
            links[title] = (number, name)
    for title in sorted((set(titles) | set(disc)) - SHARED):
        names = ([titles[title]] if title in titles else []) + disc.get(title, [])
        number, name = links.get(title, ("", line(names[0])))
        if not number:
            # The surest match, then XboxUnity's name before the discs'.
            found = [(match[0], n, -ratings(games[match[1]]), match[1]) for n, said in enumerate(names) if (match := find(said))]
            number = min(found)[3] if found else ""
        links[title] = (number, name)
    LINKS.write_text("".join(f"{title}\t{number}\t{name}\n" for title, (number, name) in sorted(links.items())))
    return {title: number for title, (number, _) in links.items() if number in games}


def rank(region):
    return REGIONS.index(region) if region in REGIONS else len(REGIONS)


def line(text):
    """Text as one line of one field."""
    return " ".join((text or "").split())


def read(archive):
    """The games, their other names, and their pictures."""
    games, others, pictures = {}, [], collections.defaultdict(list)
    with zipfile.ZipFile(archive) as packed, packed.open("Metadata.xml") as xml:
        events = ET.iterparse(xml, events=("start", "end"))
        _, root = next(events)
        for event, entry in events:
            if event != "end" or entry.tag not in ("Game", "GameImage", "GameAlternateName"):
                continue
            number = entry.findtext("DatabaseID")
            if entry.tag == "Game":
                if entry.findtext("Platform") == "Microsoft Xbox 360":
                    games[number] = {field.tag: field.text for field in entry}
            elif entry.tag == "GameAlternateName":
                others.append((number, entry.findtext("AlternateName") or ""))
            else:
                file = entry.findtext("FileName") or ""
                if PICTURE.fullmatch(file):
                    pictures[number, entry.findtext("Type")].append((rank(entry.findtext("Region") or ""), file.removesuffix(".jpg")))
            root.clear()
    return games, others, pictures


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    archive = pathlib.Path(sys.argv[1]) / "Metadata.zip"
    if not archive.exists():
        archive.write_bytes(fetch(URL, 600))
    games, others, pictures = read(archive)
    find = matcher(games, others)
    disc, names = listed()
    links = link(games, find, unity(archive.parent), disc)
    taken = {}

    def usable(picture):
        # Flux knows a picture by the first eight figures of its name.
        return taken.setdefault(picture.rsplit("_", 1)[-1][:8], picture) == picture

    def some(number, kind, most):
        found = [picture for _, picture in sorted(pictures.get((number, kind), []), key=lambda p: p[0])]
        return [picture for picture in found if usable(picture)][:most]

    # What each game is found by: its own name before another's other name,
    # then the names in Flux's list that are written otherwise.
    called, keys = collections.defaultdict(list), set()
    known = sorted(games, key=lambda number: -ratings(games[number]))
    spellings = [(number, games[number].get("Name") or "") for number in known] + [(number, name) for number, name in others if number in games]
    spellings += [(match[1], name) for name in names if (match := find(name))]
    for number, name in spellings:
        if key(name) and key(name) not in keys:
            keys.add(key(name))
            called[number].append(key(name))
    titles = collections.defaultdict(list)
    for title, number in links.items():
        titles[number].append(title)

    rows = []
    for number, game in sorted(games.items(), key=lambda entry: int(entry[0])):
        genres = []
        for genre in (game.get("Genres") or "").split(";"):
            genre = GENRES.get(genre.strip())
            if genre and genre not in genres:
                genres.append(genre)
        fields = [
            "".join(some(number, "Box - Front", 1)),
            "".join(some(number, "Fanart - Background", 1)),
            ",".join(some(number, "Screenshot - Gameplay", SHOTS)),
            str(round(float(game.get("CommunityRating") or 0) * 100)),
            str(ratings(game)),
            (game.get("ReleaseDate") or "")[:10],
            ",".join(genres),
            line(game.get("Developer")),
            line(game.get("Publisher")),
            line(game.get("Overview")),
        ]
        if (called[number] or titles[number]) and any(field not in ("", "0") for field in fields):
            rows.append([",".join(called[number]), ",".join(titles[number]), *fields])
    lines = "".join("\t".join(row) + "\n" for row in rows)
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    packed = packer.compress(lines.encode()) + packer.flush()
    OUT.write_bytes(packed)
    linked = sum(len(row[1].split(",")) for row in rows if row[1])
    print(f"{len(games)} games, {len(rows)} kept, {linked} title ids, {len(lines) // 1024} KB, {len(packed) // 1024} KB in {OUT}")


if __name__ == "__main__":
    main()
