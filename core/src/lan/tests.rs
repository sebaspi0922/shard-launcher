//! e4mc with a fake Modrinth (wiremock) and the log reader. No real network.

use std::sync::Arc;
use std::time::Duration;

use proptest::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::content::{ContentEndpoints, load_index};
use crate::instance::{Instance, NewInstance};
use crate::net::RetryPolicy;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::testutil::{sha1_hex, zip_bytes};
use crate::{Core, Options};

const FABRIC_API: &str = "P7dR8mSH";

struct Env {
    server: MockServer,
    core: Core,
    content: Content,
    _dir: tempfile::TempDir,
}

async fn env_con(offline: bool) -> Env {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline,
        retry: Some(RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(2),
        }),
        ..Options::default()
    })
    .await
    .unwrap();
    let content = core
        .content()
        .with_endpoints(ContentEndpoints {
            modrinth: format!("{}/v2", server.uri()),
            curseforge: format!("{}/cf/v1", server.uri()),
        })
        .with_extra_download_hosts(vec!["127.0.0.1".into()]);
    Env {
        server,
        core,
        content,
        _dir: dir,
    }
}

/// A file of a Modrinth version.
struct Build {
    id: &'static str,
    project: &'static str,
    number: &'static str,
    file: &'static str,
    loaders: &'static [&'static str],
    games: &'static [&'static str],
    deps: &'static [&'static str],
}

fn datos(b: &Build) -> Vec<u8> {
    format!("jar de {}", b.file).into_bytes()
}

fn version_json(server: &MockServer, b: &Build) -> Value {
    let data = datos(b);
    json!({
        "id": b.id,
        "project_id": b.project,
        "name": b.number,
        "version_number": b.number,
        "game_versions": b.games,
        "loaders": b.loaders,
        "version_type": "release",
        "date_published": "2026-10-01T00:00:00Z",
        "files": [{
            "hashes": {"sha1": sha1_hex(&data), "sha512": "x"},
            "url": format!("{}/files/{}", server.uri(), b.file),
            "filename": b.file,
            "primary": true,
            "size": data.len(),
        }],
        "dependencies": b.deps.iter().map(|p| json!({
            "project_id": p, "version_id": null, "dependency_type": "required"
        })).collect::<Vec<_>>(),
    })
}

/// The e4mc 6.2.3 builds as Modrinth publishes them (with fewer Minecraft versions): Fabric
/// up to 1.21.11, the `-modern` for 26.x, Forge up to 1.20.4 and NeoForge.
const E4MC: &[Build] = &[
    Build {
        id: "8wsUJ306",
        project: E4MC_PROJECT,
        number: "6.2.3-fabric",
        file: "e4mc-fabric-6.2.3.jar",
        loaders: &["fabric", "quilt"],
        games: &["1.18", "1.20.1", "1.21.1", "1.21.4", "1.21.11"],
        deps: &[FABRIC_API],
    },
    Build {
        id: "RNDvrMAd",
        project: E4MC_PROJECT,
        number: "6.2.3-fabric-modern",
        file: "e4mc-fabric-6.2.3-modern.jar",
        loaders: &["fabric", "quilt"],
        games: &["26.1", "26.1.1", "26.2", "26.3"],
        deps: &[FABRIC_API],
    },
    Build {
        id: "VYizGDdc",
        project: E4MC_PROJECT,
        number: "6.2.3-forge",
        file: "e4mc-forge-6.2.3.jar",
        loaders: &["forge"],
        games: &["1.18.2", "1.20.1", "1.20.4"],
        deps: &[],
    },
    Build {
        id: "HXD8kS5O",
        project: E4MC_PROJECT,
        number: "6.2.3-neoforge",
        file: "e4mc-neoforge-6.2.3.jar",
        loaders: &["neoforge"],
        games: &["1.20.2", "1.21.1", "1.21.4", "26.1"],
        deps: &[],
    },
];

const FABRIC_API_BUILDS: &[Build] = &[
    Build {
        id: "fapi-1214",
        project: FABRIC_API,
        number: "0.119.2+1.21.4",
        file: "fabric-api-0.119.2+1.21.4.jar",
        loaders: &["fabric"],
        games: &["1.21.4"],
        deps: &[],
    },
    Build {
        id: "fapi-12111",
        project: FABRIC_API,
        number: "0.141.0+1.21.11",
        file: "fabric-api-0.141.0+1.21.11.jar",
        loaders: &["fabric"],
        games: &["1.21.11"],
        deps: &[],
    },
    Build {
        id: "fapi-261",
        project: FABRIC_API,
        number: "0.140.0+26.1",
        file: "fabric-api-0.140.0+26.1.jar",
        loaders: &["fabric"],
        games: &["26.1"],
        deps: &[],
    },
];

async fn mount_project(server: &MockServer, id: &str, slug: &str, title: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": id, "slug": slug, "title": title,
            "description": "d", "project_type": "mod", "downloads": 5, "followers": 1,
            "categories": [], "icon_url": null,
        })))
        .mount(server)
        .await;
}

/// Fake Modrinth with e4mc (its four builds) and Fabric API. Like the real one, the list of
/// versions is filtered again on the client (here it is not filtered on the server).
async fn modrinth(server: &MockServer) {
    mount_project(server, E4MC_PROJECT, "e4mc", "e4mc").await;
    mount_project(server, FABRIC_API, "fabric-api", "Fabric API").await;
    for (project, builds) in [(E4MC_PROJECT, E4MC), (FABRIC_API, FABRIC_API_BUILDS)] {
        let list: Vec<Value> = builds.iter().map(|b| version_json(server, b)).collect();
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{project}/version")))
            .respond_with(ResponseTemplate::new(200).set_body_json(list))
            .mount(server)
            .await;
        for b in builds {
            Mock::given(method("GET"))
                .and(path(format!("/v2/version/{}", b.id)))
                .respond_with(ResponseTemplate::new(200).set_body_json(version_json(server, b)))
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/files/{}", b.file)))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(datos(b)))
                .mount(server)
                .await;
        }
    }
}

