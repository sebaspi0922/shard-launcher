#!/usr/bin/env bash
set -euo pipefail
image=$(realpath "${1:?path to the AppImage}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export APPIMAGE_EXTRACT_AND_RUN=1 SHARD_TRAY=0 SLINT_BACKEND=winit-software
export SHARD_DATA_DIR="$work/data" SHARD_TIMING=1
"$image" --seed "$SHARD_DATA_DIR"
set +e
timeout 25s xvfb-run -a "$image" > "$work/shard.log" 2>&1
status=$?
set -e
cat "$work/shard.log"
[[ "$status" == 124 ]]
grep -q '^SHARD_FIRST_FRAME ' "$work/shard.log"
