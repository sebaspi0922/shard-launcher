//! I22: an instance saved and read comes back identical. Without copying the structure: the real
//! types of `instance.rs` are used and compared with `PartialEq`. With random unknown fields at the
//! top level and inside `game`, `java`, `window`, `backups` and `imported_from`.

use std::path::PathBuf;

use proptest::prelude::*;

use super::*;
use crate::proptest_util::{config, weird_string};

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

/// Texts of any kind: empty, with spaces, Unicode, control characters, NUL and odd paths.
fn texto() -> impl Strategy<Value = String> {
    prop_oneof![
        weird_string(),
        any::<String>(),
        "[ \\t]{0,3}[A-Za-zñÑáé0-9 _.-]{0,20}[ \\t]{0,3}",
    ]
}

fn opcion<T: std::fmt::Debug>(s: impl Strategy<Value = T>) -> impl Strategy<Value = Option<T>> {
    prop::option::of(s)
}

/// Fields that no known version uses, with exact JSON values (no decimals: an `f64` does not come
/// back digit for digit). The keys carry a prefix so they do not clash with the real fields.
fn extras() -> impl Strategy<Value = serde_json::Map<String, serde_json::Value>> {
    use serde_json::Value;
    let hoja = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        texto().prop_map(Value::String),
    ];
    let valor = hoja.prop_recursive(2, 8, 3, |dentro| {
        prop_oneof![
            prop::collection::vec(dentro.clone(), 0..3).prop_map(Value::Array),
            prop::collection::btree_map(texto(), dentro, 0..3)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    });
    prop::collection::btree_map(texto().prop_map(|k| format!("futuro_{k}")), valor, 0..3)
        .prop_map(|m| m.into_iter().collect())
}

fn cargador() -> impl Strategy<Value = LoaderKind> {
    prop::sample::select(vec![
        LoaderKind::Vanilla,
        LoaderKind::Fabric,
        LoaderKind::Quilt,
        LoaderKind::Forge,
        LoaderKind::NeoForge,
        LoaderKind::LabyMod,
        LoaderKind::Custom,
        LoaderKind::Horizon,
        LoaderKind::Bedrock,
    ])
}

fn juego() -> impl Strategy<Value = GameVersion> {
    (texto(), cargador(), opcion(texto()), extras()).prop_map(
        |(mc, loader, loader_version, extra)| GameVersion {
            mc,
            loader,
            loader_version,
            extra,
        },
    )
}

fn java() -> impl Strategy<Value = JavaSettings> {
    (
        opcion(texto().prop_map(PathBuf::from)),
        opcion(any::<u32>()),
        opcion(any::<u32>()),
        opcion(prop::collection::vec(texto(), 0..5)),
        extras(),
    )
        .prop_map(|(path, major, memory_mb, jvm_args, extra)| JavaSettings {
            path,
            major,
            memory_mb,
            jvm_args,
            extra,
        })
}

fn ventana() -> impl Strategy<Value = WindowSettings> {
    (
        opcion(any::<u32>()),
        opcion(any::<u32>()),
        any::<bool>(),
        extras(),
    )
        .prop_map(|(width, height, fullscreen, extra)| WindowSettings {
            width,
            height,
            fullscreen,
            extra,
        })
}

fn copias() -> impl Strategy<Value = BackupSettings> {
    (
        any::<bool>(),
        opcion(any::<u32>()),
        opcion(any::<u32>()),
        extras(),
    )
        .prop_map(|(auto, interval_hours, max_count, extra)| BackupSettings {
            auto,
            interval_hours,
            max_count,
            extra,
        })
}

fn importada() -> impl Strategy<Value = Option<ImportedFrom>> {
    opcion((texto(), texto(), opcion(texto()), extras()).prop_map(
        |(kind, original_id, folder, extra)| ImportedFrom {
            kind,
            original_id,
            folder,
            extra,
        },
    ))
}

