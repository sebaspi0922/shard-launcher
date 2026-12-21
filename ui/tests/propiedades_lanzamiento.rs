//! Properties of the account the UI launches with (`launch_account`, what
//! `CoreActions::launch` uses) against the real core (temporary folder, no network and with
//! secrets in memory). Whatever the `accounts.json` (Microsoft, offline and Shard accounts
//! in any order, with the active one empty, nonexistent or a Shard one, and with the name of
//! one account equal to the id of another) and whatever account is requested (none, one
//! from the list, Shard or not, an id that does not exist, an account name or an uppercase
//! id):
//!
//! - the launch never uses a Shard account;
//! - if the requested one exists and is not a Shard one, it uses that;
//! - otherwise, it falls back to the file's active one when it is not a Shard one, and if
//!   not to the first one that is not a Shard one; with none, it fails with "account not
//!   found".
//!
//! The request is only recognized by exact id: a name or an uppercase id falls back to the
//! active one, as today. Limit: the choice lives in a function that also resolves against
//! the core, so it is tested whole, not the pure part separately; the tokio task that calls
//! it and delivers the result to the UI is left out.

use std::sync::Arc;

use lcore::auth::{Account, AccountKind};
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::backend::launch_account;

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x4c41_4e5a),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Names that repeat across accounts (also with different case).
const NOMBRES: [&str; 4] = ["Steve", "steve", "Alex_01", "Notch"];

/// A starting account and, sometimes, the index of another one whose id becomes its name.
fn cuenta_sembrada() -> impl Strategy<Value = (Account, Option<usize>)> {
    let kind = prop::sample::select(vec![
        AccountKind::Msa,
        AccountKind::Offline,
        AccountKind::Shard,
    ]);
    let nombre_de_otra = prop_oneof![3 => Just(None), 1 => (0usize..8).prop_map(Some)];
    (
        kind,
        "[0-9a-f]{32}",
        prop::sample::select(NOMBRES.to_vec()),
        nombre_de_otra,
    )
        .prop_map(|(kind, hex, name, otra)| {
            let id = if kind == AccountKind::Shard {
                format!("shard{hex}{hex}")
            } else {
                hex
            };
            (
                Account {
                    id,
                    name: name.to_owned(),
                    kind,
                    skin_url: None,
                    added_at: 1,
                    last_used: None,
                    extra: Default::default(),
                },
                otra,
            )
        })
}

/// What the launch requests (`opts.account`); the indices are modulo the list.
#[derive(Clone, Debug)]
enum Pide {
    Nada,
    Id(usize),
    IdEnMayusculas(usize),
    Nombre(usize),
    Fantasma,
}

fn pide() -> impl Strategy<Value = Pide> {
    prop_oneof![
        1 => Just(Pide::Nada),
        4 => (0usize..8).prop_map(Pide::Id),
        1 => (0usize..8).prop_map(Pide::IdEnMayusculas),
        1 => (0usize..8).prop_map(Pide::Nombre),
        1 => Just(Pide::Fantasma),
    ]
}

#[test]
fn el_lanzamiento_nunca_usa_una_cuenta_de_shard_y_respeta_la_pedida() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let ruta = core.paths().accounts_file();

    let entrada = (
        prop::collection::vec(cuenta_sembrada(), 0..7),
        // No active one, one from the list (by position) or an id that does not exist.
        prop_oneof![Just(None), (0usize..8).prop_map(Some)],
        any::<bool>(),
        pide(),
    );
    let mut runner = TestRunner::new(config(512));
    runner
        .run(&entrada, |(mut semilla, activa, activa_fantasma, pide)| {
            // Unique ids: the real file never repeats one.
            let mut vistos = std::collections::HashSet::new();
            semilla.retain(|(a, _)| vistos.insert(a.id.clone()));
            let ids: Vec<String> = semilla.iter().map(|(a, _)| a.id.clone()).collect();
            let cuentas: Vec<Account> = semilla
                .into_iter()
                .map(|(mut a, otra)| {
                    // An account's name (Shard names are set by the server) can be another's id.
                    if let Some(i) = otra.filter(|_| !ids.is_empty()) {
                        a.name = ids[i % ids.len()].clone();
                    }
                    a
                })
                .collect();
            let activa = match activa {
                Some(_) if activa_fantasma => Some("fantasma".to_owned()),
                Some(i) if !cuentas.is_empty() => Some(cuentas[i % cuentas.len()].id.clone()),
                _ => None,
            };
            let json = serde_json::json!({ "schema": 1, "active": activa, "accounts": cuentas });
            std::fs::write(&ruta, serde_json::to_vec(&json).unwrap()).unwrap();

            let pedida: Option<String> = match &pide {
                Pide::Nada => None,
                Pide::Id(i) => cuentas
                    .get(i % cuentas.len().max(1))
                    .map(|a| a.id.clone())
                    .or(Some("fantasma".into())),
                Pide::IdEnMayusculas(i) => cuentas
                    .get(i % cuentas.len().max(1))
                    .map(|a| a.id.to_uppercase())
                    .or(Some("FANTASMA".into())),
                Pide::Nombre(i) => cuentas
                    .get(i % cuentas.len().max(1))
                    .map(|a| a.name.clone())
                    .or(Some("Nadie".into())),
                Pide::Fantasma => Some("fantasma".into()),
            };

            // What must come out, written with the properties and not with the function.
            let usable = |a: &&Account| a.kind != AccountKind::Shard;
            let por_id = |id: &str| cuentas.iter().filter(usable).find(|a| a.id == id);
            let esperada = pedida
                .as_deref()
                .and_then(por_id)
                .or_else(|| activa.as_deref().and_then(por_id))
                .or_else(|| cuentas.iter().find(usable));

            let resultado = rt.block_on(launch_account(&core, pedida.as_deref()));
            match (esperada, resultado) {
                (Some(esperada), Ok(usada)) => {
                    prop_assert!(
                        usada.kind != AccountKind::Shard,
                        "lanzó con una cuenta de Shard: {:?}",
                        usada.id
                    );
                    prop_assert_eq!(&usada, esperada, "pedida {:?}, activa {:?}", pedida, activa);
                }
                (None, Err(lcore::Error::AccountNotFound(_))) => {}
                (esperada, resultado) => prop_assert!(
                    false,
                    "esperaba {:?} y salió {:?} (pedida {:?}, activa {:?})",
                    esperada.map(|a| &a.id),
                    resultado.map(|a| a.id),
                    pedida,
                    activa
                ),
            }
            // A requested account that exists and is not a Shard one wins over the active one and
            // the order.
            if let Some(a) = pedida.as_deref().and_then(por_id) {
                let usada = rt.block_on(launch_account(&core, Some(&a.id))).unwrap();
                prop_assert_eq!(&usada.id, &a.id);
            }
            Ok(())
        })
        .unwrap();
}
