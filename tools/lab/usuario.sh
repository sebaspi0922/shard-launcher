#!/usr/bin/env bash
# Lab: what a person does with the .deb on a clean system.
set -euo pipefail
image=$1
tag=${image//[:\/]/-}
mkdir -p shots www
new=dist/lab-0.2.1; old=dist/lab-0.2.1-beta.1
cp "$new/latest.json" www/
Xvfb :77 -nolisten tcp -ac -screen 0 1120x640x24 & sleep 1
box=$(docker run -d --init --network host -v "$PWD/dist:/dist:ro" -v /tmp/.X11-unix:/tmp/.X11-unix -v /tmp/wl:/wl "$image" sleep infinity)
python3 -m http.server 8790 --bind 127.0.0.1 -d www > /dev/null 2>&1 &
trap 'docker rm -f "$box" >/dev/null; kill $(jobs -p) 2>/dev/null || true' EXIT
r() { docker exec -e DEBIAN_FRONTEND=noninteractive "$box" "$@"; }
u() { docker exec -u ana -w /home/ana -e HOME=/home/ana -e DISPLAY=:77 -e SHARD_TRAY=0 -e SHARD_UPDATE_URL=http://127.0.0.1:8790/latest.json -e APPIMAGE=/home/ana/Other.AppImage "$box" "$@"; }
r useradd -m ana
r apt-get update -qq
echo "== apt install (exactly what the docs say, with recommended packages)"
r sh -c "cd /dist/lab-0.2.1-beta.1 && apt-get install -y ./Shard-0.2.1-beta.1-linux-x86_64.deb" > apt.log 2>&1 || { cat apt.log; exit 1; }
tail -3 apt.log
r dpkg-query -W shard-launcher
echo "== menu entry"
r apt-get install -y -qq --no-install-recommends desktop-file-utils libglib2.0-bin python3-gi gir1.2-glib-2.0 gir1.2-gtk-3.0 > /dev/null 2>&1
r desktop-file-validate /usr/share/applications/dev.shard.Shard.desktop
r python3 -c '
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gio
apps = [a for a in Gio.AppInfo.get_all() if a.get_id() == "dev.shard.Shard.desktop"]
a = apps[0]
print("in the menu:", a.get_name(), "|", a.get_description(), "|", a.get_commandline(), "|", a.get_categories(), "| show:", a.should_show())
assert a.should_show()
from gi.repository import Gtk
i = Gtk.IconTheme(); i.set_custom_theme("hicolor")
f = i.lookup_icon("dev.shard.Shard", 48, 0).get_filename()
print("icon:", f); assert f.startswith("/usr/share/icons/")
'
u sh -c 'command -v shard shard-ui'
u shard-ui --seed /home/ana/.local/share/shard
u sh -c 'echo mine > Other.AppImage'
echo "== shard update"
u shard update | tee up.txt
grep -q 'sudo apt install ./Shard-0.2.1-linux-x86_64.deb' up.txt
if u shard update --install; then echo "it installed"; exit 1; fi
if docker exec -e HOME=/root -e SHARD_UPDATE_URL=http://127.0.0.1:8790/latest.json -e APPIMAGE=/usr/bin/shard-ui "$box" shard update --install; then echo "root installed"; exit 1; fi
[[ $(u cat Other.AppImage) == mine ]]
r dpkg -V shard-launcher | grep -v /usr/share/doc || echo "package files intact"
for lang in es en; do
    u shard settings set language "$lang"
    u sh -c 'echo $$ > /tmp/p; SHARD_LOG=shard_ui=info exec shard-ui' > "ui-$lang.log" 2>&1 &
    for _ in $(seq 60); do grep -q 'nueva disponible' "ui-$lang.log" && break; sleep 1; done
    grep -a '0.2.1-linux-x86_64.deb' "ui-$lang.log" || { cat "ui-$lang.log"; exit 1; }
    sleep 2
    import -display :77 -window root "shots/notice-$lang-$tag.png"
    xwininfo -display :77 -root -tree 2>/dev/null | grep -i shard || true
    # A real click on «Copiar», and what another program finds on the clipboard.
    [[ $lang == es ]] && x=950 || x=952
    echo stale | xclip -display :77 -selection clipboard
    DISPLAY=:77 xdotool mousemove "$x" 619 sleep 0.3 click 1
    sleep 1
    import -display :77 -window root "shots/copied-$lang-$tag.png"
    copied=$(timeout 5 xclip -display :77 -selection clipboard -o)
    echo "copied ($lang): $copied"
    [[ $copied == "sudo apt install ./Shard-0.2.1-linux-x86_64.deb" ]] || exit 1
    [[ $lang == es ]] && { u sh -c 'kill $(cat /tmp/p)'; wait $! || true; }
done
echo "== the command of the notice, with the app open"
r apt-get install -y -qq --no-install-recommends sudo > /dev/null 2>&1
r sh -c 'echo "ana ALL=(ALL) NOPASSWD:ALL" > /etc/sudoers.d/ana'
# What was copied, as it was copied, in the folder of the file.
u sh -c "cd /dist/lab-0.2.1 && $copied" | tail -3
[[ $(r dpkg-query -W -f '${Version}' shard-launcher) == 0.2.1 ]]
u sh -c 'kill -0 $(cat /tmp/p)' && echo "the app is still open"
u sh -c 'readlink /proc/$(cat /tmp/p)/exe'
u sh -c 'kill $(cat /tmp/p)'
u shard --version
u shard update | tee up2.txt; grep -q 'latest version' up2.txt
echo "== Wayland"
export XDG_RUNTIME_DIR=/tmp/wl
sudo mkdir -p /tmp/wl; sudo chown "$USER" /tmp/wl; chmod 700 /tmp/wl
weston --backend=headless-backend.so --socket=lab --idle-time=0 > weston.log 2>&1 &
for _ in $(seq 20); do [[ -S /tmp/wl/lab ]] && break; sleep 0.5; done
[[ -S /tmp/wl/lab ]] || { cat weston.log; exit 1; }
chmod 755 /tmp/wl; chmod 777 /tmp/wl/lab
docker exec -u ana -e HOME=/home/ana -e WAYLAND_DISPLAY=/wl/lab -e SHARD_TRAY=0 -e SHARD_TIMING=1 "$box" timeout 8 shard-ui > wl.log 2>&1 || true
grep '^SHARD_FIRST_FRAME' wl.log || { cat wl.log weston.log; exit 1; }
echo "usuario: OK"