/// Instance with all fields random, across their whole range.
fn instancia() -> impl Strategy<Value = Instance> {
    (
        (any::<u32>(), texto(), texto(), juego()),
        (any::<i64>(), opcion(any::<i64>()), any::<u64>()),
        (
            java(),
            ventana(),
            copias(),
            any::<bool>(),
            importada(),
            extras(),
        ),
    )
        .prop_map(
            |(
                (schema, id, name, game),
                (created_at, last_played, playtime_seconds),
                (java, window, backups, dev_console, imported_from, extra),
            )| Instance {
                schema,
                id,
                name,
                game,
                created_at,
                last_played,
                playtime_seconds,
                java,
                window,
                backups,
                dev_console,
                imported_from,
                extra,
            },
        )
}

/// Ids valid as a folder, to go through `Core::save_instance`.
fn id_de_carpeta() -> impl Strategy<Value = String> {
    "[a-z0-9][a-z0-9-]{0,20}"
}

proptest! {
    #![proptest_config(config(256))]

    /// `from_slice(to_vec_pretty(i)) == i`, and also with `to_vec` and `to_string`.
    #[test]
    fn json_ida_y_vuelta(i in instancia()) {
        let bonito = serde_json::to_vec_pretty(&i).unwrap();
        prop_assert_eq!(&serde_json::from_slice::<Instance>(&bonito).unwrap(), &i);
        let compacto = serde_json::to_vec(&i).unwrap();
        prop_assert_eq!(&serde_json::from_slice::<Instance>(&compacto).unwrap(), &i);
        // After coming back, writing it again gives the same bytes: there is no drift.
        let otra: Instance = serde_json::from_slice(&bonito).unwrap();
        prop_assert_eq!(serde_json::to_vec_pretty(&otra).unwrap(), bonito);
    }
}

proptest! {
    #![proptest_config(config(24))]

    /// What Shard writes to `instance.json` (async and sync) is read back the same.
    #[test]
    fn archivo_ida_y_vuelta(i in instancia()) {
        let dir = tempfile::tempdir().unwrap();
        let ruta = dir.path().join("instance.json");
        run(write_json(&ruta, &i)).unwrap();
        let leida = run(read_json::<Instance>(&ruta)).unwrap();
        prop_assert_eq!(leida.as_ref(), Some(&i));
        let bytes = std::fs::read(&ruta).unwrap();
        prop_assert!(bytes.ends_with(b"\n"));

        let otra = dir.path().join("sync").join("instance.json");
        std::fs::create_dir_all(otra.parent().unwrap()).unwrap();
        write_json_std(&otra, &i).unwrap();
        let leida = run(read_json::<Instance>(&otra)).unwrap();
        prop_assert_eq!(leida.as_ref(), Some(&i));
    }
}

proptest! {
    #![proptest_config(config(12))]

    /// Through the core API: `save_instance` and then `get_instance`/`list_instances`.
    #[test]
    fn guardar_y_leer_con_el_nucleo(mut i in instancia(), id in id_de_carpeta()) {
        run(async {
            let dir = tempfile::tempdir().unwrap();
            let core = Core::open(crate::Options {
                data_dir: Some(dir.path().to_path_buf()),
                secrets: Some(std::sync::Arc::new(crate::secrets::MemoryStore::default())),
                offline: true,
                ..crate::Options::default()
            })
            .await
            .unwrap();
            i.id = id.clone();
            core.save_instance(&i).await.unwrap();
            prop_assert_eq!(&core.get_instance(&id).await.unwrap(), &i);
            prop_assert_eq!(core.list_instances().await.unwrap(), vec![i.clone()]);
            Ok(())
        })?;
    }
}

