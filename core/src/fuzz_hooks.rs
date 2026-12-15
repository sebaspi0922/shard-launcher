//! Entradas para `core/fuzz`: solo existen al compilar con cargo-fuzz
//! (`--cfg fuzzing`). Exponen tal cual los extractores y lectores privados;
//! no cambian nada del producto.

use std::path::Path;

/// Extractor de JDK (`.zip`, `.tar.gz`, `.tgz`, según el nombre).
pub fn extraer_jdk(archive: &Path, dest: &Path) {
    let _ = crate::java::extract_archive(archive, dest);
}

/// Desempaquetado de una build de Horizon (`.zip`, `.tar.gz`, `.tgz`).
pub fn desempaquetar_horizon(archive: &Path, dest: &Path) {
    let _ = crate::horizon::unpack(archive, dest);
}

/// Desempaquetado de los `overrides` de un modpack (`.zip`): los prefijos se
/// aplican en orden y los posteriores pisan a los anteriores.
pub fn extraer_overrides(archive: &Path, prefixes: &[String], dest: &Path) {
    let _ = crate::content::modpack::extract_overrides(archive, prefixes, dest);
}

/// Restauración de un backup (`.zip`): extrae todo lo que cuelga de `strip`.
pub fn restaurar_backup(archive: &Path, dest: &Path, strip: &str) {
    crate::backup::extraer_para_fuzz(archive, dest, strip);
}

/// La tubería de `world::read_level` sobre `bytes` (con o sin gzip) y, si se
/// pudo leer, la vuelta: escribe lo leído, lo lee otra vez y exige el mismo
/// valor. Usa `dir/level.dat` (y lo que `write_level` deja al lado).
pub fn leer_level(bytes: &[u8], dir: &Path) {
    let path = dir.join("level.dat");
    std::fs::write(&path, bytes).unwrap();
    let Ok(v) = crate::world::read_level(&path) else {
        return;
    };
    crate::world::write_level(&path, &v).expect("lo leído no se puede escribir");
    let v2 = crate::world::read_level(&path).expect("lo escrito no se puede leer");
    assert!(
        mismo_valor(&v, &v2),
        "ida y vuelta distinta:\n{v:?}\n{v2:?}"
    );
}

/// `==` de NBT, pero con los decimales comparados por sus bits: `NaN != NaN`.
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

/// `servers::parse_servers_dat` sobre `bytes` (con o sin gzip).
pub fn leer_servers_dat(bytes: &[u8]) {
    let _ = crate::servers::parse_servers_dat(bytes);
}
