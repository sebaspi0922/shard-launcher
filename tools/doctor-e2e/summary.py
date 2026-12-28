#!/usr/bin/env python3
"""Reads the results of `run.py` and measures the doctor.

    python3 -I tools/doctor-e2e/summary.py <out> [--half tuning|final|all] [--rows]

`--rows` lists each case, and refuses to do so for the final half. The metrics are explained in
`docs/doctor-e2e.md`.
"""

import argparse
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent

# What each kind of diagnosis tells the player is wrong.
MEANS = {
    "missing_dependency": {"missing_dependency"},
    "dependency_version_mismatch": {"wrong_version", "loader_version"},
    "forge_dependency_version_mismatch": {"wrong_version", "loader_version"},
    "dependency_renamed": {"wrong_version"},
    "loader_too_old": {"loader_version"},
    "java_version_mismatch": {"java"},
    "out_of_memory": {"memory"},
    "reserve_space_failed": {"memory"},
    "memory_exceeds_ram": {"memory"},
    "low_memory_for_mods": {"memory"},
    "bad_jvm_flag": {"jvm_args", "memory"},
    "bad_jvm_flag_unknown": {"jvm_args"},
    "mixin_crash_known": {"broken_mod", "mods_clash", "wrong_version"},
    "mod_code_crash": {"broken_mod", "mods_clash"},
    "verify_error": {"broken_mod", "mods_clash"},
    "incompatible_mods": {"mods_clash", "wrong_version"},
    "block_id_conflict": {"mods_clash"},
    "duplicate_mods": {"duplicate"},
    "wrong_loader_mod": {"other_loader"},
    "corrupted_archive": {"damaged_mod_file"},
    "corrupted_options": {"damaged_config"},
    "corrupted_servers_dat": {"damaged_config"},
    "corrupted_config": {"damaged_config"},
    "corrupted_world": {"damaged_world"},
    "session_lock_corrupted": {"damaged_world"},
    "world_tick_crash_known": {"broken_mod", "damaged_world"},
    "vanilla_opengl_not_supported": {"graphics"},
    "pixel_format_not_accelerated": {"graphics"},
    "native_driver_crash": {"graphics"},
    "mod_needs_newer_opengl": {"graphics"},
    "native_crash_no_report": {"graphics"},
    "shader_newer_than_game": {"graphics"},
    "loader_install_broken": {"damaged_install"},
    "game_files_damaged": {"damaged_install"},
    "closed_by_system": {"closed_from_outside", "memory"},
    "closed_from_outside": {"closed_from_outside"},
    "closed_while_frozen": {"closed_from_outside"},
}
# They say that something failed, but not what: neither right nor a false accusation.
UNSURE = {"unknown_crash", "mixin_crash_unknown", "world_tick_crash_unknown",
          "incompatible_mod_set_fabric", "forge_mod_resolution_failed",
          "bad_jvm_flag_no_custom_args"}
# Changes a mod or takes it away.
TOUCHES = {"disable_mod", "update_mod"}


def norm(s):
    return re.sub(r"[^a-z0-9]", "", s.lower())


def means(kind):
    return {"mods_clash"} if kind.startswith("incompatible_pair_") else MEANS.get(kind, set())


def same_mod(name, culprits, ids):
    """Is `name` (a file or an id) one of `culprits`? `ids`: file -> id, from the jars."""
    mine = {norm(name), norm(ids.get(name, ""))} - {""}
    return any(norm(c) in m or m in norm(c) for c in culprits for m in mine if len(m) >= 3 and norm(c))


