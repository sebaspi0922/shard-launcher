//! Properties of the candidate check and the candidate cache.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use sha1::Digest;

use super::*;
use crate::doctor::metadata::{MetaFormat, Rule};
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::{Core, Options};

// --- B046: the key of a critical problem includes the affected mod -----------------------

fn loader() -> impl Strategy<Value = LoaderKind> {
    prop::sample::select(vec![
        LoaderKind::Fabric,
        LoaderKind::Quilt,
        LoaderKind::Forge,
        LoaderKind::NeoForge,
    ])
}

/// The id with which each loader presents itself as a dependency.
fn id_del_loader(l: LoaderKind) -> &'static str {
    match l {
        LoaderKind::Fabric => "fabricloader",
        LoaderKind::Quilt => "quilt_loader",
        LoaderKind::Forge => "forge",
        _ => "neoforge",
    }
}

/// A platform dependency that is met (`*`) or not (a range that includes nothing
/// similar to the test versions).
fn regla(id: &str, rota: bool, maven: bool) -> Rule {
    let versions = match (rota, maven) {
        (false, _) => Vec::new(),
        (true, false) => vec!["1.0".to_owned()],
        (true, true) => vec!["[1.0,1.1)".to_owned()],
    };
    Rule {
        id: id.to_owned(),
        versions,
        maven,
    }
}

