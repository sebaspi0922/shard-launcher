#!/usr/bin/env python3
"""Chooses the packs of the marathon and what each one will suffer. Nobody picks by hand.

    python3 -I tools/modpack-marathon/plan.py

Reads `tools/modpack-lab/packs.json` (100 packs pinned by version and hash, the most downloaded of
each loader and Minecraft version) and writes `plan.json`. It is run once, before any result, and
the file is committed: `run.py` only obeys it.
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "modpack-lab"))
import lab  # noqa: E402

PACKS = 60
CASES_PER_PACK = 3
WINDOWS_PER_LOADER = 3
FAMILIES = ["dependency_removed", "wrong_version", "other_loader", "known_clash", "cut_config",
            "low_memory", "wrong_java", "damaged_jar"]


def order(text):
    return hashlib.sha256(text.encode()).hexdigest()


def shares():
    """The quotas of modpack-lab scaled to PACKS, by largest remainder."""
    total = sum(share for _, _, share in lab.QUOTAS)
    exact = [share * PACKS / total for _, _, share in lab.QUOTAS]
    out = [int(x) for x in exact]
    rest = sorted(range(len(exact)), key=lambda i: (-(exact[i] - out[i]), i))
    for i in rest[: PACKS - sum(out)]:
        out[i] += 1
    return out


def main():
    packs = json.loads((HERE.parent / "modpack-lab" / "packs.json").read_text())["packs"]
    chosen = []
    for (loader, versions, _), share in zip(lab.QUOTAS, shares()):
        group = [p for p in packs if p["loader"] == loader and p["minecraft"] in versions]
        group.sort(key=lambda p: -p["downloads"])
        chosen += group[:share]
    # Two halves by pack: what is learned from one pack is never measured on the same pack.
    halves = {}
    for i, loader in enumerate(sorted({p["loader"] for p in chosen})):
        names = sorted((p["slug"] for p in chosen if p["loader"] == loader), key=order)
        for j, name in enumerate(names):
            halves[name] = ("tuning", "final")[(i + j) % 2]
    cases = {}
    for half in ("tuning", "final"):
        names = sorted((n for n, h in halves.items() if h == half), key=order)
        for i, name in enumerate(names):
            cases[name] = [FAMILIES[(i * CASES_PER_PACK + k) % len(FAMILIES)]
                           for k in range(CASES_PER_PACK)]
    windows = set()
    for loader in {p["loader"] for p in chosen}:
        group = sorted((p for p in chosen if p["loader"] == loader), key=lambda p: -p["downloads"])
        windows |= {p["slug"] for p in group[:WINDOWS_PER_LOADER]}
    out = [{**p, "half": halves[p["slug"]], "damages": cases[p["slug"]],
            "windows": p["slug"] in windows} for p in chosen]
    (HERE / "plan.json").write_text(json.dumps({"schema": 1, "packs": out}, indent=1) + "\n")
    print(len(out), "packs,", sum(len(p["damages"]) for p in out), "cases,",
          sum(p["windows"] for p in out), "also on Windows,",
          sum(p["half"] == "final" for p in out), "in the final half")


if __name__ == "__main__":
    main()