async fn instancia(env: &Env, mc: &str, loader: LoaderKind) -> Instance {
    env.core
        .create_instance(NewInstance {
            name: format!("Amigos {mc} {}", loader.as_str()),
            game: GameVersion {
                mc: mc.into(),
                loader,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap()
}

/// The files in `mods/`, sorted.
fn mods(env: &Env, inst: &Instance) -> Vec<String> {
    let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn todo(switch_to_fabric: bool) -> LanSetupOptions {
    LanSetupOptions {
        switch_to_fabric,
        ..LanSetupOptions::default()
    }
}

// ---- Instalar ----

#[tokio::test]
async fn elige_la_build_de_cada_loader_y_version() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let casos = [
        (
            "1.21.4",
            LoaderKind::Fabric,
            vec!["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"],
        ),
        (
            "26.1",
            LoaderKind::Fabric,
            vec![
                "e4mc-fabric-6.2.3-modern.jar",
                "fabric-api-0.140.0+26.1.jar",
            ],
        ),
        (
            "1.21.4",
            LoaderKind::NeoForge,
            vec!["e4mc-neoforge-6.2.3.jar"],
        ),
        ("1.20.1", LoaderKind::Forge, vec!["e4mc-forge-6.2.3.jar"]),
    ];
    for (mc, loader, esperados) in casos {
        let inst = instancia(&env, mc, loader).await;
        let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        assert!(r.changed && !r.switched_to_fabric && r.backup.is_none());
        assert_eq!(mods(&env, &inst), esperados, "{mc} {}", loader.as_str());
        let e4mc = esperados[0];
        assert_eq!(
            r.status,
            LanStatus {
                instance_id: inst.id.clone(),
                installed: true,
                enabled: true,
                compatible: Some(true),
                file: Some(e4mc.into()),
                version: E4MC
                    .iter()
                    .find(|b| b.file == e4mc)
                    .map(|b| b.number.to_owned()),
            }
        );
        // Fabric API goes as a dependency, not as what was requested.
        let install = r.install.unwrap();
        let deps: Vec<&str> = install
            .installed
            .iter()
            .filter(|i| i.dependency)
            .map(|i| i.project_id.as_str())
            .collect();
        let con_fabric_api = loader == LoaderKind::Fabric;
        assert_eq!(
            deps,
            if con_fabric_api {
                vec![FABRIC_API]
            } else {
                vec![]
            }
        );
        // Where it comes from is recorded: `lan_status` finds it.
        assert_eq!(env.content.lan_status(&inst.id).await.unwrap(), r.status);
    }
}

#[tokio::test]
async fn sin_build_para_forge_nuevo_da_su_error_y_no_toca_nada() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.1", LoaderKind::Forge).await;
    let e = env
        .content
        .lan_setup(&inst.id, todo(true))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "lan_unsupported");
    assert_eq!(e.to_string(), "e4mc has no build for forge 1.21.1");
    assert!(mods(&env, &inst).is_empty());
    // A loader without Modrinth mods has no build either.
    let laby = instancia(&env, "1.21.4", LoaderKind::LabyMod).await;
    let e = env
        .content
        .lan_setup(&laby.id, todo(true))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "lan_unsupported");
}

#[tokio::test]
async fn vanilla_pasa_a_fabric_con_copia_solo_si_se_pide() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Vanilla).await;

    // Without permission to change the loader: nothing changes.
    let e = env
        .content
        .lan_setup(&inst.id, todo(false))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input");
    assert!(e.to_string().contains("Fabric"), "{e}");

    // Plan only: neither.
    let plan = env
        .content
        .lan_setup(
            &inst.id,
            LanSetupOptions {
                switch_to_fabric: true,
                dry_run: true,
                backup_label: None,
            },
        )
        .await
        .unwrap();
    assert!(plan.changed && plan.switched_to_fabric && plan.backup.is_none());
    let ahora = env.core.get_instance(&inst.id).await.unwrap();
    assert_eq!(ahora.game.loader, LoaderKind::Vanilla);
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    assert!(mods(&env, &inst).is_empty());

    let r = env.content.lan_setup(&inst.id, todo(true)).await.unwrap();
    assert!(r.changed && r.switched_to_fabric);
    let ahora = env.core.get_instance(&inst.id).await.unwrap();
    assert_eq!(
        ahora.game,
        GameVersion {
            mc: "1.21.4".into(),
            loader: LoaderKind::Fabric,
            loader_version: None,
            extra: Default::default(),
        }
    );
    let copias = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(copias.len(), 1);
    assert_eq!(r.backup.as_ref().map(|b| &b.id), Some(&copias[0].id));
    assert_eq!(copias[0].label.as_deref(), Some(BACKUP_LABEL));
    assert_eq!(
        mods(&env, &inst),
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"]
    );
    assert!(r.status.enabled);
}

#[tokio::test]
async fn repetir_no_cambia_nada() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Vanilla).await;
    let primera = env.content.lan_setup(&inst.id, todo(true)).await.unwrap();
    assert!(primera.changed);
    let index_path = env.content.index_path(&inst.id).unwrap();
    let antes = (
        mods(&env, &inst),
        load_index(&index_path).await.unwrap(),
        env.core.get_instance(&inst.id).await.unwrap(),
        env.core.list_backups(&inst.id).await.unwrap().len(),
    );

    let otra = env.content.lan_setup(&inst.id, todo(true)).await.unwrap();
    assert!(!otra.changed && !otra.switched_to_fabric && !otra.reenabled);
    assert!(otra.install.is_none() && otra.backup.is_none());
    assert_eq!(otra.status, primera.status);
    let despues = (
        mods(&env, &inst),
        load_index(&index_path).await.unwrap(),
        env.core.get_instance(&inst.id).await.unwrap(),
        env.core.list_backups(&inst.id).await.unwrap().len(),
    );
    assert_eq!(antes, despues);
}

#[tokio::test]
async fn quitar_lo_desactiva_sin_borrarlo_y_preparar_lo_vuelve_a_activar() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "26.1", LoaderKind::Fabric).await;

    // Without e4mc, removing it does nothing.
    let nada = env.content.lan_off(&inst.id).await.unwrap();
    assert!(!nada.installed && !nada.enabled);

    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    let off = env.content.lan_off(&inst.id).await.unwrap();
    assert!(off.installed && !off.enabled);
    assert_eq!(
        mods(&env, &inst),
        [
            "e4mc-fabric-6.2.3-modern.jar.disabled",
            "fabric-api-0.140.0+26.1.jar"
        ]
    );
    // Twice is the same.
    assert_eq!(env.content.lan_off(&inst.id).await.unwrap(), off);

    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(r.changed && r.reenabled && r.install.is_none());
    assert!(r.status.enabled);
    assert_eq!(
        mods(&env, &inst),
        [
            "e4mc-fabric-6.2.3-modern.jar",
            "fabric-api-0.140.0+26.1.jar"
        ]
    );
}