/// An `instance.json` from a newer version, with fields this one does not know, is read, and
/// rewriting it keeps them all: the top-level ones and those inside `game`, `java`, `window`,
/// `backups` and `imported_from` (#232).
#[test]
fn campos_desconocidos_se_leen_y_se_conservan_al_reescribir() {
    let json = r#"{
        "schema": 7,
        "id": "futura",
        "name": "De una versión nueva",
        "game": { "mc": "26.2", "loader": "fabric", "loader_version": "0.19.3", "extra": [1, 2] },
        "created_at": 5,
        "icon": "icono.png",
        "notes": "notas",
        "java": { "memory_mb": 4096, "gc": "zgc" },
        "window": { "fullscreen": true, "monitor": 2 },
        "backups": { "auto": true, "compress": "zstd" },
        "imported_from": { "kind": "prism", "original_id": "x", "url": "https://e.x" },
        "tags": ["a", "b"]
    }"#;
    let i: Instance = serde_json::from_str(json).unwrap();
    assert_eq!(i.schema, 7);
    assert_eq!(i.name, "De una versión nueva");
    assert_eq!(i.java.memory_mb, Some(4096));
    assert!(i.window.fullscreen && i.backups.auto);
    assert_eq!(i.imported_from.as_ref().unwrap().kind, "prism");

    // Rewritten, it carries everything that was read, field by field and at every level (plus what
    // the old version adds by default, such as `playtime_seconds`).
    fn contiene(nuevo: &serde_json::Value, viejo: &serde_json::Value, ruta: &str) {
        match viejo {
            serde_json::Value::Object(m) => {
                for (k, v) in m {
                    let dentro = nuevo
                        .get(k)
                        .unwrap_or_else(|| panic!("se perdió {ruta}/{k}"));
                    contiene(dentro, v, &format!("{ruta}/{k}"));
                }
            }
            _ => assert_eq!(nuevo, viejo, "cambió {ruta}"),
        }
    }
    let reescrito: serde_json::Value = serde_json::to_value(&i).unwrap();
    contiene(&reescrito, &serde_json::from_str(json).unwrap(), "");
    // What is known does come back the same.
    assert_eq!(serde_json::from_value::<Instance>(reescrito).unwrap(), i);
}

/// A minimal `instance.json` (only what is mandatory) is read with the default values and
/// those values come back the same.
#[test]
fn instancia_minima_vuelve_igual() {
    let json = r#"{"schema":1,"id":"a","name":"A",
        "game":{"mc":"26.2","loader":"vanilla"},"created_at":0}"#;
    let i: Instance = serde_json::from_str(json).unwrap();
    assert_eq!(i.game.loader_version, None);
    assert_eq!(i.java, JavaSettings::default());
    assert_eq!(i.window, WindowSettings::default());
    assert_eq!(i.backups, BackupSettings::default());
    assert!(i.imported_from.is_none() && !i.dev_console && i.last_played.is_none());
    let otra: Instance = serde_json::from_slice(&serde_json::to_vec_pretty(&i).unwrap()).unwrap();
    assert_eq!(otra, i);
}

/// `Some(vec![])` ("no arguments") and `None` ("the global ones") are not confused when
/// coming back.
#[test]
fn argumentos_vacios_no_se_confunden_con_los_globales() {
    for args in [None, Some(vec![]), Some(vec![String::new()])] {
        let mut i: Instance = serde_json::from_str(
            r#"{"schema":1,"id":"a","name":"A","game":{"mc":"1","loader":"vanilla"},"created_at":0}"#,
        )
        .unwrap();
        i.java.jvm_args = args.clone();
        let otra: Instance =
            serde_json::from_slice(&serde_json::to_vec_pretty(&i).unwrap()).unwrap();
        assert_eq!(otra.java.jvm_args, args);
    }
}

/// A Java path that is not Unicode (possible on Linux with `--java <ruta>`) is not silently
/// saved as another: saving fails and the previous file stays intact.
#[cfg(unix)]
#[test]
fn java_con_ruta_no_unicode_falla_sin_tocar_el_archivo() {
    use std::os::unix::ffi::OsStringExt;

    let mut i: Instance = serde_json::from_str(
        r#"{"schema":1,"id":"a","name":"A","game":{"mc":"1","loader":"vanilla"},"created_at":0}"#,
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("instance.json");
    run(write_json(&ruta, &i)).unwrap();
    let antes = std::fs::read(&ruta).unwrap();

    i.java.path = Some(PathBuf::from(std::ffi::OsString::from_vec(vec![
        b'/', 0xff, 0xfe,
    ])));
    assert!(run(write_json(&ruta, &i)).is_err());
    assert_eq!(std::fs::read(&ruta).unwrap(), antes);
}
