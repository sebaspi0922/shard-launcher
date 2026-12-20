#!/usr/bin/env python3
"""Drops the given files from the system page cache, to measure a "cold disk"
start without being root:

  frio.py PATH [PATH …]          files or folders (walked entirely)
  frio.py --residente PATH …     only counts how much is in memory (touches nothing)

Uses `posix_fadvise(POSIX_FADV_DONTNEED)` (Linux). Dirty pages are not
dropped: `sync` is run first. Typical use:

  python3 tools/medir/frio.py $B/shard-ui-bench $F/i17 /usr/share/fonts
"""
import ctypes
import mmap
import os
import sys
from pathlib import Path


def archivos(rutas):
    for r in rutas:
        p = Path(r)
        if p.is_dir():
            for d, _, nombres in os.walk(p):
                for n in nombres:
                    f = Path(d) / n
                    if f.is_file() and not f.is_symlink():
                        yield f
        elif p.is_file():
            yield p
        else:
            print(f"frio.py: {p} does not exist", file=sys.stderr)


def residente(ruta: Path):
    """(pages in memory, total pages) according to mincore(2)."""
    tam = ruta.stat().st_size
    if tam == 0:
        return 0, 0
    libc = ctypes.CDLL(None, use_errno=True)
    libc.mmap.restype = ctypes.c_void_p
    libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_long]
    libc.mincore.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p]
    libc.munmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    fd = os.open(ruta, os.O_RDONLY)
    try:
        base = libc.mmap(None, tam, mmap.PROT_READ, mmap.MAP_SHARED, fd, 0)
        if base in (None, ctypes.c_void_p(-1).value):
            raise OSError(ctypes.get_errno(), "mmap")
        paginas = -(-tam // mmap.PAGESIZE)
        vec = (ctypes.c_ubyte * paginas)()
        try:
            if libc.mincore(base, tam, vec) != 0:
                raise OSError(ctypes.get_errno(), "mincore")
        finally:
            libc.munmap(base, tam)
        return sum(v & 1 for v in vec), paginas
    finally:
        os.close(fd)


def main(argv):
    solo_contar = "--residente" in argv
    rutas = [a for a in argv if a != "--residente"]
    if not rutas:
        print(__doc__)
        return 2
    if not hasattr(os, "posix_fadvise"):
        print("frio.py: this system has no posix_fadvise (Linux only)", file=sys.stderr)
        return 1
    if not solo_contar:
        os.sync()
    n = bytes_ = en_mem = total = 0
    for f in archivos(rutas):
        try:
            if solo_contar:
                a, b = residente(f)
                en_mem += a
                total += b
            else:
                fd = os.open(f, os.O_RDONLY)
                try:
                    os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
                finally:
                    os.close(fd)
                bytes_ += f.stat().st_size
            n += 1
        except OSError as e:
            print(f"frio.py: {f}: {e}", file=sys.stderr)
    if solo_contar:
        print(f"{n} files: {en_mem} of {total} pages in memory ({100 * en_mem / max(total, 1):.1f} %)")
    else:
        print(f"{n} files, {bytes_ / 1048576:.1f} MB out of the cache")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
