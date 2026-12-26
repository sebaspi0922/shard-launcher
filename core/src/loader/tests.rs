//! Invariant: every saved instance has a loader compatible with its Minecraft
//! version. It is tested from the outside (`create_instance` and `update_instance`,
//! as the CLI, MCP and UI use them) with generated sequences of changes.

use std::sync::Arc;

use proptest::prelude::*;

use crate::content::{Content, ContentEndpoints};
use crate::instance::{GameVersion, Instance, LoaderKind, NewInstance};
use crate::launcher::Core;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::{Error, Options};

/// Prefix that NeoForge gives to the builds of `mc` (`1.21.1` → `21.1.`,
/// `26.2` → `26.2.0.`, `1.20.1` → `47.`). Written separately from `neoforge_prefix`
/// on purpose.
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

/// What every saved instance must satisfy (the part that needs no network).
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
        // Without an installed build a Horizon instance cannot exist. There are no builds
        // here, so the property never saves a Horizon: that combination (build + changes of
        // mc and loader) is covered by
        // `horizon::tests::instancia_horizon_siempre_con_la_mc_de_su_build`.
        LoaderKind::Horizon => Err("horizon sin build".into()),
        // With the Forge list in the cache, only versions of its mc are saved.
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

/// What is in the Forge cache (`<mc>-<version>`): it is checked for the mc values here.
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

/// Pairs of Minecraft whose NeoForge prefixes look alike (`21.1.` versus `21.10.`):
/// that is where a loose comparison goes wrong, and a random string almost never
/// puts them together.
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
    // NeoForge with the build of a Minecraft with a similar prefix.
    let parecida =
        (proptest::sample::select(PARECIDAS), 0u16..300).prop_map(|((a, b), n)| GameVersion {
            mc: a.into(),
            loader: LoaderKind::NeoForge,
            loader_version: Some(format!("{}{n}", prefijo(b))),
            extra: Default::default(),
        });
    // Forge with a version from the cached list, of its mc or of another.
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

/// The changes that the CLI (`shard instance set mc|loader|loader-version`) and the
/// UI (changing the whole game) make on the instance. They are applied as they are,
/// without resetting anything: the core only validates, and what does not fit is
/// rejected.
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

    /// Create and then change mc, loader and version in any order: what is saved is
    /// always consistent; if the change is rejected, the instance stays as it was.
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
    // The core does not drop the version on its own: leaving it the same is choosing it,
    // and a NeoForge 21.1.77 is not for 1.21.4. This holds with `mc` alone or with the
    // whole game.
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
    // Whoever changes the mc and chooses the version (or "the latest", `None`) saves it.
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
    // An instance that is already inconsistent (saved by an earlier version) can still
    // be played and edited: only what changes in the game is validated.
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
    // Fabric and Quilt have both published 0.16.x: choosing the same version by hand
    // when switching from one to the other is a choice, and the core saves it as it is
    // (it does not set it to `None`).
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
    // Vanilla has no loader version: leaving the Quilt one is rejected.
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
    // Without a prefix to compare against (snapshots, pre-releases) it is let through:
    // that is what happened before and such a pack can still be created.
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
    // Instance saved before validation: {1.21.4, Fabric 0.16.1} with a profile that
    // inherits from 1.21.1. It launches anyway, but a warning says the mc is not the
    // one it claims.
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
    // Consistent: no warning.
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
    // Without a list (the version picker was never opened) there is nothing to compare
    // against: it passes.
    let sin_lista = core
        .create_instance(nueva("1.21.4", "47.1.0"))
        .await
        .unwrap();
    core.delete_instance(&sin_lista.id).await.unwrap();

    super::forge::sembrar_cache(&core, &["1.20.1-47.1.0", "1.20.1-47.4.10", "1.21.4-54.0.0"]).await;
    // `{1.21.4, Forge, 47.1.0}` is for 1.20.1: it fails when launching (404), so it is
    // not saved.
    let err = core
        .create_instance(nueva("1.21.4", "47.1.0"))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("47.1.0"), "{err}");
    assert!(core.list_instances().await.unwrap().is_empty());

    // Nor for a Minecraft whose builds, all listed, have no installer.
    super::forge::sembrar_cache(
        &core,
        &[
            "1.4.7-6.6.2.534",
            "1.20.1-47.1.0",
            "1.20.1-47.4.10",
            "1.21.4-54.0.0",
        ],
    )
    .await;
    for v in ["47.1.0", "6.6.2.534"] {
        let created = core.create_instance(nueva("1.4.7", v)).await;
        assert!(
            matches!(created, Err(Error::InvalidInput(_))),
            "{created:?}"
        );
    }

    let i = core
        .create_instance(nueva("1.21.4", "54.0.0"))
        .await
        .unwrap();
    // Changing only the mc while leaving the Forge version of the other one is not
    // saved either.
    let err = aplicar(&core, &i.id, Cambio::Mc("1.20.1".into()))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(
        core.get_instance(&i.id).await.unwrap().game,
        forge("1.21.4", "54.0.0")
    );
    // With one from its mc, or without a version (the latest), it is.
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
    // An mc that the list knows nothing about (1.7.10 is not there) is not rejected.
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
    // It is only validated if the game changes: a `{1.21.4, Forge 47.1.0}` saved before
    // validation can still be renamed.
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

