#!/usr/bin/env bash
# Arranca el AppImage en un Ubuntu 24.04 mínimo (sin fontconfig, X11 ni
# xkbcommon) y comprueba los mensajes de libs_linux:
#   a) --cli --version funciona sin nada;
#   b) sin DISPLAY: código 3 y «No hay sesión gráfica»;
#   c) con DISPLAY y sin bibliotecas: código 3, nombra lo que falta con su
#      «apt install» y pide el diálogo (un zenity falso lo registra);
#   e) con todo menos libxkbcommon-x11-0: código 3 (no el panic 101);
#   d) con las bibliotecas de X11 y sin fontconfig: llega al primer frame.
# En CI usa `docker run` con ubuntu:24.04; en local, `--rootfs DIR` usa una
# copia de un rootfs de Ubuntu con unshare y chroot. El display es un Xvfb
# nuevo o el de SMOKE_DISPLAY (p. ej. :55) si ya hay uno.
# Uso: smoke-minimal.sh [--rootfs DIR] <AppImage>
set -euo pipefail
rootfs=
if [[ "${1-}" == --rootfs ]]; then
    rootfs=$(realpath "${2:?carpeta del rootfs}")
    shift 2
fi
image=$(realpath "${1:?ruta al AppImage}")
work=$(mktemp -d)
xvfb=
cleanup() {
    [[ -n "$xvfb" ]] && kill "$xvfb" 2>/dev/null
    rm -rf "$work" 2>/dev/null || true
}
trap cleanup EXIT
mkdir -p "$work/out/bin"

display=${SMOKE_DISPLAY-}
if [[ -z "$display" ]]; then
    n=99
    while [[ -e /tmp/.X11-unix/X$n ]]; do n=$((n + 1)); done
    Xvfb ":$n" -nolisten tcp -ac -screen 0 1280x800x24 > "$work/xvfb.log" 2>&1 &
    xvfb=$!
    for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X$n ]] && break; sleep 0.2; done
    [[ -S /tmp/.X11-unix/X$n ]] || { cat "$work/xvfb.log"; echo "Xvfb no arrancó" >&2; exit 1; }
    display=:$n
fi

if [[ -n "$rootfs" ]]; then
    cp -a --reflink=auto "$rootfs" "$work/root"
    mkdir -p "$work/root/tmp/.X11-unix" "$work/root/out" "$work/root/shard"
    touch "$work/root/shard/Shard.AppImage"
else
    docker pull -q ubuntu:24.04 > /dev/null
fi

# Ejecuta un sh dentro del sistema mínimo, con /shard/Shard.AppImage, /out
# (los registros) y el socket de X. En el rootfs, los cambios (bibliotecas)
# se quedan para los casos siguientes; en docker cada caso parte de cero.
dentro() {
    local script="set -e; export APPIMAGE_EXTRACT_AND_RUN=1 SHARD_TRAY=0 SHARD_DATA_DIR=/root/d; $1"
    if [[ -n "$rootfs" ]]; then
        unshare -r -m -p -f --kill-child bash -c '
            r=$1; shift
            mount -t proc proc "$r/proc"
            mount --rbind /dev "$r/dev"
            mount --bind "$IMAGE" "$r/shard/Shard.AppImage"
            mount --bind "$OUT" "$r/out"
            mount --bind /tmp/.X11-unix "$r/tmp/.X11-unix"
            exec /usr/sbin/chroot "$r" /usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root SMOKE_MODO=rootfs sh -c "$1"
        ' _ "$work/root" "$script"
    else
        docker run --rm -v "$image:/shard/Shard.AppImage:ro" -v "$work/out:/out" -v /tmp/.X11-unix:/tmp/.X11-unix \
            -e SMOKE_MODO=docker ubuntu:24.04 sh -c "$script"
    fi
}
export IMAGE=$image OUT=$work/out

# Instala paquetes dentro. En el rootfs dpkg no puede correr los postinst
# (un solo uid): se descargan con sus dependencias y se desempaquetan.
instalar='instalar() {
    apt-get -o APT::Sandbox::User=root update -qq > /out/apt.log 2>&1
    if [ "$SMOKE_MODO" = docker ]; then
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends "$@" >> /out/apt.log 2>&1
    else
        apt-get -o APT::Sandbox::User=root install -y -qq --download-only --no-install-recommends "$@" >> /out/apt.log 2>&1
        for f in /var/cache/apt/archives/*.deb; do dpkg-deb -x "$f" /; done
        ldconfig
    fi
}'

fallo() { echo "FALLO: $*" >&2; exit 1; }
# corre <caso> <script>: deja la salida en $work/<caso>.log y el código en $st.
corre() {
    set +e
    dentro "$2" > "$work/$1.log" 2>&1
    st=$?
    set -e
    echo "── $1 (código $st)"
    cat "$work/$1.log"
}

corre a '/shard/Shard.AppImage --cli --version'
[[ $st == 0 ]] || fallo "a: --cli --version salió con $st"
grep -Eq '^shard [0-9]+\.[0-9]+\.[0-9]+' "$work/a.log" || fallo "a: sin «shard X.Y.Z»"

corre b 'exec /shard/Shard.AppImage'
[[ $st == 3 ]] || fallo "b: sin DISPLAY salió con $st, no 3"
grep -q 'No hay sesión gráfica' "$work/b.log" || fallo "b: falta «No hay sesión gráfica»"
grep -q 'Shard.AppImage --cli' "$work/b.log" || fallo "b: no menciona Shard.AppImage --cli"

# zenity falso: registra sus argumentos.
printf '#!/bin/sh\nprintf "%%s\\n" "$@" > /out/zenity.args\n' > "$work/out/bin/zenity"
chmod +x "$work/out/bin/zenity"
corre c "PATH=/out/bin:\$PATH DISPLAY=$display exec /shard/Shard.AppImage"
[[ $st == 3 ]] || fallo "c: sin bibliotecas salió con $st, no 3"
for s in libXcursor.so.1 libXi.so.6 'sudo apt install .*libxcursor1 .*libxi6'; do
    grep -q "$s" "$work/c.log" || fallo "c: falta «$s» en stderr"
done
grep -q 'libXcursor.so.1' "$work/out/zenity.args" 2>/dev/null || fallo "c: no se pidió el diálogo a zenity"
echo "zenity recibió: $(tr '\n' ' ' < "$work/out/zenity.args")"

x11='libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon0'
corre e "$instalar; instalar $x11; DISPLAY=$display exec /shard/Shard.AppImage"
[[ $st == 3 ]] || fallo "e: sin libxkbcommon-x11 salió con $st, no 3"
grep -q 'libxkbcommon-x11.so.0' "$work/e.log" || fallo "e: no nombra libxkbcommon-x11.so.0"
grep -q 'libxkbcommon-x11-0' "$work/e.log" || fallo "e: no nombra el paquete libxkbcommon-x11-0"

corre d "$instalar; instalar $x11 libxkbcommon-x11-0
    if ldconfig -p | grep -q libfontconfig.so.1; then echo 'hay libfontconfig: el caso no vale' >&2; exit 9; fi
    DISPLAY=$display SLINT_BACKEND=winit-software SHARD_TIMING=1 exec timeout 25 /shard/Shard.AppImage"
[[ $st == 124 ]] || fallo "d: con X11 salió con $st antes de tiempo"
grep -q '^SHARD_FIRST_FRAME ' "$work/d.log" || fallo "d: sin SHARD_FIRST_FRAME"
echo "smoke-minimal: OK"
