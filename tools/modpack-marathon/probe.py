"""What some jars of the packs of the plan say about themselves. Only text of their metadata is printed.

    python3 -I probe.py <pack> <text in the name of the jar> [...]"""

import hashlib
import io
import json
import sys
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).parent
TEXTS = ("fabric.mod.json", "quilt.mod.json", "mcmod.info", "META-INF/mods.toml", "META-INF/neoforge.mods.toml",
         "META-INF/jarjar/metadata.json", "META-INF/MANIFEST.MF")


def get(url, sha512):
    request = urllib.request.Request(url, headers={"User-Agent": "modpack-marathon-lab"})
    with urllib.request.urlopen(request, timeout=120) as r:
        data = r.read()
    if hashlib.sha512(data).hexdigest() != sha512:
        raise SystemExit(f"wrong hash: {url}")
    return data


def show(name, data, depth=0):
    pad = "  " * depth
    print(f"{pad}== {name} ({len(data)} bytes)")
    z = zipfile.ZipFile(io.BytesIO(data))
    names = z.namelist()
    print(f"{pad}{len(names)} entries; services: {[n for n in names if n.startswith('META-INF/services/')][:8]}")
    for t in TEXTS:
        if t in names:
            raw = z.read(t)
            print(f"{pad}-- {t} {raw[:3]!r}")
            for line in raw.decode("utf-8", "replace").splitlines()[:45]:
                print(f"{pad}   {line[:180]}")
    for n in names:
        if n.endswith(".jar") and depth < 2:
            show(n, z.read(n), depth + 1)


def main():
    packs = {p["slug"]: p for p in json.loads((HERE / "plan.json").read_text())["packs"]}
    for slug, text in zip(sys.argv[1::2], sys.argv[2::2]):
        pack = packs[slug]
        if pack["half"] != "tuning":
            raise SystemExit(f"{slug} is of the final half: it is not looked at")
        z = zipfile.ZipFile(io.BytesIO(get(pack["url"], pack["sha512"])))
        found = [(f["path"], get(f["downloads"][0], f["hashes"]["sha512"]))
                 for f in json.loads(z.read("modrinth.index.json"))["files"] if text in f["path"].lower()]
        found += [(n, z.read(n)) for n in z.namelist() if text in n.lower() and n.endswith(".jar")]
        for name, data in found:
            print(f"#### {slug}")
            show(name, data)


main()