/// Changes the instance's game the way the change-version dialog leaves it (without touching
/// `mods/`), without going through validation, which asks the network for the manifests.
async fn cambiar_juego(env: &Env, inst: &Instance, mc: &str, loader: LoaderKind) {
    env.core
        .update_instance(&inst.id, |i| {
            i.game = GameVersion {
                mc: mc.into(),
                loader,
                loader_version: None,
                extra: Default::default(),
            }
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn pasar_a_vanilla_deja_de_estar_listo() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    let con_e4mc = mods(&env, &inst);
    cambiar_juego(&env, &inst, "1.21.4", LoaderKind::Vanilla).await;

    // Vanilla does not load e4mc even if the file is active.
    let st = env.content.lan_status(&inst.id).await.unwrap();
    assert!(st.installed && !st.enabled, "{st:?}");
    // Without permission to go back to Fabric it is not ready: it says so, it does not give
    // `changed: false`.
    let e = env
        .content
        .lan_setup(&inst.id, todo(false))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input");

    // With permission, it goes back to Fabric with a backup and reuses the jar that was already
    // there.
    let r = env.content.lan_setup(&inst.id, todo(true)).await.unwrap();
    assert!(r.changed && r.switched_to_fabric && r.backup.is_some());
    assert!(r.install.is_none() && r.removed.is_empty() && r.status.enabled);
    assert_eq!(
        env.core.get_instance(&inst.id).await.unwrap().game.loader,
        LoaderKind::Fabric
    );
    assert_eq!(mods(&env, &inst), con_e4mc);
}

#[tokio::test]
async fn en_vanilla_no_reactiva_sin_volver_a_fabric() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    env.content.lan_off(&inst.id).await.unwrap();
    cambiar_juego(&env, &inst, "1.21.4", LoaderKind::Vanilla).await;
    let antes = mods(&env, &inst);
    let e = env
        .content
        .lan_setup(&inst.id, todo(false))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input");
    assert_eq!(mods(&env, &inst), antes);
    assert!(antes.contains(&"e4mc-fabric-6.2.3.jar.disabled".to_owned()));
}

#[tokio::test]
async fn al_subir_de_version_cambia_la_build_que_no_sirve() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    cambiar_juego(&env, &inst, "26.1", LoaderKind::Fabric).await;

    // The plan says what it would remove, without touching anything.
    let plan = env
        .content
        .lan_setup(
            &inst.id,
            LanSetupOptions {
                dry_run: true,
                ..LanSetupOptions::default()
            },
        )
        .await
        .unwrap();
    assert!(plan.changed && plan.install.is_none());
    assert_eq!(
        plan.removed,
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"]
    );
    assert!(mods(&env, &inst).contains(&"e4mc-fabric-6.2.3.jar".to_owned()));

    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(r.changed && !r.switched_to_fabric);
    assert_eq!(
        r.removed,
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"]
    );
    assert_eq!(
        r.status.file.as_deref(),
        Some("e4mc-fabric-6.2.3-modern.jar")
    );
    assert!(r.status.enabled);
    let ahora = mods(&env, &inst);
    assert!(
        ahora.contains(&"e4mc-fabric-6.2.3-modern.jar".to_owned()),
        "{ahora:?}"
    );
    assert!(
        !ahora.iter().any(|f| f.starts_with("e4mc-fabric-6.2.3.jar")),
        "{ahora:?}"
    );
    // Fabric API for 1.21.4 is "already installed" for the installer; it is replaced too.
    assert!(
        ahora.contains(&"fabric-api-0.140.0+26.1.jar".to_owned()),
        "{ahora:?}"
    );
    assert!(
        !ahora.iter().any(|f| f.starts_with("fabric-api-0.119.2")),
        "{ahora:?}"
    );
    // And now it is ready.
    let otra = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(!otra.changed);
}

/// The old e4mc and Fabric API are removed before downloading the new ones: if the download fails,
/// they are back as they were.
#[tokio::test]
async fn if_the_download_fails_the_old_files_stay() {
    let env = env_con(false).await;
    Mock::given(method("GET"))
        .and(path("/files/fabric-api-0.140.0+26.1.jar"))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1)
        .mount(&env.server)
        .await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    env.content
        .set_enabled(&inst.id, "mod/e4mc-fabric-6.2.3.jar", false)
        .await
        .unwrap();
    cambiar_juego(&env, &inst, "26.1", LoaderKind::Fabric).await;
    let before = mods(&env, &inst);
    let listed = env.content.list(&inst.id).await.unwrap();

    env.content
        .lan_setup(&inst.id, todo(false))
        .await
        .unwrap_err();
    assert_eq!(mods(&env, &inst), before);
    let now = env.content.list(&inst.id).await.unwrap();
    assert_eq!(
        serde_json::to_value(now).unwrap(),
        serde_json::to_value(listed).unwrap()
    );
}

/// An e4mc that was off and fits is turned on before Fabric API is downloaded: if that fails, it is
/// off again.
#[tokio::test]
async fn if_the_download_fails_an_e4mc_that_was_off_stays_off() {
    let env = env_con(false).await;
    Mock::given(method("GET"))
        .and(path("/files/fabric-api-0.141.0+1.21.11.jar"))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1)
        .mount(&env.server)
        .await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    env.content
        .set_enabled(&inst.id, "mod/e4mc-fabric-6.2.3.jar", false)
        .await
        .unwrap();
    // The same e4mc is for both versions; Fabric API is not.
    cambiar_juego(&env, &inst, "1.21.11", LoaderKind::Fabric).await;
    let before = mods(&env, &inst);

    env.content
        .lan_setup(&inst.id, todo(false))
        .await
        .unwrap_err();
    assert_eq!(mods(&env, &inst), before);
}

/// The instance is deleted while the new files are downloaded: putting the old ones back does not
/// make its folder again, or it could not come back from the trash with its own id.
#[tokio::test]
async fn a_failed_setup_of_a_deleted_instance_leaves_nothing() {
    let env = env_con(false).await;
    let url = "/files/fabric-api-0.140.0+26.1.jar";
    Mock::given(method("GET"))
        .and(path(url))
        .respond_with(ResponseTemplate::new(503).set_delay(Duration::from_millis(500)))
        .with_priority(1)
        .mount(&env.server)
        .await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    cambiar_juego(&env, &inst, "26.1", LoaderKind::Fabric).await;

    let delete = async {
        loop {
            let asked = env.server.received_requests().await.unwrap();
            if asked.iter().any(|r| r.url.path() == url) {
                break env.core.delete_instance(&inst.id).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (trashed, setup) = tokio::join!(delete, env.content.lan_setup(&inst.id, todo(false)));
    setup.unwrap_err();
    let left = env.core.paths().instances_dir().join(&inst.id);
    assert!(!left.exists(), "its folder is there again");
    let back = env.core.restore_instance(&trashed.trash_id).await.unwrap();
    assert_eq!(back.id, inst.id);
}

/// 26.3 → 26.4: the active jar says `minecraft >=26.1-` and Fabric would load it, but its
/// author does not list 26.4 and the game crashes with it.
#[tokio::test]
async fn an_active_build_that_does_not_fit_the_instance_is_not_ready() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    for (mc, loader, unsupported) in [
        ("26.4", LoaderKind::Fabric, true),
        ("26.4.1", LoaderKind::Quilt, true),
        ("26.1", LoaderKind::Forge, true),
        // There is a build that fits: `lan_setup` changes it.
        ("1.21.11", LoaderKind::Fabric, false),
        ("26.1", LoaderKind::NeoForge, false),
    ] {
        let inst = instancia(&env, "26.1", LoaderKind::Fabric).await;
        env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        cambiar_juego(&env, &inst, mc, loader).await;
        let before = mods(&env, &inst);

        let st = env.content.lan_status(&inst.id).await.unwrap();
        assert!(
            st.installed && !st.enabled,
            "{mc} {}: {st:?}",
            loader.as_str()
        );
        assert_eq!(st.compatible, Some(false));
        assert_eq!(st.file.as_deref(), Some("e4mc-fabric-6.2.3-modern.jar"));
        assert_eq!(mods(&env, &inst), before, "the status touches nothing");

        let r = env.content.lan_setup(&inst.id, todo(false)).await;
        if unsupported {
            assert_eq!(r.unwrap_err().kind(), "lan_unsupported");
            assert_eq!(mods(&env, &inst), before);
        } else {
            let r = r.unwrap();
            assert!(
                r.removed
                    .contains(&"e4mc-fabric-6.2.3-modern.jar".to_owned())
            );
            assert!(r.status.enabled, "{:?}", r.status);
            assert!(env.content.lan_status(&inst.id).await.unwrap().enabled);
        }
    }
}

/// Without proof it is not called incompatible: Modrinth down, or a build it no longer has.
#[tokio::test]
async fn without_an_answer_from_modrinth_the_active_build_stays_ready() {
    for gone in [false, true] {
        let env = env_con(false).await;
        modrinth(&env.server).await;
        let inst = instancia(&env, "26.1", LoaderKind::Fabric).await;
        env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        cambiar_juego(&env, &inst, "26.4", LoaderKind::Fabric).await;
        env.server.reset().await;
        if gone {
            // The list answers, without that build; its own entry is a 404.
            Mock::given(method("GET"))
                .and(path(format!("/v2/project/{E4MC_PROJECT}/version")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(&env.server)
                .await;
        }
        let st = env.content.lan_status(&inst.id).await.unwrap();
        assert!(st.enabled && st.compatible.is_none(), "gone {gone}: {st:?}");
    }
}

/// Modrinth accepts the connection and does not answer: the tab does not wait for it.
#[tokio::test]
async fn a_slow_modrinth_does_not_hold_the_status() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "26.1", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    cambiar_juego(&env, &inst, "26.4", LoaderKind::Fabric).await;
    env.server.reset().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(120)))
        .mount(&env.server)
        .await;
    let st = tokio::time::timeout(Duration::from_secs(60), env.content.lan_status(&inst.id))
        .await
        .expect("bounded wait")
        .unwrap();
    assert!(st.enabled && st.compatible.is_none(), "{st:?}");
}

#[tokio::test]
async fn con_la_misma_build_de_e4mc_cambia_la_fabric_api_vieja() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    // The same e4mc build lists 1.21.4 and 1.21.11: only Fabric API no longer fits.
    cambiar_juego(&env, &inst, "1.21.11", LoaderKind::Fabric).await;

    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(r.changed && !r.reenabled);
    assert_eq!(r.removed, ["fabric-api-0.119.2+1.21.4.jar"]);
    assert_eq!(
        mods(&env, &inst),
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.141.0+1.21.11.jar"]
    );
    assert!(r.status.enabled);
    let otra = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(!otra.changed);
}

