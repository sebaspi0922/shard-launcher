#!/usr/bin/env python3
"""Measures the results of `run.py` with the criteria of README.md.

    python3 -I tools/modpack-marathon/summary.py <out> [--half tuning|final|all] [--rows] [--packs]

`--packs` lists how each pack installs and opens. `--rows` lists the damages, and refuses to do so
for the final half: rules are written looking at the tuning half only."""

import argparse
import importlib.util
import json
import re
import statistics
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from jars import norm  # noqa: E402

spec = importlib.util.spec_from_file_location("e2e_summary", HERE.parent / "doctor-e2e" / "summary.py")
e2e = importlib.util.module_from_spec(spec)
spec.loader.exec_module(e2e)


def owners(name, ids):
    """The installed files with this name: the file or its own mod; if there is none, the only file
    that brings it inside."""
    n = norm(name)
    direct = {f for f, m in ids.items() if n in {norm(f), *map(norm, m["own"])}}
    inner = {f for f, m in ids.items() if n in map(norm, m["inner"])}
    return direct or (inner if len(inner) == 1 else set())


# Where a diagnosis names a mod or a file. The rest are versions, loaders and classes.
NAMING = ("mod_file", "other", "other_file", "file", "files", "mods", "dependency", "dependencies", "mod",
          "mod_id", "required_by", "file_name", "relative_path", "config")


def names_of(d):
    """Every mod or file that a diagnosis names."""
    fix = d.get("fix") or {}
    said = [d.get("culprit"), *(d["params"].get(k) for k in NAMING), *(fix.get(k) for k in NAMING)]
    return {norm(p) for s in said if s for p in [s, *re.split(r"[,;\n]\s*", str(s))]} - {""}


def accused(d, ids):
    """The installed files that a diagnosis holds responsible, or that its fix would touch."""
    fix = d.get("fix") or {}
    said = [d.get("culprit"), d["params"].get("mod_file"),
            fix.get("file_name") if fix.get("type") in e2e.TOUCHES else None]
    return {f for name in said if name for f in owners(name, ids)}

def seen(report):
    return [d for d in report.get("diagnoses", []) if d["severity"] != "info"]


def judge(case, installed):
    truth = case["truth"]
    # What an earlier fix put in the pack was not there when its mods were read, and also counts.
    ids = {**{f: {"own": [f], "inner": []} for f in case["mods_before"] if f.endswith(".jar")},
           **installed, **truth.get("added", {})}
    ds = seen(case["report"])
    top = ds[0] if ds else None
    guilty = {norm(c) for c in truth["culprits"]}
    innocent = set(ids) - set(truth["guilty"]) - set(truth["involved"])
    named = bool(top and guilty & names_of(top))
    says = e2e.means(top["kind"]) if top else set()
    if top and top["kind"] == "closed_by_system":
        says = {"closed_from_outside"}  # The lab never closes a game like that: it is no answer.
    later = [d for r in case["rounds"] for d in seen(r["plan"].get("report", {}))]
    before = {m for m in case["mods_before"] if m.endswith(".jar")}
    after = set(case["rounds"][-1]["mods_after"]) if case["rounds"] else before
    gone = before - after
    plan = case["rounds"][0]["plan"] if case["rounds"] else {}
    return {
        "family": case["family"], "what": case["what"], "first": case["first"]["state"],
        "kind": top and top["kind"],
        "cause": bool(says & set(truth["causes"]) or named and says & set(truth.get("if_named", []))),
        "has_mod": bool(guilty), "mod": named, "base": case["base"],
        "silent": top is None, "unsure": bool(top and not e2e.means(top["kind"])),
        "offers": any(not a.get("error") for a in plan.get("actions", [])),
        "opens": case["opens_after_fix"],
        "blames_first": sorted(accused(top, ids) & innocent) if top else [],
        "blames": sorted({f for d in ds + later for f in accused(d, ids) & innocent}),
        "touches": sorted(gone & innocent),
        "rounds": sum(bool(r["applied"]) for r in case["rounds"]),
        "last": case["rounds"][-1].get("game", {}).get("state") if case["rounds"] else None,
    }


def share(rows, key):
    n = sum(bool(r[key]) for r in rows)
    return f"{n}/{len(rows)}" + (f" ({100 * n / len(rows):.0f} %)" if rows else "")


