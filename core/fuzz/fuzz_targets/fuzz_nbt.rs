//! Invariant: reading any `level.dat` or `servers.dat` (plain or gzipped) never panics or
//! uses unbounded memory, and what could be read either is written and read back the same,
//! or `write_level` rejects it ("pasa de …") and the file stays as it was: what cannot
//! happen is an `Ok` that leaves something different or unreadable. NBT is rejected if
//! written it would exceed 16 MiB, and so is text that in CESU-8 exceeds 65,535 bytes (it
//! is read as plain UTF-8, where a NUL or an emoji takes less).
//!
//! The first byte chooses how the rest arrive: as they are, or inside a gzip that we build
//! here (mutating bytes does not hit the CRC of a gzip). Note: in mode 1 the decompressed
//! size never exceeds the input size, so it cannot see a bomb (a few KB of gzip that
//! declare millions of elements). Only the `*_gzip` seeds test that (real gzip in mode 0,
//! bombs included): without them the fuzzer does not reach a valid gzip. It does not reach
//! the 16 MiB of `MAX_LEVEL_BYTES` with `-max_len=65536` either: that a plain level.dat
//! larger than that does not break the round trip is tested by
//! `world::tests::level_dat_plano_enorme_no_rompe_la_ida_y_vuelta`.
//!
//! The memory cap is set by the libFuzzer flags. An allocation of more than 64 MB is a
//! failure (`-malloc_limit_mb`, as in the sheet) and RSS does not exceed 512 MB
//! (`-rss_limit_mb`), with `ASAN_OPTIONS=quarantine_size_mb=0`: by default ASan keeps up to
//! 256 MB of already freed memory (the `Value`s from the read and the round trip), which
//! counts as RSS without being live memory. The peak of a single input, measured with
//! `-runs=1`, comes from the seeds "at the cap" (the most that `nbt::check` lets through
//! of each shape: about 64 MiB of counted memory): 156 to 218 MB with the quarantine at 0
//! (of which 40 MB belong to the fuzzer itself) and 433 to 537 MB with the default one,
//! which is what forced raising the limit.
//!
//! ```text
//! ASAN_OPTIONS=quarantine_size_mb=0 cargo +nightly fuzz run fuzz_nbt corpus \
//!     corpus_semilla/fuzz_nbt -- -max_total_time=600 -rss_limit_mb=512 \
//!     -malloc_limit_mb=64 -max_len=65536
//! ```
//!
//! `corpus_semilla/fuzz_nbt` comes from `semillas.py` (the first byte is the mode).

#![no_main]

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;

/// One folder for the whole process: `leer_level` writes its `level.dat` there.
/// It carries the pid (several processes at once do not step on each other) and is deleted
/// on exit.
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
        // SAFETY: `borrar` is `extern "C"` and does not panic.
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
