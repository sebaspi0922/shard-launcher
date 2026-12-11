#!/usr/bin/env bash
# Falla si un binario de Linux enlaza (NEEDED) algo fuera de glibc y libgcc.
# Lo demás (fontconfig, X11, Wayland…) se abre con dlopen: si faltara como
# NEEDED, el cargador abortaría antes de main sin que Shard pueda avisar.
# Uso: check-needed.sh <binario>...
set -euo pipefail
[[ $# -gt 0 ]] || { echo "uso: $0 <binario>..." >&2; exit 2; }
status=0
for bin in "$@"; do
    needed=$(readelf -d "$bin" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
    [[ -n "$needed" ]] || { echo "$bin: sin NEEDED (¿no es un ELF dinámico?)" >&2; exit 1; }
    while read -r lib; do
        case "$lib" in
            libc.so.* | libm.so.* | libgcc_s.so.* | ld-linux*.so.* | libpthread.so.* | libdl.so.*) ;;
            *) echo "$bin: NEEDED no permitida: $lib" >&2; status=1 ;;
        esac
    done <<< "$needed"
    echo "$bin: NEEDED = $(echo $needed)"
done
exit $status
