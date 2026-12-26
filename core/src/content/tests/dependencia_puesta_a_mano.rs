//! Installing a mod with dependencies never leaves two jars of the same mod in
//! `mods/`: a dependency that the user placed by hand (with no entry in
//! `content.json`) is recognized by the id its jar declares, not by the file name,
//! and it is not downloaded again under another name.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::doctor::metadata::{JarMeta, read_jar};
use crate::proptest_util::config;

const DEPENDENCIA: &str = "FA";
const ID_DEPENDENCIA: &str = "fabric-api";
const ARCHIVO_DEPENDENCIA: &str = "fabric-api-0.105.0.jar";
const VERSION_DEPENDENCIA: &str = "0.105.0";

/// What the mod requires of the dependency, and whether a version (of the three
/// used) satisfies it.
const EXIGENCIAS: [&str; 4] = ["*", ">=0.105.0", "<0.105.0", ">=0.100.0"];
const VERSIONES: [&str; 3] = ["0.100.0", "0.110.0", "1.0.0"];

fn cumple(exigencia: &str, version: &str) -> bool {
    let n = |v: &str| -> Vec<u32> { v.split('.').map(|p| p.parse().unwrap()).collect() };
    match exigencia {
        "*" => true,
        e if e.starts_with(">=") => n(version) >= n(&e[2..]),
        e if e.starts_with('<') => n(version) < n(&e[1..]),
        e => panic!("exigencia desconocida: {e}"),
    }
}

/// Mods of each jar in `mods/`: (file, id) of the active ones.
fn ids_activos(mods: &std::path::Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(mods).unwrap().flatten() {
        let nombre = e.file_name().to_string_lossy().into_owned();
        if !nombre.to_lowercase().ends_with(".jar") {
            continue;
        }
        if let JarMeta::Mods { mods, .. } = read_jar(&e.path(), &nombre, true) {
            out.extend(mods.into_iter().map(|m| (nombre.clone(), m.id)));
        }
    }
    out.sort();
    out
}

/// A mod `M<i>` that requires the dependency `FA` with requirement `i`, and `FA`
/// (Fabric API 0.105.0 with a different file name than the one placed by hand).
async fn montar(env: &Env) {
    for (i, exigencia) in EXIGENCIAS.iter().enumerate() {
        let (id, archivo) = (format!("M{i}"), format!("m{i}.jar"));
        let jar = fabric_mod(
            &format!("mod-{i}"),
            "1.0.0",
            json!({"depends": {ID_DEPENDENCIA: exigencia}}),
        );
        mount_project(&env.server, &id, "mod").await;
        let version = format!("v-{id}");
        let mut v = Ver::new(&version, &id, &archivo, &jar);
        v.deps.push((DEPENDENCIA, "required"));
        mount_versions(&env.server, &id, vec![v.json(&env.server)]).await;
        mount_file(&env.server, &archivo, &jar).await;
    }
    let jar = fabric_mod(ID_DEPENDENCIA, VERSION_DEPENDENCIA, json!({}));
    mount_simple(&env.server, DEPENDENCIA, "mod", ARCHIVO_DEPENDENCIA, &jar).await;
}

/// What is placed by hand before installing.
#[derive(Debug, Clone, Copy)]
enum APie {
    /// Fabric API activo.
    Activo,
    /// Fabric API disabled (`.jar.disabled`): the game does not load it.
    Desactivado,
    /// Another mod with the same file name as Fabric API but a different id.
    OtroMod,
}

const NOMBRES: [&str; 4] = [
    "fabric-api-0.100.jar",
    "fapi.jar",
    "FabricAPI.JAR",
    "zz-lib.jar",
];

