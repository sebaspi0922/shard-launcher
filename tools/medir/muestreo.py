#!/usr/bin/env python3
"""Samples the memory of a process every 500 ms (Linux):

  muestreo.py PID [--cada 0.5] [--csv FILE]
  muestreo.py --lanzar [--cada 0.5] [--csv FILE] -- COMMAND [ARGS …]

Each sample: `unix_us,pss_kb,rss_kb,vmhwm_kb` (PSS from /proc/PID/smaps_rollup,
VmRSS and VmHWM from /proc/PID/status). It ends when the process dies and writes
the summary (observed PSS peak and final VmHWM). The same `unix_us` clock as the
driver's `SHARD_PHASE` and `SHARD_MEM` lets you match the points of the
`SHARD_BENCH=memoria` script.
"""
import argparse
import subprocess
import sys
import time


def leer(pid: int):
    """(pss, rss, hwm) in kB, or None if the process no longer exists."""
    try:
        with open(f"/proc/{pid}/smaps_rollup") as f:
            pss = next((int(l.split()[1]) for l in f if l.startswith("Pss:")), 0)
        rss = hwm = 0
        with open(f"/proc/{pid}/status") as f:
            for l in f:
                if l.startswith("VmRSS:"):
                    rss = int(l.split()[1])
                elif l.startswith("VmHWM:"):
                    hwm = int(l.split()[1])
        return pss, rss, hwm
    except (FileNotFoundError, ProcessLookupError, PermissionError):
        return None


def muestrear(pid: int, cada: float, salida, proceso=None) -> int:
    n, pico_pss, ultimo = 0, 0, (0, 0, 0)
    print("unix_us,pss_kb,rss_kb,vmhwm_kb", file=salida)
    siguiente = time.monotonic()
    while True:
        # A child that has already finished stays a zombie until wait(): /proc is no use.
        m = None if proceso is not None and proceso.poll() is not None else leer(pid)
        if m is None:
            break
        ultimo = m
        pico_pss = max(pico_pss, m[0])
        print(f"{time.time_ns() // 1000},{m[0]},{m[1]},{m[2]}", file=salida, flush=True)
        n += 1
        siguiente += cada
        time.sleep(max(0.0, siguiente - time.monotonic()))
    print(f"muestras={n} pss_pico_kb={pico_pss} vmhwm_final_kb={ultimo[2]}", file=sys.stderr)
    return n


def main() -> int:
    argv = sys.argv[1:]
    orden = []
    if "--" in argv:
        i = argv.index("--")
        argv, orden = argv[:i], argv[i + 1:]
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("pid", nargs="?", type=int)
    p.add_argument("--lanzar", action="store_true", help="launches the command after `--` and samples it")
    p.add_argument("--cada", type=float, default=0.5)
    p.add_argument("--csv", help="output file (standard output by default)")
    a = p.parse_args(argv)
    if a.lanzar == (a.pid is not None) or (a.lanzar and not orden):
        p.error("either a PID, or --lanzar -- COMMAND")
    proceso = subprocess.Popen(orden) if a.lanzar else None
    pid = proceso.pid if proceso else a.pid
    salida = open(a.csv, "w") if a.csv else sys.stdout
    try:
        muestrear(pid, a.cada, salida, proceso)
    finally:
        if a.csv:
            salida.close()
    return proceso.wait() if proceso else 0


if __name__ == "__main__":
    sys.exit(main())
