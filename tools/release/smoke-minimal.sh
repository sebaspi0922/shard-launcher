#!/usr/bin/env bash
# Starts the AppImage on a minimal Ubuntu 24.04 (without fontconfig, X11 or
# xkbcommon) and checks the libs_linux messages:
#   a) --cli --version works with nothing;
#   b) without DISPLAY: code 3 and "No hay sesión gráfica";
#   c) with DISPLAY and without libraries: code 3, names what is missing with its
#      "apt install" and asks for the dialog (a fake zenity records it);
#   e) with everything except libxkbcommon-x11-0: code 3 (not the panic 101);
#   d) with the X11 libraries and without fontconfig: it reaches the first frame.
# In CI it uses `docker run` with ubuntu:24.04; locally, `--rootfs DIR` uses a
# copy of an Ubuntu rootfs with unshare and chroot. The display is a new Xvfb
# or SMOKE_DISPLAY (e.g. :55) if there is already one.
# Usage: smoke-minimal.sh [--rootfs DIR] <AppImage>
set -euo pipefail
rootfs=
if [[ "${1-}" == --rootfs ]]; then
    rootfs=$(realpath "${2:?rootfs folder}")
    shift 2
fi
image=$(realpath "${1:?path to the AppImage}")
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
    [[ -S /tmp/.X11-unix/X$n ]] || { cat "$work/xvfb.log"; echo "Xvfb did not start" >&2; exit 1; }
    display=:$n
fi

if [[ -n "$rootfs" ]]; then
    cp -a --reflink=auto "$rootfs" "$work/root"
    mkdir -p "$work/root/tmp/.X11-unix" "$work/root/out" "$work/root/shard"
    touch "$work/root/shard/Shard.AppImage"
else
    docker pull -q ubuntu:24.04 > /dev/null
fi

# Runs an sh inside the minimal system, with /shard/Shard.AppImage, /out
# (the logs) and the X socket. In the rootfs, changes (libraries)
# stay for the following cases; in docker each case starts from scratch.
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

# Installs packages inside. In the rootfs dpkg cannot run the postinst scripts
# (a single uid): they are downloaded with their dependencies and unpacked.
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

fallo() { echo "FAIL: $*" >&2; exit 1; }
# corre <caso> <script>: leaves the output in $work/<caso>.log and the code in $st.
corre() {
    set +e
    dentro "$2" > "$work/$1.log" 2>&1
    st=$?
    set -e
    echo "── $1 (code $st)"
    cat "$work/$1.log"
}

corre a '/shard/Shard.AppImage --cli --version'
[[ $st == 0 ]] || fallo "a: --cli --version exited with $st"
grep -Eq '^shard [0-9]+\.[0-9]+\.[0-9]+' "$work/a.log" || fallo "a: no \"shard X.Y.Z\""

corre b 'exec /shard/Shard.AppImage'
[[ $st == 3 ]] || fallo "b: without DISPLAY exited with $st, not 3"
grep -q 'No hay sesión gráfica' "$work/b.log" || fallo "b: missing \"No hay sesión gráfica\""
grep -q 'Shard.AppImage --cli' "$work/b.log" || fallo "b: does not mention Shard.AppImage --cli"

# zenity falso: registra sus argumentos.
printf '#!/bin/sh\nprintf "%%s\\n" "$@" > /out/zenity.args\n' > "$work/out/bin/zenity"
chmod +x "$work/out/bin/zenity"
corre c "PATH=/out/bin:\$PATH DISPLAY=$display exec /shard/Shard.AppImage"
[[ $st == 3 ]] || fallo "c: without libraries exited with $st, not 3"
for s in libXcursor.so.1 libXi.so.6 'sudo apt install .*libxcursor1 .*libxi6'; do
    grep -q "$s" "$work/c.log" || fallo "c: missing \"$s\" in stderr"
done
grep -q 'libXcursor.so.1' "$work/out/zenity.args" 2>/dev/null || fallo "c: the dialog was not requested from zenity"
echo "zenity received: $(tr '\n' ' ' < "$work/out/zenity.args")"

x11='libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon0'
corre e "$instalar; instalar $x11; DISPLAY=$display exec /shard/Shard.AppImage"
[[ $st == 3 ]] || fallo "e: without libxkbcommon-x11 exited with $st, not 3"
grep -q 'libxkbcommon-x11.so.0' "$work/e.log" || fallo "e: does not name libxkbcommon-x11.so.0"
grep -q 'libxkbcommon-x11-0' "$work/e.log" || fallo "e: does not name the package libxkbcommon-x11-0"

corre d "$instalar; instalar $x11 libxkbcommon-x11-0
    if ldconfig -p | grep -q libfontconfig.so.1; then echo 'libfontconfig is present: the case is not valid' >&2; exit 9; fi
    DISPLAY=$display SLINT_BACKEND=winit-software SHARD_TIMING=1 exec timeout 25 /shard/Shard.AppImage"
[[ $st == 124 ]] || fallo "d: with X11 exited with $st too early"
grep -q '^SHARD_FIRST_FRAME ' "$work/d.log" || fallo "d: no SHARD_FIRST_FRAME"
echo "smoke-minimal: OK"