/// Prepara la instancia, instala `M<exigencia>` y devuelve (instancia, resultado).
async fn instalar(
    env: &Env,
    a_pie: APie,
    nombre: &str,
    version: &str,
    exigencia: usize,
) -> (Instance, InstallOutcome) {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let (id, version) = match a_pie {
        APie::OtroMod => ("otro-mod", "1.0.0"),
        _ => (ID_DEPENDENCIA, version),
    };
    let archivo = match a_pie {
        APie::Desactivado => format!("{nombre}.disabled"),
        _ => nombre.to_owned(),
    };
    std::fs::write(mods.join(archivo), fabric_mod(id, version, json!({}))).unwrap();
    let out = env
        .content
        .install(
            &inst.id,
            Source::Modrinth,
            &format!("M{exigencia}"),
            None,
            None,
        )
        .await
        .unwrap();
    (inst, out)
}

#[tokio::test]
async fn la_dependencia_puesta_a_mano_no_se_baja_con_otro_nombre() {
    let env = env().await;
    montar(&env).await;
    let (inst, out) = instalar(&env, APie::Activo, "fabric-api-0.100.jar", "0.110.0", 0).await;
    let mods = game_dir(&env, &inst).join("mods");

    let copias: Vec<_> = ids_activos(&mods)
        .into_iter()
        .filter(|(_, id)| id == ID_DEPENDENCIA)
        .collect();
    assert_eq!(copias.len(), 1, "dos jars de {ID_DEPENDENCIA}: {copias:?}");
    assert!(!mods.join(ARCHIVO_DEPENDENCIA).exists());
    let hechos: Vec<_> = out.installed.iter().map(|i| i.file.as_str()).collect();
    assert_eq!(hechos, ["m0.jar"]);
    assert_eq!(out.skipped.len(), 1);
    assert_eq!(out.skipped[0].project_id, DEPENDENCIA);
    assert!(
        out.skipped[0].reason.contains("fabric-api-0.100.jar"),
        "{}",
        out.skipped[0].reason
    );
    let index = index_of(&env, &inst).await;
    assert!(index.find("mod", ARCHIVO_DEPENDENCIA).is_none());
    assert_eq!(index.files.len(), 1);
}

#[tokio::test]
async fn si_la_version_puesta_a_mano_no_sirve_se_instala_la_dependencia() {
    let env = env().await;
    montar(&env).await;
    // The mod requires >=0.105.0 and by hand there is 0.100.0: the usual behavior is kept.
    let (inst, out) = instalar(&env, APie::Activo, "fabric-api-0.100.jar", "0.100.0", 1).await;
    let mods = game_dir(&env, &inst).join("mods");

    assert!(mods.join(ARCHIVO_DEPENDENCIA).is_file());
    assert!(out.skipped.is_empty());
    assert!(
        index_of(&env, &inst)
            .await
            .find("mod", ARCHIVO_DEPENDENCIA)
            .is_some()
    );
}

/// Whatever the name, the version, whether it is active and what the mod requires:
/// after installing there are no two active jars of the same mod, unless the copy
/// placed by hand does not meet what the mod requires (then the dependency is
/// installed, as usual); and what is omitted is left neither on disk nor in
/// `content.json`.
#[test]
fn instalar_no_deja_dos_jars_del_mismo_mod_si_la_puesta_a_mano_sirve() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let env = rt.block_on(async {
        let env = env().await;
        montar(&env).await;
        env
    });
    let estrategia = (
        prop_oneof![
            Just(APie::Activo),
            Just(APie::Desactivado),
            Just(APie::OtroMod)
        ],
        0..NOMBRES.len(),
        0..VERSIONES.len(),
        0..EXIGENCIAS.len(),
    );
    TestRunner::new(config(24))
        .run(&estrategia, |(a_pie, n, v, e)| {
            let (inst, out) = rt.block_on(instalar(&env, a_pie, NOMBRES[n], VERSIONES[v], e));
            let mods = game_dir(&env, &inst).join("mods");
            let sirve = matches!(a_pie, APie::Activo) && cumple(EXIGENCIAS[e], VERSIONES[v]);
            let copias = ids_activos(&mods)
                .into_iter()
                .filter(|(_, id)| id == ID_DEPENDENCIA)
                .count();
            let en_indice = rt
                .block_on(index_of(&env, &inst))
                .find("mod", ARCHIVO_DEPENDENCIA)
                .is_some();
            if sirve {
                prop_assert_eq!(copias, 1, "{:?} {} {}", a_pie, NOMBRES[n], VERSIONES[v]);
                prop_assert!(!mods.join(ARCHIVO_DEPENDENCIA).exists());
                prop_assert!(!en_indice);
                prop_assert!(out.skipped.iter().any(|s| s.project_id == DEPENDENCIA));
                prop_assert!(out.installed.iter().all(|i| !i.dependency));
            } else {
                prop_assert!(mods.join(ARCHIVO_DEPENDENCIA).is_file());
                prop_assert!(en_indice);
                prop_assert!(out.installed.iter().any(|i| i.dependency));
            }
            Ok(())
        })
        .unwrap();
}

