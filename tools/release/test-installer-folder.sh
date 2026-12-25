#!/usr/bin/env bash
# Updating with the Windows installer keeps the folder that the person chose, and stops
# if Shard is open or an own server is on. It builds windows.nsi with placeholder files and
# installs three versions: the first one in another folder, the others without choosing, and
# the last one while a program runs as shard-ui.exe and then as shard.exe.
# Usage (Windows, Git Bash): MAKENSIS=/path/to/makensis.exe test-installer-folder.sh
#       (Linux):             WINE=wine test-installer-folder.sh
# It installs for real: use a throwaway user or wine prefix.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=${WORK:-$(mktemp -d)}
run() { MSYS2_ARG_CONV_EXCL='*' ${WINE:-} "$@"; }
native() { if command -v cygpath > /dev/null; then cygpath -w "$1"; else echo "$1"; fi; }

for v in 0.0.1 0.0.2 0.0.3; do
    root="$work/$v"
    mkdir -p "$root/target/release" "$root/dist"
    for f in target/release/shard-ui.exe target/release/shard.exe LICENSE; do echo "$v" > "$root/$f"; done
    MSYS2_ARG_CONV_EXCL='-D' "${MAKENSIS:-makensis}" -V2 "-DVERSION=$v" "-DROOT=$(native "$root")" "$(native "$here/windows.nsi")"
done

chosen='C:\ShardInstallerTest'
run "$work/0.0.1/dist/Shard-0.0.1-windows-x86_64-setup.exe" /S "/D=$chosen"
run "$work/0.0.2/dist/Shard-0.0.2-windows-x86_64-setup.exe" /S
found=$(run cmd.exe /c "type $chosen\\shard-ui.exe" 2> /dev/null | tr -d '\r')
key='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Shard'
run reg.exe query "$key" /v UninstallString 2> /dev/null || true
if [[ $found != 0.0.2 ]]; then
    echo "the update went to another folder: $chosen still has $found" >&2
    exit 1
fi

# A program that runs until its file "running" is deleted.
cat > "$work/open.nsi" << 'NSI'
Unicode true
OutFile "open.exe"
RequestExecutionLevel user
SilentInstall silent
Section
  FileOpen $0 "$EXEDIR\running" w
  FileClose $0
  IfFileExists "$EXEDIR\running" 0 +3
  Sleep 200
  Goto -2
SectionEnd
NSI
"${MAKENSIS:-makensis}" -V2 "$(native "$work/open.nsi")"
if command -v cygpath > /dev/null; then dir=$(cygpath -u "$chosen"); else dir="${WINEPREFIX:-$HOME/.wine}/drive_c/${chosen#*\\}"; fi
cp "$work/open.exe" "$dir/shard-ui.exe"
run "$dir/shard-ui.exe" &
trap 'rm -f "$dir/running"' EXIT
for _ in $(seq 60); do [[ -e $dir/running ]] && break; sleep 0.5; done
[[ -e $dir/running ]] || { echo "the program did not start" >&2; exit 1; }

code=0
run "$work/0.0.3/dist/Shard-0.0.3-windows-x86_64-setup.exe" /S || code=$?
registered=$(run reg.exe query "$key" /v DisplayVersion 2> /dev/null | tr -d '\r' | awk '/DisplayVersion/ {print $3}')
if [[ $code == 0 || $registered != 0.0.2 || $(cat "$dir/shard.exe") != 0.0.2 ]]; then
    echo "with Shard open, the update ended with code $code, version $registered and shard.exe $(cat "$dir/shard.exe")" >&2
    exit 1
fi

rm "$dir/running"
wait
run "$work/0.0.3/dist/Shard-0.0.3-windows-x86_64-setup.exe" /S
if [[ $(cat "$dir/shard-ui.exe") != 0.0.3 ]]; then
    echo "after closing Shard, the update did not replace it" >&2
    exit 1
fi

# An own server that is on (`shard host start`) runs as shard.exe with no window: the update
# stops without changing any file, and the box names the server.
cp "$work/0.0.2/target/release/shard-ui.exe" "$dir/shard-ui.exe"
run reg.exe add "$key" /v DisplayVersion /d 0.0.2 /f > /dev/null 2>&1
cp "$work/open.exe" "$dir/shard.exe"
run "$dir/shard.exe" &
for _ in $(seq 60); do [[ -e $dir/running ]] && break; sleep 0.5; done
[[ -e $dir/running ]] || { echo "the program did not start" >&2; exit 1; }

code=0
run "$work/0.0.3/dist/Shard-0.0.3-windows-x86_64-setup.exe" /S || code=$?
registered=$(run reg.exe query "$key" /v DisplayVersion 2> /dev/null | tr -d '\r' | awk '/DisplayVersion/ {print $3}')
if [[ $code == 0 || $registered != 0.0.2 || $(cat "$dir/shard-ui.exe") != 0.0.2 ]]; then
    echo "with an own server on, the update ended with code $code, version $registered and shard-ui.exe $(cat "$dir/shard-ui.exe")" >&2
    exit 1
fi
if ! grep -q "Can't replace this file.*shard host stop" "$here/windows.nsi"; then
    echo "the box of a file in use does not say how to turn the server off" >&2
    exit 1
fi

rm "$dir/running"
wait
run "$work/0.0.3/dist/Shard-0.0.3-windows-x86_64-setup.exe" /S
if [[ $(cat "$dir/shard-ui.exe") != 0.0.3 || $(cat "$dir/shard.exe") != 0.0.3 ]]; then
    echo "after turning the server off, the update did not replace Shard" >&2
    exit 1
fi