/// A Core with a network (the server is a local `MockServer`, see `maven_de_prueba`).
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

    // The (recent) cache does not know 54.0.5 yet, but the network does: it is created.
    super::forge::sembrar_cache(&core, &["1.21.4-54.0.0"]).await;
    let i = core.create_instance(nueva("54.0.5")).await.unwrap();
    assert_eq!(i.game, forge("1.21.4", "54.0.5"));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // A version that is not in the network list either is still rejected.
    let err = core.create_instance(nueva("99.9.9")).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    // A version from the list requests nothing.
    core.create_instance(nueva("54.0.0")).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    // If the network does not give the list (here, 404), there is nothing to compare
    // against and it is not rejected.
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

    // Without a cached copy: `{1.21.4, Forge 47.1.0}` is for 1.20.1 and is rejected on creation.
    let err = core.create_instance(nueva("47.1.0")).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    assert!(err.to_string().contains("47.1.0"), "{err}");
    assert!(core.list_instances().await.unwrap().is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // The list stayed in the cache: a valid version is created without requesting again.
    core.create_instance(nueva("54.0.0")).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // Switching loader to Forge with a version of another mc is not saved either.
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

/// While a version change asks the network, another process saves its own: it does not wait for
/// the answer and both changes stay.
#[tokio::test]
async fn a_version_change_that_waits_for_the_network_keeps_what_another_process_saves() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

    let server = MockServer::start().await;
    super::forge::maven_de_prueba(&server.uri());
    let answer = ResponseTemplate::new(200)
        .set_body_string(lista_de_forge(&["1.21.4-54.0.0"]))
        .set_delay(std::time::Duration::from_secs(1));
    Mock::given(any()).respond_with(answer).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (app, cli) = (
        abrir_con_red(dir.path()).await,
        abrir_con_red(dir.path()).await,
    );
    let id = crate::testutil::instance(&app, "Survival").await;

    let change = app.update_instance(&id, |i| i.game = forge("1.21.4", "54.0.0"));
    let play = async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        cli.record_play_session(&id, 60).await.unwrap()
    };
    let (changed, played) = tokio::join!(change, play);
    changed.unwrap();
    assert_eq!(played.game.loader, LoaderKind::Vanilla, "it waited");
    let i = app.get_instance(&id).await.unwrap();
    assert_eq!(
        (i.game, i.playtime_seconds),
        (forge("1.21.4", "54.0.0"), 60)
    );
}

