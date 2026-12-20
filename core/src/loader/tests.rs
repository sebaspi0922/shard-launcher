//! Invariante: toda instancia guardada tiene un loader compatible con su versión
//! de Minecraft. Se prueba por fuera (`create_instance` y `update_instance`, como
//! los usan la CLI, MCP y la UI) con secuencias de cambios generadas.

use std::sync::Arc;

use proptest::prelude::*;

use crate::instance::{GameVersion, Instance, LoaderKind, NewInstance};
use crate::launcher::Core;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::{Error, Options};

/// Prefijo que NeoForge da a las compilaciones de `mc` (`1.21.1` → `21.1.`,
/// `26.2` → `26.2.0.`, `1.20.1` → `47.`). Escrito aparte de `neoforge_prefix` a propósito.
fn prefijo(mc: &str) -> String {
    if mc == "1.20.1" {
        return "47.".into();
    }
    let p: Vec<&str> = mc.split('.').collect();
    let cola = p.get(2).copied().unwrap_or("0");
    if p[0] == "1" {
        format!("{}.{cola}.", p[1])
    } else {
        format!("{}.{}.{cola}.", p[0], p[1])
    }
}

/// Lo que debe cumplir toda instancia guardada (la parte que no necesita red).
fn coherente(g: &GameVersion) -> Result<(), String> {
    match g.loader {
        LoaderKind::Vanilla if g.loader_version.is_some() => {
            Err("vanilla con loader_version".into())
        }
        LoaderKind::NeoForge => match &g.loader_version {
            Some(v) if !v.starts_with(&prefijo(&g.mc)) => {
                Err(format!("neoforge {v} no es de {}", g.mc))
            }
            _ => Ok(()),
        },
        // Sin build instalada una instancia Horizon no puede existir. Aquí no hay builds, así
        // que la propiedad nunca guarda una Horizon: esa combinación (build + cambios de mc y
        // loader) la cubre `horizon::tests::instancia_horizon_siempre_con_la_mc_de_su_build`.
        LoaderKind::Horizon => Err("horizon sin build".into()),
        // Con la lista de Forge en caché, solo se guardan versiones de su mc.
        LoaderKind::Forge => match (
            &g.loader_version,
            FORGE.iter().any(|f| f.starts_with(&format!("{}-", g.mc))),
        ) {
            (Some(v), true) if !FORGE.contains(&format!("{}-{v}", g.mc).as_str()) => {
                Err(format!("forge {v} no es de {}", g.mc))
            }
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

/// Lo que hay en la caché de Forge (`<mc>-<versión>`): para las mc de aquí se comprueba.
const FORGE: &[&str] = &[
    "1.20.1-47.1.0",
    "1.20.1-47.4.10",
    "1.21.1-52.0.2",
    "1.21.4-54.0.0",
];

const MCS: &[&str] = &[
    "1.20.1", "1.21", "1.21.1", "1.21.4", "1.21.10", "26.1", "26.2.1",
];
const VERSIONES: &[&str] = &[
    "21.0.5", "21.1.77", "21.1.5", "21.10.5", "21.4.9", "26.1.0.3", "26.2.1.5", "47.1.106",
    "0.19.3", "47.1.0", "47.4.10", "52.0.2", "54.0.0",
];

fn mc() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::sample::select(MCS).prop_map(str::to_owned),
        "1\\.(1[6-9]|2[0-1])(\\.[0-9]{1,2})?",
        "2[5-7]\\.[1-4](\\.[0-9])?",
    ]
}

fn loader_version() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        Just(None),
        proptest::sample::select(VERSIONES).prop_map(|v| Some(v.to_owned())),
        "[0-9]{2}\\.[0-9]{1,2}\\.[0-9]{1,3}".prop_map(Some),
    ]
}

fn loader() -> impl Strategy<Value = LoaderKind> {
    proptest::sample::select(vec![
        LoaderKind::Vanilla,
        LoaderKind::Fabric,
        LoaderKind::Quilt,
        LoaderKind::Forge,
        LoaderKind::NeoForge,
        LoaderKind::Horizon,
    ])
}

/// Pares de Minecraft cuyos prefijos de NeoForge se parecen (`21.1.` frente a `21.10.`): ahí
/// es donde se equivoca una comparación floja, y una cadena aleatoria casi nunca los junta.
const PARECIDAS: &[(&str, &str)] = &[
    ("1.21.1", "1.21.10"),
    ("1.21.10", "1.21.1"),
    ("26.1", "26.10"),
    ("26.10", "26.1"),
];

