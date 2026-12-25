#!/usr/bin/env python3
"""Until every pack that a plan asks for has its result: waits, reads and asks again for what is missing.

    python3 -I tools/modpacks-300/drive.py <want.json> <folder>

`want.json`: [{"tag", "ref", "half" or "packs", "os": [...]}]. What is missing was left by a job that gave its
machine to the checks of the repository, or by a machine that GitHub cut. Three times at most per pack."""

import json
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import results  # noqa: E402


def gh(path):
    while True:
        r = subprocess.run(["gh", "api", f"repos/{results.REPO}/{path}"], capture_output=True, text=True)
        if r.returncode == 0:
            return json.loads(r.stdout)
        time.sleep(60)


def git(*args):
    return subprocess.run(["git", "-C", str(HERE.parents[1]), *args], capture_output=True, text=True, check=True).stdout


def current():
    """The run of the last push, once there is one."""
    head = git("log", "-1", "--format=%H", "--", "tools/modpacks-300/lab.json").strip()
    for r in gh("actions/runs?branch=lab/modpacks-300&per_page=20")["workflow_runs"]:
        if r["name"] == "Lab 300 play" and r["conclusion"] != "cancelled" and git("merge-base", head, r["head_sha"]).strip() == head:
            return r
    return None


def missing(wants, folder):
    plan, out = json.loads((HERE / "plan.json").read_text())["packs"], []
    for want, system in ((w, s) for w in wants for s in w["os"]):
        chosen = want.get("packs") or [p["slug"] for p in plan if p["half"] == want["half"] and (system == "linux" or p["windows"])]
        left = [s for s in chosen if not (folder / f"{want['tag']}-{system}" / s / "result.json").exists()]
        if left:
            out.append({"tag": want["tag"], "ref": want["ref"], "os": [system], "packs": left, "per_job": want.get("per_job", 5)})
    return out


def main():
    wants, folder = json.loads(Path(sys.argv[1]).read_text()), Path(sys.argv[2])
    asked = Counter()
    while True:
        run = current()
        if run is None:
            time.sleep(30)
            continue
        last = None
        while run["status"] != "completed":
            results.fetch(run["id"], folder)
            time.sleep(180)
            run = gh(f"actions/runs/{run['id']}")
            last = run["status"]
        results.fetch(run["id"], folder)
        print(time.strftime("%H:%M"), "run", run["id"], last, run["conclusion"], flush=True)
        todo = missing(wants, folder)
        for r in todo:
            r["packs"] = [s for s in r["packs"] if asked[(r["tag"], r["os"][0], s)] < 3]
        todo = [r for r in todo if r["packs"]]
        if not todo:
            return
        # A pack only spends one of its times if a machine was really given to it.
        new = {r["tag"] for r in todo if not (folder / f"{r['tag']}-{r['os'][0]}").exists()}
        for r in todo:
            asked.update((r["tag"], r["os"][0], s) for s in r["packs"] if r["tag"] not in new and run["conclusion"] != "failure")
        (HERE / "lab.json").write_text(json.dumps({"parallel": 7, "runs": todo}, indent=1) + "\n")
        git("commit", "-qm", f"Lab 300: {sum(len(r['packs']) for r in todo)} packs that are still missing", "--", "tools/modpacks-300/lab.json")
        git("push", "-q", "origin", "lab/modpacks-300")
        print("asked again for", [(r["tag"], r["os"][0], len(r["packs"])) for r in todo], flush=True)
        time.sleep(60)


if __name__ == "__main__":
    main()
