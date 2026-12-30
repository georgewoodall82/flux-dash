#!/usr/bin/env python3
"""Bakes the community's Aurora trainer pack into core/assets/trainers.bin.

    python3 tools/gen_trainers.py <folder>

The pack's listing and its trainers (about 40 MB) are downloaded to <folder>,
which should be outside the repository, if they are not there. Each file is
checked against the checksum git has of it, then read by flux-core itself
(`core/examples/bake_trainers.rs`), so that what is listed is what the console
would make of it. To take in a newer pack, delete <folder>/commit.json.

Trainers are other people's programs: they are never committed, only what each
says of itself. assets/trainers.url pins the commit they were read at.
"""

import concurrent.futures
import hashlib
import json
import pathlib
import subprocess
import sys
import urllib.parse
import urllib.request

PACK = "StonedModder/Aurora-JTAG-RGH-Trainer-Pack-Repository"
ROOT = pathlib.Path(__file__).resolve().parent.parent
ASSETS = ROOT / "core" / "assets"


def fetch(url):
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "flux-tools"}), timeout=60) as answer:
        return answer.read()


def kept(path, url):
    if not path.exists():
        path.write_bytes(fetch(url))
    return json.loads(path.read_text())


def main():
    folder = pathlib.Path(sys.argv[1]).resolve()
    files = folder / "files"
    files.mkdir(parents=True, exist_ok=True)
    commit = kept(folder / "commit.json", f"https://api.github.com/repos/{PACK}/commits/main")["sha"]
    tree = kept(folder / f"tree-{commit}.json", f"https://api.github.com/repos/{PACK}/git/trees/{commit}?recursive=1")
    if tree.get("truncated"):
        sys.exit("GitHub cut the listing short")
    base = f"https://raw.githubusercontent.com/{PACK}/{commit}/"
    # Many are in the pack twice: the shorter path is the one in its place.
    listed = {}
    for item in sorted(tree["tree"], key=lambda item: (len(item["path"]), item["path"])):
        if item["type"] == "blob" and item["path"].lower().endswith(".xex") and item["path"].startswith("Aurora/"):
            listed.setdefault(item["sha"], item["path"])

    def get(sha):
        to = files / f"{sha}.xex"
        if not to.exists():
            data = fetch(base + urllib.parse.quote(listed[sha]))
            if hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest() != sha:
                raise ValueError(f"{listed[sha]} is not the file listed")
            to.write_bytes(data)

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        list(pool.map(get, listed))
    manifest = folder / "manifest.tsv"
    manifest.write_text("".join(f"{sha}\t{path}\t{files / sha}.xex\n" for sha, path in sorted(listed.items(), key=lambda item: item[1])))
    (ASSETS / "trainers.url").write_text(base + "\n")
    if not (ASSETS / "trainers.bin").exists():
        (ASSETS / "trainers.bin").write_bytes(b"")
    subprocess.run(["cargo", "run", "--release", "-q", "-p", "flux-core", "--example", "bake_trainers", "--", manifest, ASSETS / "trainers.bin"], cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
