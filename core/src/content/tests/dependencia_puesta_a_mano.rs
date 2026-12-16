//! Instalar un mod con dependencias nunca deja dos jars del mismo mod en
//! `mods/`: una dependencia que el usuario puso a mano (sin entrada en
//! `content.json`) se reconoce por el id que declara su jar, no por el nombre
//! del archivo, y no se vuelve a bajar con otro nombre.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::doctor::metadata::{JarMeta, read_jar};
use crate::proptest_util::config;

const DEPENDENCIA: &str = "FA";
const ID_DEPENDENCIA: &str = "fabric-api";
const ARCHIVO_DEPENDENCIA: &str = "fabric-api-0.105.0.jar";
const VERSION_DEPENDENCIA: &str = "0.105.0";

/// Lo que el mod pide de la dependencia, y si una versión (de las tres que
/// se usan) lo cumple.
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

/// Mods de cada jar de `mods/`: (archivo, id) de los activos.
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

/// Un mod `M<i>` que pide la dependencia `FA` con la exigencia `i`, y `FA`
/// (Fabric API 0.105.0 con otro nombre de archivo que el puesto a mano).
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

/// Qué hay puesto a mano antes de instalar.
#[derive(Debug, Clone, Copy)]
enum APie {
    /// Fabric API activo.
    Activo,
    /// Fabric API desactivado (`.jar.disabled`): el juego no lo carga.
    Desactivado,
    /// Otro mod con el mismo nombre de archivo de Fabric API pero otro id.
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
    // El mod pide >=0.105.0 y a mano hay la 0.100.0: se conserva lo de siempre.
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

/// Sea cual sea el nombre, la versión, si está activo y lo que pide el mod:
/// tras instalar no hay dos jars activos del mismo mod salvo que la copia
/// puesta a mano no cumpla lo que pide el mod (entonces se instala la
/// dependencia, como siempre); y lo omitido no queda en disco ni en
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

// ---- El plan puro: qué copia puesta a mano sirve ----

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

/// Con ids tomados de un grupo pequeño, versiones y reglas cualquiera: si
/// alguna copia presente tiene el id de un mod de la dependencia y ninguna
/// regla de los mods bajados la rechaza, la dependencia se omite (y la copia
/// devuelta tiene ese id y las cumple); si no, no se omite.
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
