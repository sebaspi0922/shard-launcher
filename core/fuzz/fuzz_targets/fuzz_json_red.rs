//! Invariante: ningún JSON ni texto que llega de la red o de otro launcher
//! entra en pánico, gasta memoria sin tope ni deja salir una ruta de su
//! carpeta. El primer byte elige el lector (versión de Mojang, índice de
//! assets, manifiesto, Fabric, promociones y Maven de Forge, Modrinth,
//! CurseForge, `.mrpack`, `manifest.json` de CurseForge, `latest.json`, Prism,
//! `.minecraft`, Roxy, Horizon y Yggdrasil: ver `lcore::fuzz_hooks::json_red`)
//! y el resto es el cuerpo tal cual. Lo que se lee se vuelve a escribir y a
//! leer igual (donde el tipo se puede escribir) y los textos que salen no
//! crecen sin tope respecto de la entrada.
//!
//! El tope de memoria lo ponen las banderas de libFuzzer. Con `-max_len=262144`
//! las semillas (los JSON reales de `core/tests/fixtures`) caben enteras.
//!
//! ```text
//! cargo +nightly fuzz run fuzz_json_red corpus corpus_semilla/fuzz_json_red -- \
//!     -max_total_time=600 -rss_limit_mb=2048 -malloc_limit_mb=256 \
//!     -max_len=262144 -timeout=20
//! ```
//!
//! `corpus_semilla/fuzz_json_red` sale de `semillas_json_red.py`.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Some((tag, cuerpo)) = data.split_first() {
        lcore::fuzz_hooks::json_red(*tag, cuerpo);
    }
});
