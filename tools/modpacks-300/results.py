#!/usr/bin/env python3
"""The results travel in the log of each job: they are text and small screenshots.

    results.py print <out>                 in the job, after each pack
    results.py fetch <run id> <folder>     afterwards, with `gh api`: one folder per tag and system"""

import base64
import io
import json
import re
import subprocess
import sys
import tarfile
from pathlib import Path

REPO = "sebaspi0922/shard-launcher"
KINDS = {".json", ".log", ".txt", ".jpg"}


def show(out):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w:xz") as tar:
        for p in sorted(Path(out).rglob("*")):
            # Only what the lab wrote: never a jar, a pack or a file of the game.
            if p.is_file() and p.suffix in KINDS and p.stat().st_size < 5 << 20:
                tar.add(p, p.relative_to(out).as_posix())
    text = base64.b64encode(data.getvalue()).decode()
    print("RESULTS-BEGIN")
    for i in range(0, len(text), 4000):
        print("R:" + text[i: i + 4000])
    print("RESULTS-END", flush=True)


def gh(path):
    return subprocess.run(["gh", "api", f"repos/{REPO}/{path}"], capture_output=True, check=True).stdout


def fetch(run, folder):
    folder, page, jobs = Path(folder), 1, []
    folder.mkdir(parents=True, exist_ok=True)
    while True:
        found = json.loads(gh(f"actions/runs/{run}/jobs?per_page=100&page={page}"))["jobs"]
        jobs += found
        if len(found) < 100:
            break
        page += 1
    for job in jobs:
        if not job["name"].startswith("play ") or job["status"] != "completed":
            continue
        done = folder / f".{job['id']}"
        if done.exists():
            continue
        tag, system = job["name"].split(" ")[1:3]
        try:
            log = gh(f"actions/jobs/{job['id']}/logs").decode("utf-8", "replace")
        except subprocess.CalledProcessError:
            print("no log:", job["name"])
            continue
        dest = folder / f"{tag}-{system}"
        dest.mkdir(parents=True, exist_ok=True)
        blocks = re.findall(r"RESULTS-BEGIN(.*?)RESULTS-END", log, re.S)
        for block in blocks:
            text = "".join(re.findall(r"(?m)^\S+ R:([\w+/=]+)\s*$", block))
            with tarfile.open(fileobj=io.BytesIO(base64.b64decode(text)), mode="r:xz") as tar:
                tar.extractall(dest, filter="data")
        print(job["conclusion"], len(blocks), "packs:", job["name"][:90])
        done.touch()
    for d in sorted(p for p in folder.iterdir() if p.is_dir()):
        print(d.name, len(list(d.glob("*/result.json"))))


if __name__ == "__main__":
    {"print": show, "fetch": fetch}[sys.argv[1]](*sys.argv[2:])
