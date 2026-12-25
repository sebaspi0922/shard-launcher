#!/usr/bin/env python3
"""Measures the results of `play.py` with the criteria of README.md.

    python3 -I tools/modpacks-300/summary.py <folder> [--half work|final|all] [--packs] [--open-final]

`--packs` lists each pack. For the final half it refuses, unless `--open-final`: nobody looks at those
packs while there is something left to correct."""

import argparse
import json
import statistics
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "modpack-marathon")]
import importlib.util  # noqa: E402

spec = importlib.util.spec_from_file_location("marathon_summary", HERE.parent / "modpack-marathon" / "summary.py")
marathon = importlib.util.module_from_spec(spec)
spec.loader.exec_module(marathon)
accused, seen = marathon.accused, marathon.seen


def good(t):
    return t["game"]["world"] == "world"


def outcome(r):
    """One word for the pack: where it stopped, by the last try that agrees with the verdict."""
    if r.get("error"):
        return "lab_error"
    if not r.get("install", {}).get("ok"):
        return "not_installed"
    tries = r["tries"]
    if not tries:
        return "lab_error"
    if r.get("opens"):
        return "world"
    g = [t for t in tries if not good(t)][-1]["game"]
    return g["world"] if g["menu"] == "menu" else f"menu_{g['menu']}"


def row(r, doctor=None):
    o, tries = outcome(r), r.get("tries") or []
    if r.get("again") and good(r["again"]):
        tries = [r["again"]]
    if doctor:
        tries = [{**t, "report": t["others"].get(doctor, {})} for t in tries]
    ds = [d for t in tries if good(t) for d in seen(t["report"])] if o == "world" else []
    menu = any(t["game"]["menu"] == "menu" for t in tries) if o != "world" else True
    if o not in ("world", "not_installed", "lab_error"):
        menu = sum(t["game"]["menu"] == "menu" for t in tries) * 2 > len(tries)
    best = next((t["game"] for t in tries if good(t)), None)
    return {"slug": r["slug"], "outcome": o, "installed": bool(r.get("install", {}).get("ok")), "menu": menu,
            "tries": len(tries), "unsteady": len({good(t) for t in tries}) > 1,
            "warns": [d["kind"] for d in ds], "accused": sorted({f for d in ds for f in accused(d, r["ids"])}),
            "accused_by": sorted({d["kind"] for d in ds if accused(d, r["ids"])}),
            "doctor": sorted({(d["kind"], d.get("culprit")) for t in tries if not good(t) for d in seen(t["report"])}, key=str),
            "after_doctor": r.get("opens_after_fix"), "with_8_gb": (r.get("with_8_gb") or {}).get("state"),
            "menu_s": best and best.get("menu_marker_seconds"), "world_s": best and best.get("arrived_seconds"),
            "peak_mb": best and best["peak_mb"], "install_s": r.get("install", {}).get("seconds"),
            "problems": r.get("install", {}).get("problems"), "lab_opened": any(t["game"].get("worlds_opened_by_lab") for t in tries)}


def load(folder, half="all"):
    found = [json.loads(p.read_text(encoding="utf-8")) for p in sorted(Path(folder).glob("*/result.json"))]
    return [r for r in found if half == "all" or r["half"] == half]


def share(n, of):
    return f"{n}/{of}" + (f" ({100 * n / of:.0f} %)" if of else "")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("folder")
    ap.add_argument("--half", default="work", choices=["work", "final", "all"])
    ap.add_argument("--packs", action="store_true")
    ap.add_argument("--open-final", action="store_true")
    ap.add_argument("--doctor", help="what another version of the Doctor says of the same games")
    a = ap.parse_args()
    if a.packs and a.half != "work" and not a.open_final:
        ap.error("the packs of the final half are not listed while there is something to correct")
    results = load(a.folder, a.half)
    rows = [row(r, a.doctor) for r in results]
    if a.packs:
        for r, x in sorted(zip(results, rows), key=lambda p: (p[1]["outcome"], p[0]["slug"])):
            i = r.get("install", {})
            print(f"{x['outcome']:18} {r['slug'][:38]:38} {i.get('mc', '?'):8} {i.get('loader', '?'):8} mods={i.get('mods', '?')} "
                  f"tries={x['tries']}{'~' if x['unsteady'] else ''} menu={x['menu_s']} world={x['world_s']} mb={x['peak_mb']}"
                  + (f" ACCUSED {x['accused_by']} {x['accused']}" if x["accused"] else f" warns={x['warns']}" if x["warns"] else "")
                  + (f" doctor={x['doctor']} after={x['after_doctor']} 8gb={x['with_8_gb']}" if x["outcome"] != "world" else "")
                  + (f" PROBLEMS={x['problems'][:2]}" if x["problems"] else "") + (" (lab opened worlds)" if x["lab_opened"] else ""))
    ok = [x for x in rows if x["outcome"] == "world"]
    lost = [x for x in rows if x["outcome"] in ("lab_lost", "lab_error")]
    n = len(rows)

    def median(k):
        return statistics.median([x[k] for x in ok if x[k] is not None]) if any(x[k] is not None for x in ok) else None
    print(json.dumps({"packs": n, "installs": share(sum(x["installed"] for x in rows), n), "menu": share(sum(x["menu"] for x in rows), n),
                      "world, one minute": share(len(ok), n), "not measured by the lab": len(lost), "outcomes": Counter(x["outcome"] for x in rows),
                      "unsteady": sum(x["unsteady"] for x in rows), "good packs with a warning": share(sum(bool(x["warns"]) for x in ok), len(ok)),
                      "good packs with a mod accused": share(sum(bool(x["accused"]) for x in ok), len(ok)),
                      "accused by": Counter(k for x in ok for k in x["accused_by"]),
                      "medians": {k: median(k) for k in ("install_s", "menu_s", "world_s", "peak_mb")}}, indent=1, default=str))


if __name__ == "__main__":
    main()
