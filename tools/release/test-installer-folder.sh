#!/usr/bin/env bash
# Updating with the Windows installer keeps the folder that the person chose. It builds
# windows.nsi with placeholder files and installs two versions: the first one in another
# folder, the second one without choosing.
# Usage (Windows, Git Bash): MAKENSIS=/path/to/makensis.exe test-installer-folder.sh
#       (Linux):             WINE=wine test-installer-folder.sh
# It installs for real: use a throwaway user or wine prefix.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=${WORK:-$(mktemp -d)}
run() { MSYS2_ARG_CONV_EXCL='*' ${WINE:-} "$@"; }
native() { if command -v cygpath > /dev/null; then cygpath -w "$1"; else echo "$1"; fi; }

for v in 0.0.1 0.0.2; do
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
