#!/usr/bin/env python3
"""Before each pack: the checks of the pull requests and the releases go first.

    yield_first.py <number of the job>

If another workflow of the repository waits for a machine, or a release is being made, only one of every
four jobs of the lab goes on (2 of 8). The others wait ten minutes, and then leave their machine: exit 1."""

import json
import subprocess
import sys
import time

REPO = "sebaspi0922/shard-launcher"
WAITING = {"queued", "pending", "requested", "waiting"}


def runs(query):
    r = subprocess.run(["gh", "api", f"repos/{REPO}/actions/{query}"], capture_output=True, text=True)
    return json.loads(r.stdout)["workflow_runs"] if r.returncode == 0 else None


def busy():
    queued, release = runs("runs?status=queued&per_page=50"), runs("workflows/release.yml/runs?per_page=10")
    if queued is None or release is None:
        return "GitHub does not answer"
    others = [r["name"] for r in queued if not r["name"].startswith("Lab 300")]
    making = [r["id"] for r in release if r["status"] in WAITING | {"in_progress"}]
    return f"waiting: {others}, releases: {making}" if others or making else None


def main():
    if int(sys.argv[1]) % 4 == 0:
        return 0
    for _ in range(5):
        why = busy()
        if not why:
            return 0
        print("others go first:", why, flush=True)
        time.sleep(120)
    return 1


if __name__ == "__main__":
    sys.exit(main())
