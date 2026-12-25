#!/usr/bin/env python3
"""Chooses the 300 packs of this lab. Nobody picks by hand, and it runs once, before any result.

    python3 -I tools/modpacks-300/select_packs.py > plan.json

The most downloaded packs of Modrinth in each group of loader and Minecraft version (the quotas of
`modpack-lab`, times three), without the 60 packs of the first marathon. When a group runs short, the
most downloaded of the same loader take its place, and then those of any loader."""

import hashlib
import json
import sys
import time
import urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "modpack-lab"))
import lab  # noqa: E402

TOTAL, FINAL_EVERY, WINDOWS_EVERY, PAGES = 300, 3, 10, 5


def order(p):
    return hashlib.sha256(p["slug"].encode()).hexdigest()


def hits(loader, versions):
    facets = [["project_type:modpack"], [f"categories:{loader}"], [f"versions:{v}" for v in versions]]
    for page in range(PAGES):
        query = urllib.parse.urlencode({"facets": json.dumps(facets), "index": "downloads", "limit": 100,
                                        "offset": page * 100})
        found = lab.get_json(f"{lab.API}/search?{query}")["hits"]
        yield from found
        if len(found) < 100:
            return


def main():
    before = {p["slug"] for p in json.loads((HERE.parent / "modpack-marathon" / "plan.json").read_text())["packs"]}
    listed = {p["slug"] for p in json.loads((HERE.parent / "modpack-lab" / "packs.json").read_text())["packs"]}
    seen, groups = set(), []

    def fill(group, want):
        for hit in group["hits"]:
            if want <= 0:
                break
            if hit["project_id"] in seen or hit["slug"] in before:
                continue
            time.sleep(0.25)
            pack = lab.pin(hit, group["loader"], group["versions"])
            if pack:
                seen.add(hit["project_id"])
                # Installed once by `modpack-lab`, never opened.
                group["packs"].append({**pack, "listed_before": hit["slug"] in listed})
                want -= 1
        return want

    for loader, versions, share in lab.QUOTAS:
        group = {"loader": loader, "versions": versions, "want": share * TOTAL // 100, "packs": [],
                 "hits": hits(loader, versions)}
        groups.append(group)
        group["short"] = fill(group, group["want"])
        print(f"{loader} {'/'.join(versions)}: {len(group['packs'])} of {group['want']}", file=sys.stderr)
    for group in groups:
        others = sorted(groups, key=lambda g: (g["loader"] != group["loader"], -g["want"]))
        for other in others:
            if group["short"] <= 0:
                break
            print(f"{group['short']} of {group['loader']} {group['versions']} from {other['versions']}", file=sys.stderr)
            group["short"] = fill(other, group["short"])
    # In each group, by the hash of the name: two packs to work and one for the final measure.
    packs = [p for g in groups for p in sorted(g["packs"], key=order)]
    halves = {"work": [], "final": []}
    for i, p in enumerate(packs):
        p["half"] = "final" if i % FINAL_EVERY == FINAL_EVERY - 1 else "work"
        halves[p["half"]].append(p)
    for half in halves.values():
        for i, p in enumerate(half):
            p["windows"] = i % WINDOWS_EVERY == WINDOWS_EVERY // 2
    print(json.dumps({"schema": 1, "chosen": time.strftime("%Y-%m-%d"), "packs": packs}, indent=1, ensure_ascii=False))


if __name__ == "__main__":
    main()
