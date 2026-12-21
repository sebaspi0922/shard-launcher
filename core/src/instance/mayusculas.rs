//! Ids that differ only in case (Sebas's decision, 15-Dec): the id is the folder name, but
//! create, import and recover do not leave two that on Windows and macOS would be the same
//! folder. If they are already on disk (copied by hand on Linux), `list_instances` lists them
//! without failing and `case_conflicts` gives the warning.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::*;
use crate::Options;
use crate::import::common::alloc_id;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

async fn abrir(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

fn juego() -> GameVersion {
    GameVersion {
        mc: "1.21".into(),
        loader: LoaderKind::Vanilla,
        loader_version: None,
        extra: Default::default(),
    }
}

fn instancia(id: &str) -> Instance {
    Instance {
        schema: INSTANCE_SCHEMA,
        id: id.into(),
        name: id.into(),
        game: juego(),
        created_at: 0,
        last_played: None,
        playtime_seconds: 0,
        java: JavaSettings::default(),
        window: WindowSettings::default(),
        backups: BackupSettings::default(),
        dev_console: false,
        imported_from: None,
        extra: Default::default(),
    }
}

/// Hand-made instance in `instances/<carpeta>`. `false` if there is already a folder with
/// that name (on a disk that does not distinguish case, that of another variant).
fn a_mano(core: &Core, carpeta: &str) -> bool {
    let dir = core.paths().instances_dir().join(carpeta);
    if dir.exists() {
        return false;
    }
    std::fs::create_dir_all(dir.join("game")).unwrap();
    let json = serde_json::to_vec(&instancia(carpeta)).unwrap();
    std::fs::write(dir.join("instance.json"), json).unwrap();
    true
}

/// `s` with uppercase in the letters that `mascara` marks.
fn con_mascara(s: &str, mascara: &[bool]) -> String {
    s.chars()
        .zip(mascara.iter().chain(std::iter::repeat(&false)))
        .flat_map(|(c, &m)| {
            let c: Vec<char> = if m {
                c.to_uppercase().collect()
            } else {
                vec![c]
            };
            c
        })
        .collect()
}

/// An id that is going to be created (`base`, a slug) and the folder already on disk.
#[derive(Debug, Clone)]
struct Par {
    base: String,
    existente: String,
    /// `true`: they differ only in case; `false`: also in something else.
    solo_mayusculas: bool,
}

fn par() -> impl Strategy<Value = Par> {
    (
        "[a-z][a-z0-9]{0,7}(-[a-z0-9]{1,3})?",
        prop::collection::vec(any::<bool>(), 12),
        any::<bool>(),
        "[a-z0-9]{1,2}",
    )
        .prop_map(|(base, mascara, solo, extra)| {
            let mut existente = con_mascara(&base, &mascara);
            if solo && existente == base {
                // At least one capital (the first is always a letter).
                existente = con_mascara(&base, &[true]);
            }
            if !solo {
                existente.push_str(&extra);
            }
            Par {
                base,
                existente,
                solo_mayusculas: solo,
            }
        })
}

/// Result of creating or importing `p.base` with `p.existente` on disk: if they differ only
/// in case, the own error with both ids; if not, the requested id. And two ids like that
/// never remain in the list.
async fn comprobar(core: &Core, p: &Par, r: Result<String>) -> Result<(), TestCaseError> {
    if p.solo_mayusculas {
        match r {
            Err(Error::InstanceIdCaseConflict { id, existing }) => {
                prop_assert_eq!(&id, &p.base);
                prop_assert_eq!(&existing, &p.existente);
            }
            otro => prop_assert!(false, "se esperaba instance_id_case_conflict: {:?}", otro),
        }
    } else {
        prop_assert_eq!(
            r.map_err(|e| TestCaseError::fail(e.to_string()))?,
            p.base.clone()
        );
    }
    let lista = core.list_instances().await.unwrap();
    prop_assert_eq!(case_conflicts(&lista), Vec::<Vec<String>>::new());
    Ok(())
}

proptest! {
    #![proptest_config(config(32))]

    /// Create (CLI, MCP and UI call `create_instance`), import (the plan of Prism, Roxy and
    /// `.minecraft` is `alloc_id` and all place with `place_imported`) and recover from the trash
    /// with a folder on disk that differs only in case: create and import fail with
    /// `instance_id_case_conflict`; recover takes the next free id so as not to leave the
    /// instance trapped in the trash. There is no rename or duplicate: `update_instance` does
    /// not change the id (`actualizar_ignora_el_id_que_pone_el_cierre`). With ids that differ
    /// in something else, they coexist.
    #[test]
    fn crear_importar_y_recuperar_no_dejan_ids_que_solo_cambian_en_mayusculas(p in par()) {
        run(async {
            // Create, with the name in uppercase (the id is its slug).
            let tmp = tempfile::tempdir().unwrap();
            let core = abrir(tmp.path()).await;
            prop_assert!(a_mano(&core, &p.existente));
            let r = core
                .create_instance(NewInstance { name: p.base.to_uppercase(), game: juego() })
                .await;
            comprobar(&core, &p, r.map(|i| i.id)).await?;

            // Import: the plan and, separately, the placement (in case the folder appears later).
            let tmp = tempfile::tempdir().unwrap();
            let core = abrir(tmp.path()).await;
            prop_assert!(a_mano(&core, &p.existente));
            let plan = alloc_id(core.paths(), &p.base, &mut HashSet::new());
            comprobar(&core, &p, plan).await?;
            let staged = core.import_staging_dir().await.unwrap();
            let r = core.place_imported(&staged, &p.base, &p.base, instancia("")).await;
            comprobar(&core, &p, r.map(|i| i.id)).await?;

            // Recover: deleted before the other folder appeared.
            let tmp = tempfile::tempdir().unwrap();
            let core = abrir(tmp.path()).await;
            let i = core
                .create_instance(NewInstance { name: p.base.clone(), game: juego() })
                .await
                .unwrap();
            prop_assert_eq!(&i.id, &p.base);
            let t = core.delete_instance(&i.id).await.unwrap();
            prop_assert!(a_mano(&core, &p.existente));
            let r = core.restore_instance(&t.trash_id).await.unwrap();
            let esperado = if p.solo_mayusculas { format!("{}-2", p.base) } else { p.base.clone() };
            prop_assert_eq!(r.id, esperado);
            let lista = core.list_instances().await.unwrap();
            prop_assert_eq!(case_conflicts(&lista), Vec::<Vec<String>>::new());
            Ok(())
        })?;
    }

    /// With folders on disk that differ only in case (also outside ASCII: `ñ`/`Ñ`, `ω`/`Ω`, and
    /// the sigma: `σ`, `ς` and `Σ`), `list_instances` does not fail, lists them all and
    /// `case_conflicts` gives exactly those groups, with a warning that names each id. On a disk
    /// that does not distinguish case the variants cannot be created and there are no groups.
    #[test]
    fn listar_avisa_de_ids_que_solo_cambian_en_mayusculas(
        bases in prop::collection::btree_set("[a-zñéøωжσς]{1,5}", 1..4),
        variantes in prop::collection::vec(
            (any::<prop::sample::Index>(), prop::collection::vec(any::<bool>(), 5)),
            0..6,
        ),
    ) {
        run(async {
            let tmp = tempfile::tempdir().unwrap();
            let core = abrir(tmp.path()).await;
            let bases: Vec<String> = bases.into_iter().collect();
            for b in &bases {
                a_mano(&core, b);
            }
            for (i, mascara) in &variantes {
                a_mano(&core, &con_mascara(i.get(&bases), mascara));
            }
            // What really remained on disk, grouped by its uppercase letter by letter (in this
            // alphabet each letter gives only one; `σ` and `ς` give `Σ`). Not `str::to_lowercase`:
            // with the sigma it depends on the position (`Σα` gives `σα`, not `ςα`).
            let mut en_disco: Vec<String> = std::fs::read_dir(core.paths().instances_dir())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            en_disco.sort();
            let mut grupos: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for n in &en_disco {
                let clave: String = n.chars().flat_map(char::to_uppercase).collect();
                grupos.entry(clave).or_default().push(n.clone());
            }
            let esperados: Vec<Vec<String>> =
                grupos.into_values().filter(|g| g.len() > 1).collect();

            let lista = core.list_instances().await.unwrap();
            let mut ids: Vec<String> = lista.iter().map(|i| i.id.clone()).collect();
            ids.sort();
            prop_assert_eq!(&ids, &en_disco);
            let avisos = case_conflicts(&lista);
            prop_assert_eq!(&avisos, &esperados);
            for g in &avisos {
                let aviso = case_conflict_warning(g);
                prop_assert!(g.iter().all(|id| aviso.contains(id.as_str())), "{}", aviso);
            }
            Ok(())
        })?;
    }
}

/// A fixed case from the table: `Survival` made by hand and "Survival" is created.
#[tokio::test]
async fn crear_survival_con_survival_en_mayusculas_da_el_error_propio() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    assert!(a_mano(&core, "Survival"));
    let e = core
        .create_instance(NewInstance {
            name: "Survival".into(),
            game: juego(),
        })
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "instance_id_case_conflict");
    assert!(e.to_string().contains("Survival"), "{e}");
    assert!(e.to_string().contains("survival"), "{e}");
    // `unique_instance_id` follows the same rule: it does not give an id that create would
    // reject.
    let e = core.unique_instance_id("Survival").await.unwrap_err();
    assert_eq!(e.kind(), "instance_id_case_conflict");
    assert_eq!(
        core.unique_instance_id("Survival 2").await.unwrap(),
        "survival-2"
    );
    // And with another name it can.
    let otra = core
        .create_instance(NewInstance {
            name: "Survival 2".into(),
            game: juego(),
        })
        .await
        .unwrap();
    assert_eq!(otra.id, "survival-2");
}