// ---- The pure plan: which hand-placed copy is good enough ----

use super::super::dependencia_puesta::copia_puesta;
use crate::doctor::metadata::{MetaFormat, ModMeta, Rule};

fn mod_meta(file: &str, id: &str, version: &str, depends: Vec<Rule>) -> ModMeta {
    ModMeta {
        file: file.into(),
        enabled: true,
        format: MetaFormat::Fabric,
        id: id.into(),
        version: version.into(),
        name: None,
        provides: Vec::new(),
        depends,
        breaks: Vec::new(),
        conflicts: Vec::new(),
        nested: Vec::new(),
    }
}

fn regla(id: &str, exigencia: &str) -> Rule {
    Rule {
        id: id.into(),
        versions: if exigencia == "*" {
            Vec::new()
        } else {
            vec![exigencia.into()]
        },
        maven: false,
    }
}

/// With ids taken from a small group, and arbitrary versions and rules: if some
/// present copy has the id of a mod of the dependency and none of the rules of the
/// downloaded mods rejects it, the dependency is omitted (and the returned copy has
/// that id and meets them); otherwise, it is not omitted.
#[test]
fn una_copia_con_el_mismo_id_que_sirve_siempre_omite_la_dependencia() {
    let ids = prop::sample::select(&["a", "b", "c"][..]);
    let version = prop::sample::select(&["0.100.0", "0.110.0", "1.0.0"][..]);
    let exigencia = prop::sample::select(&EXIGENCIAS[..]);
    let presente = (ids.clone(), version.clone());
    let estrategia = (
        prop::collection::vec(ids.clone(), 1..3),
        prop::collection::vec(presente, 0..5),
        prop::collection::vec((ids, exigencia), 0..4),
    );
    TestRunner::new(config(256))
        .run(&estrategia, |(nuevo, presentes, reglas)| {
            let nuevo: Vec<ModMeta> = nuevo
                .iter()
                .map(|id| mod_meta("dep.jar", id, VERSION_DEPENDENCIA, vec![]))
                .collect();
            let presentes: Vec<ModMeta> = presentes
                .iter()
                .enumerate()
                .map(|(i, (id, v))| mod_meta(&format!("p{i}.jar"), id, v, vec![]))
                .collect();
            let pedido = mod_meta(
                "m.jar",
                "m",
                "1.0.0",
                reglas.iter().map(|(id, e)| regla(id, e)).collect(),
            );
            let bajados: Vec<ModMeta> = nuevo.iter().cloned().chain([pedido]).collect();
            let sirve = |p: &ModMeta| {
                nuevo.iter().any(|n| n.id == p.id)
                    && reglas
                        .iter()
                        .filter(|(id, _)| *id == p.id)
                        .all(|(_, e)| cumple(e, &p.version))
            };
            let esperado = presentes.iter().any(sirve);
            match copia_puesta(&nuevo, &presentes, &bajados) {
                Some(p) => {
                    prop_assert!(esperado);
                    prop_assert!(sirve(p), "devuelve una copia que no sirve: {:?}", p);
                }
                None => prop_assert!(!esperado, "había una copia que sirve"),
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn un_jar_sin_mods_o_sin_copias_no_omite_nada() {
    let dep = mod_meta("dep.jar", "a", "1.0.0", vec![]);
    assert!(copia_puesta(&[], std::slice::from_ref(&dep), &[]).is_none());
    assert!(copia_puesta(&[dep], &[], &[]).is_none());
}

/// Kotlin for Forge is a library jar: its mod is among what it provides, and an old copy is
/// not good for who asks for a newer one.
#[test]
fn the_version_of_a_provided_mod_also_decides() {
    let library = |file: &str, version: &str| ModMeta {
        format: MetaFormat::Forge,
        provides: vec![("kotlinforforge".into(), version.into())],
        ..mod_meta(file, "thedarkcolour.kotlinforforge", version, vec![])
    };
    let nuevo = [library("kff-4.12.0-all.jar", "4.12.0")];
    let presentes = [library("kff-4.9.0-all.jar", "4.9.0")];
    let pide = |exigencia| {
        [mod_meta(
            "m.jar",
            "m",
            "1.0",
            vec![regla("kotlinforforge", exigencia)],
        )]
    };
    assert!(copia_puesta(&nuevo, &presentes, &pide(">=4.0.0")).is_some());
    assert!(copia_puesta(&nuevo, &presentes, &pide(">=4.10.0")).is_none());
}

/// An ordinary mod with an old library inside is still good: another jar, or the loader, can
/// bring the new one, and the copy that is not going to be installed asks for nothing.
#[test]
fn an_old_nested_library_does_not_reject_a_good_copy() {
    let dep = |file: &str, version: &str, nested: &str, depends| ModMeta {
        provides: vec![("nested".into(), nested.into())],
        ..mod_meta(file, "dep", version, depends)
    };
    let nuevo = [dep(
        "dep-2.jar",
        "2.0",
        "2.0",
        vec![regla("nested", ">=2.0")],
    )];
    let presentes = [dep("mine.jar", "1.0", "1.0", vec![])];
    let pide = |nested: &str| ModMeta {
        provides: vec![("nested".into(), nested.into())],
        ..mod_meta(
            "m.jar",
            "m",
            "1.0",
            vec![regla("dep", ">=1.0"), regla("nested", ">=2.0")],
        )
    };
    let solo_dep = mod_meta("m.jar", "m", "1.0", vec![regla("dep", ">=1.0")]);
    let sirve = |m: ModMeta| {
        let bajados: Vec<ModMeta> = nuevo.iter().cloned().chain([m]).collect();
        copia_puesta(&nuevo, &presentes, &bajados).is_some()
    };
    assert!(sirve(solo_dep));
    assert!(sirve(pide("2.1")));
    assert!(sirve(pide("1.5")));
}

/// Changing the version of a mod asks the same of a copy placed by hand as installing it: an old
/// library that the new version does not accept does not take the place of the good one.
#[tokio::test]
async fn changing_version_keeps_the_dependency_when_the_copy_by_hand_is_too_old() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let library = fabric_mod(ID_DEPENDENCIA, VERSION_DEPENDENCIA, json!({}));
    mount_simple(
        &env.server,
        DEPENDENCIA,
        "mod",
        ARCHIVO_DEPENDENCIA,
        &library,
    )
    .await;
    let old = fabric_mod(
        "mod-a",
        "1.0.0",
        json!({"depends": {ID_DEPENDENCIA: ">=0.100.0"}}),
    );
    let new = fabric_mod(
        "mod-a",
        "2.0.0",
        json!({"depends": {ID_DEPENDENCIA: ">=0.105.0"}}),
    );
    let mut v1 = Ver::new("v1", "A", "a-1.jar", &old);
    v1.deps = vec![(DEPENDENCIA, "required")];
    let mut v2 = Ver::new("v2", "A", "a-2.jar", &new);
    v2.deps = vec![(DEPENDENCIA, "required")];
    v2.number = "2.0.0";
    mount_project(&env.server, "A", "mod").await;
    mount_versions(&env.server, "A", vec![v1.json(&env.server)]).await;
    Mock::given(method("GET"))
        .and(path("/v2/version/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v2.json(&env.server)))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-1.jar", &old).await;
    mount_file(&env.server, "a-2.jar", &new).await;

    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("fabric-api-0.100.jar"),
        fabric_mod(ID_DEPENDENCIA, "0.100.0", json!({})),
    )
    .unwrap();
    // The copy by hand is good for version 1: it is not installed again.
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert!(!mods.join(ARCHIVO_DEPENDENCIA).exists());

    let (done, added) = env
        .content
        .change_version(&inst.id, "a-1.jar", "v2")
        .await
        .unwrap();
    assert_eq!(done.file, "a-2.jar");
    let added: Vec<_> = added.iter().map(|i| i.project_id.as_str()).collect();
    assert_eq!(added, [DEPENDENCIA], "in mods/: {:?}", ids_activos(&mods));
    assert!(mods.join(ARCHIVO_DEPENDENCIA).is_file());
}

/// A library of the previous loader is not a copy: the game does not load it, so the one that was
/// just downloaded stays.
#[tokio::test]
async fn a_library_for_another_loader_does_not_replace_the_dependency() {
    let env = env().await;
    let inst = instance(&env, "1.20.1", LoaderKind::Forge).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let forge = crate::doctor::metadata::tests::jar(&[(
        "META-INF/mods.toml",
        b"modLoader=\"javafml\"\nloaderVersion=\"[46,)\"\nlicense=\"LGPL-3\"\n[[mods]]\nmodId=\"architectury\"\nversion=\"9.2.14\"\n",
    )]);
    std::fs::write(mods.join("architectury-9.2.14-forge.jar"), forge).unwrap();
    // "Change version" to Fabric: the mods stay.
    env.core
        .update_instance(&inst.id, |i| {
            i.game.loader = LoaderKind::Fabric;
            i.game.loader_version = Some("0.16.10".into());
        })
        .await
        .unwrap();

    let good = "architectury-9.2.14-fabric.jar";
    let library = fabric_mod("architectury", "9.2.14", json!({}));
    let asked = fabric_mod(
        "mod-a",
        "1.0.0",
        json!({"depends": {"architectury": ">=9.0.0"}}),
    );
    let mut a = Ver::new("v-A", "A", "a.jar", &asked);
    a.game = "1.20.1";
    a.deps = vec![("ARCH", "required")];
    let mut arch = Ver::new("v-ARCH", "ARCH", good, &library);
    arch.game = "1.20.1";
    for (v, file, data) in [(a, "a.jar", &asked), (arch, good, &library)] {
        mount_project(&env.server, v.project, "mod").await;
        mount_versions(&env.server, v.project, vec![v.json(&env.server)]).await;
        mount_file(&env.server, file, data).await;
    }

    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert!(
        mods.join(good).is_file(),
        "skipped: {:?}, in mods/: {:?}",
        out.skipped,
        ids_activos(&mods)
    );
}

/// Nor is one for the previous Minecraft, whatever the mod asks of its version.
#[tokio::test]
async fn a_library_for_another_minecraft_does_not_replace_the_dependency() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let library =
        |version, game| fabric_mod("lib", version, json!({"depends": {"minecraft": game}}));
    std::fs::write(mods.join("mine.jar"), library("1.0.0", "~1.20.1")).unwrap();
    let good = library("1.1.0", "~1.21.1");
    mount_simple(&env.server, "LIB", "mod", "lib-1.1.0.jar", &good).await;
    let asked = fabric_mod("mod-a", "1.0.0", json!({"depends": {"lib": "*"}}));
    let mut a = Ver::new("v-A", "A", "a.jar", &asked);
    a.deps = vec![("LIB", "required")];
    mount_project(&env.server, "A", "mod").await;
    mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
    mount_file(&env.server, "a.jar", &asked).await;

    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert!(mods.join("lib-1.1.0.jar").is_file(), "{out:?}");
}
