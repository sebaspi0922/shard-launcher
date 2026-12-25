#!/usr/bin/env python3
"""The jobs that `lab.json` asks for, as the matrices of the workflow.

`lab.json`: {"runs": [{"tag": "main", "ref": "<commit>", "os": ["linux", "windows"], "cases": 3,
"packs": ["<slug>", ...], "half": "tuning" | "final", "trial": "<families>"}]}. Without `packs` or
`half`, the whole plan. On Windows only the packs that the plan marks, with one case each."""

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUNNERS = {"linux": "ubuntu-24.04", "windows": "windows-2022"}


def main():
    plan = json.loads((HERE / "plan.json").read_text())["packs"]
    builds, jobs = [], []
    for run in json.loads((HERE / "lab.json").read_text())["runs"]:
        for system in run["os"]:
            builds.append({"tag": run["tag"], "ref": run["ref"], "os": system, "runner": RUNNERS[system]})
            chosen = run.get("packs") or [p["slug"] for p in plan if run.get("half") in (None, p["half"])
                                          and (system == "linux" or p["windows"])]
            for slug in chosen:
                jobs.append({"tag": run["tag"], "os": system, "runner": RUNNERS[system], "slug": slug,
                             "cases": run.get("cases", 3) if system == "linux" else 1, "trial": run.get("trial", "")})
    print("builds=" + json.dumps(builds))
    print("jobs=" + json.dumps(jobs))


if __name__ == "__main__":
    main()
