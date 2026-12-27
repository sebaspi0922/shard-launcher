#!/usr/bin/env python3
"""Weighs shard-ui binaries as they ship: startup, memory at rest and size.

  weigh.py --data DATA OUT NAME=BINARY [NAME=BINARY …]

  python3 tools/medir/weigh.py --data ~/bench-shard/fixtures/i17 out \\
      before=/path/shard-ui after=target/release/shard-ui

It needs no instrumented binary: it uses the `SHARD_TIMING` stamps and what the
system says of the process. Everything runs in displays of its own (headless
weston and Xvnc), with a D-Bus session and a tray of its own and no network, never in
anyone's session.
Runs are interleaved (A B, B A, …) and each one starts with a new copy of the data.

Startup, in ms since exec, on Wayland (`--starts` runs, once with everything in the page
cache and once with the binary, the data and the fonts dropped from it):
  window   first frame handed to the compositor;
  ready    the instances reached the model of Home (`SHARD_READY`);
  useful   first frame handed after that: the person can already play.

Memory, in MB, on X11 (`--mems` runs), after 8 s at rest in each place:
  home     Home, without touching anything;
  library  Instances;
  browsed  back on Home after Instances, Explore, Servers, Skins, Settings and one instance.
`pss` is the one to compare. `anon` is its private part: heap, stacks and data. `file` is the
code and libraries, which the system can drop and read again. `shmem` is the window's buffers. A run
in which the system swapped the app out is repeated.

Requires weston, Xvnc, xdotool, gdbus, dbus-run-session, python3-gi and unshare,
and `import` (ImageMagick) for `--shots`. OUT must be on a real disk. Sizes come from the binary
itself and from `strip` on a copy.
"""
import argparse
import contextlib
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import frio  # noqa: E402

CPUS = os.environ.get("CPUS", "4-7")
TRAY = HERE.parent / "slint/sni-watcher.py"
LOAD_MAX = float(os.environ.get("CARGA_MAX", "3"))
# Rail of the default window (`--shots` shows whether the clicks still land where they should).
HOME, INSTANCES, EXPLORE, SERVERS, SKINS = ((36, y) for y in (90, 138, 186, 234, 282))
SETTINGS, FIRST_CARD = (36, 542), (200, 180)
TOUR = [("explore", EXPLORE), ("servers", SERVERS), ("skins", SKINS), ("settings", SETTINGS), ("instances", INSTANCES), ("instance", FIRST_CARD)]


def calm():
    """Waits until the machine is quiet and has memory to spare: another build would spoil the
    numbers, and a system short of memory takes pages from the app."""
    while True:
        load = os.getloadavg()[0]
        free = int(re.search(r"MemAvailable:\s+(\d+)", Path("/proc/meminfo").read_text())[1]) / 2**20
        if load <= LOAD_MAX and free >= 3:
            return
        print(f"load {load:.1f}, {free:.1f} GB available: waiting", file=sys.stderr)
        time.sleep(10)


def launch(binary, data, log, **env):
    """Starts the binary without network and in a session D-Bus of its own that has a tray.
    Returns the process to wait for, its PID and when it was executed (µs since the epoch)."""
    skip = ("DISPLAY", "WAYLAND_DISPLAY", "SLINT_BACKEND", "SLINT_SCALE_FACTOR", "SHARD_LOG")
    env = {k: v for k, v in os.environ.items() if k not in skip} | {"SHARD_TIMING": "1", "SLINT_SCALE_FACTOR": "1", "LC_ALL": "C", "CPUS": CPUS} | env
    script = """
        python3 "$0" & gdbus wait --session --timeout 5 org.kde.StatusNotifierWatcher || exit 1
        echo "BORN $$ $EPOCHREALTIME"; exec taskset -c "$CPUS" "$@" """
    cmd = ["unshare", "-cn", "dbus-run-session", "--", "bash", "-c", script, str(TRAY)]
    proc = subprocess.Popen([*cmd, str(binary), "--data-dir", str(data)], env=env, stdout=log, stderr=log)
    end = time.monotonic() + 10
    while time.monotonic() < end and proc.poll() is None:
        if m := re.search(rb"^BORN (\d+) (\d+)\.(\d+)$", Path(log.name).read_bytes(), re.M):
            return proc, int(m[1]), int(m[2] + m[3])
        time.sleep(0.002)
    proc.kill()
    raise RuntimeError(f"{binary} did not start: {log.name}")


def stop(proc, pid):
    try:
        os.kill(pid, 15)
    except OSError:
        pass
    try:
        proc.wait(5)
    except subprocess.TimeoutExpired:
        os.kill(pid, 9)
        proc.wait()


