//! Invariant: no JSON or text that arrives from the network or from another launcher
//! panics, uses unbounded memory or lets a path out of its folder. The first byte chooses
//! the reader (Mojang version, asset index, manifest, Fabric, Forge promotions and Maven,
//! Modrinth, CurseForge, `.mrpack`, CurseForge `manifest.json`, `latest.json`, Prism,
//! `.minecraft`, Roxy, Horizon and Yggdrasil: see `lcore::fuzz_hooks::json_red`) and the
//! rest is the body as is. What is read is written again and read back the same (where the
//! type can be written) and the texts that come out do not grow without bound relative to
//! the input.
//!
//! The memory cap is set by the libFuzzer flags. With `-max_len=262144` the seeds (the real
//! JSONs in `core/tests/fixtures`) fit whole.
//!
//! ```text
//! cargo +nightly fuzz run fuzz_json_red corpus corpus_semilla/fuzz_json_red -- \
//!     -max_total_time=600 -rss_limit_mb=2048 -malloc_limit_mb=256 \
//!     -max_len=262144 -timeout=20
//! ```
//!
//! `corpus_semilla/fuzz_json_red` comes from `semillas_json_red.py`.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Some((tag, cuerpo)) = data.split_first() {
        lcore::fuzz_hooks::json_red(*tag, cuerpo);
    }
});
