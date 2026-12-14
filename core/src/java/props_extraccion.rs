//! Invariante: extraer el `.zip` o el `.tar.gz` de un JDK nunca crea, cambia
//! ni borra nada fuera de su carpeta, sea cual sea la secuencia de entradas.

use proptest::prelude::*;

use super::*;
use crate::proptest_util::config;
use crate::proptest_util::extraccion::{entrada, extrae_y_comprueba, tar_gz_de, zip_de};

proptest! {
    // Con menos casos no aparece el enlace duro a un enlace simbólico.
    #![proptest_config(config(3000))]

    #[test]
    fn tar_gz_del_jdk_no_escribe_fuera(entradas in prop::collection::vec(entrada(), 0..10)) {
        extrae_y_comprueba(&tar_gz_de(&entradas), "jdk.tar.gz", true, extract_archive)?;
    }
}

proptest! {
    #![proptest_config(config(500))]

    #[test]
    fn zip_del_jdk_no_escribe_fuera(entradas in prop::collection::vec(entrada(), 0..10)) {
        extrae_y_comprueba(&zip_de(&entradas), "jdk.zip", true, extract_archive)?;
    }
}

/// Enlace simbólico legítimo (apunta dentro) y enlace duro a él desde una
/// carpeta más alta: el duro es otro enlace con el mismo texto, que desde
/// allí apunta fuera. Después, un archivo que pasa por él.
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
    let r = extrae_y_comprueba(&tar_gz_de(&secuencia), "jdk.tar.gz", true, extract_archive);
    assert!(r.is_ok(), "{r:?}");
}
