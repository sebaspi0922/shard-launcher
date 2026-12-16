//! I22: leer y reescribir `instance.json` / `settings.json` no pierde datos. Una Shard vieja que
//! guarda el tiempo de juego sobre un archivo escrito por una más nueva debe dejar intactos los
//! campos que no conoce y no bajar el `schema`. Alcance: los campos de primer nivel y los de
//! `game`, `java`, `window`, `backups` e `imported_from` (#232); `content.json` queda fuera. Los
//! números que no caben en `i64`/`u64` (enteros de 128 bits, `1e20`) o con más de ~17 dígitos
//! decimales tampoco se conservan al dígito: `serde_json` los pasa a `f64`. Los extras de estos
//! tests no los usan a propósito.

mod comun;

use std::path::Path;

use comun::abrir;
use lcore::Core;
use lcore::instance::{BackupSettings, GameVersion, Instance, LoaderKind, NewInstance};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use serde_json::{Map, Value, json};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

async fn nueva(core: &Core, nombre: &str) -> Instance {
    core.create_instance(NewInstance {
        name: nombre.to_owned(),
        game: GameVersion {
            mc: "1.21.1".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        },
    })
    .await
    .unwrap()
}

fn leer(ruta: &Path) -> Map<String, Value> {
    let Value::Object(m) = serde_json::from_slice(&std::fs::read(ruta).unwrap()).unwrap() else {
        panic!("{} no es un objeto", ruta.display());
    };
    m
}

fn escribir(ruta: &Path, m: &Map<String, Value>) {
    std::fs::write(ruta, serde_json::to_vec_pretty(m).unwrap()).unwrap();
}

