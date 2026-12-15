//! Una entrada de `content.json` sin su archivo en disco no cuenta como instalada.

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

    // El usuario lo borra sin pasar por `content.json`.
    std::fs::remove_file(&jar).unwrap();
    let otra = env
        .content
        .install(&inst.id, Source::Modrinth, "sodium", None, None)
        .await
        .unwrap();

    assert!(otra.skipped.is_empty(), "{:?}", otra.skipped);
    assert_eq!(otra.installed.len(), 1);
    assert_eq!(std::fs::read(&jar).unwrap(), b"sodium");
    // La entrada se sustituye, no se duplica.
    let files = index_of(&env, &inst).await.files;
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].file, "sodium.jar");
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
    // El plan cuenta la instalación y tampoco escribe.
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

/// Para cada proyecto pedido (con su entrada en el índice o sin ella y su archivo activo,
/// desactivado o ausente): el que no está en disco se instala y no sale como «ya instalado»;
/// el que está se salta si el índice lo tiene y se queda como estaba; al final cada proyecto
/// tiene una sola entrada.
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
            &prop::collection::vec((any::<bool>(), disco()), 1..=5),
            |modelo| {
                let inst = rt.block_on(instance(&env, "1.21.1", LoaderKind::Fabric));
                let mods = game_dir(&env, &inst).join("mods");
                std::fs::create_dir_all(&mods).unwrap();
                let mut files = Vec::new();
                for (n, (en_indice, estado)) in modelo.iter().enumerate() {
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
                        files.push(entrada(&p, &f, p.as_bytes()));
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
                for (n, (en_indice, estado)) in modelo.iter().enumerate() {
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