/// The final sigma: `ας` and `ΑΣ` differ only in case (`ς` and `σ` are the same letter).
/// With `ΑΣ` in the trash and a hand-made `ας`, recovering takes `ΑΣ-2`.
#[tokio::test]
async fn la_sigma_final_choca_con_la_mayuscula() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    assert!(a_mano(&core, "ΑΣ"));
    let t = core.delete_instance("ΑΣ").await.unwrap();
    assert!(a_mano(&core, "ας"));
    let r = core.restore_instance(&t.trash_id).await.unwrap();
    assert_eq!(r.id, "ΑΣ-2");
    let lista = core.list_instances().await.unwrap();
    assert_eq!(case_conflicts(&lista), Vec::<Vec<String>>::new());
    // And if both are on disk, a warning is given.
    assert_eq!(
        case_conflicts(&[
            instancia("ας"),
            instancia("ΑΣ"),
            instancia("σα"),
            instancia("ςα")
        ]),
        [
            vec!["ΑΣ".to_owned(), "ας".to_owned()],
            vec!["ςα".to_owned(), "σα".to_owned()]
        ]
    );
}

/// A numbered one that collides in case counts as taken in the plan and when placing: with
/// Shard's `mundo` and a hand-made `MUNDO-2`, an import of "Mundo" goes to `mundo-3`.
#[tokio::test]
async fn un_numerado_que_choca_en_mayusculas_esta_ocupado() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let mundo = core
        .create_instance(NewInstance {
            name: "Mundo".into(),
            game: juego(),
        })
        .await
        .unwrap();
    assert_eq!(mundo.id, "mundo");
    assert!(a_mano(&core, "MUNDO-2"));

    // The plan (Prism, Roxy and `.minecraft`).
    let plan = alloc_id(core.paths(), "Mundo", &mut HashSet::new()).unwrap();
    assert_eq!(plan, "mundo-3");

    // The placement, with a plan that still gave `mundo-2` (the folder appeared later).
    let staged = core.import_staging_dir().await.unwrap();
    let i = core
        .place_imported(&staged, "mundo-2", "mundo", instancia(""))
        .await
        .unwrap();
    assert_eq!(i.id, "mundo-3");
    let lista = core.list_instances().await.unwrap();
    assert_eq!(case_conflicts(&lista), Vec::<Vec<String>>::new());
    let mut ids: Vec<String> = lista.into_iter().map(|i| i.id).collect();
    ids.sort();
    assert_eq!(ids, ["MUNDO-2", "mundo", "mundo-3"]);
}

