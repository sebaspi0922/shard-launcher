//! #168: reescribir `accounts.json` (añadir, activar o quitar una cuenta) no pierde lo que una
//! Shard más nueva escribió en él: ni el `schema` (no se baja a 1), ni los campos de primer nivel
//! ni los de cada cuenta. Los extras de estos tests no usan números que `serde_json` pase a `f64`.

mod comun;

use std::path::Path;

use comun::abrir;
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

fn leer(ruta: &Path) -> Map<String, Value> {
    let Value::Object(m) = serde_json::from_slice(&std::fs::read(ruta).unwrap()).unwrap() else {
        panic!("{} no es un objeto", ruta.display());
    };
    m
}

/// JSON cualquiera de profundidad acotada, sin f64.
fn valor() -> impl Strategy<Value = Value> {
    let hoja = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        "\\PC{0,12}".prop_map(Value::String),
    ];
    hoja.prop_recursive(3, 16, 4, |dentro| {
        prop_oneof![
            prop::collection::vec(dentro.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map("\\PC{0,6}", dentro, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// Claves que ninguna versión conocida usa.
fn extras() -> impl Strategy<Value = Vec<(String, Value)>> {
    prop::collection::btree_map(
        "\\PC{0,8}".prop_map(|s| format!("futuro_{s}")),
        valor(),
        1..6,
    )
    .prop_map(|m| m.into_iter().collect())
}

fn cuenta(id: &str, nombre: &str, extras: &[(String, Value)]) -> Value {
    let mut c = json!({
        "id": id, "name": nombre, "kind": "offline", "skin_url": null, "added_at": 5, "last_used": null,
    });
    for (k, v) in extras {
        c[k] = v.clone();
    }
    c
}

proptest! {
    #![proptest_config(config(24))]

    /// Un `accounts.json` con `schema` futuro y campos nuevos (arriba y en cada cuenta) sobrevive
    /// a añadir una cuenta, activar otra y quitar la primera.
    #[test]
    fn cuentas_conservan_campos_y_schema(
        arriba in extras(),
        de_a in extras(),
        de_b in extras(),
        schema in 1u32..=u32::MAX,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let ruta = dir.path().join("accounts.json");
        rt().block_on(async {
            let core = abrir(dir.path()).await;
            let mut m = Map::new();
            m.insert("schema".into(), json!(schema));
            m.insert("active".into(), json!("a"));
            m.insert("accounts".into(), json!([cuenta("a", "Ana", &de_a), cuenta("b", "Beto", &de_b)]));
            for (k, v) in &arriba {
                m.insert(k.clone(), v.clone());
            }
            std::fs::write(&ruta, serde_json::to_vec_pretty(&m).unwrap()).unwrap();

            core.add_offline_account("Carla").await.unwrap();
            let m = leer(&ruta);
            prop_assert_eq!(m["schema"].as_u64().unwrap(), u64::from(schema));
            for (k, v) in &arriba {
                prop_assert_eq!(m.get(k), Some(v), "se perdió {:?} del primer nivel", k);
            }
            let cuentas = m["accounts"].as_array().unwrap();
            prop_assert_eq!(cuentas.len(), 3);
            for (c, extras) in cuentas.iter().zip([&de_a, &de_b]) {
                for (k, v) in extras {
                    prop_assert_eq!(c.get(k), Some(v), "se perdió {:?} de la cuenta {}", k, c["id"]);
                }
            }

            core.set_active_account("b").await.unwrap();
            core.remove_account("a").await.unwrap();
            let m = leer(&ruta);
            prop_assert_eq!(m["schema"].as_u64().unwrap(), u64::from(schema));
            prop_assert_eq!(&m["active"], &json!("b"));
            for (k, v) in &arriba {
                prop_assert_eq!(m.get(k), Some(v));
            }
            let cuentas = m["accounts"].as_array().unwrap();
            prop_assert_eq!(cuentas.len(), 2);
            for (k, v) in &de_b {
                prop_assert_eq!(cuentas[0].get(k), Some(v), "se perdió {:?} de la cuenta b", k);
            }
            Ok(())
        })?;
    }
}

/// El caso de la ficha, tal cual: `schema: 2` y un campo nuevo sobreviven a añadir una cuenta.
#[tokio::test]
async fn schema_2_con_campo_nuevo_sobrevive_a_anadir_una_cuenta() {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("accounts.json");
    let core = abrir(dir.path()).await;
    let m = json!({
        "schema": 2,
        "active": null,
        "accounts": [],
        "sync": {"servidor": "x"},
    });
    std::fs::write(&ruta, m.to_string()).unwrap();

    core.add_offline_account("Ana").await.unwrap();

    let m = leer(&ruta);
    assert_eq!(m["schema"], json!(2));
    assert_eq!(m["sync"], json!({"servidor": "x"}));
    assert_eq!(m["accounts"].as_array().unwrap().len(), 1);
}

/// Un archivo de esta versión (`schema: 1`, sin extras) no gana campos (las claves salen
/// ordenadas porque `Map` las ordena al leer).
#[tokio::test]
async fn archivo_de_esta_version_no_gana_campos() {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("accounts.json");
    let core = abrir(dir.path()).await;

    core.add_offline_account("Ana").await.unwrap();

    let m = leer(&ruta);
    let claves: Vec<_> = m.keys().cloned().collect();
    assert_eq!(claves, ["accounts", "active", "schema"]);
    assert_eq!(m["schema"], json!(1));
    let c = m["accounts"][0].as_object().unwrap();
    let claves: Vec<_> = c.keys().cloned().collect();
    assert_eq!(
        claves,
        ["added_at", "id", "kind", "last_used", "name", "skin_url"]
    );
}
