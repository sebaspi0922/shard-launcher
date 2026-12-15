//! Invariante: desempaquetar una build de Horizon (`.zip` o `.tar.gz`) no
//! escribe fuera de la carpeta de destino, sea cual sea la secuencia de
//! entradas. `tar::unpack` deja pasar enlaces simbólicos con destino
//! absoluto; lo que importa es que no se escriba a través de ellos.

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

/// Un enlace duro a un enlace simbólico relativo, desde otra carpeta, y
/// después un archivo que pasa por él.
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
