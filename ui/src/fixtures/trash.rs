//! Datos de ejemplo de fake_bridge.dart: papelera (`sampleTrash`).

use super::{D, NOW};
use crate::trash::Trashed;

fn trashed(id: &str, name: &str, mc: &str, loader: &str, ago: i64) -> Trashed {
    let deleted_at = NOW - ago;
    Trashed {
        trash_id: format!("{id}~{deleted_at}"),
        instance: super::instance(id, name, mc, loader, None, 0),
        deleted_at,
    }
}

/// `sampleTrash()`: deleted 2 and 19 days ago.
pub fn sample_trash() -> Vec<Trashed> {
    vec![
        trashed(
            "pruebas-viejas",
            "Pruebas viejas",
            "1.20.4",
            "fabric",
            2 * D,
        ),
        trashed("hardcore-1", "Hardcore 1", "1.21.1", "vanilla", 19 * D),
    ]
}
