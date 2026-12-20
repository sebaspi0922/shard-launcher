//! Invariant: unpacking a Horizon build (`.zip` or `.tar.gz`) does not write outside the
//! destination folder, whatever the sequence of entries. `tar::unpack` lets symbolic
//! links with an absolute target through; what matters is that nothing is written through
//! them.

use proptest::prelude::*;

use super::*;
use crate::proptest_util::config;
use crate::proptest_util::extraccion::{entrada, extrae_y_comprueba, tar_gz_de, zip_de};

proptest! {
    #![proptest_config(config(1000))]

    #[test]
    fn tar_gz_de_horizon_no_escribe_fuera(entradas in prop::collection::vec(entrada(), 0..10)) {
        extrae_y_comprueba(&tar_gz_de(&entradas), "build.tar.gz", false, unpack)?;
    }

    #[test]
    fn zip_de_horizon_no_escribe_fuera(entradas in prop::collection::vec(entrada(), 0..10)) {
        extrae_y_comprueba(&zip_de(&entradas), "build.zip", true, unpack)?;
    }
}

/// A hard link to a relative symbolic link, from another folder, and then a file that
/// goes through it.
#[cfg(unix)]
#[test]
fn enlace_duro_a_un_simbolico_no_saca_de_la_carpeta() {
    use crate::proptest_util::extraccion::Entrada;
    let secuencia = [
        Entrada::Dir("a/b".into()),
        Entrada::Enlace("a/b/l".into(), "../../x".into()),
        Entrada::Duro("a/l2".into(), "a/b/l".into()),
        Entrada::Archivo("a/l2/sub/pwn".into(), b"pwn".to_vec()),
    ];
    let r = extrae_y_comprueba(&tar_gz_de(&secuencia), "build.tar.gz", false, unpack);
    assert!(r.is_ok(), "{r:?}");
}
