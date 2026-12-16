//! Invariante: leer un `level.dat` o un `servers.dat` cualquiera (plano o con
//! gzip) nunca entra en pánico ni gasta memoria sin tope, y lo que se pudo
//! leer o bien se escribe y se vuelve a leer igual, o bien `write_level` lo
//! rechaza («pasa de …») y el archivo queda como estaba: lo que no puede pasar
//! es un `Ok` que deje algo distinto o ilegible. Se rechaza el NBT que
//! escrito pasaría de 16 MiB y el texto que en CESU-8 pasa de 65 535 bytes (se
//! lee en UTF-8 corriente, donde un NUL o un emoji ocupan menos).
//!
//! El primer byte elige cómo llegan los demás: tal cual, o dentro de un gzip
//! que armamos aquí (mutar bytes no acierta con el CRC de un gzip). Ojo: en el
//! modo 1 lo descomprimido nunca pasa del tamaño de la entrada, así que no
//! puede ver una bomba (pocos KB de gzip que declaran millones de elementos).
//! Eso solo lo prueban las semillas `*_gzip` (gzip de verdad en modo 0, con
//! bombas incluidas): sin ellas el fuzzer no llega a un gzip válido. Tampoco
//! llega a los 16 MiB de `MAX_LEVEL_BYTES` con `-max_len=65536`: que un level.dat
//! plano de más de eso no rompa la ida y vuelta lo prueba
//! `world::tests::level_dat_plano_enorme_no_rompe_la_ida_y_vuelta`.
//!
//! El tope de memoria lo ponen las banderas de libFuzzer. Una reserva de más de
//! 64 MB es un fallo (`-malloc_limit_mb`, como en la ficha) y el RSS no pasa de
//! 512 MB (`-rss_limit_mb`), con `ASAN_OPTIONS=quarantine_size_mb=0`: ASan
//! guarda por defecto hasta 256 MB de memoria ya liberada (los `Value` de la
//! lectura y de la vuelta), que cuenta como RSS sin ser memoria viva. El pico
//! de una sola entrada, medido con `-runs=1`, sale de las semillas «en el
//! tope» (lo más que `nbt::check` deja pasar de cada forma: unos 64 MiB de
//! memoria contada): 156 a 218 MB con la cuarentena en 0 (de ellos, 40 MB son
//! del propio fuzzer) y 433 a 537 MB con la de por defecto, que es lo que
//! obligaba a subir el límite.
//!
//! ```text
//! ASAN_OPTIONS=quarantine_size_mb=0 cargo +nightly fuzz run fuzz_nbt corpus \
//!     corpus_semilla/fuzz_nbt -- -max_total_time=600 -rss_limit_mb=512 \
//!     -malloc_limit_mb=64 -max_len=65536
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
