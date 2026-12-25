#!/usr/bin/env python3
"""Evidence about the files of a pack, without passing the files on: only metadata and names are printed.

    python3 -I look.py look.json

look.json: [{"pack", "index": "text"?, "jar": "text"?, "inner": ["regex"]?, "has": ["text"]?, "members": ["a.b.C"]?}]
 index    entries of the index of the pack whose path has the text: path, hashes, size, env, addresses
 jar      jars whose name has the text (of the index or of the overrides): entries and metadata of its mods
 inner    besides, names of the entries that match, and the first lines of the ones that are small text
 has      names of the classes that hold this text (a name of a class or a constant)
 damaged  true: which entries of the pack do not give what its own directory of names says
 library  libraries whose name has the text in the list that Mojang publishes for the Minecraft of the pack
 members  names of the fields and methods of a class, never its code"""

import hashlib
import io
import json
import re
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
META = ("fabric.mod.json", "quilt.mod.json", "mcmod.info", "META-INF/mods.toml", "META-INF/neoforge.mods.toml",
        "META-INF/jarjar/metadata.json", "META-INF/MANIFEST.MF")
TEXT = re.compile(r"\.(json5?|toml|info|cfg|properties|txt|MF|accesswidener|mcmeta)$")


def get(url, sha=None, kind="sha512"):
    time.sleep(1)
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "modpack-lab/1.0"}), timeout=180) as r:
        data = r.read()
    got = hashlib.new(kind, data).hexdigest()
    if sha and got != sha:
        print(f"!! the hash of {url} is {got}, the index says {sha}")
    return data


def show(name, data, ask, depth=0):
    pad = "  " * depth
    print(f"{pad}== {name} ({len(data)} bytes, sha1 {hashlib.sha1(data).hexdigest()})")
    try:
        z = zipfile.ZipFile(io.BytesIO(data))
        names = z.namelist()
    except zipfile.BadZipFile as e:
        print(f"{pad}!! {e}")
        return
    print(f"{pad}{len(names)} entries; services: {[n for n in names if n.startswith('META-INF/services/')][:12]}")
    inner = [re.compile(x) for x in ask.get("inner", [])]
    for n in names:
        meta, wanted = n in META, any(x.search(n) for x in inner)
        if wanted:
            print(f"{pad}-- {n} ({z.getinfo(n).file_size})")
        if meta or (wanted and TEXT.search(n) and z.getinfo(n).file_size < 20000):
            raw = z.read(n)
            if n.endswith("MANIFEST.MF"):
                raw = re.split(rb"\r?\n\r?\n", raw)[0]
            print(f"{pad}-- {n} {raw[:3]!r}")
            for line in raw.decode("utf-8", "replace").splitlines()[:90]:
                print(f"{pad}   {line[:200]}")
    for text in ask.get("has", []):
        both = {text.encode(), text.replace(".", "/").encode()}
        print(f"{pad}has {text!r}: {[n for n in names if n.endswith('.class') and any(b in z.read(n) for b in both)][:25]}")
    for c in ask.get("members", []):
        entry = c.replace(".", "/") + ".class"
        if entry in names:
            with tempfile.TemporaryDirectory() as t:
                (Path(t) / "c.class").write_bytes(z.read(entry))
                out = subprocess.run(["javap", "-p", str(Path(t) / "c.class")], capture_output=True, text=True).stdout
            for line in out.splitlines()[:120]:
                print(f"{pad}   {line[:200]}")
        else:
            print(f"{pad}no class {c}")
    for n in names:
        if n.endswith(".jar") and depth < 2:
            show(n, z.read(n), ask, depth + 1)


def main():
    packs = {p["slug"]: p for p in json.loads((HERE / "plan.json").read_text())["packs"]}
    for ask in json.loads(Path(sys.argv[1]).read_text()):
        pack = packs[ask["pack"]]
        if pack["half"] != "work":
            raise SystemExit(f"{ask['pack']} is of the final half: it is not looked at")
        print(f"\n######## {json.dumps(ask)}")
        z = zipfile.ZipFile(io.BytesIO(get(pack["url"], pack["sha512"])))
        index = json.loads(z.read("modrinth.index.json"))
        print("dependencies", index["dependencies"], "| overrides", len(z.namelist()))
        if "index" in ask:
            for f in index["files"]:
                if ask["index"].lower() in f["path"].lower():
                    print(json.dumps(f))
            for n in z.namelist():
                if ask["index"].lower() in n.lower():
                    print("override", n, z.getinfo(n).file_size)
        if ask.get("damaged"):
            for i in z.infolist():
                try:
                    z.read(i)
                except Exception as e:  # noqa: BLE001: any reason is the answer
                    print("damaged", i.filename, i.file_size, "method", i.compress_type, "flags", i.flag_bits, e)
        if "library" in ask:
            mc = index["dependencies"]["minecraft"]
            versions = json.loads(get("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"))["versions"]
            meta = json.loads(get(next(v["url"] for v in versions if v["id"] == mc)))
            print(mc, sorted({x["name"] for x in meta["libraries"] if ask["library"] in x["name"]}))
        if "jar" in ask:
            text = ask["jar"].lower()
            for f in index["files"]:
                if text in f["path"].lower():
                    show(f["path"], get(f["downloads"][0], f["hashes"]["sha512"]), ask)
            for n in z.namelist():
                if text in n.lower() and n.endswith((".jar", ".zip")):
                    show(n, z.read(n), ask)


main()
