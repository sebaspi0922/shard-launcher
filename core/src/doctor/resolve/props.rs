//! Propiedades de la comprobación de candidatas y de la caché de candidatas.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::doctor::metadata::{MetaFormat, Rule};
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::{Core, Options};

// --- B046: la clave de un problema crítico incluye el mod afectado -----------------------

fn loader() -> impl Strategy<Value = LoaderKind> {
    prop::sample::select(vec![
        LoaderKind::Fabric,
        LoaderKind::Quilt,
        LoaderKind::Forge,
        LoaderKind::NeoForge,
    ])
}

/// El id con el que cada loader se presenta como dependencia.
fn id_del_loader(l: LoaderKind) -> &'static str {
    match l {
        LoaderKind::Fabric => "fabricloader",
        LoaderKind::Quilt => "quilt_loader",
        LoaderKind::Forge => "forge",
        _ => "neoforge",
    }
}

/// Una dependencia de la plataforma que se cumple (`*`) o que no (rango que no incluye nada
/// parecido a las versiones de la prueba).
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
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Dos mods con el mismo problema de plataforma son dos problemas distintos: la clave
    /// los separa (una por mod y dependencia rota), y un mod roto nuevo nunca «cabe» en lo
    /// que ya estaba roto.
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

/// Edad de la candidata en segundos (negativa: con fecha en el futuro). Los bordes del TTL
/// se prueban con un margen para que el reloj no los cruce durante el test.
fn edad() -> impl Strategy<Value = i64> {
    let ttl = CANDIDATE_TTL.as_secs() as i64;
    prop_oneof![
        -3600i64..0,
        0i64..ttl - 60,
        Just(ttl - 60),
        Just(ttl + 60),
        ttl + 60..10 * 24 * 3600,
    ]
}

fn con_edad(path: &std::path::Path, edad: i64) {
    let ahora = SystemTime::now();
    let t = if edad >= 0 {
        ahora - Duration::from_secs(edad as u64)
    } else {
        ahora + Duration::from_secs(edad.unsigned_abs())
    };
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

fn listar(dir: &std::path::Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn resolver_un_arreglo_borra_solo_las_candidatas_pasadas_de_ttl() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let content = rt.block_on(async {
        Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap()
        .content()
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
    // Resolver un arreglo (aunque no haga nada) poda las candidatas.
    let resolver = || {
        rt.block_on(content.resolve_content_fix(
            &inst.id,
            &FixAction::DisableMod {
                file_name: "x.jar".into(),
            },
        ))
        .unwrap();
    };
    let candidatas = content.candidates_dir();
    let ajeno = dir.path().join("cache").join("doctor-identity.json");
    let casos = (
        prop::collection::btree_map("[a-z0-9]{1,8}\\.(jar|tmp|bin)", edad(), 0..10),
        edad(),
    );
    TestRunner::new(config(64))
        .run(&casos, |(archivos, edad_ajeno)| {
            let _ = std::fs::remove_dir_all(dir.path().join("cache"));
            std::fs::create_dir_all(&candidatas).unwrap();
            for (nombre, e) in &archivos {
                let p = candidatas.join(nombre);
                std::fs::write(&p, b"x").unwrap();
                con_edad(&p, *e);
            }
            // Una carpeta (no se puede borrar con `remove_file`) y un archivo de la
            // caché vecina, los dos muy viejos: no se tocan.
            std::fs::create_dir(candidatas.join("subcarpeta")).unwrap();
            std::fs::write(&ajeno, b"{}").unwrap();
            con_edad(&ajeno, edad_ajeno.abs() + 30 * 24 * 3600);

            let ttl = CANDIDATE_TTL.as_secs() as i64;
            let mut esperadas: BTreeSet<String> = archivos
                .iter()
                .filter(|(_, e)| **e <= ttl)
                .map(|(n, _)| n.clone())
                .collect();
            esperadas.insert("subcarpeta".into());

            resolver();
            prop_assert_eq!(listar(&candidatas), esperadas.clone());
            prop_assert!(ajeno.exists());
            // Idempotente.
            resolver();
            prop_assert_eq!(listar(&candidatas), esperadas);
            Ok(())
        })
        .unwrap();
}
