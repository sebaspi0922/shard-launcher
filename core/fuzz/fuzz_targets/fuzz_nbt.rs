//! Invariante: leer un `level.dat` o un `servers.dat` cualquiera (plano o con
//! gzip) nunca entra en pánico ni gasta memoria sin tope, y lo que se pudo
//! leer se escribe y se vuelve a leer igual.
//!
//! El primer byte elige cómo llegan los demás: tal cual, o dentro de un gzip
//! que armamos aquí (mutar bytes no acierta con el CRC de un gzip). Ojo: en el
//! modo 1 lo descomprimido nunca pasa del tamaño de la entrada, así que no
//! puede ver una bomba (pocos KB de gzip que declaran millones de elementos).
//! Eso solo lo prueban las semillas `*_gzip` (gzip de verdad en modo 0, con
//! bombas incluidas): sin ellas el fuzzer no llega a un gzip válido.
//!
//! El tope de memoria lo ponen las banderas de libFuzzer. Una reserva de más de
//! 64 MB es un fallo (`-malloc_limit_mb`, como en la ficha). El límite de RSS
//! es de 1024 y no de 512 porque este objetivo vive cerca de él sin que haya
//! fuga: solo con cargar las semillas (las del tope descomprimen 1 MiB de NBT y
//! levantan una lista de 56 MiB) ya pasa de 500 MB, y en una corrida larga el
//! RSS sube todavía más. Con 512, una corrida larga da un falso
//! `out-of-memory`.
//!
//! ```text
//! cargo +nightly fuzz run fuzz_nbt corpus corpus_semilla/fuzz_nbt -- \
//!     -max_total_time=600 -rss_limit_mb=1024 -malloc_limit_mb=64 -max_len=65536
//! ```
//!
//! `corpus_semilla/fuzz_nbt` sale de `semillas.py` (el primer byte es el modo).

#![no_main]

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;

/// Una carpeta para todo el proceso: `leer_level` escribe ahí su `level.dat`.
/// Lleva el pid (varios procesos a la vez no se pisan) y se borra al salir.
fn carpeta() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let p = std::env::temp_dir().join(format!("shard-fuzz-nbt-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        unsafe extern "C" {
            fn atexit(cb: extern "C" fn()) -> i32;
        }
        extern "C" fn borrar() {
            if let Some(p) = DIR.get() {
                let _ = std::fs::remove_dir_all(p);
            }
        }
        // SAFETY: `borrar` es `extern "C"` y no entra en pánico.
        unsafe { atexit(borrar) };
        p
    })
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
