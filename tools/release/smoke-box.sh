# Clean Linux systems in docker for the package tests (`source` it; smoke-package.sh and
# smoke-linux-repo.sh). It opens a display outside, which the systems share, and gives:
#   open_box <image>     a clean system in $box, with the normal user ana; $family is apt or dnf
#   root, user           run something there as root or as ana, with the display
#   pm <verb> <args>     apt-get or dnf, without questions; it stops the test if it fails
#   installed            version of the package, as the system writes it
#   home, same_home      state of the home folder, and that it has not changed since then
#   seed, open_app, close_app, no_trace
# SMOKE_SHOTS=DIR saves a screenshot there each time the app opens (needs ImageMagick).
work=$(mktemp -d)
box=
xvfb=
cleanup() {
    [[ -n "$box" ]] && docker rm -f "$box" > /dev/null 2>&1
    [[ -n "$xvfb" ]] && kill "$xvfb" 2> /dev/null
    rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "FAIL: ${image-}: $*" >&2; exit 1; }
chmod 755 "$work"

n=99
while [[ -e /tmp/.X11-unix/X$n ]]; do n=$((n + 1)); done
Xvfb ":$n" -nolisten tcp -ac -screen 0 1280x800x24 > "$work/xvfb.log" 2>&1 &
xvfb=$!
for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X$n ]] && break; sleep 0.2; done
[[ -S /tmp/.X11-unix/X$n ]] || { cat "$work/xvfb.log"; echo "Xvfb did not start" >&2; exit 1; }

# Usage: open_box <image> [options of docker run...]
open_box() {
    image=$1
    case "$image" in *fedora*) family=dnf ;; *) family=apt ;; esac
    [[ -n "$box" ]] && docker rm -f "$box" > /dev/null
    docker pull -q "$image" > /dev/null
    box=$(docker run -d --init -v /tmp/.X11-unix:/tmp/.X11-unix "${@:2}" "$image" sleep infinity)
    root useradd -m ana
}
root() { docker exec -e DEBIAN_FRONTEND=noninteractive "$box" "$@"; }
user() { docker exec -u ana -w /home/ana -e HOME=/home/ana -e DISPLAY=":$n" -e SHARD_TRAY=0 "$box" "$@"; }
# Recommended packages are left out: with the declared dependencies alone it has to work.
# A mirror that is down or half copied must not stop a release: apt tries again, and dnf goes on
# without the updates of Fedora, because its main repository has everything Shard needs.
try_pm() {
    if [[ $family == apt ]]; then
        root apt-get -y -qq -o Acquire::Retries=3 --no-install-recommends "$@" > "$work/pm.log" 2>&1
    else
        root dnf -y --setopt=install_weak_deps=False --setopt=updates.skip_if_unavailable=1 \
            --setopt=fedora-cisco-openh264.skip_if_unavailable=1 "$@" > "$work/pm.log" 2>&1
    fi
}
pm() { try_pm "$@" || { cat "$work/pm.log" >&2; fail "$family $*"; }; }
installed() {
    if [[ $family == apt ]]; then
        root dpkg-query -W -f '${Version}' shard-launcher
    else
        root rpm -q --queryformat '%{VERSION}' shard-launcher
    fi
}
package_files() { if [[ $family == apt ]]; then root dpkg -L shard-launcher; else root rpm -ql shard-launcher; fi; }
# Every path of the home folder, with its permissions, its date and its contents.
home() { root sh -c 'cd /home/ana && find . -printf "%p %m %u %T@ %l\n" | sort && find . -type f -exec sha256sum {} + | sort' > "$work/${1:-home}"; }
same_home() { home now; diff "$work/home" "$work/now" || fail "$* changed the home folder"; }

# Sample instances, and the home folder as it is with them.
seed() {
    user shard-ui --seed /home/ana/.local/share/shard
    [[ $(user shard --json instance list) == *'"id"'* ]] || fail "no sample instances"
    home
}
# Opens the window and leaves it open. Usage: open_app [name of the screenshot]
open_app() {
    user sh -c 'echo $$ > /tmp/shard.pid; SHARD_TIMING=1 exec shard-ui' > "$work/app.log" 2>&1 &
    app=$!
    # Not always at the start of a line: another message can be written at the same time.
    for _ in $(seq 60); do grep -q 'SHARD_FIRST_FRAME ' "$work/app.log" && break; sleep 0.5; done
    grep -o 'SHARD_FIRST_FRAME .*' "$work/app.log" || { cat "$work/app.log" >&2; fail "the window did not open"; }
    if [[ -n "${SMOKE_SHOTS-}" ]]; then
        sleep 3
        mkdir -p "$SMOKE_SHOTS"
        import -display ":$n" -window root "$SMOKE_SHOTS/${image//[:\/]/-}${1:+-$1}.png"
    fi
}
close_app() {
    user sh -c 'kill -0 "$(cat /tmp/shard.pid)"' || fail "the app had closed"
    user sh -c 'kill "$(cat /tmp/shard.pid)"'
    wait "$app" || true
}
# None of the files of the package (a list) is left. Usage: no_trace <files> <what was done>
no_trace() {
    while read -r f; do
        if [[ $f == *[sS]hard* ]] && root test -e "$f"; then fail "$2 left $f"; fi
    done <<< "$1"
}
glibc() { root ldd --version | sed -n 1p; }