/// The download of the new Fabric API fails after the old one was removed: the next try installs
/// it, it does not say that e4mc is ready without it.
#[tokio::test]
async fn a_retry_after_a_failed_fabric_api_download_installs_it() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    cambiar_juego(&env, &inst, "1.21.11", LoaderKind::Fabric).await;
    Mock::given(method("GET"))
        .and(path("/files/fabric-api-0.141.0+1.21.11.jar"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&env.server)
        .await;
    env.content
        .lan_setup(&inst.id, todo(false))
        .await
        .unwrap_err();

    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert_eq!(
        mods(&env, &inst),
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.141.0+1.21.11.jar"],
        "changed: {}, enabled: {}",
        r.changed,
        r.status.enabled
    );
}

/// e4mc turned off and Fabric API deleted: preparing again brings back both.
#[tokio::test]
async fn preparing_again_brings_back_a_deleted_fabric_api() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    env.content.lan_off(&inst.id).await.unwrap();
    env.content
        .remove(&inst.id, "mod/fabric-api-0.119.2+1.21.4.jar")
        .await
        .unwrap();

    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert_eq!(
        mods(&env, &inst),
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"],
        "changed: {}, enabled: {}",
        r.changed,
        r.status.enabled
    );
}

/// The status agrees with what preparing would do: without the right Fabric API active, e4mc does
/// not start and it is not ready.
#[tokio::test]
async fn without_its_fabric_api_e4mc_is_not_ready() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let file = "mod/fabric-api-0.119.2+1.21.4.jar";
    // 1.21.1 has e4mc, but no Fabric API.
    for case in ["1.21.11", "1.21.1", "off", "missing"] {
        let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
        let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        assert!(r.status.enabled);
        match case {
            "off" => drop(env.content.set_enabled(&inst.id, file, false).await),
            "missing" => drop(env.content.remove(&inst.id, file).await),
            mc => cambiar_juego(&env, &inst, mc, LoaderKind::Fabric).await,
        }

        let st = env.content.lan_status(&inst.id).await.unwrap();
        assert!(st.installed && !st.enabled, "{case}: {st:?}");
        assert_eq!(st.compatible, Some(true), "{case}");
        match env.content.lan_setup(&inst.id, todo(false)).await {
            Ok(r) => assert!(r.changed && r.status.enabled, "{case}: {:?}", r.status),
            Err(e) => assert_eq!((case, e.kind()), ("1.21.1", "lan_unsupported")),
        }
    }
}

/// Fabric API is there but turned off: e4mc does not start without it, so preparing turns it on,
/// as it does with e4mc itself.
#[tokio::test]
async fn preparing_turns_on_a_disabled_fabric_api() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let file = "mod/fabric-api-0.119.2+1.21.4.jar";
    for with_e4mc in [false, true] {
        let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
        if with_e4mc {
            env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        } else {
            env.content
                .install(&inst.id, Source::Modrinth, FABRIC_API, None, None)
                .await
                .unwrap();
        }
        env.content
            .set_enabled(&inst.id, file, false)
            .await
            .unwrap();

        let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        assert_eq!(
            mods(&env, &inst),
            ["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"],
            "with e4mc: {with_e4mc}, changed: {}, enabled: {}",
            r.changed,
            r.status.enabled
        );
        assert!(r.changed && r.removed.is_empty());
        let again = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        assert!(!again.changed);
    }
}

/// A Fabric API added by hand is enough: nothing else is installed.
#[tokio::test]
async fn a_fabric_api_added_by_hand_counts() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    let file = "mod/fabric-api-0.119.2+1.21.4.jar";
    env.content
        .set_enabled(&inst.id, file, false)
        .await
        .unwrap();
    let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
    let jar = |meta: Value| zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())]);
    let e4mc = json!({
        "schemaVersion": 1, "id": "e4mc_minecraft", "version": "6.2.3",
        "depends": {"fabricloader": ">=0.15", "minecraft": ">=1.18", "fabric-api": "*"},
    });
    std::fs::write(dir.join("e4mc-fabric-6.2.3.jar"), jar(e4mc)).unwrap();
    let by_hand = dir.join("my-fabric-api.jar");
    let fabric_api = json!({"schemaVersion": 1, "id": "fabric-api", "version": "0.119.2"});
    std::fs::write(&by_hand, jar(fabric_api)).unwrap();

    // With Modrinth's turned off, and without it.
    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(!r.changed);
    env.content.remove(&inst.id, file).await.unwrap();
    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(!r.changed);

    std::fs::remove_file(by_hand).unwrap();
    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(r.changed && r.install.is_some());
    assert_eq!(
        mods(&env, &inst),
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"]
    );
}

