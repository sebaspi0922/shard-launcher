//! Enabling and disabling are inverses: the name that `disabled_paths` writes (the
//! same one used by Content and Worlds) is read by `classify` as the same disabled
//! file, and the active name is read again as active.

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

/// Names with content extensions or foreign ones, and repeated `.disabled` suffixes.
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

/// Where the scan reads the disabled copy: the `.disabled/` folder of datapacks
/// (`off`) or the same directory with the suffix.
fn lee_off(kind: ContentKind, destino: &Path) -> bool {
    kind == ContentKind::Datapack
        && destino
            .parent()
            .is_some_and(|p| p.file_name().is_some_and(|n| n == ".disabled"))
}

fn ida_y_vuelta(kind: ContentKind, nombre: &str, es_dir: bool) {
    // Only what `classify` accepts as active.
    let Some((base, true)) = classify(kind, nombre, es_dir, false) else {
        return;
    };
    assert_eq!(base, nombre, "un activo se lee con su nombre");
    let activo = Path::new("/g").join(nombre);
    // Each place where it can be disabled is read as the same file.
    let sitios = disabled_paths(kind, &activo);
    assert!(!sitios.is_empty());
    for (i, d) in sitios.iter().enumerate() {
        let off = lee_off(kind, d);
        // The old form of a datapack (`x.disabled`) is only valid for files.
        if kind == ContentKind::Datapack && i > 0 && es_dir {
            continue;
        }
        assert_eq!(
            classify(kind, &nombre_de(d), es_dir, off),
            Some((nombre.to_owned(), false)),
            "{kind:?} {nombre:?} dir={es_dir} -> {d:?}"
        );
    }
    // Disabling and re-enabling: removing the suffix from the name from `disabled_path`
    // returns the original.
    if kind != ContentKind::Datapack {
        assert_eq!(
            nombre_de(&disabled_path(&activo)),
            format!("{nombre}{SUFIJO}")
        );
    }
}

fn vuelta_e_ida(kind: ContentKind, nombre: &str, es_dir: bool, off: bool) {
    // Everything that `classify` reads as disabled has an active counterpart whose
    // disabled name is that same name.
    let Some((base, false)) = classify(kind, nombre, es_dir, off) else {
        return;
    };
    // `x.disabled.disabled` is the disabled form of `x.disabled`, which is already read
    // as disabled: there is no active one with that name.
    if base.ends_with(SUFIJO) && !(kind == ContentKind::Datapack && (es_dir || off)) {
        return;
    }
    // A folder `x.part.disabled` is read as `x.part` disabled, but an active `x.part`
    // is ignored (like a half-finished download). Pending from Sebas.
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
                // In datapacks, the old form is only a file.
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
            // `off` (the `.disabled/` folder) only exists in datapacks.
            vuelta_e_ida(k, &n, d, off && k == ContentKind::Datapack);
            Ok(())
        },
    )
    .unwrap();
}

/// The cases that motivated the property, fixed.
#[test]
fn datapacks_en_disabled_y_carpeta_con_sufijo() {
    // `.disabled/x.zip` is the disabled datapack `x.zip`.
    assert_eq!(
        classify(ContentKind::Datapack, "x.zip", false, true),
        Some(("x.zip".into(), false))
    );
    // A folder `x.disabled` is loaded by the game: it is active.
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
