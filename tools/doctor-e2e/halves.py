#!/usr/bin/env python3
"""Splits the cases in two halves, `tuning` and `final`, in `halves.json`.

Within each family, by the hash of the name: nobody chooses. A case that already has a half keeps
it. Rules are written looking at `tuning`; `final` is only measured at the end.

    python3 -I tools/doctor-e2e/halves.py
"""

import hashlib
import json
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
FAMILIES = {"missing_dependency", "wrong_version", "duplicate", "other_loader", "java", "memory",
            "clash", "mixin", "damaged_data", "graphics", "half_install", "no_report"}
CAUSES = {"missing_dependency", "wrong_version", "duplicate", "other_loader", "loader_version",
          "java", "memory", "jvm_args", "mods_clash", "broken_mod", "damaged_mod_file",
          "damaged_config", "damaged_world", "graphics", "damaged_install", "closed_from_outside",
          "none"}
FIELDS = {"name", "family", "story", "mc", "loader", "loader_version", "mods", "files",
          "shared_files", "set", "env", "warm_up", "world", "open_world", "game_args", "kill",
          "control", "replay", "url", "confirmed", "files_text", "exit_code", "truth",
          "required_java", "timeout", "grace", "quiet"}


def problems(path, c):
    if c.get("name") != path.stem:
        yield "the name is not the file name"
    if unknown := set(c) - FIELDS:
        yield f"unknown fields {sorted(unknown)}"
    if c.get("family") not in FAMILIES:
        yield f"family {c.get('family')}"
    truth = c.get("truth", {})
    if not truth.get("causes") or set(truth["causes"]) - CAUSES:
        yield f"causes {truth.get('causes')}"
    if not isinstance(truth.get("culprits"), list) or not truth.get("why") or not truth.get("repair"):
        yield "the truth is incomplete"
    if bool(c.get("control")) != (truth.get("causes") == ["none"]):
        yield "control and cause `none` go together"
    if c.get("replay") and not (c.get("url") and c.get("confirmed") and c.get("files_text")):
        yield "a replay needs url, confirmed and files_text"


def main():
    out = HERE / "halves.json"
    halves = json.loads(out.read_text()) if out.exists() else {}
    families, bad = defaultdict(list), 0
    for path in sorted((HERE / "cases").glob("*.json")):
        c = json.loads(path.read_text())
        for p in problems(path, c):
            bad += 1
            print(f"{path.name}: {p}")
        families["control" if c.get("control") else c.get("family")].append(c["name"])
    names = {n for v in families.values() for n in v}
    halves = {n: h for n, h in halves.items() if n in names}
    for i, family in enumerate(sorted(families)):
        order = sorted(families[family], key=lambda n: hashlib.sha256(n.encode()).hexdigest())
        count = {h: sum(halves.get(n) == h for n in order) for h in ("tuning", "final")}
        for n in order:
            if n in halves:
                continue
            # Odd families give their extra case to one half and to the other in turns.
            first, second = ("tuning", "final") if i % 2 else ("final", "tuning")
            h = first if count[first] <= count[second] else second
            halves[n] = h
            count[h] += 1
        print(f"{family:20} {count}")
    out.write_text(json.dumps(dict(sorted(halves.items())), indent=1) + "\n")
    print({h: list(halves.values()).count(h) for h in ("tuning", "final")})
    raise SystemExit(bool(bad))


if __name__ == "__main__":
    main()
