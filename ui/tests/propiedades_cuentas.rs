//! Propiedades de las cuentas contra el núcleo real (carpeta temporal, sin
//! red y con secretos en memoria): sea cual sea el `accounts.json` de partida
//! (cuentas de Microsoft, offline y de Shard en cualquier orden, con la
//! activa vacía, inexistente o de Shard) y la secuencia de altas, cambios de
//! cuenta activa y bajas,
//!
//! - el archivo no pierde ni inventa cuentas: es la lista de partida con lo
//!   que se añadió y sin lo que se quitó, en el mismo orden;
//! - la cuenta que la UI marca como activa es justo la que usa el
//!   lanzamiento sin cuenta pedida, y si la UI no marca ninguna el
//!   lanzamiento falla con «cuenta no encontrada».

use std::sync::Arc;

use lcore::auth::{Account, AccountKind, offline};
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::accounts;
use shard_ui::backend::launch_account;

fn config(cases: u32) -> Config {
    Config { cases, rng_seed: RngSeed::Fixed(0x53_4841_5244), failure_persistence: None, ..Config::default() }
}

/// Nombres de la reserva: se repiten entre cuentas y solo cambian de
/// mayúsculas, que es lo que más se parece a un choque de nombres.
const NOMBRES: [&str; 5] = ["Steve", "steve", "Alex_01", "Notch", "abc"];

fn cuenta_sembrada() -> impl Strategy<Value = Account> {
    let kind = prop::sample::select(vec![AccountKind::Msa, AccountKind::Offline, AccountKind::Shard]);
    (kind, "[0-9a-f]{32}", prop::sample::select(NOMBRES.to_vec())).prop_map(|(kind, hex, name)| {
        let id = match kind {
            AccountKind::Shard => format!("shard{hex}{hex}"),
            AccountKind::Offline => offline::offline_uuid(name).simple().to_string(),
            AccountKind::Msa => hex,
        };
        Account { id, name: name.to_owned(), kind, skin_url: None, added_at: 1, last_used: None }
    })
}

/// Qué le pasa a las cuentas. Los índices se toman módulo la lista; uno
/// pasado de largo apunta a un id que no existe.
#[derive(Clone, Debug)]
enum Op {
    AnadirOffline(&'static str),
    Activar(usize),
    Quitar(usize),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => prop::sample::select(NOMBRES.to_vec()).prop_map(Op::AnadirOffline),
        3 => (0usize..8).prop_map(Op::Activar),
        2 => (0usize..8).prop_map(Op::Quitar),
    ]
}

/// Lo que la UI y el lanzamiento dicen de la cuenta activa.
fn comprueba_activa(rt: &tokio::runtime::Runtime, core: &Core) -> Result<(), TestCaseError> {
    let file = rt.block_on(core.accounts()).unwrap();
    let vista: Vec<accounts::Account> =
        file.accounts.iter().map(|a| accounts::Account::from_core(a, file.active.as_deref())).collect();
    let ui = accounts::active(&vista).map(|a| a.id.clone());
    let lanzamiento = rt.block_on(launch_account(core, None));
    match (ui, lanzamiento) {
        (Some(ui), Ok(l)) => prop_assert_eq!(ui, l.id, "la UI y el lanzamiento eligen cuentas distintas"),
        (None, Err(lcore::Error::AccountNotFound(_))) => {}
        (ui, l) => prop_assert!(false, "UI {:?} y lanzamiento {:?}", ui, l.map(|a| a.id)),
    }
    Ok(())
}

#[test]
fn la_cuenta_activa_de_la_ui_es_la_del_lanzamiento_y_el_archivo_no_pierde_cuentas() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let ruta = core.paths().accounts_file();

    let inicio = (
        prop::collection::vec(cuenta_sembrada(), 0..6),
        // Sin activa, una de la lista (por posición) o un id que no existe.
        prop_oneof![Just(None), (0usize..8).prop_map(Some)],
        any::<bool>(),
        prop::collection::vec(op(), 0..10),
    );
    let mut runner = TestRunner::new(config(48));
    runner
        .run(&inicio, |(mut semilla, activa, activa_fantasma, ops)| {
            // Ids únicos: el archivo real nunca repite uno.
            let mut vistos = std::collections::HashSet::new();
            semilla.retain(|a| vistos.insert(a.id.clone()));
            let activa = match activa {
                Some(_) if activa_fantasma => Some("fantasma".to_owned()),
                Some(i) if !semilla.is_empty() => Some(semilla[i % semilla.len()].id.clone()),
                _ => None,
            };
            let json = serde_json::json!({ "schema": 1, "active": activa, "accounts": semilla });
            std::fs::write(&ruta, serde_json::to_vec(&json).unwrap()).unwrap();

            let mut modelo: Vec<Account> = semilla;
            let mut activa = activa;
            comprueba_activa(&rt, &core)?;
            for op in ops {
                match op {
                    Op::AnadirOffline(nombre) => {
                        let id = offline::offline_uuid(nombre).simple().to_string();
                        let r = rt.block_on(core.add_offline_account(nombre));
                        if modelo.iter().any(|a| a.id == id) {
                            prop_assert!(r.is_err(), "dos cuentas con el mismo id");
                        } else {
                            let nueva = r.expect("alta offline");
                            prop_assert_eq!((&nueva.id, &nueva.name, nueva.kind), (&id, &nombre.to_owned(), AccountKind::Offline));
                            if activa.is_none() {
                                activa = Some(id);
                            }
                            modelo.push(nueva);
                        }
                    }
                    Op::Activar(i) => {
                        let id = modelo.get(i).map_or_else(|| "fantasma".to_owned(), |a| a.id.clone());
                        let r = rt.block_on(core.set_active_account(&id));
                        prop_assert_eq!(r.is_ok(), modelo.iter().any(|a| a.id == id));
                        if r.is_ok() {
                            activa = Some(id);
                        }
                    }
                    Op::Quitar(i) => {
                        let id = modelo.get(i).map_or_else(|| "fantasma".to_owned(), |a| a.id.clone());
                        let r = rt.block_on(core.remove_account(&id));
                        prop_assert_eq!(r.is_ok(), modelo.iter().any(|a| a.id == id));
                        if r.is_ok() {
                            modelo.retain(|a| a.id != id);
                            if activa.as_deref() == Some(id.as_str()) {
                                activa = modelo.first().map(|a| a.id.clone());
                            }
                        }
                    }
                }
                let file = rt.block_on(core.accounts()).unwrap();
                prop_assert_eq!(&file.accounts, &modelo, "el archivo no es la lista esperada tras {:?}", op);
                prop_assert_eq!(&file.active, &activa, "cuenta activa del archivo tras {:?}", op);
                comprueba_activa(&rt, &core)?;
            }
            Ok(())
        })
        .unwrap();
}
