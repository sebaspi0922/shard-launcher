#!/usr/bin/env python3
"""Muestrea la memoria de un proceso cada 500 ms (Linux):

  muestreo.py PID [--cada 0.5] [--csv ARCHIVO]
  muestreo.py --lanzar [--cada 0.5] [--csv ARCHIVO] -- ORDEN [ARGS …]

Cada muestra: `unix_us,pss_kb,rss_kb,vmhwm_kb` (PSS de /proc/PID/smaps_rollup,
VmRSS y VmHWM de /proc/PID/status). Termina cuando el proceso muere y escribe
el resumen (pico de PSS observado y VmHWM final). El mismo reloj `unix_us` que
`SHARD_PHASE` y `SHARD_MEM` del driver sirve para cruzar los puntos del guion
`SHARD_BENCH=memoria`.
"""
import argparse
import subprocess
import sys
import time


def leer(pid: int):
    """(pss, rss, hwm) en kB, o None si el proceso ya no existe."""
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
    p.add_argument("--lanzar", action="store_true", help="lanza la orden tras `--` y la muestrea")
    p.add_argument("--cada", type=float, default=0.5)
    p.add_argument("--csv", help="archivo de salida (por defecto, la salida estándar)")
    a = p.parse_args(argv)
    if a.lanzar == (a.pid is not None) or (a.lanzar and not orden):
        p.error("o un PID, o --lanzar -- ORDEN")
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
