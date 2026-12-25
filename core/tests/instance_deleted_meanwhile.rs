//! An instance is deleted while something is still writing in it: its folder does not appear again,
//! so it comes back from the trash with its own id.

mod comun;

use std::time::Duration;

use comun::{abrir, abrir_con_instancia, sha1_hex};
use lcore::backup::{BackupRequest, RestoreMode};
use lcore::content::{ContentEndpoints, Source};
use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A mod for it is still being looked up: the install does not say that it went well.
#[tokio::test]
async fn a_content_install_fails_and_leaves_nothing() {
    let server = MockServer::start().await;
    let serve = async |url: &str, answer: ResponseTemplate| {
        Mock::given(method("GET"))
            .and(path(url))
            .respond_with(answer)
            .mount(&server)
            .await;
    };
    let ok = || ResponseTemplate::new(200);
    let project = json!({
        "id": "X", "slug": "x", "title": "X", "project_type": "mod", "description": "d",
        "client_side": "required", "server_side": "optional", "downloads": 1
    });
    let version = json!([{
        "id": "v-X", "project_id": "X", "name": "1.0", "version_number": "1.0",
        "version_type": "release", "game_versions": ["1.21.1"], "loaders": ["fabric"],
        "date_published": "2026-01-01T00:00:00Z", "dependencies": [],
        "files": [{
            "hashes": { "sha1": sha1_hex(b"jar"), "sha512": "" },
            "url": format!("{}/files/x.jar", server.uri()),
            "filename": "x.jar", "primary": true, "size": 3
        }]
    }]);
    serve("/v2/project/X", ok().set_body_json(project)).await;
    let slow = ok()
        .set_body_json(version)
        .set_delay(Duration::from_secs(1));
    serve("/v2/project/X/version", slow).await;
    serve("/files/x.jar", ok().set_body_bytes(b"jar")).await;

    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let id = core
        .create_instance(NewInstance {
            name: "Survival".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: Some("0.16.0".into()),
                extra: Default::default(),
            },
        })
        .await
        .unwrap()
        .id;
    let content = core
        .content()
        .with_endpoints(ContentEndpoints {
            modrinth: format!("{}/v2", server.uri()),
            curseforge: format!("{}/cf/v1", server.uri()),
        })
        .with_extra_download_hosts(vec!["127.0.0.1".into()]);

    let delete = async {
        loop {
            let asked = server.received_requests().await.unwrap();
            if asked.iter().any(|r| r.url.path().ends_with("/version")) {
                break core.delete_instance(&id).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let install = content.install(&id, Source::Modrinth, "X", None, None);
    let (trashed, installed) = tokio::join!(delete, install);

    let left = core.paths().instances_dir().join(&id);
    let jar = left.join("game/mods/x.jar").exists();
    let back = core.restore_instance(&trashed.trash_id).await.unwrap();
    assert_eq!(
        (installed.is_err(), jar, &*back.id),
        (true, false, &*id),
        "(the install failed, its jar is in the deleted instance, id it comes back with)"
    );
    assert!(!core.instance_game_dir(&id).unwrap().join("mods").exists());
}

/// One of its backups is being restored.
#[tokio::test]
async fn a_restore_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir_con_instancia(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    for i in 0..2000 {
        comun::write(game.join(format!("config/{i}.txt")), "x");
    }
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap()
        .id;

    let mut events = core.subscribe();
    let delete = async {
        loop {
            if let Ok(Event::Progress { stage, .. }) = events.recv().await
                && stage == "restore"
            {
                break core.delete_instance(&id).await;
            }
        }
    };
    let restore = core.restore_backup_without_safety_copy(&id, &backup, RestoreMode::Full);
    let (deleted, restored) = tokio::join!(delete, restore);
    // Refusing to delete it is fine too.
    let Ok(trashed) = deleted else { return };

    let left = core.paths().instances_dir().join(&id);
    assert!(
        !left.exists(),
        "deleted, and its folder is there again with {:?}; the restore: {:?}",
        std::fs::read_dir(&left).unwrap().count(),
        restored.map(|_| ())
    );
    let back = core.restore_instance(&trashed.trash_id).await.unwrap();
    assert_eq!(back.id, id);
}