def judge(case, result, ids):
    """What the player sees: the first diagnosis that is not a mere note."""
    report = result.get("report", {})
    # That something outside closed the game is a note for the doctor, and the whole answer here.
    seen = [d for d in report.get("diagnoses", [])
            if d["severity"] != "info" or d["kind"] == "closed_from_outside"]
    truth, row = case["truth"], {}
    top = seen[0] if seen else None
    row["kind"] = top["kind"] if top else None
    row["cause"] = bool(top and means(top["kind"]) & set(truth["causes"]))
    row["silent"] = not case.get("control") and top is None
    row["unsure"] = bool(top and not means(top["kind"]))
    # It does not know the cause, but says what to try next.
    row["advice"] = row["unsure"] and bool({"last_added", "halve"} & set(top["params"]))
    # An installed mod that is not to blame is named as the culprit, or a fix would touch it.
    blamed = []
    for d in seen[:1]:
        fix = d.get("fix") or {}
        name = fix.get("file_name") if fix.get("type") in TOUCHES else None
        name = name or d["params"].get("mod_file")
        if not name and d.get("culprit"):
            c = norm(d["culprit"])
            name = next((f for f, i in ids.items() if c in (norm(f), norm(i or ""))), None)
        if name:
            blamed.append(name)
    row["blamed"] = [b for b in blamed if not same_mod(b, truth["culprits"], ids)]
    gone = set()
    before = {m for m in result.get("mods_before", []) if m.endswith(".jar")}
    for step in result.get("rounds", []):
        after = set(step.get("mods_after", []))
        gone |= {m for m in before if m not in after and m + ".disabled" in after}
    row["disabled_innocent"] = sorted(g for g in gone if not same_mod(g, truth["culprits"], ids))
    row["false_blame"] = bool(row["blamed"] or row["disabled_innocent"])
    row["offers_fix"] = any(d.get("fix") for d in seen)
    row["opens"] = result.get("opens_after_fix")
    row["rounds"] = len([s for s in result.get("rounds", []) if s.get("applied")])
    return row


def load(out):
    cases = {p.stem: json.loads(p.read_text()) for p in (HERE / "cases").glob("*.json")}
    halves = json.loads((HERE / "halves.json").read_text())
    for path in sorted(Path(out).rglob("result.json")):
        result = json.loads(path.read_text())
        case = cases.get(result["case"])
        if case is None:
            continue
        inst = path.parent / "instancia.json"
        mods = json.loads(inst.read_text())["mods"] if inst.exists() else []
        yield halves.get(case["name"], "tuning"), case, result, {m["file"]: m["id"] for m in mods}


def table(rows):
    broken = [r for r in rows if not r["control"]]
    fixable = [r for r in broken if r["opens"] is not None and not r["by_hand"]]
    share = lambda k, of: f"{sum(bool(r[k]) for r in of)}/{len(of)}"  # noqa: E731
    return {"cases": len(rows), "right cause": share("cause", broken),
            "the game opens after the fix": share("opens", fixable),
            "not sure, and says what to try": share("advice", [r for r in broken if r["unsure"]]),
            "silent": share("silent", broken), "false blame": share("false_blame", rows)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--half", default="tuning", choices=["tuning", "final", "all"])
    ap.add_argument("--rows", action="store_true")
    a = ap.parse_args()
    if a.rows and a.half != "tuning":
        ap.error("the rows of the final half are not listed: nobody writes rules looking at them")
    rows, not_as_designed = [], []
    for half, case, result, ids in load(a.out):
        if a.half not in ("all", half):
            continue
        if not result.get("as_designed", True):
            not_as_designed.append(case["name"])
            continue
        row = judge(case, result, ids)
        row.update(name=case["name"], control=bool(case.get("control")),
                   by_hand=bool(case["truth"].get("by_hand")), first=result["first"]["state"])
        rows.append(row)
    if a.rows:
        for r in rows:
            marks = "".join(c if v else "." for c, v in (
                ("C", r["cause"]), ("O", r["opens"]), ("S", r["silent"]), ("B", r["false_blame"])))
            print(f"{marks} {r['name']:52} {r['first']:12} {r['kind']} fix={r['offers_fix']} "
                  f"rounds={r['rounds']} {r['blamed'] + r['disabled_innocent'] or ''}")
        print("not as designed:", ", ".join(not_as_designed) or "none")
    else:
        print(f"not as designed: {len(not_as_designed)}")
    print(json.dumps(table(rows), indent=1))


if __name__ == "__main__":
    main()