#[tokio::test]
async fn sin_lista_en_cache_y_sin_datos_de_la_red_se_crea_como_antes() {
    use wiremock::MockServer;

    // With a network but without a list (the server gives 404) there is nothing to
    // compare against: it is not rejected.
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

/// Until 1.10 many Forge builds end in the branch in Maven (`1.7.10-10.13.4.1614-1.7.10`), but
/// packs and other launchers write only the number: it is the same build.
#[tokio::test]
async fn un_pack_de_forge_antiguo_sin_la_rama_se_instala() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::forge::{Flavor, install, installed_id};
    use crate::testutil::{sha1_hex, zip_bytes};

    const FULL: &str = "1.7.10-10.13.4.1614-1.7.10";
    let universal = format!("forge-{FULL}-universal.jar");
    let profile = serde_json::json!({
        "install": {
            "path": format!("net.minecraftforge:forge:{FULL}"),
            "filePath": universal,
            "minecraft": "1.7.10",
        },
        "versionInfo": {
            "id": "1.7.10-Forge10.13.4.1614-1.7.10",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "libraries": [{"name": format!("net.minecraftforge:forge:{FULL}")}],
        },
    });
    let installer = zip_bytes(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        (&universal, b"universal"),
    ]);
    let server = MockServer::start().await;
    super::forge::maven_de_prueba(&server.uri());
    let jar = format!("/net/minecraftforge/forge/{FULL}/forge-{FULL}-installer.jar");
    for (route, body) in [
        (
            "/net/minecraftforge/forge/maven-metadata.xml".to_owned(),
            lista_de_forge(&[
                "1.7.10-10.13.4.1558-1.7.10",
                FULL,
                "1.8.9-11.15.1.2318-1.8.9",
            ])
            .into_bytes(),
        ),
        (format!("{jar}.sha1"), sha1_hex(&installer).into_bytes()),
        (jar, installer),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
    }

    let dir = tempfile::tempdir().unwrap();
    let core = abrir_con_red(dir.path()).await;
    let pack = |forge: &str| {
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "name": "viejo", "files": [],
            "dependencies": {"minecraft": "1.7.10", "forge": forge},
        });
        let file = dir.path().join(format!("{forge}.mrpack"));
        let zip = zip_bytes(&[("modrinth.index.json", index.to_string().as_bytes())]);
        std::fs::write(&file, zip).unwrap();
        file.to_str().unwrap().to_owned()
    };
    let content = Content::new(core.clone(), ContentEndpoints::default());
    let done = content
        .install_modpack(&pack("10.13.4.1614"), None)
        .await
        .unwrap();
    let version = done.instance.game.loader_version.unwrap();

    // An old installer does not run Java.
    let java = std::path::Path::new("no-java");
    let id = install(&core, Flavor::Forge, "1.7.10", &version, java)
        .await
        .unwrap();
    assert_eq!(id, "1.7.10-Forge10.13.4.1614-1.7.10");
    // It is found again without asking the network, with either name.
    let before = server.received_requests().await.unwrap().len();
    for name in [version.as_str(), "10.13.4.1614", "10.13.4.1614-1.7.10"] {
        let found = installed_id(&core, Flavor::Forge, "1.7.10", name).await;
        assert_eq!(found.unwrap().as_ref(), Some(&id), "{name}");
    }
    assert_eq!(server.received_requests().await.unwrap().len(), before);

    // The start of a number is not its name, and neither is a build of another Minecraft.
    for other in ["10.13.4.161", "10.13.4", "11.15.1.2318"] {
        let err = content
            .install_modpack(&pack(other), None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("is not for Minecraft"), "{err}");
    }
}

/// Fabric and Quilt profiles with a foreign `id`: they never overwrite another
/// installed version.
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

    /// Ids that a hostile or broken server could return: another installed version
    /// (vanilla, Forge, the other loader's profile or another version of the same one).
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

        /// If the JSON carries a different id than the requested one, it is rejected and the
        /// other version stays intact.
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

