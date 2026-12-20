//! An entry in `content.json` without its file on disk does not count as installed.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::proptest_util::config;

fn entrada(proyecto: &str, archivo: &str, datos: &[u8]) -> ContentFile {
    ContentFile {
        kind: "mod".into(),
        file: archivo.into(),
        enabled: true,
        source: "modrinth".into(),
        project_id: Some(proyecto.into()),
        project_name: Some(format!("Proyecto {proyecto}")),
        version_id: Some(format!("v-{proyecto}")),
        version_number: Some("1.0.0".into()),
        sha1: Some(sha1_hex(datos)),
        url: None,
        category: None,
    }
}

#[tokio::test]
async fn reinstala_lo_que_se_borro_a_mano() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "sodium", "mod", "sodium.jar", b"sodium").await;
    env.content
        .install(&inst.id, Source::Modrinth, "sodium", None, None)
        .await
        .unwrap();
    let jar = game_dir(&env, &inst).join("mods/sodium.jar");
    assert!(jar.exists());

    // The user deletes it without going through `content.json`.
    std::fs::remove_file(&jar).unwrap();
    let otra = env
        .content
        .install(&inst.id, Source::Modrinth, "sodium", None, None)
        .await
        .unwrap();

    assert!(otra.skipped.is_empty(), "{:?}", otra.skipped);
    assert_eq!(otra.installed.len(), 1);
    assert_eq!(std::fs::read(&jar).unwrap(), b"sodium");
    // The entry is replaced, not duplicated.
    let files = index_of(&env, &inst).await.files;
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].file, "sodium.jar");
}

/// A dependency (not requested by hand) follows the same rules: an orphan is
/// reinstalled and replaces its entry even if it has another name; a disabled one
/// counts as installed.
#[tokio::test]
async fn la_dependencia_huerfana_se_reinstala_y_la_desactivada_se_respeta() {
    for desactivada in [false, true] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        let mods = game_dir(&env, &inst).join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        let mut a = Ver::new("va", "a", "a.jar", b"a");
        a.deps = vec![("b", "required")];
        mount_project(&env.server, "a", "mod").await;
        mount_versions(&env.server, "a", vec![a.json(&env.server)]).await;
        mount_file(&env.server, "a.jar", b"a").await;
        mount_simple(&env.server, "b", "mod", "b-nuevo.jar", b"b").await;

        let archivo = if desactivada {
            "b-nuevo.jar"
        } else {
            "b-viejo.jar"
        };
        if desactivada {
            std::fs::write(mods.join("b-nuevo.jar.disabled"), b"b").unwrap();
        }
        let ruta = env
            .core
            .instance_dir(&inst.id)
            .unwrap()
            .join("content.json");
        let mut e = entrada("b", archivo, b"b");
        e.enabled = !desactivada;
        save_index(
            &ruta,
            &ContentIndex {
                schema: 1,
                files: vec![e],
            },
        )
        .await
        .unwrap();

        let r = env
            .content
            .install(&inst.id, Source::Modrinth, "a", None, None)
            .await
            .unwrap();

        let de_b = |i: &ContentIndex| -> Vec<(String, bool)> {
            i.files
                .iter()
                .filter(|f| f.project_id.as_deref() == Some("b"))
                .map(|f| (f.file.clone(), f.enabled))
                .collect()
        };
        let indice = load_index(&ruta).await.unwrap();
        assert_eq!(r.skipped.iter().any(|s| s.project_id == "b"), desactivada);
        assert!(mods.join("a.jar").exists());
        if desactivada {
            // It stays as it was: off, with no active file and with its entry.
            assert!(!mods.join("b-nuevo.jar").exists());
            assert!(mods.join("b-nuevo.jar.disabled").exists());
            assert_eq!(de_b(&indice), [("b-nuevo.jar".to_string(), false)]);
        } else {
            assert_eq!(std::fs::read(mods.join("b-nuevo.jar")).unwrap(), b"b");
            assert_eq!(de_b(&indice), [("b-nuevo.jar".to_string(), true)]);
        }
    }
}

