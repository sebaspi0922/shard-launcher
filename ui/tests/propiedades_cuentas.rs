//! Properties of the accounts against the real core (temporary folder, no network and with
//! secrets in memory): whatever the starting `accounts.json` (Microsoft, offline and Shard
//! accounts in any order, with the active one empty, nonexistent or a Shard one) and the
//! sequence of sign-ups, active account changes and removals,
//!
//! - the file neither loses nor invents accounts: it is the starting list with what was
//!   added and without what was removed, in the same order;
//! - the account the UI marks as active is exactly the one the launch uses when no account
//!   is requested, and if the UI marks none the launch fails with "account not found";
//! - looking up an account by its id gives that account, even if another one's name (Shard
//!   names are set by the server, with no 3 to 16 limit) is that id.
//!
//! Limits of what is tested: ids of 32 hex (also uppercase or with dashes, like those typed
//! by hand) and of `shard` + 64 hex, a single process (the file lock is per process) and no
//! network; the oracle is the `AccountsFile` type, so it does not see what that type
//! discards (another `schema` or unknown fields in the file).

use std::sync::Arc;

use lcore::auth::{Account, AccountKind, offline};
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::accounts;
use shard_ui::backend::launch_account;

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Names from the pool: they repeat across accounts and only differ in case, which is what
/// most resembles a name clash.
const NOMBRES: [&str; 5] = ["Steve", "steve", "Alex_01", "Notch", "abc"];

/// A starting account and, if it is a Shard one, to which arbitrary name it is renamed:
/// `Some(Ok(texto))` any text and `Some(Err(i))` the id of another account in the list
/// (uppercase if the bool is true).
type Renombre = Option<Result<String, (usize, bool)>>;

fn cuenta_sembrada() -> impl Strategy<Value = (Account, Renombre)> {
    let kind = prop::sample::select(vec![
        AccountKind::Msa,
        AccountKind::Offline,
        AccountKind::Shard,
    ]);
    let renombre = prop_oneof![
        2 => Just(None),
        1 => "[ -~]{1,40}".prop_map(|t| Some(Ok(t))),
        2 => (0usize..8, any::<bool>()).prop_map(|(i, mayus)| Some(Err((i, mayus)))),
    ];
    // Microsoft ids typed by hand may come in uppercase or with dashes.
    let forma = prop_oneof![4 => Just(0u8), 1 => Just(1u8), 1 => Just(2u8)];
    (
        kind,
        "[0-9a-f]{32}",
        prop::sample::select(NOMBRES.to_vec()),
        renombre,
        forma,
    )
        .prop_map(|(kind, hex, name, renombre, forma)| {
            let id = match kind {
                AccountKind::Shard => format!("shard{hex}{hex}"),
                AccountKind::Offline => offline::offline_uuid(name).simple().to_string(),
                AccountKind::Msa => match forma {
                    1 => hex.to_uppercase(),
                    2 => format!(
                        "{}-{}-{}-{}-{}",
                        &hex[..8],
                        &hex[8..12],
                        &hex[12..16],
                        &hex[16..20],
                        &hex[20..]
                    ),
                    _ => hex,
                },
            };
            let cuenta = Account {
                id,
                name: name.to_owned(),
                kind,
                skin_url: None,
                added_at: 1,
                last_used: None,
                extra: Default::default(),
            };
            (
                cuenta,
                if kind == AccountKind::Shard {
                    renombre
                } else {
                    None
                },
            )
        })
}

/// Applies the Shard renames over the list already without repeated ids.
fn renombra(semilla: Vec<(Account, Renombre)>) -> Vec<Account> {
    let ids: Vec<String> = semilla.iter().map(|(a, _)| a.id.clone()).collect();
    semilla
        .into_iter()
        .map(|(mut a, renombre)| {
            match renombre {
                Some(Ok(texto)) => a.name = texto,
                Some(Err((i, mayus))) if ids[i % ids.len()] != a.id => {
                    let id = &ids[i % ids.len()];
                    a.name = if mayus { id.to_uppercase() } else { id.clone() };
                }
                _ => {}
            }
            a
        })
        .collect()
}

/// What happens to the accounts. Indices are taken modulo the list; one that goes past the
/// end points to an id that does not exist.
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

/// What the UI and the launch say about the active account.
fn comprueba_activa(rt: &tokio::runtime::Runtime, core: &Core) -> Result<(), TestCaseError> {
    let file = rt.block_on(core.accounts()).unwrap();
    let vista: Vec<accounts::Account> = file
        .accounts
        .iter()
        .map(|a| accounts::Account::from_core(a, file.active.as_deref()))
        .collect();
    let ui = accounts::active(&vista).map(|a| a.id.clone());
    let lanzamiento = rt.block_on(launch_account(core, None));
    match (ui, lanzamiento) {
        (Some(ui), Ok(l)) => {
            prop_assert_eq!(ui, l.id, "la UI y el lanzamiento eligen cuentas distintas")
        }
        (None, Err(lcore::Error::AccountNotFound(_))) => {}
        (ui, l) => prop_assert!(false, "UI {:?} y lanzamiento {:?}", ui, l.map(|a| a.id)),
    }
    // Looking up by exact id always gives that account, whatever the others' names are.
    for a in &file.accounts {
        let hallada = rt.block_on(core.find_account(&a.id));
        prop_assert_eq!(
            hallada.as_ref().map(|h| &h.id).ok(),
            Some(&a.id),
            "find_account({}) con nombres {:?}",
            a.id,
            file.accounts.iter().map(|a| &a.name).collect::<Vec<_>>()
        );
    }
    Ok(())
}

#[test]
fn la_cuenta_activa_de_la_ui_es_la_del_lanzamiento_y_el_archivo_no_pierde_cuentas() {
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

    let inicio = (
        prop::collection::vec(cuenta_sembrada(), 0..6),
        // No active one, one from the list (by position) or an id that does not exist.
        prop_oneof![Just(None), (0usize..8).prop_map(Some)],
        any::<bool>(),
        prop::collection::vec(op(), 0..10),
    );
    let mut runner = TestRunner::new(config(48));
    runner
        .run(&inicio, |(mut semilla, activa, activa_fantasma, ops)| {
            // Unique ids: the real file never repeats one.
            let mut vistos = std::collections::HashSet::new();
            semilla.retain(|(a, _)| vistos.insert(a.id.clone()));
            let semilla = renombra(semilla);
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
                            prop_assert_eq!(
                                (&nueva.id, &nueva.name, nueva.kind),
                                (&id, &nombre.to_owned(), AccountKind::Offline)
                            );
                            if activa.is_none() {
                                activa = Some(id);
                            }
                            modelo.push(nueva);
                        }
                    }
                    Op::Activar(i) => {
                        let id = modelo
                            .get(i)
                            .map_or_else(|| "fantasma".to_owned(), |a| a.id.clone());
                        let r = rt.block_on(core.set_active_account(&id));
                        prop_assert_eq!(r.is_ok(), modelo.iter().any(|a| a.id == id));
                        if r.is_ok() {
                            activa = Some(id);
                        }
                    }
                    Op::Quitar(i) => {
                        let id = modelo
                            .get(i)
                            .map_or_else(|| "fantasma".to_owned(), |a| a.id.clone());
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
                prop_assert_eq!(
                    &file.accounts,
                    &modelo,
                    "el archivo no es la lista esperada tras {:?}",
                    op
                );
                prop_assert_eq!(
                    &file.active,
                    &activa,
                    "cuenta activa del archivo tras {:?}",
                    op
                );
                comprueba_activa(&rt, &core)?;
            }
            Ok(())
        })
        .unwrap();
}
