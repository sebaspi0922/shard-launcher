//! Entradas para `core/fuzz`: solo existen al compilar con cargo-fuzz
//! (`--cfg fuzzing`). Exponen los extractores privados tal cual.

use std::path::Path;

/// Extractor de JDK (`.zip`, `.tar.gz`, `.tgz`, según el nombre).
pub fn extraer_jdk(archive: &Path, dest: &Path) {
    let _ = crate::java::extract_archive(archive, dest);
}

/// Desempaquetado de una build de Horizon (`.zip`, `.tar.gz`, `.tgz`).
pub fn desempaquetar_horizon(archive: &Path, dest: &Path) {
    let _ = crate::horizon::unpack(archive, dest);
}

/// Topes de la lectura de metadatos de jars (`doctor::metadata`), para que el
/// objetivo de fuzz compruebe los mismos números que usa el código.
pub const MAX_NESTING: u32 = crate::doctor::metadata::MAX_NESTING;
pub const MAX_ENTRY_BYTES: u64 = crate::doctor::metadata::MAX_ENTRY_BYTES;
pub const MAX_NESTED_JARS: u32 = crate::doctor::metadata::MAX_NESTED_JARS;
pub const MAX_OUTPUT_BYTES: u64 = crate::doctor::metadata::MAX_OUTPUT_BYTES;
