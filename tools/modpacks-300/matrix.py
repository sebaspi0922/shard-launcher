#!/usr/bin/env python3
"""The jobs that `lab.json` asks for, as the matrices of the workflow.

`lab.json`: {"parallel": 8, "runs": [{"tag": "main", "ref": "<commit>", "os": ["linux"], "half": "work" | "final",
"packs": ["<slug>", ...], "per_job": 5, "doctors": {"<name>": "<commit>"}}]}. On Windows, without `packs`, only those that the plan marks.
Neighbours in the plan share the game and the loader, and so they share the downloads."""

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUNNERS = {"linux": "ubuntu-24.04", "windows": "windows-2022"}


def main():
    plan = json.loads((HERE / "plan.json").read_text(encoding="utf-8"))["packs"]
    lab = json.loads((HERE / "lab.json").read_text())
    builds, jobs = [], []
    for run in lab["runs"]:
        for system in run["os"]:
            builds.append({"tag": run["tag"], "ref": run["ref"], "os": system, "runner": RUNNERS[system]})
            # Other versions of the Doctor, which only read what this one played.
            for name, ref in run.get("doctors", {}).items():
                builds.append({"tag": f"doctor-{name}", "ref": ref, "os": system, "runner": RUNNERS[system]})
            chosen = run.get("packs") or [p["slug"] for p in plan if p["half"] == run["half"] and (system == "linux" or p["windows"])]
            size = run.get("per_job", 5)
            for i in range(0, len(chosen), size):
                jobs.append({"tag": run["tag"], "os": system, "runner": RUNNERS[system], "n": len(jobs), "slugs": " ".join(chosen[i:i + size])})
    print("parallel=" + str(min(lab.get("parallel", 8), 8)))
    print("builds=" + json.dumps(builds))
    print("jobs=" + json.dumps(jobs))


if __name__ == "__main__":
    main()