/// Any JSON of bounded depth. No f64: see the header, those numbers are rounded.
fn valor() -> impl Strategy<Value = Value> {
    let hoja = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        "\\PC{0,12}".prop_map(Value::String),
        Just(json!("")),
    ];
    hoja.prop_recursive(3, 16, 4, |dentro| {
        prop_oneof![
            prop::collection::vec(dentro.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map("\\PC{0,6}", dentro, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// Keys that no known version uses (the prefix avoids clashing with the real fields).
fn extras() -> impl Strategy<Value = Vec<(String, Value)>> {
    prop::collection::btree_map(
        "\\PC{0,8}".prop_map(|s| format!("futuro_{s}")),
        valor(),
        1..6,
    )
    .prop_map(|m| m.into_iter().collect())
}

fn assert_extras(m: &Map<String, Value>, extras: &[(String, Value)]) {
    for (k, v) in extras {
        assert_eq!(m.get(k), Some(v), "se perdió o cambió el campo {k:?}");
    }
}

/// Objetos anidados de `instance.json` que pueden traer campos nuevos.
const ANIDADOS: [&str; 5] = ["game", "java", "window", "backups", "imported_from"];

/// Pone `extras` dentro de cada objeto anidado (`imported_from` se crea si no estaba).
fn meter_anidados(m: &mut Map<String, Value>, extras: &[Vec<(String, Value)>]) {
    m.insert(
        "imported_from".into(),
        json!({"kind": "roxy", "original_id": "x"}),
    );
    for (nombre, extras) in ANIDADOS.iter().zip(extras) {
        let Some(Value::Object(o)) = m.get_mut(*nombre) else {
            panic!("{nombre} no es un objeto");
        };
        for (k, v) in extras {
            o.insert(k.clone(), v.clone());
        }
    }
}

fn assert_anidados(m: &Map<String, Value>, extras: &[Vec<(String, Value)>]) {
    for (nombre, extras) in ANIDADOS.iter().zip(extras) {
        let Some(Value::Object(o)) = m.get(*nombre) else {
            panic!("{nombre} no es un objeto: {m:?}");
        };
        for (k, v) in extras {
            assert_eq!(o.get(k), Some(v), "{nombre}: se perdió o cambió {k:?}");
        }
    }
}

proptest! {
    #![proptest_config(config(24))]

    /// Campos nuevos dentro de `game`, `java`, `window`, `backups` e `imported_from` sobreviven a
    /// guardar (`update_instance`, una partida, la papelera) y a leer de nuevo.
    #[test]
    fn anidados_conservan_campos(
        extras in prop::collection::vec(extras(), 5),
        nombre in "[A-Za-z0-9 ]{1,12}",
    ) {
        let dir = tempfile::tempdir().unwrap();
        rt().block_on(async {
            let core = abrir(dir.path()).await;
            let i = nueva(&core, "Mundo").await;
            let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
            let mut m = leer(&ruta);
            meter_anidados(&mut m, &extras);
            escribir(&ruta, &m);

            core.update_instance(&i.id, |i| i.name = nombre.clone()).await.unwrap();
            assert_anidados(&leer(&ruta), &extras);
            let r = core.record_play_session(&i.id, 30).await.unwrap();
            assert_anidados(&leer(&ruta), &extras);
            prop_assert_eq!(core.get_instance(&i.id).await.unwrap(), r);

            let borrada = core.delete_instance(&i.id).await.unwrap();
            let r = core.restore_instance(&borrada.trash_id).await.unwrap();
            assert_anidados(&leer(&core.instance_dir(&r.id).unwrap().join("instance.json")), &extras);
            Ok(())
        })?;
    }

    /// Cambiar un campo conocido de un objeto anidado (la memoria de Java) no borra los
    /// desconocidos de ese mismo objeto, y el campo cambiado vale lo nuevo.
    #[test]
    fn editar_un_anidado_conserva_sus_campos(extras in prop::collection::vec(extras(), 5), mem in 512u32..32768) {
        let dir = tempfile::tempdir().unwrap();
        rt().block_on(async {
            let core = abrir(dir.path()).await;
            let i = nueva(&core, "Mundo").await;
            let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
            let mut m = leer(&ruta);
            meter_anidados(&mut m, &extras);
            escribir(&ruta, &m);

            core.update_instance(&i.id, |i| {
                i.java.memory_mb = Some(mem);
                i.window.fullscreen = true;
                i.backups.auto = true;
            }).await.unwrap();

            let m = leer(&ruta);
            assert_anidados(&m, &extras);
            prop_assert_eq!(m["java"]["memory_mb"].as_u64().unwrap(), u64::from(mem));
            prop_assert_eq!(m["window"]["fullscreen"].as_bool().unwrap(), true);
            prop_assert_eq!(m["backups"]["auto"].as_bool().unwrap(), true);
            Ok(())
        })?;
    }

    /// Guardar los ajustes de copias automáticas (lo que hacen la UI y el puente, que los arman
    /// sin campos desconocidos) cambia los conocidos y conserva los desconocidos de `backups`.
    #[test]
    fn ajustes_de_copias_conservan_campos(
        extras in prop::collection::vec(extras(), 5),
        auto in any::<bool>(),
        horas in prop::option::of(1u32..1000),
        max in prop::option::of(1u32..1000),
    ) {
        let dir = tempfile::tempdir().unwrap();
        rt().block_on(async {
            let core = abrir(dir.path()).await;
            let i = nueva(&core, "Mundo").await;
            let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
            let mut m = leer(&ruta);
            meter_anidados(&mut m, &extras);
            escribir(&ruta, &m);

            let ajustes = BackupSettings {
                auto,
                interval_hours: horas,
                max_count: max,
                extra: Default::default(),
            };
            core.update_backup_settings(&i.id, ajustes).await.unwrap();

            let m = leer(&ruta);
            assert_anidados(&m, &extras);
            prop_assert_eq!(m["backups"]["auto"].as_bool().unwrap(), auto);
            prop_assert_eq!(m["backups"]["interval_hours"].as_u64().map(|n| n as u32), horas);
            prop_assert_eq!(m["backups"]["max_count"].as_u64().map(|n| n as u32), max);
            Ok(())
        })?;
    }

    /// Una partida (`record_play_session`) sobre un `instance.json` de una versión más nueva
    /// conserva sus campos desconocidos y no baja el `schema`.
    #[test]
    fn partida_conserva_campos_y_schema(extras in extras(), schema in 1u32..=u32::MAX) {
        let dir = tempfile::tempdir().unwrap();
        rt().block_on(async {
            let core = abrir(dir.path()).await;
            let i = nueva(&core, "Mundo").await;
            let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
            let mut m = leer(&ruta);
            m.insert("schema".into(), json!(schema));
            for (k, v) in &extras {
                m.insert(k.clone(), v.clone());
            }
            escribir(&ruta, &m);

            let r = core.record_play_session(&i.id, 90).await.unwrap();
            prop_assert_eq!(r.playtime_seconds, 90);

            let m = leer(&ruta);
            assert_extras(&m, &extras);
            prop_assert_eq!(m["schema"].as_u64().unwrap(), u64::from(schema));
            prop_assert_eq!(m["playtime_seconds"].as_u64().unwrap(), 90);
            // And what is read afterwards is still the same as what was saved.
            prop_assert_eq!(core.get_instance(&i.id).await.unwrap(), r);
            Ok(())
        })?;
    }

    /// Same with any change (`update_instance`), and twice in a row.
    #[test]
    fn cambio_conserva_campos_dos_veces(extras in extras(), nombre in "[A-Za-z0-9 ]{1,12}") {
        let dir = tempfile::tempdir().unwrap();
        rt().block_on(async {
            let core = abrir(dir.path()).await;
            let i = nueva(&core, "Mundo").await;
            let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
            let mut m = leer(&ruta);
            for (k, v) in &extras {
                m.insert(k.clone(), v.clone());
            }
            escribir(&ruta, &m);

            core.update_instance(&i.id, |i| i.name = nombre.clone()).await.unwrap();
            core.update_instance(&i.id, |i| i.dev_console = true).await.unwrap();

            let m = leer(&ruta);
            assert_extras(&m, &extras);
            prop_assert_eq!(m["name"].as_str().unwrap(), nombre.as_str());
            prop_assert_eq!(m["dev_console"].as_bool().unwrap(), true);
            Ok(())
        })?;
    }

    /// `settings.json` from a newer version: `update_settings` does not delete what it does not
    /// know, even if it was written after opening the `Core` (another Shard on the same
    /// directory).
    #[test]
    fn ajustes_conservan_campos_desconocidos(extras in extras(), mem in 512u32..32768) {
        let dir = tempfile::tempdir().unwrap();
        let ruta = dir.path().join("settings.json");
        rt().block_on(async {
            let core = abrir(dir.path()).await;
            // Another version writes the file while the first is already open.
            let mut m = Map::new();
            m.insert("schema".into(), json!(7));
            for (k, v) in &extras {
                m.insert(k.clone(), v.clone());
            }
            escribir(&ruta, &m);

            core.update_settings(|s| s.default_memory_mb = mem).await.unwrap();

            let m = leer(&ruta);
            assert_extras(&m, &extras);
            prop_assert_eq!(m["schema"].as_u64().unwrap(), 7);
            prop_assert_eq!(m["default_memory_mb"].as_u64().unwrap(), u64::from(mem));
            // Reopening (another Shard, another process) reads the same.
            let otra = abrir(dir.path()).await;
            prop_assert_eq!(otra.settings().await.default_memory_mb, mem);
            Ok(())
        })?;
    }
}

/// Two `Core`s on the same directory: what one saves (and a new field written by hand) is
/// not deleted by the other when it changes a different setting.
#[tokio::test]
async fn ajustes_de_otro_core_no_se_pisan() {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("settings.json");
    let a = abrir(dir.path()).await;
    let b = abrir(dir.path()).await;
    b.update_settings(|s| s.default_memory_mb = 3000)
        .await
        .unwrap();
    let mut m = leer(&ruta);
    m.insert("futuro".into(), json!(1));
    escribir(&ruta, &m);

    let r = a
        .update_settings(|s| s.check_updates = false)
        .await
        .unwrap();

    assert_eq!(r.default_memory_mb, 3000);
    assert!(!r.check_updates);
    let m = leer(&ruta);
    assert_eq!(m["default_memory_mb"], json!(3000));
    assert_eq!(m["futuro"], json!(1));
    assert_eq!(m["check_updates"], json!(false));
}

/// The case from the ticket, as is: an `instance.json` with `schema: 2` and a new field.
#[tokio::test]
async fn schema_futuro_con_campo_nuevo_sobrevive_a_una_partida() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = nueva(&core, "Mundo").await;
    let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
    let mut m = leer(&ruta);
    m.insert("schema".into(), json!(2));
    m.insert("mods_profile".into(), json!("x"));
    escribir(&ruta, &m);

    core.record_play_session(&i.id, 60).await.unwrap();

    let m = leer(&ruta);
    assert_eq!(m["schema"], json!(2));
    assert_eq!(m["mods_profile"], json!("x"));
    assert_eq!(m["playtime_seconds"], json!(60));
}

/// Sending an instance to the trash and recovering it does not delete what is unknown either.
#[tokio::test]
async fn papelera_y_recuperar_conservan_campos() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = nueva(&core, "Mundo").await;
    let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
    let mut m = leer(&ruta);
    m.insert("schema".into(), json!(3));
    m.insert("mods_profile".into(), json!({"a": [1, 2]}));
    escribir(&ruta, &m);

    let borrada = core.delete_instance(&i.id).await.unwrap();
    let r = core.restore_instance(&borrada.trash_id).await.unwrap();

    let m = leer(&core.instance_dir(&r.id).unwrap().join("instance.json"));
    assert_eq!(m["schema"], json!(3));
    assert_eq!(m["mods_profile"], json!({"a": [1, 2]}));
}

/// A hand-written `loader` in capitals (`Fabric`) does not make the instance disappear from
/// the list: `LoaderKind::parse` already accepts it.
#[tokio::test]
async fn cargador_con_mayusculas_no_esconde_la_instancia() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = nueva(&core, "Mundo").await;
    let ruta = core.instance_dir(&i.id).unwrap().join("instance.json");
    let mut m = leer(&ruta);
    m["game"]["loader"] = json!("Fabric");
    escribir(&ruta, &m);

    let lista = core.list_instances().await.unwrap();
    assert_eq!(
        lista.len(),
        1,
        "la instancia con loader «Fabric» desapareció"
    );
    assert_eq!(lista[0].game.loader, LoaderKind::Fabric);
    assert_eq!(
        core.get_instance(&i.id).await.unwrap().game.loader,
        LoaderKind::Fabric
    );
}

/// `reconcile_sessions` closes an orphan session with `update_instance`: the new field remains.
#[tokio::test]
async fn reconciliar_partidas_conserva_campos() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = nueva(&core, "Mundo").await;
    let carpeta = core.instance_dir(&i.id).unwrap();
    let ruta = carpeta.join("instance.json");
    let mut m = leer(&ruta);
    m.insert("schema".into(), json!(4));
    m.insert("mods_profile".into(), json!({"a": [1, 2]}));
    escribir(&ruta, &m);

    // A session opened 10 min ago whose pid is not the game (this test's pid).
    let ahora = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let registro = json!({
        "started_at": ahora - 600,
        "pid": std::process::id(),
        "running": true,
    });
    std::fs::write(carpeta.join(".last_launch.json"), registro.to_string()).unwrap();
    let logs = core.instance_game_dir(&i.id).unwrap().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("latest.log"), "x").unwrap();

    assert_eq!(core.reconcile_sessions().await.unwrap(), 1);

    let m = leer(&ruta);
    assert!(
        m["playtime_seconds"].as_u64().unwrap() >= 590,
        "no sumó la partida: {m:?}"
    );
    assert_eq!(m["schema"], json!(4));
    assert_eq!(m["mods_profile"], json!({"a": [1, 2]}));
}