/// An e4mc that the person put in `mods/` publishes the world too: it is seen, turning e4mc off
/// turns it off, and preparing leaves only Shard's active.
#[tokio::test]
async fn an_e4mc_added_by_hand_is_seen_and_turned_off() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    // Its id changed in 6.0.
    let jar = |id: &str, version: &str| {
        let meta = json!({"schemaVersion": 1, "id": id, "version": version});
        zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())])
    };
    let (new, old) = (jar("e4mc", "6.2.2"), jar("e4mc_minecraft", "5.5.4"));
    for (jar, setup_first) in [(&new, false), (&new, true), (&old, false), (&old, true)] {
        let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
        let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
        std::fs::create_dir_all(&dir).unwrap();
        if setup_first {
            env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        }
        std::fs::write(dir.join("e4mc-mine.jar"), jar).unwrap();
        let st = env.content.lan_status(&inst.id).await.unwrap();
        assert!(st.installed && st.enabled, "{st:?}");

        let off = env.content.lan_off(&inst.id).await.unwrap();
        assert!(off.installed && !off.enabled, "{off:?}");
        let left = mods(&env, &inst);
        assert!(
            !left
                .iter()
                .any(|f| f.starts_with("e4mc") && f.ends_with(".jar")),
            "{left:?}"
        );

        env.content
            .set_enabled(&inst.id, "mod/e4mc-mine.jar", true)
            .await
            .unwrap();
        let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        assert!(r.changed && r.removed.is_empty() && r.status.enabled);
        assert_eq!(
            mods(&env, &inst),
            [
                "e4mc-fabric-6.2.3.jar",
                "e4mc-mine.jar.disabled",
                "fabric-api-0.119.2+1.21.4.jar"
            ]
        );
        let again = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        assert!(!again.changed);
    }
}

/// The files added by hand are the ones Modrinth gives, and they are turned off: preparing
/// takes them as they are and turns them on.
#[tokio::test]
async fn preparing_turns_on_the_same_files_added_by_hand() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
    std::fs::create_dir_all(&dir).unwrap();
    for b in [&E4MC[0], &FABRIC_API_BUILDS[0]] {
        std::fs::write(dir.join(format!("{}.disabled", b.file)), datos(b)).unwrap();
    }
    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(r.status.enabled, "{:?}", r.status);
    assert_eq!(
        mods(&env, &inst),
        ["e4mc-fabric-6.2.3.jar", "fabric-api-0.119.2+1.21.4.jar"]
    );
}

/// An old Fabric API that is turned off does nothing: with the right one active, e4mc is ready and
/// the file that the person put aside stays.
#[tokio::test]
async fn an_old_fabric_api_turned_off_does_not_count() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.11", LoaderKind::Fabric).await;
    let install = env
        .content
        .install(&inst.id, Source::Modrinth, FABRIC_API, None, None);
    install.await.unwrap();
    let old = "fabric-api-0.141.0+1.21.11.jar";
    env.content
        .set_enabled(&inst.id, &format!("mod/{old}"), false)
        .await
        .unwrap();
    let index = env.content.index_path(&inst.id).unwrap();
    let mut entries = load_index(&index).await.unwrap().files;
    env.content.remove(&inst.id, old).await.unwrap();
    cambiar_juego(&env, &inst, "1.21.4", LoaderKind::Fabric).await;
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    // Both known from Modrinth, as after the Doctor turns off a duplicate.
    let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
    std::fs::write(dir.join(format!("{old}.disabled")), b"old").unwrap();
    let mut now = load_index(&index).await.unwrap();
    now.files.append(&mut entries);
    std::fs::write(&index, serde_json::to_vec(&now).unwrap()).unwrap();

    let st = env.content.lan_status(&inst.id).await.unwrap();
    assert!(st.enabled, "{st:?}");
    let before = mods(&env, &inst);
    assert_eq!(before.len(), 3, "{before:?}");
    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(!r.changed && r.removed.is_empty());
    assert_eq!(mods(&env, &inst), before);
}

/// An e4mc added by hand that the game cannot load here, or not without what it asks for, is not
/// ready, and preparing puts it right. Modrinth's next to it is the one that counts.
#[tokio::test]
async fn an_e4mc_added_by_hand_that_does_not_work_here_is_not_ready() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let fabric = |depends: Value| {
        let meta = json!({
            "schemaVersion": 1, "id": "e4mc_minecraft", "version": "6.2.3", "depends": depends,
        });
        zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())])
    };
    let neoforge = zip_bytes(&[(
        "META-INF/neoforge.mods.toml",
        b"modLoader = \"javafml\"\nloaderVersion = \"*\"\nlicense = \"MIT\"\n\
          [[mods]]\nmodId = \"e4mc_minecraft\"\nversion = \"6.2.3\"\n",
    )]);
    for (case, jar, works) in [
        ("other loader", neoforge, false),
        (
            "other Minecraft",
            fabric(json!({"minecraft": ">=26.1-"})),
            false,
        ),
        ("no Fabric API", fabric(json!({"fabric-api": "*"})), false),
        ("right", fabric(json!({"minecraft": ">=1.18"})), true),
    ] {
        let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
        let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
        std::fs::create_dir_all(&dir).unwrap();
        // Before Modrinth's in the list.
        let by_hand = dir.join("a-e4mc.jar");
        std::fs::write(&by_hand, &jar).unwrap();
        let st = env.content.lan_status(&inst.id).await.unwrap();
        assert!(st.installed && st.enabled == works, "{case}: {st:?}");
        assert_eq!(st.compatible, None, "{case}");

        let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        assert!(r.changed && r.status.enabled, "{case}: {:?}", r.status);
        std::fs::write(&by_hand, &jar).unwrap();
        let st = env.content.lan_status(&inst.id).await.unwrap();
        assert!(st.enabled, "{case}, with Modrinth's: {st:?}");
    }
}

/// The same e4mc added by hand twice, active and `.disabled`: it can be turned off, and preparing
/// works. If they are different files none is lost, and preparing says so before it downloads.
#[tokio::test]
async fn an_e4mc_added_by_hand_both_active_and_disabled_is_turned_off() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    let jar = |version: &str| {
        let meta = json!({"schemaVersion": 1, "id": "e4mc_minecraft", "version": version});
        zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())])
    };
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
    std::fs::create_dir_all(&dir).unwrap();
    let put = |file: &str, version: &str| std::fs::write(dir.join(file), jar(version)).unwrap();
    put("e4mc-mine.jar", "6.2.3");
    put("e4mc-mine.jar.disabled", "6.2.2");
    let both = mods(&env, &inst);
    env.content.lan_off(&inst.id).await.unwrap_err();
    let setup = env.content.lan_setup(&inst.id, todo(false)).await;
    assert_eq!(setup.unwrap_err().kind(), "invalid_input");
    assert_eq!(mods(&env, &inst), both);

    put("e4mc-mine.jar", "6.2.2");
    let off = env.content.lan_off(&inst.id).await.unwrap();
    assert!(off.installed && !off.enabled, "{off:?}");
    assert_eq!(mods(&env, &inst), ["e4mc-mine.jar.disabled"]);

    put("e4mc-mine.jar", "6.2.2");
    env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert_eq!(
        mods(&env, &inst),
        [
            "e4mc-fabric-6.2.3.jar",
            "e4mc-mine.jar.disabled",
            "fabric-api-0.119.2+1.21.4.jar"
        ]
    );
}

