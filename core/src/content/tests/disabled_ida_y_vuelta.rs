//! Activar y desactivar son inversas: el nombre que escribe `disabled_paths`
//! (el mismo que usan Contenido y Mundos) lo lee `classify` como el mismo
//! archivo desactivado, y el nombre activo vuelve a leerse como activo.

use std::path::Path;

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::content::manage::{classify, disabled_path, disabled_paths};
use crate::proptest_util::config;

const SUFIJO: &str = ".disabled";

fn tipos() -> impl Strategy<Value = ContentKind> {
    prop_oneof![
        Just(ContentKind::Mod),
        Just(ContentKind::ResourcePack),
        Just(ContentKind::Datapack),
        Just(ContentKind::Shader),
    ]
}

/// Nombres con extensiones de contenido o ajenas y sufijos `.disabled` repetidos.
fn nombres() -> impl Strategy<Value = String> {
    (
        prop_oneof![Just(""), Just(".")],
        prop_oneof![
            Just("a"),
            Just("B"),
            Just("x.y"),
            Just("mod-1"),
            Just("p.disabled")
        ],
        prop_oneof![
            Just(""),
            Just(".jar"),
            Just(".JAR"),
            Just(".zip"),
            Just(".litemod"),
            Just(".hshader"),
            Just(".part"),
            Just(".txt")
        ],
        0usize..3,
    )
        .prop_map(|(punto, stem, ext, n)| format!("{punto}{stem}{ext}{}", SUFIJO.repeat(n)))
}

fn nombre_de(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

/// Donde el escaneo lee la copia desactivada: la carpeta `.disabled/` de
/// datapacks (`off`) o el mismo directorio con el sufijo.
fn lee_off(kind: ContentKind, destino: &Path) -> bool {
    kind == ContentKind::Datapack
        && destino
            .parent()
            .is_some_and(|p| p.file_name().is_some_and(|n| n == ".disabled"))
}

fn ida_y_vuelta(kind: ContentKind, nombre: &str, es_dir: bool) {
    // Solo lo que `classify` acepta como activo.
    let Some((base, true)) = classify(kind, nombre, es_dir, false) else {
        return;
    };
    assert_eq!(base, nombre, "un activo se lee con su nombre");
    let activo = Path::new("/g").join(nombre);
    // Cada sitio donde puede estar desactivado se lee como el mismo archivo.
    let sitios = disabled_paths(kind, &activo);
    assert!(!sitios.is_empty());
    for (i, d) in sitios.iter().enumerate() {
        let off = lee_off(kind, d);
        // La forma antigua de un datapack (`x.disabled`) solo vale para archivos.
        if kind == ContentKind::Datapack && i > 0 && es_dir {
            continue;
        }
        assert_eq!(
            classify(kind, &nombre_de(d), es_dir, off),
            Some((nombre.to_owned(), false)),
            "{kind:?} {nombre:?} dir={es_dir} -> {d:?}"
        );
    }
    // Desactivar y reactivar: quitar el sufijo del nombre de `disabled_path`
    // devuelve el original.
    if kind != ContentKind::Datapack {
        assert_eq!(
            nombre_de(&disabled_path(&activo)),
            format!("{nombre}{SUFIJO}")
        );
    }
}

fn vuelta_e_ida(kind: ContentKind, nombre: &str, es_dir: bool, off: bool) {
    // Todo lo que `classify` lee como desactivado tiene un activo cuyo
    // desactivado es ese mismo nombre.
    let Some((base, false)) = classify(kind, nombre, es_dir, off) else {
        return;
    };
    // `x.disabled.disabled` es el desactivado de `x.disabled`, que ya se lee
    // como desactivado: no hay activo con ese nombre.
    if base.ends_with(SUFIJO) && !(kind == ContentKind::Datapack && (es_dir || off)) {
        return;
    }
    // Una carpeta `x.part.disabled` se lee como `x.part` desactivado, pero
    // `x.part` activo se ignora (como una descarga a medias). Pendiente de Sebas.
    if base.ends_with(".part") {
        return;
    }
    let Some((b2, true)) = classify(kind, &base, es_dir, false) else {
        panic!("{kind:?} {nombre:?} dir={es_dir} off={off}: la base {base:?} no es activa");
    };
    assert_eq!(b2, base);
    let sitios = disabled_paths(kind, &Path::new("/g").join(&base));
    assert!(
        sitios.iter().any(|d| {
            nombre_de(d) == nombre && lee_off(kind, d) == off
                // En datapacks, la forma antigua solo es un archivo.
                && !(kind == ContentKind::Datapack && !off && es_dir)
        }),
        "{kind:?} {nombre:?} dir={es_dir} off={off}: ningún sitio de {sitios:?}"
    );
}

#[test]
fn desactivar_y_reactivar_son_inversas() {
    let mut r = TestRunner::new(config(2000));
    r.run(
        &(tipos(), nombres(), any::<bool>(), any::<bool>()),
        |(k, n, d, off)| {
            ida_y_vuelta(k, &n, d);
            // `off` (la carpeta `.disabled/`) solo existe en datapacks.
            vuelta_e_ida(k, &n, d, off && k == ContentKind::Datapack);
            Ok(())
        },
    )
    .unwrap();
}

/// Los casos que motivaron la propiedad, fijos.
#[test]
fn datapacks_en_disabled_y_carpeta_con_sufijo() {
    // `.disabled/x.zip` es el datapack `x.zip` desactivado.
    assert_eq!(
        classify(ContentKind::Datapack, "x.zip", false, true),
        Some(("x.zip".into(), false))
    );
    // Una carpeta `x.disabled` la carga el juego: está activa.
    assert_eq!(
        classify(ContentKind::Datapack, "x.disabled", true, false),
        Some(("x.disabled".into(), true))
    );
    // Un archivo `x.zip.disabled` es la forma antigua de desactivado.
    assert_eq!(
        classify(ContentKind::Datapack, "x.zip.disabled", false, false),
        Some(("x.zip".into(), false))
    );
}
