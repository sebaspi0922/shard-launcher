//! Invariante: leer un `level.dat` o un `servers.dat` cualquiera (plano o con
//! gzip) nunca entra en pánico ni gasta memoria sin tope, y lo que se pudo
//! leer se escribe y se vuelve a leer igual.
//!
//! El primer byte elige cómo llegan los demás: tal cual, o dentro de un gzip
//! que armamos aquí (mutar bytes no acierta con el CRC de un gzip). El tope de
//! memoria lo ponen las banderas de libFuzzer:
//!
//! ```text
//! cargo +nightly fuzz run fuzz_nbt corpus corpus_semilla/fuzz_nbt -- \
//!     -max_total_time=600 -rss_limit_mb=512 -malloc_limit_mb=128 -max_len=65536
//! ```
//!
//! `corpus_semilla/fuzz_nbt` sale de `semillas.py` (el primer byte es el modo).

#![no_main]

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;

/// Una carpeta para todo el proceso: `leer_level` escribe ahí su `level.dat`.
fn carpeta() -> &'static PathBuf {
    static DIR: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &DIR.get_or_init(|| {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().to_owned();
        (t, p)
    })
    .1
}

fuzz_target!(|data: &[u8]| {
    let Some((modo, resto)) = data.split_first() else {
        return;
    };
    let bytes = if modo & 1 == 1 {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(resto).unwrap();
        gz.finish().unwrap()
    } else {
        resto.to_vec()
    };
    lcore::fuzz_hooks::leer_level(&bytes, carpeta());
    lcore::fuzz_hooks::leer_servers_dat(&bytes);
});