/// The id that `get_instance` (and `find_instance`) gives is always the name of an
/// `instances` folder, even if the system opens the folder under another name: on Windows
/// `mundo.` and `mundo ` open `mundo`; on macOS an NFC accent opens the NFD folder.
#[tokio::test]
async fn el_id_es_siempre_el_nombre_de_una_carpeta() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    assert!(a_mano(&core, "mundo"));
    assert!(a_mano(&core, "cafe\u{301}"));
    let carpetas: Vec<String> = std::fs::read_dir(core.paths().instances_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    for q in [
        "mundo",
        "MUNDO",
        "mundo.",
        "mundo ",
        "caf\u{e9}",
        "cafe\u{301}",
    ] {
        if let Ok(i) = core.get_instance(q).await {
            assert!(carpetas.contains(&i.id), "{q:?} -> {:?}", i.id);
        }
        if let Ok(i) = core.find_instance(q).await {
            assert!(carpetas.contains(&i.id), "{q:?} -> {:?}", i.id);
        }
    }
    assert_eq!(core.get_instance("mundo").await.unwrap().id, "mundo");
}

/// On Windows, Win32 strips the trailing dot: `mundo.` opens `mundo`, but it is not its id.
#[cfg(windows)]
#[tokio::test]
async fn en_windows_un_punto_final_no_es_otro_id() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    assert!(a_mano(&core, "mundo"));
    for q in ["mundo.", "mundo "] {
        let e = core.get_instance(q).await.unwrap_err();
        assert_eq!(e.kind(), "instance_not_found", "{q:?}");
        assert!(core.delete_instance(q).await.is_err(), "{q:?}");
    }
    assert_eq!(core.list_instances().await.unwrap().len(), 1);
}

/// Recovering `SURVIVAL` from the trash and creating "Survival" at the same time, on
/// different threads: one of the two wins and the other sees its folder (create gives the
/// error, recover takes `SURVIVAL-2`). `SURVIVAL` and `survival` never remain together.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recuperar_y_crear_a_la_vez_no_dejan_dos_variantes() {
    for _ in 0..40 {
        let tmp = tempfile::tempdir().unwrap();
        let core = abrir(tmp.path()).await;
        assert!(a_mano(&core, "SURVIVAL"));
        let t = core.delete_instance("SURVIVAL").await.unwrap();
        let (r, c) = tokio::join!(
            core.restore_instance(&t.trash_id),
            core.create_instance(NewInstance {
                name: "Survival".into(),
                game: juego(),
            }),
        );
        let r = r.unwrap();
        if let Err(e) = &c {
            assert_eq!(e.kind(), "instance_id_case_conflict", "{e}");
        }
        let lista = core.list_instances().await.unwrap();
        assert_eq!(
            case_conflicts(&lista),
            Vec::<Vec<String>>::new(),
            "recuperada {:?}, creada {:?}",
            r.id,
            c.map(|i| i.id)
        );
    }
}