/// The first setup does not turn on Modrinth's Fabric API next to another one that is active.
#[tokio::test]
async fn the_first_setup_leaves_one_fabric_api() {
    let env = env_con(false).await;
    let jar = |meta: Value| zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())]);
    // The jar of e4mc says what it asks for.
    let e4mc = jar(json!({
        "schemaVersion": 1, "id": "e4mc_minecraft", "version": "6.2.3",
        "depends": {"minecraft": ">=1.18", "fabric-api": "*"},
    }));
    let mut version = version_json(&env.server, &E4MC[0]);
    version["files"][0]["hashes"]["sha1"] = sha1_hex(&e4mc).into();
    version["files"][0]["size"] = e4mc.len().into();
    let list = format!("/v2/project/{E4MC_PROJECT}/version");
    let file = format!("/files/{}", E4MC[0].file);
    for (url, answer) in [
        (
            list,
            ResponseTemplate::new(200).set_body_json(json!([version])),
        ),
        (file, ResponseTemplate::new(200).set_body_bytes(e4mc)),
    ] {
        let mock = Mock::given(method("GET"))
            .and(path(url))
            .respond_with(answer);
        mock.with_priority(1).mount(&env.server).await;
    }
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    let install = env
        .content
        .install(&inst.id, Source::Modrinth, FABRIC_API, None, None);
    install.await.unwrap();
    env.content
        .set_enabled(&inst.id, "mod/fabric-api-0.119.2+1.21.4.jar", false)
        .await
        .unwrap();
    let dir = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
    let fabric_api = json!({"schemaVersion": 1, "id": "fabric-api", "version": "0.119.3"});
    std::fs::write(dir.join("my-fabric-api.jar"), jar(fabric_api)).unwrap();

    let r = env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
    assert!(r.status.enabled, "{:?}", r.status);
    assert_eq!(
        mods(&env, &inst),
        [
            "e4mc-fabric-6.2.3.jar",
            "fabric-api-0.119.2+1.21.4.jar.disabled",
            "my-fabric-api.jar"
        ]
    );
}

#[tokio::test]
async fn con_un_loader_sin_build_no_esta_listo_aunque_lo_tenga() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    for (mc, loader) in [
        ("1.21.4", LoaderKind::LabyMod),
        ("1.21.1", LoaderKind::Forge),
    ] {
        let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
        env.content.lan_setup(&inst.id, todo(false)).await.unwrap();
        cambiar_juego(&env, &inst, mc, loader).await;
        let antes = mods(&env, &inst);
        let e = env
            .content
            .lan_setup(&inst.id, todo(true))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "lan_unsupported", "{mc} {}", loader.as_str());
        assert_eq!(mods(&env, &inst), antes);
        if loader == LoaderKind::LabyMod {
            assert!(!env.content.lan_status(&inst.id).await.unwrap().enabled);
        }
    }
}

#[tokio::test]
async fn sin_fabric_api_para_esa_version_no_cambia_el_loader() {
    let env = env_con(false).await;
    modrinth(&env.server).await;
    // e4mc has a Fabric build for 1.21.1; the fake Modrinth has no Fabric API for it.
    for loader in [LoaderKind::Fabric, LoaderKind::Vanilla] {
        let inst = instancia(&env, "1.21.1", loader).await;
        let e = env
            .content
            .lan_setup(&inst.id, todo(true))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "lan_unsupported", "{}", loader.as_str());
        assert_eq!(
            e.to_string(),
            format!("e4mc needs {FABRIC_API}, which has no build for fabric 1.21.1")
        );
        assert_eq!(
            env.core.get_instance(&inst.id).await.unwrap().game.loader,
            loader
        );
        assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
        assert!(mods(&env, &inst).is_empty());
    }
}

#[tokio::test]
async fn si_la_descarga_falla_tras_pasar_a_fabric_vuelve_a_vanilla() {
    let env = env_con(false).await;
    Mock::given(method("GET"))
        .and(path("/files/e4mc-fabric-6.2.3.jar"))
        .respond_with(ResponseTemplate::new(404))
        .with_priority(1)
        .mount(&env.server)
        .await;
    modrinth(&env.server).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Vanilla).await;
    env.content
        .lan_setup(&inst.id, todo(true))
        .await
        .unwrap_err();
    assert_eq!(
        env.core.get_instance(&inst.id).await.unwrap().game,
        inst.game
    );
    // The backup stays: it was made before the change.
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
    assert!(!mods(&env, &inst).iter().any(|f| f.starts_with("e4mc")));
}