#[tokio::test]
async fn listar_y_planificar_no_tocan_el_indice() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "sodium", "mod", "sodium.jar", b"sodium").await;
    let ruta = env
        .core
        .instance_dir(&inst.id)
        .unwrap()
        .join("content.json");
    save_index(
        &ruta,
        &ContentIndex {
            schema: 1,
            files: vec![entrada("sodium", "sodium.jar", b"sodium")],
        },
    )
    .await
    .unwrap();
    let antes = std::fs::read(&ruta).unwrap();

    assert!(env.content.list(&inst.id).await.unwrap().is_empty());
    // The plan counts the installation and does not write either.
    let plan = env
        .content
        .install_many(&inst.id, Source::Modrinth, &["sodium"], None, None, true)
        .await
        .unwrap();
    assert_eq!(plan.installed.len(), 1);
    assert!(plan.skipped.is_empty());

    assert_eq!(std::fs::read(&ruta).unwrap(), antes);
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Disco {
    Activo,
    Desactivado,
    Ausente,
}

fn disco() -> impl Strategy<Value = Disco> {
    prop_oneof![
        Just(Disco::Activo),
        Just(Disco::Desactivado),
        Just(Disco::Ausente)
    ]
}

/// For each requested project (with its entry in the index or without it, and its
/// file active, disabled or absent): the one that is not on disk is installed and
/// does not come out as "already installed"; the one that is there is skipped if the
/// index has it and stays as it was; in the end each project has a single entry.
/// The orphan entry may be named like the new version or differently
/// (`p{n}-viejo.jar`): in both cases the installation replaces it.
#[test]
fn el_indice_sin_archivo_no_impide_instalar() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let env = rt.block_on(async {
        let env = env().await;
        for n in 0..5 {
            let (p, f) = (format!("p{n}"), format!("p{n}.jar"));
            mount_simple(&env.server, &p, "mod", &f, p.as_bytes()).await;
        }
        env
    });
    TestRunner::new(config(32))
        .run(
            &prop::collection::vec((any::<bool>(), disco(), any::<bool>()), 1..=5),
            |modelo| {
                let inst = rt.block_on(instance(&env, "1.21.1", LoaderKind::Fabric));
                let mods = game_dir(&env, &inst).join("mods");
                std::fs::create_dir_all(&mods).unwrap();
                let mut files = Vec::new();
                for (n, (en_indice, estado, viejo)) in modelo.iter().enumerate() {
                    let (p, f) = (format!("p{n}"), format!("p{n}.jar"));
                    match estado {
                        Disco::Activo => std::fs::write(mods.join(&f), p.as_bytes()).unwrap(),
                        Disco::Desactivado => {
                            std::fs::write(mods.join(format!("{f}.disabled")), p.as_bytes())
                                .unwrap()
                        }
                        Disco::Ausente => {}
                    }
                    if *en_indice {
                        // An orphan may have a different name than the new version.
                        let viejo = *estado == Disco::Ausente && *viejo;
                        let nombre = if viejo { format!("p{n}-viejo.jar") } else { f };
                        files.push(entrada(&p, &nombre, p.as_bytes()));
                    }
                }
                let ruta = env
                    .core
                    .instance_dir(&inst.id)
                    .unwrap()
                    .join("content.json");
                rt.block_on(save_index(&ruta, &ContentIndex { schema: 1, files }))
                    .unwrap();

                let ids: Vec<String> = (0..modelo.len()).map(|n| format!("p{n}")).collect();
                let pedidos: Vec<&str> = ids.iter().map(String::as_str).collect();
                let r = rt
                    .block_on(env.content.install_many(
                        &inst.id,
                        Source::Modrinth,
                        &pedidos,
                        None,
                        None,
                        false,
                    ))
                    .unwrap();

                let indice = rt.block_on(load_index(&ruta)).unwrap();
                for (n, (en_indice, estado, _)) in modelo.iter().enumerate() {
                    let (p, f) = (format!("p{n}"), format!("p{n}.jar"));
                    let saltado = r.skipped.iter().any(|s| s.project_id == p);
                    let activo = mods.join(&f).exists();
                    let apagado = mods.join(format!("{f}.disabled")).exists();
                    match estado {
                        Disco::Ausente => {
                            prop_assert!(!saltado, "{p} salta sin tener archivo");
                            prop_assert!(activo, "{p} no se instaló");
                        }
                        Disco::Activo | Disco::Desactivado => {
                            prop_assert_eq!(saltado, *en_indice, "{} saltado", p);
                            prop_assert_eq!(activo, *estado == Disco::Activo);
                            prop_assert_eq!(apagado, *estado == Disco::Desactivado);
                        }
                    }
                    let propias = indice
                        .files
                        .iter()
                        .filter(|e| e.project_id.as_deref() == Some(p.as_str()))
                        .count();
                    prop_assert_eq!(propias, 1, "entradas de {}", p);
                }
                rt.block_on(env.core.delete_instance(&inst.id)).unwrap();
                Ok(())
            },
        )
        .unwrap();
}
