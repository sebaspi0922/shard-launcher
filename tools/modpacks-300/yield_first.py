#!/usr/bin/env python3
"""Before each pack: the checks of the pull requests and the releases go first.

    yield_first.py <number of the job>

If another workflow of the repository waits for a machine, or a release is being made, only the two jobs of
the lab with the lowest numbers go on. The others look three times in four minutes, and then leave their
machine: exit 1. What they leave is asked for again later."""

import json
import os
import subprocess
import sys
import time

REPO = "sebaspi0922/shard-launcher"
WAITING = {"queued", "pending", "requested", "waiting"}
AT_ONCE = 2


def api(query):
    r = subprocess.run(["gh", "api", f"repos/{REPO}/actions/{query}"], capture_output=True, text=True, encoding="utf-8")
    return json.loads(r.stdout) if r.returncode == 0 else None


def busy():
    queued, release = api("runs?status=queued&per_page=50"), api("workflows/release.yml/runs?per_page=10")
    if queued is None or release is None:
        return "GitHub does not answer"
    others = [r["name"] for r in queued["workflow_runs"] if not r["name"].startswith("Lab 300")]
    making = [r["id"] for r in release["workflow_runs"] if r["status"] in WAITING | {"in_progress"}]
    return f"waiting: {others}, releases: {making}" if others or making else None


def first(number):
    """Whether this job is one of the two that go on."""
    playing = []
    for page in (1, 2):
        found = api(f"runs/{os.environ['GITHUB_RUN_ID']}/jobs?per_page=100&page={page}")
        if found is None:
            return False
        playing += [int(j["name"].split()[3]) for j in found["jobs"] if j["name"].startswith("play ") and j["status"] == "in_progress"]
    return number in sorted(playing)[:AT_ONCE]


def main():
    for left in (2, 1, 0):
        why = busy()
        if not why or first(int(sys.argv[1])):
            return 0
        print("others go first:", why, flush=True)
        if left:
            time.sleep(120)
    return 1


if __name__ == "__main__":
    sys.exit(main())