fn game() -> impl Strategy<Value = GameVersion> {
    let libre =
        (mc(), loader(), loader_version()).prop_map(|(mc, loader, loader_version)| GameVersion {
            mc,
            loader,
            loader_version,
            extra: Default::default(),
        });
    // NeoForge con la compilación de una Minecraft de prefijo parecido.
    let parecida =
        (proptest::sample::select(PARECIDAS), 0u16..300).prop_map(|((a, b), n)| GameVersion {
            mc: a.into(),
            loader: LoaderKind::NeoForge,
            loader_version: Some(format!("{}{n}", prefijo(b))),
            extra: Default::default(),
        });
    // Forge con una versión de la lista en caché, de su mc o de otra.
    let forja = (
        proptest::sample::select(FORGE),
        proptest::sample::select(FORGE),
    )
        .prop_map(|(a, b)| GameVersion {
            mc: a.split_once('-').unwrap().0.into(),
            loader: LoaderKind::Forge,
            loader_version: Some(b.split_once('-').unwrap().1.into()),
            extra: Default::default(),
        });
    prop_oneof![3 => libre, 1 => parecida, 1 => forja]
}

/// Los cambios que hacen la CLI (`shard instance set mc|loader|loader-version`) y la UI
/// (cambiar el juego entero) sobre la instancia. Se aplican tal cual, sin reiniciar nada:
/// el núcleo solo valida, y lo que no encaja se rechaza.
#[derive(Debug, Clone)]
enum Cambio {
    Mc(String),
    Loader(LoaderKind),
    LoaderVersion(Option<String>),
    Juego(GameVersion),
}

fn cambio() -> impl Strategy<Value = Cambio> {
    prop_oneof![
        mc().prop_map(Cambio::Mc),
        loader().prop_map(Cambio::Loader),
        loader_version().prop_map(Cambio::LoaderVersion),
        game().prop_map(Cambio::Juego),
    ]
}

async fn abrir(dir: &std::path::Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

async fn aplicar(core: &Core, id: &str, c: Cambio) -> Result<Instance, Error> {
    core.update_instance(id, move |i| match c {
        Cambio::Mc(v) => i.game.mc = v,
        Cambio::Loader(l) => i.game.loader = l,
        Cambio::LoaderVersion(v) => i.game.loader_version = v,
        Cambio::Juego(g) => i.game = g,
    })
    .await
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

proptest! {
    #![proptest_config(config(48))]

    /// Crear y luego cambiar mc, loader y versión en cualquier orden: lo guardado
    /// siempre es coherente; si el cambio se rechaza, la instancia queda como estaba.
    #[test]
    fn lo_guardado_siempre_es_coherente(
        inicial in game(),
        cambios in proptest::collection::vec(cambio(), 1..8),
    ) {
        let rt = runtime();
        rt.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let core = abrir(dir.path()).await;
            super::forge::sembrar_cache(&core, FORGE).await;
            let creada = core
                .create_instance(NewInstance { name: "x".into(), game: inicial.clone() })
                .await;
            let Ok(creada) = creada else { return Ok(()) };
            let guardada = core.get_instance(&creada.id).await.unwrap();
            prop_assert_eq!(coherente(&guardada.game), Ok(()), "crear {:?}", inicial);
            for c in cambios {
                let antes = core.get_instance(&creada.id).await.unwrap();
                let r = aplicar(&core, &creada.id, c.clone()).await;
                let despues = core.get_instance(&creada.id).await.unwrap();
                prop_assert_eq!(
                    coherente(&despues.game),
                    Ok(()),
                    "{:?} sobre {:?} dejó {:?}",
                    c,
                    antes.game,
                    despues.game
                );
                if r.is_err() {
                    prop_assert_eq!(&despues.game, &antes.game, "un cambio rechazado no guarda nada");
                }
            }
            Ok(())
        })?;
    }
}

fn neoforge(mc: &str, v: &str) -> GameVersion {
    GameVersion {
        mc: mc.into(),
        loader: LoaderKind::NeoForge,
        loader_version: Some(v.into()),
        extra: Default::default(),
    }
}

