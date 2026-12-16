//! Ids que solo se diferencian en las mayúsculas (decisión de Sebas, 15-dic): el id es el
//! nombre de la carpeta, pero crear, importar y recuperar no dejan dos que en Windows y
//! macOS serían la misma carpeta. Si ya están en disco (copiadas a mano en Linux),
//! `list_instances` las lista sin fallar y `case_conflicts` da el aviso.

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

/// Instancia hecha a mano en `instances/<carpeta>`. `false` si ya hay una carpeta con ese
/// nombre (en un disco que no distingue mayúsculas, la de otra variante).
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

/// `s` con mayúsculas en las letras que marca `mascara`.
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

/// Un id que se va a crear (`base`, un slug) y la carpeta que ya está en disco.
#[derive(Debug, Clone)]
struct Par {
    base: String,
    existente: String,
    /// `true`: solo se diferencian en mayúsculas; `false`: también en otra cosa.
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
                // Al menos una mayúscula (la primera es siempre una letra).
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

/// Resultado de crear o importar `p.base` con `p.existente` en disco: si solo se diferencian
/// en mayúsculas, el error propio con los dos ids; si no, el id pedido. Y nunca quedan en la
/// lista dos ids así.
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

    /// Crear (CLI, MCP y UI llaman a `create_instance`), importar (el plan de Prism, Roxy y
    /// .minecraft es `alloc_id` y todos colocan con `place_imported`) y recuperar de la
    /// papelera con una carpeta en disco que solo se diferencia en mayúsculas: crear e
    /// importar fallan con `instance_id_case_conflict`; recuperar toma el siguiente id libre
    /// para no dejar la instancia atrapada en la papelera. No hay renombrar ni duplicar:
    /// `update_instance` no cambia el id (`actualizar_ignora_el_id_que_pone_el_cierre`).
    /// Con ids que se diferencian en algo más, conviven.
    #[test]
    fn crear_importar_y_recuperar_no_dejan_ids_que_solo_cambian_en_mayusculas(p in par()) {
        run(async {
            // Crear, con el nombre en mayúsculas (el id es su slug).
            let tmp = tempfile::tempdir().unwrap();
            let core = abrir(tmp.path()).await;
            prop_assert!(a_mano(&core, &p.existente));
            let r = core
                .create_instance(NewInstance { name: p.base.to_uppercase(), game: juego() })
                .await;
            comprobar(&core, &p, r.map(|i| i.id)).await?;

            // Importar: el plan y, aparte, la colocación (por si la carpeta aparece después).
            let tmp = tempfile::tempdir().unwrap();
            let core = abrir(tmp.path()).await;
            prop_assert!(a_mano(&core, &p.existente));
            let plan = alloc_id(core.paths(), &p.base, &mut HashSet::new());
            comprobar(&core, &p, plan).await?;
            let staged = core.import_staging_dir().await.unwrap();
            let r = core.place_imported(&staged, &p.base, &p.base, instancia("")).await;
            comprobar(&core, &p, r.map(|i| i.id)).await?;

            // Recuperar: borrada antes de que apareciera la otra carpeta.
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

    /// Con carpetas en disco que solo se diferencian en mayúsculas (también fuera de ASCII:
    /// `ñ`/`Ñ`, `ω`/`Ω`, y la sigma: `σ`, `ς` y `Σ`), `list_instances` no falla, las lista todas y `case_conflicts` da
    /// justo esos grupos, con un aviso que nombra cada id. En un disco que no distingue
    /// mayúsculas las variantes no se pueden crear y no hay grupos.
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
            // Lo que de verdad quedó en disco, agrupado por su mayúscula letra a letra (en este
            // alfabeto cada letra da una sola; `σ` y `ς` dan `Σ`). No `str::to_lowercase`:
            // con la sigma depende de la posición (`Σα` da `σα`, no `ςα`).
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

/// Un caso fijo de la tabla: `Survival` hecho a mano y se crea «Survival».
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
    // `unique_instance_id` sigue la misma regla: no da un id que crear rechazaría.
    let e = core.unique_instance_id("Survival").await.unwrap_err();
    assert_eq!(e.kind(), "instance_id_case_conflict");
    assert_eq!(
        core.unique_instance_id("Survival 2").await.unwrap(),
        "survival-2"
    );
    // Y con otro nombre sí se puede.
    let otra = core
        .create_instance(NewInstance {
            name: "Survival 2".into(),
            game: juego(),
        })
        .await
        .unwrap();
    assert_eq!(otra.id, "survival-2");
}

/// La sigma final: `ας` y `ΑΣ` solo se diferencian en mayúsculas (`ς` y `σ` son la misma
/// letra). Con `ΑΣ` en la papelera y `ας` hecho a mano, recuperar toma `ΑΣ-2`.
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
    // Y si están las dos en disco, se avisa.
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

/// Un numerado que choca en mayúsculas cuenta como ocupado en el plan y al colocar: con
/// `mundo` de Shard y `MUNDO-2` hecho a mano, una importación de «Mundo» va a `mundo-3`.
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

    // El plan (Prism, Roxy y `.minecraft`).
    let plan = alloc_id(core.paths(), "Mundo", &mut HashSet::new()).unwrap();
    assert_eq!(plan, "mundo-3");

    // La colocación, con un plan que aún daba `mundo-2` (la carpeta apareció después).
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

/// El id que da `get_instance` (y `find_instance`) es siempre el nombre de una carpeta de
/// `instances`, aunque el sistema abra la carpeta con otro nombre: en Windows `mundo.` y
/// `mundo ` abren `mundo`; en macOS una tilde en NFC abre la carpeta en NFD.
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

/// En Windows, Win32 quita el punto final: `mundo.` abre `mundo`, pero no es su id.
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

/// Recuperar `SURVIVAL` de la papelera y crear «Survival» a la vez, en hilos distintos:
/// una de las dos gana y la otra ve su carpeta (crear da el error, recuperar toma
/// `SURVIVAL-2`). Nunca quedan `SURVIVAL` y `survival` a la vez.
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