fn mod_con_plataforma(n: usize, l: LoaderKind, mc_roto: bool, loader_roto: bool) -> JarMeta {
    let maven = matches!(l, LoaderKind::Forge | LoaderKind::NeoForge);
    let format = match l {
        LoaderKind::Quilt => MetaFormat::Quilt,
        LoaderKind::Forge => MetaFormat::Forge,
        LoaderKind::NeoForge => MetaFormat::NeoForge,
        _ => MetaFormat::Fabric,
    };
    let id = format!("mod{n}");
    JarMeta::Mods {
        mods: vec![ModMeta {
            file: format!("{id}-1.0.jar"),
            enabled: true,
            format,
            id,
            version: "1.0".into(),
            name: None,
            provides: Vec::new(),
            depends: vec![
                regla("minecraft", mc_roto, maven),
                regla(id_del_loader(l), loader_roto, maven),
            ],
            breaks: Vec::new(),
            conflicts: Vec::new(),
        }],
        packages: Vec::new(),
        forge_era: Default::default(),
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Two mods with the same platform problem are two different problems: the key
    /// separates them (one per mod and broken dependency), and a newly broken mod never
    /// "fits" in what was already broken.
    #[test]
    fn el_problema_de_plataforma_se_cuenta_por_mod(
        l in loader(),
        mc in prop::sample::select(vec!["1.20.4", "1.21.4", "26.3"]),
        mods in prop::collection::vec((any::<bool>(), any::<bool>()), 1..8),
        nuevo in (any::<bool>(), any::<bool>()),
    ) {
        prop_assume!(nuevo.0 || nuevo.1);
        let t = Target { mc, loader: l, loader_version: Some("0.16.0") };
        let jars: Vec<JarMeta> = mods
            .iter()
            .enumerate()
            .map(|(n, (m, lo))| mod_con_plataforma(n, l, *m, *lo))
            .collect();
        let base = critical_keys(&jars, &t);
        let rotas = mods.iter().map(|(m, lo)| usize::from(*m) + usize::from(*lo)).sum::<usize>();
        prop_assert_eq!(base.len(), rotas, "{:?}", base);

        let mut con_nuevo = jars;
        con_nuevo.push(mod_con_plataforma(mods.len(), l, nuevo.0, nuevo.1));
        let despues = critical_keys(&con_nuevo, &t);
        prop_assert!(!despues.is_subset(&base), "{:?} cabe en {:?}", despues, base);
    }
}

// --- B051: la poda de candidatas ---------------------------------------------------------

/// The candidates' deadline, written here (24 h) and not read from `CANDIDATE_TTL`: so
/// changing the deadline in the code makes the test fail.
const TTL_S: i64 = 24 * 3600;

/// Age of the candidate in seconds (negative: with a date in the future). The TTL edges
/// are tested with a margin so that the clock does not cross them during the test.
fn edad() -> impl Strategy<Value = i64> {
    let ttl = TTL_S;
    prop_oneof![
        -3600i64..0,
        0i64..ttl - 60,
        Just(ttl - 60),
        Just(ttl + 60),
        ttl + 60..10 * 24 * 3600,
    ]
}

fn con_edad(path: &std::path::Path, edad: i64) {
    poner_fecha(path, edad).unwrap();
}

/// Changes the date of a file or a folder. On Windows a folder cannot be opened with
/// `File::open`: there it fails and the folder keeps the current date.
fn poner_fecha(path: &std::path::Path, edad: i64) -> std::io::Result<()> {
    let ahora = SystemTime::now();
    let t = if edad >= 0 {
        ahora - Duration::from_secs(edad as u64)
    } else {
        ahora + Duration::from_secs(edad.unsigned_abs())
    };
    if path.is_dir() {
        std::fs::File::open(path)?.set_modified(t)
    } else {
        std::fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(t)
    }
}

fn listar(dir: &std::path::Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// A minimal `fabric.mod.json` in a zip, the jar of the dependency that gets downloaded.
fn jar_de(id: &str) -> Vec<u8> {
    crate::doctor::metadata::tests::fabric_jar(serde_json::json!({
        "schemaVersion": 1, "id": id, "version": "1.0.0"
    }))
}

#[test]
fn resolver_un_arreglo_borra_solo_las_candidatas_pasadas_de_ttl() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let jar = jar_de("libprueba");
    let jar_sha1 = hex::encode(sha1::Sha1::digest(&jar));
    let (server, content) = rt.block_on(async {
        // Mock Modrinth: one version of the dependency and its file.
        let server = wiremock::MockServer::start().await;
        let version = serde_json::json!({
            "id": "v1", "project_id": "PL", "name": "1.0.0", "version_number": "1.0.0",
            "game_versions": ["1.21.1"], "loaders": ["fabric"], "version_type": "release",
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{
                "hashes": {"sha1": jar_sha1, "sha512": "x"},
                "url": format!("{}/files/libprueba.jar", server.uri()),
                "filename": "libprueba.jar", "primary": true, "size": jar.len(),
            }],
            "dependencies": [],
        });
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v2/project/libprueba/version"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(vec![version]))
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/files/libprueba.jar"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(jar.clone()))
            .mount(&server)
            .await;
        let content = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap()
        .content()
        .with_endpoints(crate::content::ContentEndpoints {
            modrinth: format!("{}/v2", server.uri()),
            curseforge: format!("{}/cf/v1", server.uri()),
        })
        .with_extra_download_hosts(vec!["127.0.0.1".into()]);
        (server, content)
    });
    let inst = rt.block_on(async {
        let inst = content
            .core
            .create_instance(NewInstance {
                name: "Prueba".into(),
                game: GameVersion {
                    mc: "1.21.1".into(),
                    loader: LoaderKind::Fabric,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        let mods = content
            .core
            .instance_game_dir(&inst.id)
            .unwrap()
            .join("mods");
        std::fs::create_dir_all(mods).unwrap();
        inst
    });
    // Resolve installing a dependency: downloads its candidate and prunes the old ones.
    let resolver = || {
        let plan = rt
            .block_on(content.resolve_content_fix(
                &inst.id,
                &FixAction::InstallDependency {
                    mod_id: "libprueba".into(),
                },
            ))
            .unwrap();
        assert_eq!(plan.len(), 1, "{plan:?}");
        // The HTTP cache is saved in the background: without waiting for it, that write
        // recreates `cache/` while the next case deletes it.
        rt.block_on(content.core.http().esperar_escrituras());
    };
    let candidatas = content.candidates_dir();
    let descargada = format!("{jar_sha1}.jar");
    let ajeno = dir.path().join("cache").join("doctor-identity.json");
    let casos = (
        prop::collection::btree_map("[a-z0-9]{1,8}\\.(jar|tmp|bin)", edad(), 0..10),
        edad(),
    );
    TestRunner::new(config(64))
        .run(&casos, |(archivos, edad_ajeno)| {
            match std::fs::remove_dir_all(dir.path().join("cache")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{e}"),
                _ => {}
            }
            std::fs::create_dir_all(&candidatas).unwrap();
            for (nombre, e) in &archivos {
                let p = candidatas.join(nombre);
                std::fs::write(&p, b"x").unwrap();
                con_edad(&p, *e);
            }
            // A folder (it cannot be deleted with `remove_file`) and a file from the neighboring
            // cache, both very old: they are not touched.
            std::fs::create_dir(candidatas.join("subcarpeta")).unwrap();
            let _ = poner_fecha(&candidatas.join("subcarpeta"), 30 * 24 * 3600);
            std::fs::write(&ajeno, b"{}").unwrap();
            con_edad(&ajeno, edad_ajeno.abs() + 30 * 24 * 3600);

            let ttl = TTL_S;
            let mut esperadas: BTreeSet<String> = archivos
                .iter()
                .filter(|(_, e)| **e <= ttl)
                .map(|(n, _)| n.clone())
                .collect();
            esperadas.insert("subcarpeta".into());
            // The candidate that has just been downloaded is new: it stays.
            esperadas.insert(descargada.clone());

            resolver();
            prop_assert_eq!(listar(&candidatas), esperadas.clone());
            prop_assert!(ajeno.exists());
            // Idempotente.
            resolver();
            prop_assert_eq!(listar(&candidatas), esperadas);
            Ok(())
        })
        .unwrap();
    drop(server);
}
