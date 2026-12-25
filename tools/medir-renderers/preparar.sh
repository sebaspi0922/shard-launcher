#!/usr/bin/env bash
# Builds an instrumented copy of shard-ui to compare renderers (step 1b).
# It does not touch the working tree: it exports HEAD to a separate folder and patches it.
#
#   tools/medir-renderers/preparar.sh [CARPETA]   (default target/medir-renderers)
#
# Patches (only in the copy):
#   - i-slint-backend-winit: `SHARD_FRAME unix_us=... draw_us=...` on each render;
#   - controller.rs: `SHARD_ROUTE unix_us=... route=...` on each page change;
#   - main.rs: with `SHARD_BENCH=1` it runs bench_driver.rs (clicks and wheel through
#     Slint events, without xdotool, so it works in a headless compositor);
#   - Cargo.toml: enables `renderer-skia` to measure Skia too.
# Leaves the binary in CARPETA/shard-ui-bench.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=${1:-$root/target/medir-renderers}
src=$out/build
rm -rf "$src"
mkdir -p "$src/source"
git -C "$root" archive HEAD | tar -xf - -C "$src/source"
winit=$(printf '%s\n' "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/i-slint-backend-winit-1.19.1 | head -n 1)
[ -d "$winit" ] || { echo "missing $winit: build shard-ui once first" >&2; exit 1; }
cp -a "$winit" "$src/winit"
python3 - "$src" "$here/bench_driver.rs" <<'PY'
from pathlib import Path
import shutil, sys
out = Path(sys.argv[1])
def patch(p, old, new):
    s = p.read_text(); assert s.count(old) == 1, (p, old); p.write_text(s.replace(old, new))
patch(out/'winit/winitwindowadapter.rs', '        let outcome = renderer.render(self.window());', '''        static TIMING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let start = (*TIMING.get_or_init(|| std::env::var_os("SHARD_TIMING").is_some()))
            .then(std::time::Instant::now);
        let outcome = renderer.render(self.window());
        if matches!(outcome, Ok(DrawOutcome::Success)) && let Some(start) = start {
            let draw_us = start.elapsed().as_micros();
            let unix_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros();
            eprintln!("SHARD_FRAME unix_us={unix_us} draw_us={draw_us}");
        }''')
old = '        on!(ctl, ui, on_route_changed, |c, r| {\n'
patch(out/'source/ui/src/controller.rs', old, old + '''            if std::env::var_os("SHARD_TIMING").is_some() {
                let unix_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros();
                eprintln!("SHARD_ROUTE unix_us={unix_us} route={r:?}");
            }
''')
shutil.copy(sys.argv[2], out/'source/ui/src/bench1b.rs')
m = out/'source/ui/src/main.rs'
patch(m, 'use std::path::PathBuf;\n', 'mod bench1b;\nuse std::path::PathBuf;\n')
patch(m, '    slint::run_event_loop_until_quit().expect("bucle de eventos");',
      '    if std::env::var_os("SHARD_BENCH").is_some() {\n        bench1b::start(&ui);\n    }\n    slint::run_event_loop_until_quit().expect("bucle de eventos");')
patch(out/'source/ui/Cargo.toml', '    "renderer-femtovg",\n', '    "renderer-femtovg",\n    "renderer-skia",\n')
PY
cd "$src/source"
export CARGO_TARGET_DIR="$out/target"
nice -n 19 ionice -c3 cargo --config "patch.crates-io.i-slint-backend-winit.path='$src/winit'" build -p shard-ui --release
cp "$out/target/release/shard-ui" "$out/shard-ui-bench"
echo "ready: $out/shard-ui-bench"
