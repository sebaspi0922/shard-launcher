#!/usr/bin/env bash
# Prueba el AppRun que escribe linux.sh sin construir el AppImage: lo saca del
# heredoc, con binarios, getconf y zenity falsos.
#   - glibc vieja y UI: código 3 y diálogo;
#   - glibc vieja y CLI (--cli o enlace `shard`): solo stderr, sin diálogo y
#     código 127 (el 3 es «no existe» en el contrato del CLI);
#   - glibc buena: despacha a shard o a shard-ui con los argumentos.
# Uso: test-apprun.sh
set -euo pipefail
here=$(dirname "$(realpath "$0")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app=$work/app
mkdir -p "$app/usr/bin" "$work/bin"
sed -n "/<<'APPRUN'$/,/^APPRUN$/p" "$here/linux.sh" | sed '1d;$d' | sed 's/@GLIBC@/2.35/' > "$app/AppRun"
grep -q '^exec ' "$app/AppRun" || { echo "no encuentro el AppRun en linux.sh" >&2; exit 1; }
chmod +x "$app/AppRun"
for b in shard shard-ui; do
    printf '#!/bin/sh\necho "%s $*"\n' "$b" > "$app/usr/bin/$b"
    chmod +x "$app/usr/bin/$b"
done
cat > "$work/bin/getconf" <<'EOF'
#!/bin/sh
echo "glibc $FAKE_GLIBC"
EOF
cat > "$work/bin/zenity" <<EOF
#!/bin/sh
echo zenity >> "$work/zenity.log"
EOF
chmod +x "$work/bin/getconf" "$work/bin/zenity"

fallos=0
fallo() { echo "FALLO: $*" >&2; fallos=$((fallos + 1)); }
# corre <glibc> <ARGV0> <args...>: deja rc, out, err y si se pidió el diálogo.
corre() {
    local g=$1 argv0=$2
    shift 2
    rm -f "$work/zenity.log"
    rc=0
    env -u WAYLAND_DISPLAY -u APPIMAGE DISPLAY=:0 PATH="$work/bin:$PATH" FAKE_GLIBC="$g" ARGV0="$argv0" \
        "$app/AppRun" "$@" > "$work/out" 2> "$work/err" || rc=$?
    out=$(cat "$work/out")
    err=$(cat "$work/err")
    dialogo=no
    [[ -e $work/zenity.log ]] && dialogo=sí
    return 0
}

corre 2.31 /x/Shard.AppImage
[[ $rc == 3 ]] || fallo "UI con glibc vieja: código $rc, esperaba 3"
[[ $err == *"glibc 2.35"* ]] || fallo "UI con glibc vieja: stderr «$err»"
[[ $dialogo == sí ]] || fallo "UI con glibc vieja: no pidió el diálogo"
[[ -z $out ]] || fallo "UI con glibc vieja: arrancó «$out»"

corre 2.31 /x/Shard.AppImage --cli instance list --json
[[ $rc == 127 ]] || fallo "--cli con glibc vieja: código $rc, esperaba 127"
[[ $err == *"glibc 2.35"* ]] || fallo "--cli con glibc vieja: stderr «$err»"
[[ $dialogo == no ]] || fallo "--cli con glibc vieja: pidió el diálogo"
[[ -z $out ]] || fallo "--cli con glibc vieja: stdout «$out»"

corre 2.31 /x/shard instance list
[[ $rc == 127 ]] || fallo "enlace shard con glibc vieja: código $rc, esperaba 127"
[[ $dialogo == no ]] || fallo "enlace shard con glibc vieja: pidió el diálogo"

corre 2.39 /x/Shard.AppImage --cli instance list
[[ $rc == 0 && $out == "shard instance list" ]] || fallo "--cli: código $rc, «$out»"
corre 2.39 /x/shard --version
[[ $rc == 0 && $out == "shard --version" ]] || fallo "enlace shard: código $rc, «$out»"
corre 2.39 /x/Shard.AppImage --foo
[[ $rc == 0 && $out == "shard-ui --foo" ]] || fallo "UI: código $rc, «$out»"
[[ $dialogo == no ]] || fallo "UI con glibc buena: pidió el diálogo"

[[ $fallos == 0 ]] || exit 1
echo "AppRun: bien"
