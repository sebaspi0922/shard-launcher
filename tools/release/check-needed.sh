#!/usr/bin/env bash
# Fails if a Linux binary links (NEEDED) anything outside glibc and libgcc.
# The rest (fontconfig, X11, Wayland...) is opened with dlopen: if it were missing as
# NEEDED, the loader would abort before main without Shard being able to warn.
# Usage: check-needed.sh <binario>...
set -euo pipefail
[[ $# -gt 0 ]] || { echo "usage: $0 <binary>..." >&2; exit 2; }
status=0
for bin in "$@"; do
    needed=$(readelf -d "$bin" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
    [[ -n "$needed" ]] || { echo "$bin: no NEEDED (is it not a dynamic ELF?)" >&2; exit 1; }
    while read -r lib; do
        case "$lib" in
            libc.so.* | libm.so.* | libgcc_s.so.* | ld-linux*.so.* | libpthread.so.* | libdl.so.*) ;;
            *) echo "$bin: NEEDED not allowed: $lib" >&2; status=1 ;;
        esac
    done <<< "$needed"
    echo "$bin: NEEDED = $(echo $needed)"
done
exit $status