def table(rows):
    named = [r for r in rows if r["has_mod"]]
    for r in rows:
        r["false"] = bool(r["blames"] or r["touches"])
    return {"cases": len(rows), "right cause": share(rows, "cause"), "right mod or file": share(named, "mod"),
            "offers a fix": share(rows, "offers"), "opens after the fix": share(rows, "opens"),
            "silent": share(rows, "silent"), "false accusation, first answer": share(rows, "blames_first"),
            "false accusation, anywhere": share(rows, "false")}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--half", default="tuning", choices=["tuning", "final", "all"])
    ap.add_argument("--os", default="linux")
    ap.add_argument("--rows", action="store_true")
    ap.add_argument("--packs", action="store_true")
    a = ap.parse_args()
    if a.rows and a.half != "tuning":
        ap.error("the cases of the final half are not listed: nobody writes rules looking at them")
    results = [json.loads(p.read_text(encoding="utf-8")) for p in sorted(Path(a.out).glob("*/result.json"))]
    results = [r for r in results if r["os"] == a.os and a.half in ("all", r["half"])]
    opened, controls = [], []
    for r in results:
        i, c = r.get("install", {}), r.get("control")
        line = f"{r['slug']:42} {i.get('mc', '?'):8} {i.get('loader', '?'):8} mods={i.get('mods', '?')}"
        if not c:
            line += f" NOT INSTALLED {i.get('blame')} {str(r.get('error', ''))[-200:]}"
        else:
            ds = seen(c["report"])
            ok = c["state"] == "menu"
            good = c.get("again", c["first"])
            controls.append({"opens": ok, "warns": ok and bool(ds), "accuses": ok and any(accused(d, r["ids"]) for d in ds)})
            if ok:
                opened.append(good)
            line += (f" {c['first']['state']} {c['first']['seconds']}s {c['first']['peak_mb']}MB"
                     f" install={i['seconds']}s" + (f" again={c['again']['state']}" if "again" in c else "")
                     + (f" after_doctor={c['opens_after_fix']}" if "opens_after_fix" in c else "")
                     + (f" 8gb={c['with_8_gb']['state']}" if "with_8_gb" in c else "")
                     + (f" PROBLEMS={i['problems'][:2]}" if i.get("problems") else ""))
            if a.half == "tuning" or not ok:
                line += f" doctor={[(d['kind'], d.get('culprit')) for d in ds]}"
        if a.packs:
            print(line)
    cases = [(r, c) for r in results for c in r["cases"]]
    rows = [{**judge(c, r["ids"]), "slug": r["slug"]} for r, c in cases if c.get("breaks")]
    if a.rows:
        for r in rows:
            marks = "".join(m if r[k] else "." for m, k in zip("CMFO", ("cause", "mod", "offers", "opens")))
            print(f"{marks} {r['slug'][:30]:30} {r['family']:18} {r['first']:12} {r['kind']} rounds={r['rounds']} "
                  f"last={r['last']} | {r['what'][:120]}" + (f" | BLAMES {r['blames']} TOUCHES {r['touches']}"
                                                            if r["blames"] or r["touches"] else ""))
        for r, c in cases:
            if c.get("error"):
                print("LAB ERROR", r["slug"], c["family"], c["error"].strip().splitlines()[-1])
    print(json.dumps({
        "packs": len(results), "installed": sum(bool(r.get("install", {}).get("ok")) for r in results),
        "open as they come": sum(c["opens"] for c in controls),
        "seconds to the menu, median": statistics.median(g["seconds"] for g in opened) if opened else None,
        "peak memory MB, median": statistics.median(g["peak_mb"] for g in opened) if opened else None,
        "healthy packs with a warning": share([c for c in controls if c["opens"]], "warns"),
        "healthy packs with a mod accused": share([c for c in controls if c["opens"]], "accuses"),
        "damages that did not stop the game": sum(not c.get("breaks") and "error" not in c for _, c in cases),
        "damages on a pack that had to be repaired first": sum(r["base"] != "as it comes" for r in rows),
        "lab errors": sum("error" in c for _, c in cases), "damages": table(rows),
        "by family": {f: {k: share([r for r in rows if r["family"] == f], k) for k in ("cause", "opens")}
                      for f in sorted(Counter(r["family"] for r in rows))}}, indent=1))


if __name__ == "__main__":
    main()