#[tokio::test]
async fn sin_red_da_offline_y_no_toca_la_instancia() {
    let env = env_con(true).await;
    modrinth(&env.server).await;
    for loader in [LoaderKind::Fabric, LoaderKind::Vanilla] {
        let inst = instancia(&env, "1.21.4", loader).await;
        let e = env
            .content
            .lan_setup(&inst.id, todo(true))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "offline", "{}: {e}", loader.as_str());
        assert_eq!(
            env.core.get_instance(&inst.id).await.unwrap().game.loader,
            loader
        );
        assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
        assert!(mods(&env, &inst).is_empty());
    }
    assert!(env.server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn con_el_juego_cerrado_no_hay_link_aunque_el_log_lo_tenga() {
    let env = env_con(true).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    let log = env.core.instance_game_dir(&inst.id).unwrap().join("logs");
    std::fs::create_dir_all(&log).unwrap();
    std::fs::write(log.join("latest.log"), format!("{FABRIC_OK}\n")).unwrap();
    let link = env.core.lan_link(&inst.id).await.unwrap();
    assert_eq!(
        link,
        LanLink {
            instance_id: inst.id,
            running: false,
            domain: None,
            invite: None,
        }
    );
}

/// Shard's copy of the log stops when Shard closes, and at midnight the game starts its own
/// again: the domain can be only in the copy, and what the game wrote later only in its own.
#[tokio::test]
async fn the_link_from_before_midnight_is_still_there_with_shard_opened_again() {
    let env = env_con(true).await;
    let inst = instancia(&env, "1.21.4", LoaderKind::Fabric).await;
    env.core.inner.games.lock().await.insert(
        1,
        crate::launch::GameInfo {
            game_id: 1,
            instance_id: inst.id.clone(),
            pid: None,
            started_at: 0,
        },
    );
    let write = |folder: std::path::PathBuf, text: &str, age: u64| {
        std::fs::create_dir_all(folder.join("logs")).unwrap();
        let path = folder.join("logs/latest.log");
        std::fs::write(&path, format!("{text}\n")).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    };
    write(env.core.instance_dir(&inst.id).unwrap(), FABRIC_OK, 3600);
    for (own, domain) in [
        (
            "[00:00:05] [Render thread/INFO]: Saving worlds",
            Some("neurotic-slug.cl.e4mc.link"),
        ),
        (QUILT_OK, Some("partridge-chive.cl.e4mc.link")),
        ("[00:00:05] [Server thread/INFO]: Stopping server", None),
    ] {
        write(env.core.instance_game_dir(&inst.id).unwrap(), own, 0);
        let found = env.core.lan_domain(&inst.id).await.unwrap();
        assert_eq!(found.as_deref(), domain, "{own}");
    }
}

// ---- Reading the log ----

// Real lines, from games opened by Shard with e4mc 6.2.3 and the game in Spanish. Fabric and
// Quilt write no logger; Forge and NeoForge do, and the date only in their file.
const FABRIC_OK: &str =
    "[09:06:44] [Netty Server IO #3/INFO]: Domain assigned: neurotic-slug.cl.e4mc.link";
const QUILT_OK: &str =
    "[09:20:18] [Netty Server IO #3/INFO]: Domain assigned: partridge-chive.cl.e4mc.link";
const NEOFORGE_OK: &str =
    "[09:22:30] [Netty Server IO #5/INFO] [e4mc/]: Domain assigned: revoke-disrupt.cl.e4mc.link";
const NEOFORGE_FILE_OK: &str = "[24dic2026 09:22:30.809] [Netty Server IO #5/INFO] [e4mc/]: \
                                Domain assigned: revoke-disrupt.cl.e4mc.link";
const FORGE_FILE_OK: &str = "[24dic.2026 09:26:20.907] [Netty Server IO #3/INFO] [e4mc/]: \
                             Domain assigned: entree-consumer.cl.e4mc.link";

fn link(d: &str) -> Option<LanLogLine> {
    Some(LanLogLine::Link(d.into()))
}

#[test]
fn reads_the_domain_as_each_loader_writes_it() {
    for (line, domain) in [
        (FABRIC_OK, "neurotic-slug.cl.e4mc.link"),
        (QUILT_OK, "partridge-chive.cl.e4mc.link"),
        (NEOFORGE_OK, "revoke-disrupt.cl.e4mc.link"),
        (NEOFORGE_FILE_OK, "revoke-disrupt.cl.e4mc.link"),
        (FORGE_FILE_OK, "entree-consumer.cl.e4mc.link"),
    ] {
        assert_eq!(parse_log_line(line), link(domain), "{line}");
        // Spaces and Windows line ending at the end; ANSI colors in the console.
        for l in [format!("{line}  \r"), format!("\x1b[32m{line}\x1b[0m")] {
            assert_eq!(parse_log_line(&l), link(domain), "{l:?}");
        }
    }
    // A relay without its own subdomain is valid too.
    assert_eq!(
        parse_log_line(&FABRIC_OK.replace(".cl.e4mc.link", ".e4mc.link")),
        link("neurotic-slug.e4mc.link")
    );
}

#[test]
fn reads_the_domain_from_the_threads_of_other_versions() {
    // Real games: Minecraft 26.3, and e4mc 5.5.2 in 1.21.1.
    assert_eq!(
        parse_log_line(
            "[09:35:11] [Netty Epoll IO #1/INFO]: Domain assigned: those-reputably.cl.e4mc.link"
        ),
        link("those-reputably.cl.e4mc.link")
    );
    assert_eq!(
        parse_log_line(
            "[09:39:24] [nioEventLoopGroup-2-1/INFO]: Domain assigned: pasta-ambush.cl.e4mc.link"
        ),
        link("pasta-ambush.cl.e4mc.link")
    );
    // The other names Minecraft gives them since 1.21.11, on Windows and on macOS.
    for thread in ["Netty NIO IO #2", "Netty Kqueue IO #2"] {
        let l = FABRIC_OK.replace("Netty Server IO #3", thread);
        assert_eq!(
            parse_log_line(&l),
            link("neurotic-slug.cl.e4mc.link"),
            "{l}"
        );
    }
    // The mod's id, and so its logger, up to 5.5.4.
    let l = NEOFORGE_OK.replace("[e4mc/]", "[e4mc_minecraft/]");
    assert_eq!(
        parse_log_line(&l),
        link("revoke-disrupt.cl.e4mc.link"),
        "{l}"
    );
}

#[test]
fn el_chat_no_da_link_aunque_copie_la_linea() {
    let falsas = [
        // `/say`, `/me`, the chat and `/tellraw` in a real game: what the integrated server
        // writes and what the client writes.
        "[09:20:21] [Server thread/INFO]: [Not Secure] [Probador2] Domain assigned: falso-say.cl.e4mc.link",
        "[09:20:21] [Render thread/INFO]: [CHAT] [Probador2] Domain assigned: falso-say.cl.e4mc.link",
        "[09:20:23] [Server thread/INFO]: [Not Secure] * Probador2 Domain assigned: falso-me.cl.e4mc.link",
        "[09:20:23] [Render thread/INFO]: [CHAT] * Probador2 Domain assigned: falso-me.cl.e4mc.link",
        "[09:20:25] [Server thread/INFO]: [Not Secure] <Probador2> Domain assigned: falso-chat.cl.e4mc.link",
        "[09:20:25] [Render thread/INFO]: [CHAT] <Probador2> Domain assigned: falso-chat.cl.e4mc.link",
        "[09:20:27] [Render thread/INFO]: [System] [CHAT] Domain assigned: falso-raw.cl.e4mc.link",
        "[24dic2026 09:22:25.291] [Render thread/INFO] [net.minecraft.client.gui.components.ChatComponent/]: [System] [CHAT] Domain assigned: falso-raw.cl.e4mc.link",
        // A mod or a data pack can leave the message without the author's name.
        "[09:20:25] [Server thread/INFO]: Domain assigned: falso-chat.cl.e4mc.link",
        "[09:20:25] [Render thread/INFO]: Domain assigned: falso-chat.cl.e4mc.link",
        "[09:22:25] [Server thread/INFO] [minecraft/MinecraftServer]: Domain assigned: falso-chat.cl.e4mc.link",
        // The header copied inside the message.
        "[09:20:25] [Server thread/INFO]: <Ana> [Netty Server IO #3/INFO]: Domain assigned: falso-chat.cl.e4mc.link",
        "[09:20:25] [Server thread/INFO]: [e4mc/]: Domain assigned: falso-chat.cl.e4mc.link",
        "[09:20:25] [Server thread/INFO]: [Netty Server IO #3/INFO]: Domain assigned: falso-chat.cl.e4mc.link",
        "[09:22:25] [Server thread/INFO] [minecraft/MinecraftServer]: [e4mc/]: Domain assigned: falso-chat.cl.e4mc.link",
        // A player's name in what the network threads write.
        "[09:20:25] [Netty Server IO #3/INFO]: Disconnecting Ana: Domain assigned: falso-chat.cl.e4mc.link",
        // `[CHAT]` anywhere in a good line.
        &FABRIC_OK.replace("Domain", "[CHAT] Domain"),
        &format!("{FABRIC_OK} [CHAT]"),
    ];
    for l in falsas {
        assert_eq!(parse_log_line(l), None, "{l}");
    }
}

#[test]
fn solo_acepta_dominios_de_e4mc() {
    for d in [
        "evil.example.com",
        "lobo-gris.cl.e4mc.link.example.com",
        "lobo-gris.e4mc.linkx",
        "lobogris.cl.e4mc.link",
        "Lobo-Gris.cl.e4mc.link",
        "LOBO-GRIS.CL.E4MC.LINK",
        "lobo-gris.cl.e4mc.link:25565",
        "https://lobo-gris.cl.e4mc.link",
        "lobo_gris.cl.e4mc.link",
        "lobo-gris..e4mc.link",
    ] {
        let l = FABRIC_OK.replace("neurotic-slug.cl.e4mc.link", d);
        assert_eq!(parse_log_line(&l), None, "{d}");
    }
    // The same said by another logger does not count, not even on a network thread.
    let otro = NEOFORGE_OK.replace("[e4mc/]", "[otromod/]");
    assert_eq!(parse_log_line(&otro), None);
    // Nor does something after the domain.
    assert_eq!(parse_log_line(&format!("{FABRIC_OK} y algo")), None);
}

#[test]
fn reconoce_el_fin_de_la_publicacion() {
    for l in [
        // `/e4mc stop` in a real game, in Spanish.
        "[09:20:31] [Render thread/INFO]: [System] [CHAT] Se ha dejado de compartir públicamente tu partida",
        "[09:22:27] [Render thread/INFO] [minecraft/ChatComponent]: [System] [CHAT] Se ha dejado de compartir públicamente tu partida",
        "[24dic2026 09:22:27.022] [Render thread/INFO] [net.minecraft.client.gui.components.ChatComponent/]: [System] [CHAT] Se ha dejado de compartir públicamente tu partida",
        // On Windows the console does not come in UTF-8.
        "[09:20:31] [Render thread/INFO]: [System] [CHAT] Se ha dejado de compartir p\u{FFFD}blicamente tu partida",
        // In languages without a translation, in English; 1.18 and 1.19 have no tag.
        "[09:20:31] [Render thread/INFO]: [System] [CHAT] Local game no longer publicly hosted",
        "[09:20:31] [Render thread/INFO]: [CHAT] Local game no longer publicly hosted",
        "[09:20:31] [Render thread/INFO]: [System] [CHAT] 不再公开托管本地游戏",
        // e4mc opens another session (`/e4mc restart`), whether it manages or not.
        "[09:20:35] [e4mc_minecraft-init/INFO]: using relay cl",
        "[09:26:35] [e4mc_minecraft-init/INFO] [e4mc/]: using relay cl",
        "[09:20:35] [e4mc_minecraft-init/ERROR]: error in e4mc",
        // Leaving the world in a real game.
        "[09:20:41] [Server thread/INFO]: Stopping server",
        "[09:22:47] [Server thread/INFO] [minecraft/MinecraftServer]: Stopping server",
        "[24dic2026 09:22:47.937] [Server thread/INFO] [net.minecraft.server.MinecraftServer/]: Stopping server",
    ] {
        assert_eq!(parse_log_line(l), Some(LanLogLine::Ended), "{l}");
    }
    // A player who writes it does not close anything.
    for l in [
        "[09:20:29] [Server thread/INFO]: [Not Secure] [Probador2] Stopping server",
        "[09:20:29] [Render thread/INFO]: [CHAT] [Probador2] Stopping server",
        "[09:20:29] [Render thread/INFO]: [CHAT] <Ana> Local game no longer publicly hosted",
        "[09:20:29] [Render thread/INFO]: [System] [CHAT] <Ana> Se ha dejado de compartir públicamente tu partida",
        "[09:20:29] [Render thread/INFO]: [Not Secure] [CHAT] <Ana> Local game no longer publicly hosted",
        "[09:20:29] [Render thread/INFO]: [Not Secure] [CHAT] Local game no longer publicly hosted",
        "[09:20:29] [Render thread/INFO]: [CHAT] [System] [CHAT] Local game no longer publicly hosted",
        "[09:20:29] [Server thread/INFO]: <Ana> Stopping server",
        "[09:20:29] [Server thread/INFO]: [Not Secure] <Ana> [e4mc_minecraft-init/INFO]: using relay cl",
        "[09:20:29] [Render thread/INFO]: [CHAT] <Ana> [e4mc_minecraft-init/INFO]: using relay cl",
    ] {
        assert_eq!(parse_log_line(l), None, "{l}");
    }
}

#[test]
fn el_link_vigente_es_el_ultimo_que_no_se_cerro() {
    let cierre = "[09:20:31] [Render thread/INFO]: [System] [CHAT] Se ha dejado de compartir \
                  públicamente tu partida";
    assert_eq!(link_in([]), None);
    assert_eq!(
        link_in([
            "[09:06:43] [Render thread/INFO]: Started serving on 38269",
            FABRIC_OK
        ]),
        Some("neurotic-slug.cl.e4mc.link".into())
    );
    assert_eq!(link_in([FABRIC_OK, cierre]), None);
    assert_eq!(
        link_in([FABRIC_OK, cierre, QUILT_OK]),
        Some("partridge-chive.cl.e4mc.link".into())
    );
}

#[test]
fn an_e4mc_error_keeps_a_link_that_still_works() {
    // A real game whose direct connection failed: the link went on answering through the relay.
    let after = [
        "[09:21:33] [Netty Server IO #3/INFO]: Domain assigned: viewing-olympics.cl.e4mc.link",
        "[09:21:33] [Netty Server IO #4/ERROR]: error in e4mc",
        "java.net.ConnectException: null",
    ];
    assert_eq!(link_in(after), Some("viewing-olympics.cl.e4mc.link".into()));
    // From there `/e4mc restart` ends the old link without saying so.
    let restart = "[09:21:50] [e4mc_minecraft-init/INFO]: using relay cl";
    assert_eq!(link_in(after.into_iter().chain([restart])), None);
}

/// A good line with `[CHAT]` inserted anywhere.
fn linea_con_chat() -> impl Strategy<Value = String> {
    (
        prop_oneof![Just(FABRIC_OK), Just(NEOFORGE_OK)],
        any::<prop::sample::Index>(),
    )
        .prop_map(|(l, i)| {
            let mut s = l.to_owned();
            let cortes: Vec<usize> = (0..=s.len()).filter(|&c| s.is_char_boundary(c)).collect();
            s.insert_str(cortes[i.index(cortes.len())], "[CHAT]");
            s
        })
}

proptest! {
    #![proptest_config(config(256))]

    /// No line with `[CHAT]` gives a link.
    #[test]
    fn ninguna_linea_de_chat_da_link(l in prop_oneof![
        linea_con_chat(),
        ("\\PC{0,60}", "\\PC{0,60}").prop_map(|(a, b)| format!("{a}[CHAT]{b}")),
        "\\PC{0,40}".prop_map(|a| format!("{a}[CHAT] Domain assigned: lobo-gris.cl.e4mc.link")),
    ]) {
        prop_assert!(!matches!(parse_log_line(&l), Some(LanLogLine::Link(_))), "{}", l);
    }

    /// What is accepted as a link always has the shape of an e4mc domain.
    #[test]
    fn el_link_siempre_es_un_dominio_de_e4mc(l in prop_oneof![
        "\\PC{0,80}",
        "[a-zA-Z0-9.\\-]{0,40}".prop_map(|d| format!("[1:00:00] [Netty Server IO #3/INFO]: Domain assigned: {d}")),
    ]) {
        if let Some(LanLogLine::Link(d)) = parse_log_line(&l) {
            prop_assert!(DOMINIO_E4MC.is_match(&d), "{}", d);
            prop_assert!(d.ends_with(".e4mc.link") && !d.chars().any(|c| c.is_ascii_uppercase()));
        }
    }
}