def memory(pid):
    """MB from /proc/PID/smaps_rollup."""
    kb = {}
    for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()[1:]:
        k, v = line.split(":")
        kb[k] = int(v.split()[0]) / 1024
    names = {"pss": "Pss", "rss": "Rss", "anon": "Pss_Anon", "file": "Pss_File", "shmem": "Pss_Shmem", "swap": "SwapPss"}
    return {k: kb[v] for k, v in names.items()}


# In the log of libwayland `[ms.µs]` is the real clock in µs modulo 2^32.
REQUEST = re.compile(rb"\[\s*(\d+)\.(\d+)\].*-> wl_surface[@#]\d+\.(attach|commit)\((.*)")
READY = re.compile(rb"^SHARD_READY ms=\S+ unix_us=(\d+)", re.M)


def frames(log, born):
    """ms since `born` of every commit that carries a buffer."""
    out, attached = [], False
    for m in REQUEST.finditer(log):
        if m[3] == b"attach":
            attached = not m[4].startswith(b"nil")
        elif attached:
            out.append(((int(m[1]) * 1000 + int(m[2]) - born) % 2**32) / 1000)
            attached = False
    return out


def start_once(binary, seed, sock, tmp, cold):
    data = Path(tmp) / "data"
    shutil.copytree(seed, data)
    if cold:
        with contextlib.redirect_stdout(sys.stderr):
            frio.main([str(binary), str(data), "/usr/share/fonts", "/var/cache/fontconfig"])
    with open(Path(tmp).parent / "app.log", "wb") as log:
        proc, pid, born = launch(binary, data, log, WAYLAND_DISPLAY=sock, WAYLAND_DEBUG="1")
    try:
        end = time.monotonic() + 15
        while time.monotonic() < end:
            time.sleep(0.02)
            text = Path(log.name).read_bytes()
            ready = READY.search(text)
            shown = frames(text, born)
            ready = (int(ready[1]) - born) / 1000 if ready else None
            useful = [f for f in shown if ready is not None and f >= ready]
            if useful:
                return {"window": shown[0], "ready": ready, "useful": useful[0]}
        raise RuntimeError(f"{binary}: no useful window in 15 s ({log.name})")
    finally:
        stop(proc, pid)
        shutil.rmtree(data)


def memory_once(binary, seed, display, tmp, shots):
    data = Path(tmp) / "data"
    shutil.copytree(seed, data)
    subprocess.run([sys.executable, HERE / "fixtures.py", "precarga", data], check=True, stdout=subprocess.DEVNULL)

    def x(*args):
        return subprocess.run(["xdotool", *map(str, args)], env=os.environ | {"DISPLAY": display}, check=True, capture_output=True, text=True, timeout=20).stdout

    def look(name, wait):
        time.sleep(wait)
        if shots:
            subprocess.run(["import", "-display", display, "-window", "root", f"{shots}-{name}.png"], check=True)

    with open(Path(tmp).parent / "app.log", "wb") as log:
        proc, pid, _ = launch(binary, data, log, DISPLAY=display)
    try:
        window = x("search", "--sync", "--onlyvisible", "--class", "dev.shard.Shard").split()[0]

        def click(at):
            x("mousemove", "--window", window, *at, "click", 1)

        out = {}
        look("home", 8)
        out["home"] = memory(pid)
        click(INSTANCES)
        look("library", 8)
        out["library"] = memory(pid)
        for name, at in TOUR:
            click(at)
            look(name, 2)
        click(HOME)
        look("browsed", 8)
        out["browsed"] = memory(pid)
        return out
    finally:
        stop(proc, pid)
        shutil.rmtree(data)


@contextlib.contextmanager
def server(cmd, ready, log, env=None):
    with open(log, "wb") as f:
        proc = subprocess.Popen(list(map(str, cmd)), stdout=f, stderr=f, env=env)
    try:
        end = time.monotonic() + 10
        while not ready.exists():
            if time.monotonic() > end or proc.poll() is not None:
                raise RuntimeError(f"{cmd[0]} did not start: {log}")
            time.sleep(0.05)
        time.sleep(0.5)
        yield
    finally:
        proc.terminate()
        proc.wait()


