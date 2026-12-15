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