#[tokio::test]
async fn cambiar_mc_sin_cambiar_la_version_del_loader_se_rechaza() {
    // El núcleo no suelta la versión por su cuenta: dejarla igual es elegirla, y una
    // NeoForge 21.1.77 no es de 1.21.4. Vale con `mc` solo o con el juego entero.
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = core
        .create_instance(NewInstance {
            name: "pack".into(),
            game: neoforge("1.21.1", "21.1.77"),
        })
        .await
        .unwrap();
    let err = aplicar(&core, &i.id, Cambio::Mc("1.21.4".into()))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let err = aplicar(&core, &i.id, Cambio::Juego(neoforge("1.21.4", "21.1.77")))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(core.get_instance(&i.id).await.unwrap().game, i.game);
    // Quien cambia la mc y elige la versión (o «la más reciente», `None`) la guarda.
    let g = GameVersion {
        mc: "1.21.4".into(),
        loader: LoaderKind::NeoForge,
        loader_version: None,
        extra: Default::default(),
    };
    let i = aplicar(&core, &i.id, Cambio::Juego(g)).await.unwrap();
    assert_eq!(i.game.loader_version, None);
    let i = aplicar(&core, &i.id, Cambio::Juego(neoforge("1.21.1", "21.1.77")))
        .await
        .unwrap();
    assert_eq!(core.get_instance(&i.id).await.unwrap().game, i.game);
}

#[tokio::test]
async fn crear_con_version_de_otro_minecraft_se_rechaza() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let err = core
        .create_instance(NewInstance {
            name: "pack".into(),
            game: neoforge("1.21.4", "21.1.77"),
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let err = core
        .create_instance(NewInstance {
            name: "pack".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Vanilla,
                loader_version: Some("21.1.77".into()),
                extra: Default::default(),
            },
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(core.list_instances().await.unwrap().is_empty());
}

#[tokio::test]
async fn editar_otra_cosa_no_depende_del_estado_del_juego() {
    // Una instancia ya incoherente (guardada por una versión anterior) sigue
    // pudiendo jugarse y editarse: solo se valida lo que cambia en el juego.
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = core
        .create_instance(NewInstance {
            name: "vieja".into(),
            game: neoforge("1.21.1", "21.1.77"),
        })
        .await
        .unwrap();
    let mut rota = i.clone();
    rota.game.mc = "1.21.4".into();
    core.save_instance(&rota).await.unwrap();
    let i = core.record_play_session(&i.id, 60).await.unwrap();
    assert_eq!(i.playtime_seconds, 60);
    assert_eq!(i.game.mc, "1.21.4");
    assert_eq!(i.game.loader_version.as_deref(), Some("21.1.77"));
}

fn juego(mc: &str, loader: LoaderKind, v: &str) -> GameVersion {
    GameVersion {
        mc: mc.into(),
        loader,
        loader_version: Some(v.into()),
        extra: Default::default(),
    }
}

#[tokio::test]
async fn cambiar_de_loader_respeta_la_version_que_se_pide() {
    // Fabric y Quilt han publicado ambos 0.16.x: elegir la misma versión a mano al pasar
    // de uno a otro es una elección, y el núcleo la guarda tal cual (no la pone en `None`).
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = core
        .create_instance(NewInstance {
            name: "pack".into(),
            game: juego("1.21.1", LoaderKind::Fabric, "0.16.1"),
        })
        .await
        .unwrap();
    let g = juego("1.21.1", LoaderKind::Quilt, "0.16.1");
    let i = aplicar(&core, &i.id, Cambio::Juego(g.clone()))
        .await
        .unwrap();
    assert_eq!(i.game, g);
    assert_eq!(core.get_instance(&i.id).await.unwrap().game, g);
    // Vanilla no tiene versión de loader: dejar la de Quilt se rechaza.
    let err = aplicar(&core, &i.id, Cambio::Loader(LoaderKind::Vanilla))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(core.get_instance(&i.id).await.unwrap().game, g);
}

#[tokio::test]
async fn neoforge_1_20_1_exige_compilaciones_47() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let nueva = |v: &str| NewInstance {
        name: "pack".into(),
        game: neoforge("1.20.1", v),
    };
    let err = core.create_instance(nueva("21.1.77")).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(core.list_instances().await.unwrap().is_empty());
    let i = core.create_instance(nueva("47.1.106")).await.unwrap();
    assert_eq!(i.game.loader_version.as_deref(), Some("47.1.106"));
}

#[test]
fn el_prefijo_de_neoforge_no_confunde_un_minor_de_dos_cifras() {
    // 21.10.x es de 1.21.10, no de 1.21.1 (y 21.1.x no es de 1.21.10).
    let ok = |mc: &str, v: &str| super::check_game(&neoforge(mc, v));
    assert!(ok("1.21.1", "21.10.5").is_err());
    assert!(ok("1.21.10", "21.10.5").is_ok());
    assert!(ok("1.21.1", "21.1.5").is_ok());
    assert!(ok("1.21.10", "21.1.5").is_err());
    assert!(ok("1.21", "21.0.5").is_ok());
    assert!(ok("1.21", "21.01.5").is_err());
}

#[test]
fn neoforge_con_un_snapshot_no_se_rechaza() {
    // Sin prefijo contra el que comparar (snapshots, pre-releases) se deja pasar: es lo
    // que pasaba antes y un pack así puede seguir creándose.
    for mc in ["24w14a", "1.21.5-pre1", "25w01a"] {
        assert!(
            super::check_game(&neoforge(mc, "21.5.0-beta")).is_ok(),
            "{mc}"
        );
    }
}

#[test]
fn el_mensaje_de_neoforge_nombra_el_prefijo_esperado() {
    let err = super::check_game(&neoforge("1.21.4", "21.1.77")).unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("'21.4.'"), "{err}");
}