/// I25: an instance with "the latest" is pinned to the loader version that its first
/// launch resolves; a new stable only reaches it with `update_loader`.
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

    /// A new stable comes out: the cached list expires (as if half an hour had passed).
    async fn sale_una_estable_nueva(core: &Core, server: &MockServer, flavor: Flavor) {
        let _ = std::fs::remove_dir_all(core.paths().http_cache_dir());
        manifiesto_de_mojang(core).await;
        manifiesto(server, flavor, &["0.17.0", "0.16.10"]).await;
    }

    /// Mojang manifest in the cache, with `MC` without a SHA-1: the local JSON is valid.
    async fn manifiesto_de_mojang(core: &Core) {
        let body = serde_json::json!({
            "latest": {"release": MC, "snapshot": MC},
            "versions": [{"id": MC, "type": "release", "url": "http://sin-red.invalid/v.json"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &body.to_string())
            .await;
    }

    /// What is needed to launch without a network: a fake vanilla `MC` already installed
    /// (jar and empty assets index) and an offline account.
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

    /// New instance with a fake Java (it is not run).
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

    /// Prepares the launch for real (`prepare_launch`): the version id that would be launched.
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

            // «Actualizar loader» (Update loader) moves it to the new one, with a backup first.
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

            // Already on the latest: it neither changes nor makes another backup.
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
        // `0.17.0-beta.1` is newer than the stable (the list goes from newest to oldest).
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

    /// The person moves the instance to Quilt while "Update loader" waits for its backup: the
    /// version of Fabric is not written on Quilt.
    #[tokio::test]
    async fn updating_does_not_pin_the_old_loader_version_on_a_new_loader() {
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        manifiesto(&server, Flavor::Fabric, &["0.17.0", "0.16.10"]).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        let id = crear(&core, "Race", juego(MC, LoaderKind::Fabric, "0.16.10")).await;

        // Another backup of the instance is running: the one of the update waits for it.
        let turn = crate::file_lock::take_turn(core.paths().root(), &format!("backup-{id}"), None)
            .await
            .unwrap();
        assert!(turn.is_some());
        let update = core.update_loader(&id, false, None);
        let change = async {
            // When it asks for the list, the update has already read the instance.
            while server.received_requests().await.unwrap().is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let quilt = GameVersion {
                mc: MC.into(),
                loader: LoaderKind::Quilt,
                loader_version: None,
                extra: Default::default(),
            };
            core.change_instance_version(&id, quilt, None)
                .await
                .unwrap();
            drop(turn);
        };
        let (updated, ()) = tokio::join!(update, change);

        let game = core.get_instance(&id).await.unwrap().game;
        assert_eq!(
            (game.loader, game.loader_version.as_deref()),
            (LoaderKind::Quilt, None),
            "{updated:?}"
        );
        assert_eq!(updated.unwrap_err().kind(), "invalid_input");
    }

    /// A cut loader profile is downloaded again, like a missing one.
    #[tokio::test]
    async fn a_cut_loader_profile_is_downloaded_again() {
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        manifiesto(&server, Flavor::Fabric, &["0.16.10"]).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        vanilla_falsa(&core).await;
        let id = crear(&core, "Cut", juego(MC, LoaderKind::Fabric, "0.16.10")).await;
        let version = lanzar(&core, &id).await;
        let profile = core
            .paths()
            .versions_dir()
            .join(format!("{version}/{version}.json"));
        let good = std::fs::read(&profile).unwrap();
        std::fs::write(&profile, &good[..good.len() / 2]).unwrap();

        let r = core.prepare_launch(&id, &LaunchOptions::default()).await;
        assert!(r.is_ok(), "{}", r.err().unwrap());
        assert_eq!(std::fs::read(&profile).unwrap(), good);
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
        // As an earlier Shard wrote it: `game` without `loader_version`.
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

/// Quilt publishes its list without an order (Fabric's goes from newest to oldest), and
/// whoever reads `loader_versions` takes the first one for the newest.
mod quilt_unordered_list {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::fabric::{Flavor, base_de_prueba, latest_stable};

    const MC: &str = "1.21.1";

    /// Shaped like the real one: a beta first, and the first stable is not the newest.
    const UNORDERED: &[&str] = &[
        "0.20.0-beta.9",
        "0.24.0",
        "0.9.0",
        "0.30.1",
        "0.31.0-beta.2",
        "0.20.0-beta.10",
        "0.30.2",
        "0.31.0-beta.10",
        "0.30.2-beta.1",
        "0.26.4",
    ];

    /// The metadata server of this thread answers with `versions`, in that order.
    async fn serve(versions: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        base_de_prueba(&server.uri());
        let list: Vec<_> = versions
            .iter()
            .map(|v| serde_json::json!({"loader": {"version": v}}))
            .collect();
        Mock::given(method("GET"))
            .and(path(format!("/versions/loader/{MC}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(list))
            .mount(&server)
            .await;
        server
    }

    async fn names(core: &Core, loader: LoaderKind) -> Vec<String> {
        let list = core.loader_versions(loader, MC).await.unwrap();
        list.into_iter().map(|v| v.version).collect()
    }

    #[tokio::test]
    async fn the_newest_stable_is_chosen() {
        let _server = serve(UNORDERED).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        let latest = latest_stable(&core, Flavor::Quilt, MC).await.unwrap();
        assert_eq!(latest, "0.30.2");
    }

    #[tokio::test]
    async fn without_a_stable_the_newest_beta_is_chosen() {
        let _server = serve(&["0.20.0-beta.9", "0.9.0-beta.1", "0.20.0-beta.10"]).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        let latest = latest_stable(&core, Flavor::Quilt, MC).await.unwrap();
        assert_eq!(latest, "0.20.0-beta.10");
    }

    #[tokio::test]
    async fn the_list_goes_from_newest_to_oldest() {
        let _server = serve(UNORDERED).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        assert_eq!(
            names(&core, LoaderKind::Quilt).await,
            [
                "0.31.0-beta.10",
                "0.31.0-beta.2",
                "0.30.2",
                "0.30.2-beta.1",
                "0.30.1",
                "0.26.4",
                "0.24.0",
                "0.20.0-beta.10",
                "0.20.0-beta.9",
                "0.9.0",
            ]
        );
    }

    /// A version that is not understood does not go ahead of the others, nor is it lost.
    #[tokio::test]
    async fn a_version_that_is_not_understood_goes_last() {
        let _server = serve(&["next", "0.24.0", "0.30.2"]).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        assert_eq!(
            names(&core, LoaderKind::Quilt).await,
            ["0.30.2", "0.24.0", "next"]
        );
    }

    /// Fabric's list and choice are the ones of its server, whatever its order.
    #[tokio::test]
    async fn fabric_keeps_the_order_of_its_server() {
        let _server = serve(UNORDERED).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        assert_eq!(names(&core, LoaderKind::Fabric).await, UNORDERED);
        let latest = latest_stable(&core, Flavor::Fabric, MC).await.unwrap();
        assert_eq!(latest, "0.24.0");
    }

    /// "Update loader" goes up to the newest stable, and never down from it or from a newer
    /// beta chosen by hand.
    #[tokio::test]
    async fn update_loader_only_goes_up() {
        let _server = serve(UNORDERED).await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;
        for (from, updated) in [
            ("0.24.0", true),
            ("0.30.2-beta.1", true),
            ("0.30.2", false),
            ("0.31.0-beta.2", false),
        ] {
            let instance = core
                .create_instance(NewInstance {
                    name: from.into(),
                    game: juego(MC, LoaderKind::Quilt, from),
                })
                .await
                .unwrap();
            let u = core.update_loader(&instance.id, false, None).await.unwrap();
            assert_eq!((u.to.as_str(), u.updated), ("0.30.2", updated), "{from}");
            let saved = core.get_instance(&instance.id).await.unwrap();
            assert_eq!(
                saved.game.loader_version.as_deref(),
                Some(if updated { "0.30.2" } else { from })
            );
        }
    }
}

/// Snapshots from before 2019-06 have spaces in their id ("1.14.2 Pre-Release 4").
mod mc_id_with_spaces {
    use super::*;
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::super::fabric::base_de_prueba;

    const MC: &str = "1.14.2 Pre-Release 4";
    const LOADER: &str = "0.16.10";

    /// The path as a server reads it: only `%XX` is decoded. In a path, `+` is a plus sign
    /// (RFC 3986), and Fabric's documentation asks for `1.14%20Pre-Release%205`.
    fn decoded(req: &Request) -> String {
        req.url
            .path_segments()
            .unwrap()
            .map(|s| s.replace("%20", " "))
            .collect::<Vec<_>>()
            .join("/")
    }

    #[tokio::test]
    async fn its_fabric_list_and_profile_arrive() {
        let server = MockServer::start().await;
        base_de_prueba(&format!("{}/v2", server.uri()));
        Mock::given(|_: &Request| true)
            .respond_with(|req: &Request| {
                let asked = decoded(req);
                if asked == format!("v2/versions/loader/{MC}") {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!([
                        {"loader": {"version": LOADER, "stable": true}}
                    ]))
                } else if asked == format!("v2/versions/loader/{MC}/{LOADER}/profile/json") {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "id": format!("fabric-loader-{LOADER}-{MC}"), "inheritsFrom": MC,
                    }))
                } else {
                    // A game version it does not know.
                    ResponseTemplate::new(400)
                }
            })
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_con_red(dir.path()).await;

        let list = core.loader_versions(LoaderKind::Fabric, MC).await;
        let profile = core
            .prepare_loader(&GameVersion {
                mc: MC.into(),
                loader: LoaderKind::Fabric,
                loader_version: Some(LOADER.into()),
                extra: Default::default(),
            })
            .await;
        let asked: Vec<String> = (server.received_requests().await.unwrap().iter())
            .map(|r| r.url.path().to_owned())
            .collect();
        assert!(
            list.is_ok() && profile.is_ok(),
            "list: {list:?}\nprofile: {profile:?}\nasked: {asked:#?}"
        );
        assert_eq!(list.unwrap()[0].version, LOADER);
        assert_eq!(profile.unwrap(), format!("fabric-loader-{LOADER}-{MC}"));
    }
}

/// With a Minecraft that they do not support, Fabric answers 400 and Quilt 404, not an empty list.
#[tokio::test]
async fn a_minecraft_without_fabric_or_quilt_is_a_version_not_found() {
    use super::fabric::base_de_prueba;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    base_de_prueba(&server.uri());
    for (mc, status, body) in [
        ("1.8.9", 400, "[]"),
        ("1.12.2", 404, r#"{"message":"not found"}"#),
        ("1.21.1", 403, "[]"),
    ] {
        Mock::given(path(format!("/versions/loader/{mc}")))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&server)
            .await;
    }
    let dir = tempfile::tempdir().unwrap();
    let core = abrir_con_red(dir.path()).await;
    for (loader, mc, kind) in [
        (LoaderKind::Fabric, "1.8.9", "version_not_found"),
        (LoaderKind::Quilt, "1.12.2", "version_not_found"),
        // Any other answer says nothing about the version.
        (LoaderKind::Fabric, "1.21.1", "http_status"),
    ] {
        let err = core.loader_versions(loader, mc).await.unwrap_err();
        assert_eq!(err.kind(), kind, "{mc}: {err}");
    }
}

/// Without the promotions (their server is not the one of the build list) nobody knows which Forge
/// is the stable one: "Update loader" does not move an instance to the newest build. The first launch
/// does use it, and pins it: the next ones do not change the build, nor wait for that server.
#[tokio::test]
async fn without_promotions_the_newest_forge_is_not_the_stable_one() {
    const PROMOTIONS: &str =
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
    for with_promotions in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let core = abrir(dir.path()).await;
        super::forge::sembrar_cache(&core, &["1.20.1-47.3.0", "1.20.1-47.4.9"]).await;
        if with_promotions {
            let promotions =
                r#"{"promos":{"1.20.1-recommended":"47.3.0","1.20.1-latest":"47.4.9"}}"#;
            core.http().seed_cache(PROMOTIONS, promotions).await;
        }
        let new = |loader_version: Option<&str>| NewInstance {
            name: "pack".into(),
            game: GameVersion {
                loader_version: loader_version.map(str::to_owned),
                ..forge("1.20.1", "")
            },
        };
        let saved = async |id: &str| core.get_instance(id).await.unwrap().game.loader_version;

        let i = core.create_instance(new(Some("47.3.0"))).await.unwrap();
        let update = core.update_loader(&i.id, false, None).await;
        match update {
            Ok(u) => assert!(with_promotions && !u.updated, "{u:?}"),
            Err(e) => assert!(!with_promotions && e.kind() == "offline", "{e}"),
        }
        assert_eq!(saved(&i.id).await.as_deref(), Some("47.3.0"));

        // Both builds are installed.
        for v in ["47.3.0", "47.4.9"] {
            let json = format!(r#"{{"id":"forge-{v}","inheritsFrom":"1.20.1","libraries":[]}}"#);
            core.save_version_json(json.as_bytes()).await.unwrap();
            let installers = core.paths().installers_dir();
            std::fs::create_dir_all(&installers).unwrap();
            let jar = crate::testutil::zip_bytes(&[("version.json", json.as_bytes())]);
            std::fs::write(
                installers.join(format!("forge-1.20.1-{v}-installer.jar")),
                jar,
            )
            .unwrap();
        }
        let mut i = core.create_instance(new(None)).await.unwrap();
        let launched = core.prepare_instance_loader(&mut i).await.unwrap();
        let expected = if with_promotions {
            ("forge-47.3.0", Some("47.3.0"))
        } else {
            ("forge-47.4.9", Some("47.4.9"))
        };
        assert_eq!((launched.as_str(), saved(&i.id).await.as_deref()), expected);
    }
}
