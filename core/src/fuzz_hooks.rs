//! Entry points for `core/fuzz`: they only exist when compiling with cargo-fuzz
//! (`--cfg fuzzing`). They expose the private extractors and readers as they are;
//! they change nothing in the product.

use std::path::Path;

/// JDK extractor (`.zip`, `.tar.gz`, `.tgz`, depending on the name).
pub fn extraer_jdk(archive: &Path, dest: &Path) {
    let _ = crate::java::extract_archive(archive, dest);
}

/// Unpacking of a Horizon build (`.zip`, `.tar.gz`, `.tgz`).
pub fn desempaquetar_horizon(archive: &Path, dest: &Path) {
    let _ = crate::horizon::unpack(archive, dest);
}

/// Unpacking of the `overrides` of a modpack (`.zip`): the prefixes are applied in order
/// and later ones overwrite earlier ones.
pub fn extraer_overrides(archive: &Path, prefixes: &[String], dest: &Path) {
    let _ = crate::content::modpack::extract_overrides(archive, prefixes, dest);
}

/// Restoring a backup (`.zip`): extracts everything under `strip`.
pub fn restaurar_backup(archive: &Path, dest: &Path, strip: &str) {
    crate::backup::extraer_para_fuzz(archive, dest, strip);
}

/// The `world::read_level` pipeline over `bytes` (with or without gzip) and, if it could
/// be read, the way back: `write_level` either saves what was read and reading it again
/// gives the same value, or rejects it ("pasa de …": the written NBT would exceed 16 MiB,
/// or a text longer than 65 535 bytes in CESU-8) and the file stays as it was. What is
/// not allowed is that it returns `Ok` and leaves something different or unreadable.
/// It uses `dir/level.dat` (and what `write_level` leaves next to it).
pub fn leer_level(bytes: &[u8], dir: &Path) {
    let path = dir.join("level.dat");
    std::fs::write(&path, bytes).unwrap();
    let Ok(v) = crate::world::read_level(&path) else {
        return;
    };
    if let Err(e) = crate::world::write_level(&path, &v) {
        assert!(
            e.to_string().contains("exceeds"),
            "lo leído no se puede escribir: {e}"
        );
        let intacto = crate::world::read_level(&path).expect("el rechazo tocó el archivo");
        assert!(mismo_valor(&v, &intacto), "el rechazo cambió el archivo");
        return;
    }
    let v2 = crate::world::read_level(&path).expect("lo escrito no se puede leer");
    assert!(
        mismo_valor(&v, &v2),
        "ida y vuelta distinta:\n{v:?}\n{v2:?}"
    );
}

/// NBT `==`, but with floats compared by their bits: `NaN != NaN`.
fn mismo_valor(a: &fastnbt::Value, b: &fastnbt::Value) -> bool {
    use fastnbt::Value::{Compound, Double, Float, List};
    match (a, b) {
        (Float(x), Float(y)) => x.to_bits() == y.to_bits(),
        (Double(x), Double(y)) => x.to_bits() == y.to_bits(),
        (List(x), List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| mismo_valor(x, y)),
        (Compound(x), Compound(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, x)| y.get(k).is_some_and(|y| mismo_valor(x, y)))
        }
        _ => a == b,
    }
}

/// `servers::parse_servers_dat` over `bytes` (with or without gzip).
pub fn leer_servers_dat(bytes: &[u8]) {
    let _ = crate::servers::parse_servers_dat(bytes);
}

/// Limits of the jar metadata reading (`doctor::metadata`), so that the fuzz target
/// checks the same numbers the code uses.
pub const MAX_NESTING: u32 = crate::doctor::metadata::MAX_NESTING;
pub const MAX_ENTRY_BYTES: u64 = crate::doctor::metadata::MAX_ENTRY_BYTES;
pub const MAX_NESTED_JARS: u32 = crate::doctor::metadata::MAX_NESTED_JARS;
pub const MAX_OUTPUT_BYTES: u64 = crate::doctor::metadata::MAX_OUTPUT_BYTES;

/// Dispatches `bytes` according to `tag` among the JSON and network text readers
/// (`fuzz_json_red`; the assertions are in [`crate::json_red`], which the tests also
/// run).
pub fn json_red(tag: u8, bytes: &[u8]) {
    crate::json_red::repartir(tag, bytes);
}