#[tokio::test]
async fn un_perfil_que_hereda_de_otra_mc_da_aviso_al_lanzar() {
    // Instancia guardada antes de la validación: {1.21.4, Fabric 0.16.1} con un perfil que
    // hereda de 1.21.1. Se lanza igual, pero se avisa de que la mc no es la que dice.
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let game = juego("1.21.4", LoaderKind::Fabric, "0.16.1");
    let id = "fabric-loader-0.16.1-1.21.4";
    let guardar = |base: &str| {
        let raw = serde_json::to_vec(&serde_json::json!({"id": id, "inheritsFrom": base}));
        let core = &core;
        async move { core.save_version_json(&raw.unwrap()).await }
    };
    guardar("1.21.1").await.unwrap();
    assert_eq!(core.prepare_loader(&game).await.unwrap(), id);
    let aviso = core.aviso_de_herencia(&game, id).await.unwrap();
    assert!(
        aviso.contains("1.21.4") && aviso.contains("1.21.1"),
        "{aviso}"
    );
    // Coherente: sin aviso.
    guardar("1.21.4").await.unwrap();
    assert_eq!(core.aviso_de_herencia(&game, id).await, None);
    // Vanilla y Custom no heredan de un loader.
    let vanilla = GameVersion {
        mc: "1.21.4".into(),
        loader: LoaderKind::Vanilla,
        loader_version: None,
        extra: Default::default(),
    };
    assert_eq!(core.aviso_de_herencia(&vanilla, id).await, None);
}

fn forge(mc: &str, v: &str) -> GameVersion {
    juego(mc, LoaderKind::Forge, v)
}

#[tokio::test]
async fn forge_se_comprueba_contra_la_lista_en_cache() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let nueva = |mc: &str, v: &str| NewInstance {
        name: "pack".into(),
        game: forge(mc, v),
    };
    // Sin lista (nunca se abrió el selector de versiones) no hay con qué comparar: pasa.
    let sin_lista = core
        .create_instance(nueva("1.21.4", "47.1.0"))
        .await
        .unwrap();
    core.delete_instance(&sin_lista.id).await.unwrap();

    super::forge::sembrar_cache(&core, &["1.20.1-47.1.0", "1.20.1-47.4.10", "1.21.4-54.0.0"]).await;
    // `{1.21.4, Forge, 47.1.0}` es de 1.20.1: falla al lanzar (404), así que no se guarda.
    let err = core
        .create_instance(nueva("1.21.4", "47.1.0"))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("47.1.0"), "{err}");
    assert!(core.list_instances().await.unwrap().is_empty());

    let i = core
        .create_instance(nueva("1.21.4", "54.0.0"))
        .await
        .unwrap();
    // Cambiar solo la mc dejando la versión de Forge de la otra tampoco se guarda.
    let err = aplicar(&core, &i.id, Cambio::Mc("1.20.1".into()))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(
        core.get_instance(&i.id).await.unwrap().game,
        forge("1.21.4", "54.0.0")
    );
    // Con una de su mc, o sin versión (la más reciente), sí.
    let g = forge("1.20.1", "47.4.10");
    assert_eq!(
        aplicar(&core, &i.id, Cambio::Juego(g.clone()))
            .await
            .unwrap()
            .game,
        g
    );
    let g = GameVersion {
        loader_version: None,
        ..forge("1.21.4", "")
    };
    assert_eq!(
        aplicar(&core, &i.id, Cambio::Juego(g.clone()))
            .await
            .unwrap()
            .game,
        g
    );
    // Una mc de la que la lista no sabe nada (1.7.10 no está) no se rechaza.
    let g = forge("1.7.10", "10.13.4.1614");
    assert_eq!(
        aplicar(&core, &i.id, Cambio::Juego(g.clone()))
            .await
            .unwrap()
            .game,
        g
    );
}