def summary(rows, names):
    """Median and spread of each metric, and the change from the first binary."""
    lines = [f"{'':<22}" + "".join(f"{n:>24}" for n in names)]
    for metric in dict.fromkeys(r["metric"] for r in rows):
        cells, base = [], None
        for n in names:
            v = [r["value"] for r in rows if r["metric"] == metric and r["binary"] == n]
            med = statistics.median(v)
            mad = statistics.median(abs(i - med) for i in v)
            change = "" if not base else f" {100 * (med / base - 1):+.0f} %"
            base = med if base is None else base
            cells.append(f"{f'{med:.1f} ±{mad:.1f}{change}':>24}")
        lines.append(f"{metric:<22}" + "".join(cells))
    return "\n".join(lines)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("out", type=Path)
    p.add_argument("binaries", nargs="+", metavar="NAME=BINARY")
    p.add_argument("--data", required=True, type=Path, help="data folder with instances (`fixtures.py instancias`)")
    p.add_argument("--starts", type=int, default=15)
    p.add_argument("--mems", type=int, default=5)
    p.add_argument("--shots", action="store_true", help="keep a screenshot of every place")
    a = p.parse_args()
    if not all(re.match(r"[\w.-]+=.", i) for i in a.binaries):
        p.error("each binary goes as NAME=BINARY")
    binaries = {n: Path(b).resolve() for n, b in (i.split("=", 1) for i in a.binaries)}
    if len(binaries) < len(a.binaries):
        p.error("two binaries have the same name")
    if a.shots and not shutil.which("import"):
        p.error("--shots needs `import` (ImageMagick)")
    a.out.mkdir(parents=True, exist_ok=True)
    if subprocess.run(["stat", "-f", "-c", "%T", a.out], check=True, capture_output=True, text=True).stdout.strip() == "tmpfs":
        p.error(f"{a.out} is a tmpfs, which cannot be dropped from memory for the cold runs")
    rows = []
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))  # so that a `kill` also closes what this started

    with open(a.out / "runs.csv", "w") as f:
        f.write("binary,metric,value\n")

    def note(binary, metric, value):
        rows.append({"binary": binary, "metric": metric, "value": value})
        with open(a.out / "runs.csv", "a") as f:  # what is measured is not lost if a later run fails
            f.write(f"{binary},{metric},{value}\n")

    def rounds(n):
        for i in range(n):
            calm()
            names = list(binaries)
            yield from ((i, b) for b in (names if i % 2 == 0 else names[::-1]))
            print(f"run {i + 1}/{n}", file=sys.stderr)

    # The sockets go apart: the path of one has to be short.
    with tempfile.TemporaryDirectory(dir=a.out) as tmp, tempfile.TemporaryDirectory(dir="/tmp") as short:
        for name, binary in binaries.items():
            binary = binaries[name] = Path(shutil.copy(binary, f"{tmp}/{name}.bin"))
            shutil.copy(binary, f"{tmp}/strip")
            note(name, "binary", binary.stat().st_size / 2**20)
            subprocess.run(["strip", f"{tmp}/strip"], check=True)
            note(name, "binary stripped", os.stat(f"{tmp}/strip").st_size / 2**20)
        sock = f"shard-weigh-{os.getpid()}"
        runtime = Path(os.environ.setdefault("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"))
        weston = [HERE.parent / "medir-renderers/weston-headless.sh", sock, 1280, 800]
        with server(weston, runtime / sock, a.out / "weston.log", os.environ | {"WESTON_RENDERER": "pixman", "TMPDIR": tmp}):
            for cold in (False, True):
                for b in binaries.values():  # warms the cache up
                    start_once(b, a.data, sock, tmp, False)
                for _, name in rounds(a.starts):
                    for k, v in start_once(binaries[name], a.data, sock, tmp, cold).items():
                        note(name, f"{'cold' if cold else 'warm'} {k}", v)
        number = next(n for n in range(90, 200) if not Path(f"/tmp/.X11-unix/X{n}").exists())
        xvnc = ["Xvnc", f":{number}", "-geometry", "1280x800", "-depth", 24, "-SecurityTypes", "None", "-rfbport", -1, "-rfbunixpath", f"{short}/vnc"]
        with server(xvnc, Path(f"/tmp/.X11-unix/X{number}"), a.out / "xvnc.log"):
            for i, name in rounds(a.mems):
                shots = a.out / name if a.shots and i == 0 else None
                for _ in range(5):
                    places = memory_once(binaries[name], a.data, f":{number}", tmp, shots)
                    if all(m["swap"] < 0.1 for m in places.values()):
                        break
                    print(f"{name}: swapped out, again", file=sys.stderr)
                    calm()
                else:
                    sys.exit(f"{name}: the system keeps swapping it out; measure when there is more memory")
                for place, m in places.items():
                    for k, v in m.items():
                        note(name, f"{place} {k}", v)

    text = summary(rows, list(binaries))
    (a.out / "summary.txt").write_text(text + "\n")
    print(text)


if __name__ == "__main__":
    main()