#[tokio::test]
async fn forge_con_una_instancia_ya_guardada_incoherente_sigue_editable() {
    // Solo se valida si el juego cambia: {1.21.4, Forge 47.1.0} guardada antes de la
    // validación se puede seguir renombrando.
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let i = core
        .create_instance(NewInstance {
            name: "pack".into(),
            game: forge("1.21.4", "47.1.0"),
        })
        .await
        .unwrap();
    super::forge::sembrar_cache(&core, &["1.20.1-47.1.0", "1.21.4-54.0.0"]).await;
    let i = core
        .update_instance(&i.id, |i| i.name = "otro".into())
        .await
        .unwrap();
    assert_eq!(i.name, "otro");
    assert_eq!(i.game, forge("1.21.4", "47.1.0"));
}

/// Un Core con red (el servidor es un `MockServer` local, ver `maven_de_prueba`).
async fn abrir_con_red(dir: &std::path::Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: false,
        ..Options::default()
    })
    .await
    .unwrap()
}

fn lista_de_forge(versiones: &[&str]) -> String {
    let v: String = versiones
        .iter()
        .map(|v| format!("<version>{v}</version>"))
        .collect();
    format!("<metadata><versioning><versions>{v}</versions></versioning></metadata>")
}

#[tokio::test]
async fn un_forge_recien_publicado_no_se_rechaza_con_la_cache_reciente() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    super::forge::maven_de_prueba(&server.uri());
    Mock::given(method("GET"))
        .and(path("/net/minecraftforge/forge/maven-metadata.xml"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(lista_de_forge(&["1.21.4-54.0.0", "1.21.4-54.0.5"])),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let core = abrir_con_red(dir.path()).await;
    let nueva = |v: &str| NewInstance {
        name: "pack".into(),
        game: forge("1.21.4", v),
    };

    // La caché (reciente) aún no conoce la 54.0.5, pero la red sí: se crea.
    super::forge::sembrar_cache(&core, &["1.21.4-54.0.0"]).await;
    let i = core.create_instance(nueva("54.0.5")).await.unwrap();
    assert_eq!(i.game, forge("1.21.4", "54.0.5"));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // Una versión que tampoco está en la lista de la red se sigue rechazando.
    let err = core.create_instance(nueva("99.9.9")).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    // Una versión de la lista no pide nada.
    core.create_instance(nueva("54.0.0")).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    // Si la red no da la lista (aquí, 404), no hay con qué comparar y no se rechaza.
    let roto = MockServer::start().await;
    super::forge::maven_de_prueba(&roto.uri());
    let dir2 = tempfile::tempdir().unwrap();
    let core2 = abrir_con_red(dir2.path()).await;
    super::forge::sembrar_cache(&core2, &["1.21.4-54.0.0"]).await;
    core2.create_instance(nueva("99.9.9")).await.unwrap();
}

#[tokio::test]
async fn sin_lista_en_cache_y_con_red_se_pide_antes_de_crear() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    super::forge::maven_de_prueba(&server.uri());
    Mock::given(method("GET"))
        .and(path("/net/minecraftforge/forge/maven-metadata.xml"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(lista_de_forge(&["1.20.1-47.1.0", "1.21.4-54.0.0"])),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let core = abrir_con_red(dir.path()).await;
    let nueva = |v: &str| NewInstance {
        name: "pack".into(),
        game: forge("1.21.4", v),
    };

    // Sin copia en caché: `{1.21.4, Forge 47.1.0}` es de 1.20.1 y se rechaza al crear.
    let err = core.create_instance(nueva("47.1.0")).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("47.1.0"), "{err}");
    assert!(core.list_instances().await.unwrap().is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // La lista quedó en caché: una versión válida se crea sin pedir otra vez.
    core.create_instance(nueva("54.0.0")).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // Cambiar de loader a Forge con una versión de otra mc tampoco se guarda.
    let vanilla = core
        .create_instance(NewInstance {
            name: "otra".into(),
            game: GameVersion {
                mc: "1.21.4".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let err = aplicar(&core, &vanilla.id, Cambio::Juego(forge("1.21.4", "47.1.0")))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
}

#[tokio::test]
async fn sin_lista_en_cache_y_sin_datos_de_la_red_se_crea_como_antes() {
    use wiremock::MockServer;

    // Con red pero sin lista (el servidor da 404) no hay con qué comparar: no se rechaza.
    let roto = MockServer::start().await;
    super::forge::maven_de_prueba(&roto.uri());
    let dir = tempfile::tempdir().unwrap();
    let core = abrir_con_red(dir.path()).await;
    core.create_instance(NewInstance {
        name: "pack".into(),
        game: forge("1.21.4", "47.1.0"),
    })
    .await
    .unwrap();
}

/// Perfiles de Fabric y Quilt con un `id` ajeno: nunca pisan otra versión instalada.
mod perfil_con_otro_id {
    use super::*;
    use proptest::test_runner::TestCaseError;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::fabric::{Flavor, base_de_prueba, install_profile};

    const MC: &str = "1.21.1";
    const LOADER: &str = "0.16.9";
    const SENTINELA: &str = r#"{"id":"intacto"}"#;

    fn flavor() -> impl Strategy<Value = Flavor> {
        prop_oneof![Just(Flavor::Fabric), Just(Flavor::Quilt)]
    }

    /// Ids que un servidor hostil o roto podría devolver: otra versión instalada
    /// (vanilla, Forge, el perfil del otro loader u otra versión del mismo).
    fn id_ajeno() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("1.21.1".to_owned()),
            Just("forge-x".to_owned()),
            Just("1.21.1-forge-52.0.2".to_owned()),
            Just("fabric-loader-0.16.9-1.20.1".to_owned()),
            Just("quilt-loader-0.16.9-1.21.1".to_owned()),
            Just("fabric-loader-0.1.0-1.21.1".to_owned()),
            "[a-zA-Z0-9._-]{1,24}",
        ]
    }

    async fn probar(flavor: Flavor, otro: String) -> Result<(), TestCaseError> {
        let esperado = flavor.version_id(MC, LOADER);
        prop_assume!(otro != esperado);
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        Mock::given(method("GET"))
            .and(path(format!(
                "/v2/versions/loader/{MC}/{LOADER}/profile/json"
            )))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(format!(r#"{{"id":"{otro}","inheritsFrom":"{MC}"}}"#)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        let ajena = core
            .paths()
            .versions_dir()
            .join(&otro)
            .join(format!("{otro}.json"));
        std::fs::create_dir_all(ajena.parent().unwrap()).unwrap();
        std::fs::write(&ajena, SENTINELA).unwrap();

        let r = install_profile(&core, flavor, MC, LOADER).await;
        prop_assert!(r.is_err(), "aceptó el id ajeno {otro:?}: {r:?}");
        prop_assert_eq!(std::fs::read_to_string(&ajena).unwrap(), SENTINELA);
        prop_assert!(
            core.installed_version_json(&esperado)
                .await
                .unwrap()
                .is_none()
        );
        Ok(())
    }

    proptest! {
        #![proptest_config(config(32))]

        /// Si el JSON trae otro id que el pedido, se rechaza y la otra versión queda intacta.
        #[test]
        fn un_id_ajeno_no_pisa_otra_version(flavor in flavor(), otro in id_ajeno()) {
            runtime().block_on(probar(flavor, otro))?;
        }
    }

    #[tokio::test]
    async fn el_id_pedido_se_instala() {
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        for flavor in [Flavor::Fabric, Flavor::Quilt] {
            let id = flavor.version_id(MC, LOADER);
            Mock::given(method("GET"))
                .and(path(format!(
                    "/v2/versions/loader/{MC}/{LOADER}/profile/json"
                )))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_string(format!(r#"{{"id":"{id}","inheritsFrom":"{MC}"}}"#)),
                )
                .mount(&server)
                .await;
            let dir = tempfile::tempdir().unwrap();
            let core = abrir_con_red(dir.path()).await;
            assert_eq!(
                install_profile(&core, flavor, MC, LOADER).await.unwrap(),
                id
            );
            assert!(core.installed_version_json(&id).await.unwrap().is_some());
            server.reset().await;
        }
    }
}

/// I25: una instancia con «la más reciente» queda fijada en la versión del loader que
/// resuelve su primer lanzamiento; una estable nueva solo le llega con `update_loader`.
mod loader_fijo {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::fabric::{Flavor, base_de_prueba};
    use crate::launch::LaunchOptions;
    use crate::testutil::sha1_hex;

    const MC: &str = "1.21.1";

    /// Servidor de metadatos simulado: la lista de versiones (la primera, estable) y sus perfiles.
    async fn manifiesto(server: &MockServer, flavor: Flavor, versiones: &[&str]) {
        server.reset().await;
        let lista: Vec<_> = versiones
            .iter()
            .enumerate()
            .map(|(n, v)| serde_json::json!({"loader": {"version": v, "stable": n == 0}}))
            .collect();
        Mock::given(method("GET"))
            .and(path(format!("/v2/versions/loader/{MC}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(lista))
            .mount(server)
            .await;
        for v in versiones {
            let id = flavor.version_id(MC, v);
            Mock::given(method("GET"))
                .and(path(format!("/v2/versions/loader/{MC}/{v}/profile/json")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_string(format!(r#"{{"id":"{id}","inheritsFrom":"{MC}"}}"#)),
                )
                .mount(server)
                .await;
        }
    }

    /// Sale una estable nueva: la lista en caché caduca (como pasada media hora).
    async fn sale_una_estable_nueva(core: &Core, server: &MockServer, flavor: Flavor) {
        let _ = std::fs::remove_dir_all(core.paths().http_cache_dir());
        manifiesto_de_mojang(core).await;
        manifiesto(server, flavor, &["0.17.0", "0.16.10"]).await;
    }

    /// Manifiesto de Mojang en la caché, con `MC` sin SHA-1: vale el JSON local.
    async fn manifiesto_de_mojang(core: &Core) {
        let body = serde_json::json!({
            "latest": {"release": MC, "snapshot": MC},
            "versions": [{"id": MC, "type": "release", "url": "http://sin-red.invalid/v.json"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &body.to_string())
            .await;
    }

    /// Lo necesario para lanzar sin red: `MC` vanilla falsa ya instalada (jar e índice de
    /// assets vacío) y una cuenta offline.
    async fn vanilla_falsa(core: &Core) {
        let escribir = |ruta: std::path::PathBuf, datos: &[u8]| {
            std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
            std::fs::write(ruta, datos).unwrap();
        };
        let paths = core.paths();
        let jar = b"cliente";
        let indice = br#"{"objects":{}}"#;
        escribir(paths.assets_dir().join("indexes/vacio.json"), indice);
        escribir(paths.versions_dir().join(format!("{MC}/{MC}.jar")), jar);
        let version = serde_json::json!({
            "id": MC,
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name} --version ${version_name}",
            "downloads": {"client": {
                "url": "http://sin-red.invalid/c.jar", "sha1": sha1_hex(jar), "size": jar.len(),
            }},
            "assetIndex": {
                "id": "vacio", "url": "http://sin-red.invalid/vacio.json",
                "sha1": sha1_hex(indice), "size": indice.len(),
            },
            "libraries": [],
        });
        escribir(
            paths.versions_dir().join(format!("{MC}/{MC}.json")),
            &serde_json::to_vec(&version).unwrap(),
        );
        manifiesto_de_mojang(core).await;
        core.add_offline_account("Steve").await.unwrap();
    }

    /// Instancia nueva con un Java de mentira (no se ejecuta).
    async fn crear(core: &Core, nombre: &str, game: GameVersion) -> String {
        let i = core
            .create_instance(NewInstance {
                name: nombre.into(),
                game,
            })
            .await
            .unwrap();
        core.update_instance(&i.id, |i| i.java.path = Some("java-de-prueba".into()))
            .await
            .unwrap();
        i.id
    }

    /// Prepara el lanzamiento de verdad (`prepare_launch`): el id de versión que se lanzaría.
    async fn lanzar(core: &Core, id: &str) -> String {
        let (_, cmd) = core
            .prepare_launch(id, &LaunchOptions::default())
            .await
            .unwrap();
        let n = cmd.args.iter().position(|a| a == "--version").unwrap();
        cmd.args[n + 1].clone()
    }

    async fn guardada(core: &Core, id: &str) -> Option<String> {
        core.get_instance(id).await.unwrap().game.loader_version
    }

    fn kind(flavor: Flavor) -> LoaderKind {
        match flavor {
            Flavor::Fabric => LoaderKind::Fabric,
            Flavor::Quilt => LoaderKind::Quilt,
        }
    }

    #[tokio::test]
    async fn la_mas_reciente_queda_fijada_al_lanzar() {
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        for flavor in [Flavor::Fabric, Flavor::Quilt] {
            manifiesto(&server, flavor, &["0.16.10"]).await;
            let dir = tempfile::tempdir().unwrap();
            let core = abrir_con_red(dir.path()).await;
            vanilla_falsa(&core).await;
            let id = crear(
                &core,
                "Fijo",
                GameVersion {
                    mc: MC.into(),
                    loader: kind(flavor),
                    loader_version: None,
                    extra: Default::default(),
                },
            )
            .await;
            let i = core.get_instance(&id).await.unwrap();
            assert_eq!(lanzar(&core, &i.id).await, flavor.version_id(MC, "0.16.10"));
            assert_eq!(
                guardada(&core, &i.id).await.as_deref(),
                Some("0.16.10"),
                "{flavor:?}"
            );

            sale_una_estable_nueva(&core, &server, flavor).await;
            assert_eq!(
                lanzar(&core, &i.id).await,
                flavor.version_id(MC, "0.16.10"),
                "{flavor:?}: la estable nueva no llega sola"
            );

            // «Actualizar loader» la pasa a la nueva, con backup antes.
            let prueba = core.update_loader(&i.id, true, None).await.unwrap();
            assert!(prueba.updated && prueba.backup.is_none());
            assert_eq!(
                guardada(&core, &i.id).await.as_deref(),
                Some("0.16.10"),
                "--dry-run no toca nada"
            );
            let u = core.update_loader(&i.id, false, None).await.unwrap();
            assert_eq!(
                (u.from.as_deref(), u.to.as_str(), u.updated),
                (Some("0.16.10"), "0.17.0", true)
            );
            let backups = core.list_backups(&i.id).await.unwrap();
            assert_eq!(backups.len(), 1);
            assert_eq!(
                backups[0].label.as_deref(),
                Some("antes de actualizar el loader desde 0.16.10")
            );
            assert_eq!(guardada(&core, &i.id).await.as_deref(), Some("0.17.0"));
            assert_eq!(lanzar(&core, &i.id).await, flavor.version_id(MC, "0.17.0"));

            // Ya en la última: no cambia ni hace otro backup.
            let u = core.update_loader(&i.id, false, None).await.unwrap();
            assert!(!u.updated && u.backup.is_none());
            assert_eq!(core.list_backups(&i.id).await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn actualizar_no_baja_a_la_estable_ni_toca_lo_que_no_tiene_lista() {
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        manifiesto(&server, Flavor::Fabric, &["0.16.10", "0.16.9"]).await;
        // `0.17.0-beta.1` es más nueva que la estable (la lista va de la más nueva a la más vieja).
        Mock::given(method("GET"))
            .and(path(format!("/v2/versions/loader/{MC}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"loader": {"version": "0.17.0-beta.1"}},
                {"loader": {"version": "0.16.10", "stable": true}},
            ])))
            .with_priority(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        let beta = core
            .create_instance(NewInstance {
                name: "Beta".into(),
                game: juego(MC, LoaderKind::Fabric, "0.17.0-beta.1"),
            })
            .await
            .unwrap();
        let u = core.update_loader(&beta.id, false, None).await.unwrap();
        assert_eq!((u.to.as_str(), u.updated), ("0.16.10", false));
        assert_eq!(
            guardada(&core, &beta.id).await.as_deref(),
            Some("0.17.0-beta.1")
        );

        let vanilla = core
            .create_instance(NewInstance {
                name: "Vanilla".into(),
                game: GameVersion {
                    mc: MC.into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        let e = core
            .update_loader(&vanilla.id, false, None)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "invalid_input");
        assert!(core.list_backups(&vanilla.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn un_instance_json_viejo_sin_el_campo_se_fija_en_el_proximo_lanzamiento() {
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        manifiesto(&server, Flavor::Fabric, &["0.16.10"]).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        vanilla_falsa(&core).await;
        let id = crear(&core, "Vieja", juego(MC, LoaderKind::Fabric, "0.16.10")).await;
        let i = core.get_instance(&id).await.unwrap();
        // Como la escribió una Shard anterior: `game` sin `loader_version`.
        let json = core.instance_dir(&i.id).unwrap().join("instance.json");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        v["game"].as_object_mut().unwrap().remove("loader_version");
        std::fs::write(&json, serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(guardada(&core, &i.id).await, None);

        lanzar(&core, &i.id).await;
        assert_eq!(guardada(&core, &i.id).await.as_deref(), Some("0.16.10"));
        sale_una_estable_nueva(&core, &server, Flavor::Fabric).await;
        assert_eq!(
            lanzar(&core, &i.id).await,
            Flavor::Fabric.version_id(MC, "0.16.10")
        );
    }
}
