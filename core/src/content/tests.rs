//! Tests with mock servers (wiremock). The real-network ones are `#[ignore]`.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{
    body_partial_json, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::modrinth::facets;
use super::*;
use crate::events::Event;
use crate::instance::{GameVersion, Instance, NewInstance};
use crate::net::RetryPolicy;
use crate::secrets::MemoryStore;
use crate::testutil::sha1_hex;
use crate::{Core, Options};

struct Env {
    server: MockServer,
    core: Core,
    content: Content,
    dir: tempfile::TempDir,
}

fn fast_retry() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 2,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(2),
    }
}

async fn env() -> Env {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        retry: Some(fast_retry()),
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
        dir,
    }
}

async fn instance(env: &Env, mc: &str, loader: LoaderKind) -> Instance {
    env.core
        .create_instance(NewInstance {
            name: "Prueba".into(),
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

fn game_dir(env: &Env, inst: &Instance) -> std::path::PathBuf {
    env.core.instance_game_dir(&inst.id).unwrap()
}

async fn index_of(env: &Env, inst: &Instance) -> ContentIndex {
    load_index(
        &env.core
            .instance_dir(&inst.id)
            .unwrap()
            .join("content.json"),
    )
    .await
    .unwrap()
}

// ---- Helpers to mock Modrinth ----

struct Ver<'a> {
    id: &'a str,
    project: &'a str,
    number: &'a str,
    file: &'a str,
    data: &'a [u8],
    deps: Vec<(&'a str, &'a str)>,
    date: &'a str,
    loader: &'a str,
    game: &'a str,
}

impl<'a> Ver<'a> {
    fn new(id: &'a str, project: &'a str, file: &'a str, data: &'a [u8]) -> Self {
        Self {
            id,
            project,
            number: "1.0.0",
            file,
            data,
            deps: Vec::new(),
            date: "2024-06-01T00:00:00Z",
            loader: "fabric",
            game: "1.21.1",
        }
    }

    fn json(&self, server: &MockServer) -> Value {
        json!({
            "id": self.id,
            "project_id": self.project,
            "name": self.number,
            "version_number": self.number,
            "game_versions": [self.game],
            "loaders": [self.loader],
            "version_type": "release",
            "date_published": self.date,
            "files": [{
                "hashes": {"sha1": sha1_hex(self.data), "sha512": "x"},
                "url": format!("{}/files/{}", server.uri(), self.file),
                "filename": self.file,
                "primary": true,
                "size": self.data.len(),
            }],
            "dependencies": self.deps.iter().map(|(p, t)| json!({
                "project_id": p, "version_id": null, "dependency_type": t
            })).collect::<Vec<_>>(),
        })
    }
}

async fn mount_file(server: &MockServer, name: &str, data: &[u8]) {
    Mock::given(method("GET"))
        .and(path(format!("/files/{name}")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.to_vec()))
        .mount(server)
        .await;
}

async fn mount_project(server: &MockServer, id: &str, ptype: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": id, "slug": id, "title": format!("Proyecto {id}"),
            "description": "d", "project_type": ptype, "downloads": 5, "followers": 1,
            "categories": [], "icon_url": null,
        })))
        .mount(server)
        .await;
}

async fn mount_versions(server: &MockServer, project: &str, versions: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{project}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(versions))
        .mount(server)
        .await;
}

/// Project with one version and its file, ready to install.
async fn mount_simple(server: &MockServer, project: &str, ptype: &str, file: &str, data: &[u8]) {
    mount_project(server, project, ptype).await;
    mount_versions(
        server,
        project,
        vec![Ver::new(&format!("v-{project}"), project, file, data).json(server)],
    )
    .await;
    mount_file(server, file, data).await;
}

// ---- Cliente de Modrinth ----

#[test]
fn facets_se_codifican_como_la_api_espera() {
    let q = ContentQuery {
        kind: ContentKind::Mod,
        mc: Some("1.21.1".into()),
        loader: Some(LoaderKind::Fabric),
        ..ContentQuery::default()
    };
    assert_eq!(
        facets(&q),
        r#"[["project_type:mod"],["versions:1.21.1"],["categories:fabric"]]"#
    );
    // Quilt also accepts Fabric mods ("or" group).
    let q = ContentQuery {
        loader: Some(LoaderKind::Quilt),
        ..q
    };
    assert_eq!(
        facets(&q),
        r#"[["project_type:mod"],["versions:1.21.1"],["categories:quilt","categories:fabric"]]"#
    );
    // Resource packs and shaders are not filtered by loader.
    let q = ContentQuery {
        kind: ContentKind::Shader,
        ..q
    };
    assert_eq!(
        facets(&q),
        r#"[["project_type:shader"],["versions:1.21.1"]]"#
    );
}

#[tokio::test]
async fn busca_en_modrinth_con_facets_y_orden() {
    let env = env().await;
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .and(query_param("query", "sodium"))
        .and(query_param(
            "facets",
            r#"[["project_type:mod"],["versions:1.21.1"],["categories:fabric"]]"#,
        ))
        .and(query_param("index", "downloads"))
        .and(query_param("limit", "5"))
        .and(query_param("offset", "10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "hits": [{
                "project_id": "AANobbMI", "slug": "sodium", "project_type": "mod",
                "title": "Sodium", "description": "Rápido", "author": "jellysquid3",
                "icon_url": "", "downloads": 100, "follows": 7,
                "categories": ["fabric"], "date_modified": "2024-01-01T00:00:00Z"
            }],
            "offset": 10, "limit": 5, "total_hits": 42
        })))
        .expect(1)
        .mount(&env.server)
        .await;
    let page = env
        .content
        .search(&ContentQuery {
            text: "sodium".into(),
            mc: Some("1.21.1".into()),
            loader: Some(LoaderKind::Fabric),
            offset: 10,
            limit: 5,
            sort: SortOrder::Downloads,
            ..ContentQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.total, 42);
    assert_eq!(page.items.len(), 1);
    let hit = &page.items[0];
    assert_eq!((hit.id.as_str(), hit.slug.as_str()), ("AANobbMI", "sodium"));
    assert_eq!(hit.kind, Some(ContentKind::Mod));
    assert_eq!(hit.icon_url, None);
}

#[tokio::test]
async fn versiones_se_filtran_por_loader_y_minecraft() {
    let env = env().await;
    let ok = Ver::new("good", "sodium", "ok.jar", b"ok");
    let mut old_mc = Ver::new("old", "sodium", "old.jar", b"old");
    old_mc.game = "1.20.1";
    let mut forge = Ver::new("forge", "sodium", "forge.jar", b"forge");
    forge.loader = "forge";
    // The server "ignores" the filter: the client filters again.
    Mock::given(method("GET"))
        .and(path("/v2/project/sodium/version"))
        .and(query_param("loaders", r#"["fabric"]"#))
        .and(query_param("game_versions", r#"["1.21.1"]"#))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![
            old_mc.json(&env.server),
            forge.json(&env.server),
            ok.json(&env.server),
        ]))
        .expect(1)
        .mount(&env.server)
        .await;
    let versions = env
        .content
        .versions(
            Source::Modrinth,
            "sodium",
            Some("1.21.1"),
            Some(LoaderKind::Fabric),
        )
        .await
        .unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].id, "good");
    assert_eq!(
        versions[0].files[0].sha1.as_deref(),
        Some(sha1_hex(b"ok").as_str())
    );
}

// ---- Installation ----

#[tokio::test]
async fn instala_cadena_de_dependencias_y_salta_las_ya_instaladas() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);

    // C is already installed (and registered): not even its version list is requested.
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::write(game.join("mods/c.jar"), b"c").unwrap();
    let cdir = env.core.instance_dir(&inst.id).unwrap();
    save_index(
        &cdir.join("content.json"),
        &ContentIndex {
            schema: 1,
            files: vec![ContentFile {
                kind: "mod".into(),
                file: "c.jar".into(),
                enabled: true,
                source: "modrinth".into(),
                project_id: Some("C".into()),
                project_name: Some("C".into()),
                version_id: None,
                version_number: None,
                sha1: Some(sha1_hex(b"c")),
                url: None,
                category: None,
            }],
        },
    )
    .await
    .unwrap();

    // A: two versions; the new one requires B (and recommends X, which is ignored).
    let mut a_new = Ver::new("a2", "A", "a-new.jar", b"a-new");
    a_new.number = "2.0.0";
    a_new.deps = vec![("B", "required"), ("X", "optional")];
    let mut a_old = Ver::new("a1", "A", "a-old.jar", b"a-old");
    a_old.date = "2023-01-01T00:00:00Z";
    mount_project(&env.server, "A", "mod").await;
    mount_versions(
        &env.server,
        "A",
        vec![a_old.json(&env.server), a_new.json(&env.server)],
    )
    .await;
    mount_file(&env.server, "a-new.jar", b"a-new").await;
    // B exige C.
    let mut b = Ver::new("b1", "B", "b.jar", b"b");
    b.deps = vec![("C", "required")];
    mount_project(&env.server, "B", "mod").await;
    mount_versions(&env.server, "B", vec![b.json(&env.server)]).await;
    mount_file(&env.server, "b.jar", b"b").await;
    mount_project(&env.server, "C", "mod").await;

    let mut events = env.core.subscribe();
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let names: Vec<_> = out.installed.iter().map(|i| i.file.as_str()).collect();
    assert_eq!(names, ["a-new.jar", "b.jar"]);
    assert!(!out.installed[0].dependency);
    assert!(out.installed[1].dependency);
    assert_eq!(out.skipped.len(), 1);
    assert_eq!(out.skipped[0].project_id, "C");
    assert!(game.join("mods/a-new.jar").is_file());
    assert!(game.join("mods/b.jar").is_file());
    assert!(!game.join("mods/a-old.jar").exists());

    let index = index_of(&env, &inst).await;
    assert_eq!(index.files.len(), 3);
    let a = index.find("mod", "a-new.jar").unwrap();
    assert_eq!(a.source, "modrinth");
    assert_eq!(a.project_id.as_deref(), Some("A"));
    assert_eq!(a.version_id.as_deref(), Some("a2"));
    assert_eq!(a.version_number.as_deref(), Some("2.0.0"));
    assert_eq!(a.sha1.as_deref(), Some(sha1_hex(b"a-new").as_str()));

    let mut progress = false;
    while let Ok(ev) = events.try_recv() {
        progress |= matches!(ev, Event::Progress { ref stage, .. } if stage == "content");
    }
    assert!(progress);

    // Requesting the same project again changes nothing: it is skipped and says so.
    let again = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert!(again.installed.is_empty());
    assert_eq!(again.skipped.len(), 1);
    assert_eq!(again.skipped[0].project_id, "A");
    assert!(again.skipped[0].reason.contains("already installed"));
    assert_eq!(index_of(&env, &inst).await.files.len(), 3);
}

#[tokio::test]
async fn instala_varios_y_dry_run_no_toca_nada() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    mount_simple(&env.server, "A", "mod", "a.jar", b"a").await;
    mount_simple(&env.server, "B", "mod", "b.jar", b"b").await;

    let plan = env
        .content
        .install_many(
            &inst.id,
            Source::Modrinth,
            &["A", "B", "A"],
            None,
            None,
            true,
        )
        .await
        .unwrap();
    assert!(plan.dry_run);
    let files: Vec<_> = plan.installed.iter().map(|i| i.file.as_str()).collect();
    assert_eq!(files, ["a.jar", "b.jar"]);
    assert_eq!(plan.skipped.len(), 1, "A repetido");
    assert!(!game.join("mods/a.jar").exists());
    assert!(!game.join("mods/b.jar").exists());
    assert!(index_of(&env, &inst).await.files.is_empty());

    let done = env
        .content
        .install_many(&inst.id, Source::Modrinth, &["A", "B"], None, None, false)
        .await
        .unwrap();
    assert!(!done.dry_run);
    assert_eq!(done.installed.len(), 2);
    assert!(game.join("mods/a.jar").is_file());
    assert!(game.join("mods/b.jar").is_file());

    // Repeating is idempotent, also in dry-run.
    for dry_run in [true, false] {
        let again = env
            .content
            .install_many(&inst.id, Source::Modrinth, &["A", "B"], None, None, dry_run)
            .await
            .unwrap();
        assert!(again.installed.is_empty());
        assert_eq!(again.skipped.len(), 2);
    }
    assert_eq!(index_of(&env, &inst).await.files.len(), 2);

    // `--version` with several projects makes no sense.
    let err = env
        .content
        .install_many(
            &inst.id,
            Source::Modrinth,
            &["A", "B"],
            Some("v-A"),
            None,
            true,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, crate::Error::InvalidInput(_)), "{err}");
}

#[tokio::test]
async fn dependencias_circulares_no_dan_vueltas() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mut a = Ver::new("a1", "A", "a.jar", b"a");
    a.deps = vec![("B", "required")];
    let mut b = Ver::new("b1", "B", "b.jar", b"b");
    b.deps = vec![("A", "required")];
    mount_project(&env.server, "A", "mod").await;
    mount_project(&env.server, "B", "mod").await;
    mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
    mount_versions(&env.server, "B", vec![b.json(&env.server)]).await;
    mount_file(&env.server, "a.jar", b"a").await;
    mount_file(&env.server, "b.jar", b"b").await;
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert_eq!(out.installed.len(), 2);
    assert_eq!(out.skipped.len(), 1);
}

#[tokio::test]
async fn las_dependencias_se_cortan_a_tres_niveles() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    for i in 0..5 {
        let (id, file) = (format!("P{i}"), format!("p{i}.jar"));
        let next = format!("P{}", i + 1);
        let vid = format!("v{i}");
        let mut v = Ver::new(&vid, &id, &file, file.as_bytes());
        if i < 4 {
            v.deps = vec![(next.as_str(), "required")];
        }
        mount_project(&env.server, &id, "mod").await;
        mount_versions(&env.server, &id, vec![v.json(&env.server)]).await;
        mount_file(&env.server, &file, file.as_bytes()).await;
    }
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "P0", None, None)
        .await
        .unwrap();
    assert_eq!(out.installed.len(), 4, "raíz + 3 niveles");
    assert!(
        out.warnings.iter().any(|w| w.contains("3 levels")),
        "{:?}",
        out.warnings
    );
    assert!(!game_dir(&env, &inst).join("mods/p4.jar").exists());
}

#[tokio::test]
async fn hash_incorrecto_no_deja_nada_instalado() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mut a = Ver::new("a1", "A", "a.jar", b"esperado");
    a.deps = vec![("B", "required")];
    mount_project(&env.server, "A", "mod").await;
    mount_project(&env.server, "B", "mod").await;
    mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
    mount_versions(
        &env.server,
        "B",
        vec![Ver::new("b1", "B", "b.jar", b"b").json(&env.server)],
    )
    .await;
    mount_file(&env.server, "a.jar", b"corrupto").await;
    mount_file(&env.server, "b.jar", b"b").await;
    let err = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, crate::Error::HashMismatch { .. }), "{err:?}");
    let game = game_dir(&env, &inst);
    assert!(!game.join("mods/a.jar").exists());
    assert!(
        !game.join("mods/b.jar").exists(),
        "se limpian también las demás"
    );
    assert!(index_of(&env, &inst).await.files.is_empty());
}

#[tokio::test]
async fn no_sobrescribe_archivos_ajenos_salvo_que_sean_identicos() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a.jar", b"real").await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();

    std::fs::write(mods.join("a.jar"), b"otro contenido").unwrap();
    let err = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already exists"), "{err}");
    assert_eq!(err.cause(), Some("already_exists"));
    assert_eq!(
        std::fs::read(mods.join("a.jar")).unwrap(),
        b"otro contenido"
    );
    assert!(index_of(&env, &inst).await.files.is_empty());

    // Identical (disabled here): it is registered without downloading.
    std::fs::remove_file(mods.join("a.jar")).unwrap();
    std::fs::write(mods.join("a.jar.disabled"), b"real").unwrap();
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert!(out.installed[0].already_present);
    let index = index_of(&env, &inst).await;
    assert!(!index.find("mod", "a.jar").unwrap().enabled);
    assert!(!mods.join("a.jar").exists());
}

#[tokio::test]
async fn resourcepacks_y_shaders_no_filtran_por_loader() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    for (id, ptype, file) in [("RP", "resourcepack", "rp.zip"), ("SH", "shader", "sh.zip")] {
        mount_project(&env.server, id, ptype).await;
        let vid = format!("v-{id}");
        let mut v = Ver::new(&vid, id, file, id.as_bytes());
        v.loader = if ptype == "shader" {
            "iris"
        } else {
            "minecraft"
        };
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{id}/version")))
            .and(query_param_is_missing("loaders"))
            .and(query_param("game_versions", r#"["1.21.1"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_json(vec![v.json(&env.server)]))
            .expect(1)
            .mount(&env.server)
            .await;
        mount_file(&env.server, file, id.as_bytes()).await;
        env.content
            .install(&inst.id, Source::Modrinth, id, None, None)
            .await
            .unwrap();
    }
    let game = game_dir(&env, &inst);
    assert!(game.join("resourcepacks/rp.zip").is_file());
    assert!(game.join("shaderpacks/sh.zip").is_file());
    let index = index_of(&env, &inst).await;
    assert!(index.find("resourcepack", "rp.zip").is_some());
    assert!(index.find("shader", "sh.zip").is_some());
}

#[tokio::test]
async fn datapacks_necesitan_mundo() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_project(&env.server, "DP", "datapack").await;
    let mut v = Ver::new("v-dp", "DP", "dp.zip", b"dp");
    v.loader = "datapack";
    mount_versions(&env.server, "DP", vec![v.json(&env.server)]).await;
    mount_file(&env.server, "dp.zip", b"dp").await;

    let err = env
        .content
        .install(&inst.id, Source::Modrinth, "DP", None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("--world"), "{err}");
    let err = env
        .content
        .install(&inst.id, Source::Modrinth, "DP", None, Some("../x"))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_path");
    let err = env
        .content
        .install(&inst.id, Source::Modrinth, "DP", None, Some("Mundo"))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("does not exist in the instance"),
        "{err}"
    );

    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("saves/Mundo")).unwrap();
    env.content
        .install(&inst.id, Source::Modrinth, "DP", None, Some("Mundo"))
        .await
        .unwrap();
    assert!(game.join("saves/Mundo/datapacks/dp.zip").is_file());
    let index = index_of(&env, &inst).await;
    assert!(index.find("datapack", "Mundo/dp.zip").is_some());

    let list = env.content.list(&inst.id).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].world.as_deref(), Some("Mundo"));
    assert!(list[0].tracked);
}

#[tokio::test]
async fn una_instancia_vanilla_no_acepta_mods() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Vanilla).await;
    mount_simple(&env.server, "A", "mod", "a.jar", b"a").await;
    let err = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("vanilla"), "{err}");
}

// ---- Lista, activar, quitar ----

#[tokio::test]
async fn lista_mezcla_disco_y_registro_y_conmuta_y_quita() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a.jar", b"a").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let game = game_dir(&env, &inst);
    std::fs::write(game.join("mods/manual.jar"), b"m").unwrap();
    std::fs::write(game.join("mods/off.jar.disabled"), b"o").unwrap();
    std::fs::write(game.join("mods/leeme.txt"), b"no es un mod").unwrap();
    std::fs::create_dir_all(game.join("resourcepacks/carpeta")).unwrap();
    std::fs::write(game.join("resourcepacks/p.zip"), b"p").unwrap();

    let list = env.content.list(&inst.id).await.unwrap();
    let files: Vec<_> = list
        .iter()
        .map(|c| (c.kind.as_str(), c.file.as_str()))
        .collect();
    assert_eq!(
        files,
        [
            ("mod", "a.jar"),
            ("mod", "manual.jar"),
            ("mod", "off.jar"),
            ("resourcepack", "carpeta"),
            ("resourcepack", "p.zip"),
        ]
    );
    let a = &list[0];
    assert!(a.tracked && a.enabled && a.source == "modrinth");
    let manual = &list[1];
    assert!(!manual.tracked && manual.source == "unknown");
    assert!(!list[2].enabled);

    // Desactivar / activar un archivo registrado.
    let item = env
        .content
        .set_enabled(&inst.id, "a.jar", false)
        .await
        .unwrap();
    assert!(!item.enabled);
    assert!(game.join("mods/a.jar.disabled").is_file());
    assert!(!game.join("mods/a.jar").exists());
    assert!(
        !index_of(&env, &inst)
            .await
            .find("mod", "a.jar")
            .unwrap()
            .enabled
    );
    // Idempotent, and accepts the name with `.disabled` and with a type prefix.
    env.content
        .set_enabled(&inst.id, "mod/a.jar.disabled", false)
        .await
        .unwrap();
    env.content
        .set_enabled(&inst.id, "a.jar", true)
        .await
        .unwrap();
    assert!(game.join("mods/a.jar").is_file());
    assert!(
        index_of(&env, &inst)
            .await
            .find("mod", "a.jar")
            .unwrap()
            .enabled
    );

    // An unregistered file is renamed without creating an entry.
    env.content
        .set_enabled(&inst.id, "manual.jar", false)
        .await
        .unwrap();
    assert!(game.join("mods/manual.jar.disabled").is_file());
    assert!(
        index_of(&env, &inst)
            .await
            .find("mod", "manual.jar")
            .is_none()
    );

    // Quitar.
    env.content
        .set_enabled(&inst.id, "a.jar", false)
        .await
        .unwrap();
    let removed = env.content.remove(&inst.id, "a.jar").await.unwrap();
    assert_eq!(removed.file, "a.jar");
    assert!(!game.join("mods/a.jar.disabled").exists());
    assert!(index_of(&env, &inst).await.files.is_empty());

    let err = env
        .content
        .remove(&inst.id, "no-existe.jar")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
}

// ---- Updates and identification ----

#[tokio::test]
async fn busca_y_aplica_actualizaciones() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let game = game_dir(&env, &inst);
    env.content
        .set_enabled(&inst.id, "a-1.jar", false)
        .await
        .unwrap();

    let mut new = Ver::new("v2", "A", "a-2.jar", b"nuevo");
    new.number = "2.0.0";
    let old_hash = sha1_hex(b"viejo");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .and(body_partial_json(json!({
            "hashes": [old_hash],
            "algorithm": "sha1",
            "loaders": ["fabric"],
            "game_versions": ["1.21.1"],
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ old_hash.clone(): new.json(&env.server) })),
        )
        .expect(2)
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"nuevo").await;

    let updates = env.content.check_updates(&inst.id).await.unwrap();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].file, "a-1.jar");
    assert_eq!(updates[0].latest.version_number, "2.0.0");
    assert!(!updates[0].enabled);

    let done = env
        .content
        .update(&inst.id, "a-1.jar")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.file, "a-2.jar");
    assert_eq!(done.to_version, "2.0.0");
    // It stays disabled and the old file disappears.
    assert!(game.join("mods/a-2.jar.disabled").is_file());
    assert!(!game.join("mods/a-1.jar.disabled").exists());
    let index = index_of(&env, &inst).await;
    assert!(index.find("mod", "a-1.jar").is_none());
    let e = index.find("mod", "a-2.jar").unwrap();
    assert!(!e.enabled);
    assert_eq!(e.version_id.as_deref(), Some("v2"));
    assert_eq!(e.sha1.as_deref(), Some(sha1_hex(b"nuevo").as_str()));
    assert_eq!(e.project_name.as_deref(), Some("Proyecto A"));
}

/// The project page changes the installed version, also to an older one: the file and its
/// entry are replaced (with a backup first), which `install` does not do.
#[tokio::test]
async fn cambia_a_otra_version_del_mismo_proyecto() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"uno").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let mut older = Ver::new("v0", "A", "a-0.jar", b"cero");
    older.number = "0.9.0";
    let other = Ver::new("w1", "B", "b-1.jar", b"otro");
    for v in [&older, &other] {
        Mock::given(method("GET"))
            .and(path(format!("/v2/version/{}", v.id)))
            .respond_with(ResponseTemplate::new(200).set_body_json(v.json(&env.server)))
            .mount(&env.server)
            .await;
    }
    mount_file(&env.server, "a-0.jar", b"cero").await;
    let game = game_dir(&env, &inst);

    // A version of another project never replaces the file.
    let e = env
        .content
        .change_version(&inst.id, "a-1.jar", "w1")
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input");
    assert!(game.join("mods/a-1.jar").is_file());
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());

    let (done, added) = env
        .content
        .change_version(&inst.id, "a-1.jar", "v0")
        .await
        .unwrap();
    assert_eq!(
        (done.file.as_str(), done.to_version.as_str()),
        ("a-0.jar", "0.9.0")
    );
    assert!(added.is_empty());
    assert_eq!(std::fs::read(game.join("mods/a-0.jar")).unwrap(), b"cero");
    assert!(!game.join("mods/a-1.jar").exists());
    let index = index_of(&env, &inst).await;
    assert_eq!(index.files.len(), 1);
    assert_eq!(index.files[0].version_id.as_deref(), Some("v0"));
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
}

/// A version that needs something new brings it, like `install`; what is already there is
/// not touched.
#[tokio::test]
async fn cambiar_de_version_instala_las_dependencias_que_faltan() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    for (project, file) in [("A", "a-1.jar"), ("B", "b.jar"), ("C", "c.jar")] {
        mount_simple(&env.server, project, "mod", file, file.as_bytes()).await;
    }
    env.content
        .install_many(&inst.id, Source::Modrinth, &["A", "C"], None, None, false)
        .await
        .unwrap();
    let mut newer = Ver::new("v2", "A", "a-2.jar", b"dos");
    newer.deps = vec![("B", "required"), ("C", "required"), ("X", "optional")];
    Mock::given(method("GET"))
        .and(path("/v2/version/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(newer.json(&env.server)))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"dos").await;

    let (done, added) = env
        .content
        .change_version(&inst.id, "mod/a-1.jar", "v2")
        .await
        .unwrap();
    assert_eq!(done.file, "a-2.jar");
    let added: Vec<_> = added.iter().map(|i| i.project_id.as_str()).collect();
    assert_eq!(added, ["B"]);
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar").is_file() && mods.join("b.jar").is_file());
    assert!(!mods.join("a-1.jar").exists());
}

/// Terralith and others publish a data pack (.zip) and a mod (.jar) under the same project: the
/// jar never replaces the zip of a world, where the game would not load it.
#[tokio::test]
async fn un_datapack_no_se_cambia_por_el_jar_de_su_proyecto() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let packs = game_dir(&env, &inst).join("saves/Mundo/datapacks");
    std::fs::create_dir_all(&packs).unwrap();
    mount_simple(&env.server, "T", "datapack", "t.zip", b"zip").await;
    env.content
        .install(&inst.id, Source::Modrinth, "T", None, Some("Mundo"))
        .await
        .unwrap();
    Mock::given(method("GET"))
        .and(path("/v2/version/vjar"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(Ver::new("vjar", "T", "t.jar", b"jar").json(&env.server)),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "t.jar", b"jar").await;

    let e = env
        .content
        .change_version(&inst.id, "datapack/Mundo/t.zip", "vjar")
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input");
    assert!(packs.join("t.zip").is_file() && !packs.join("t.jar").exists());
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn aplicar_actualizaciones_hace_backup_antes_y_dry_run_no_toca_nada() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let game = game_dir(&env, &inst);
    let mut new = Ver::new("v2", "A", "a-2.jar", b"nuevo");
    new.number = "2.0.0";
    let old_hash = sha1_hex(b"viejo");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ old_hash.clone(): new.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"nuevo").await;

    let plan = env
        .content
        .apply_updates(&inst.id, true, &mut None)
        .await
        .unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.updates.len(), 1);
    assert!(plan.applied.is_empty() && plan.backup.is_none());
    assert!(game.join("mods/a-1.jar").is_file());
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());

    let done = env
        .content
        .apply_updates(&inst.id, false, &mut None)
        .await
        .unwrap();
    assert_eq!(done.applied.len(), 1);
    let backup = done.backup.expect("backup previo");
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].id, backup.id);
    assert!(game.join("mods/a-2.jar").is_file());
    assert!(!game.join("mods/a-1.jar").exists());

    // The backup has the old file: it is possible to go back.
    let zip = std::fs::File::open(
        env.dir
            .path()
            .join("backups")
            .join(&inst.id)
            .join(format!("{}.zip", backup.id)),
    )
    .unwrap();
    let zip = zip::ZipArchive::new(zip).unwrap();
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect();
    assert!(
        names.iter().any(|n| n.ends_with("mods/a-1.jar")),
        "{names:?}"
    );
}

#[tokio::test]
async fn si_una_actualizacion_falla_devuelve_el_backup_previo() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let new = Ver::new("v2", "A", "a-2.jar", b"nuevo");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"viejo"): new.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    // `a-2.jar` cannot be downloaded: the update fails after the backup.

    let mut backup = None;
    env.content
        .apply_updates(&inst.id, false, &mut backup)
        .await
        .unwrap_err();
    let backup = backup.expect("backup previo");
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].id, backup.id);
}

/// An update that cannot be applied (here, an unsupported file type) is detected
/// before the backup: no zip of the whole instance is left and nothing is changed,
/// not even what could have been updated.
#[tokio::test]
async fn actualizacion_invalida_falla_antes_del_backup_y_sin_tocar_nada() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo-a").await;
    mount_simple(&env.server, "B", "mod", "b-1.jar", b"viejo-b").await;
    for p in ["A", "B"] {
        env.content
            .install(&inst.id, Source::Modrinth, p, None, None)
            .await
            .unwrap();
    }
    let a = Ver::new("va2", "A", "a-2.jar", b"nuevo-a");
    let b = Ver::new("vb2", "B", "b-2.exe", b"nuevo-b");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            sha1_hex(b"viejo-a"): a.json(&env.server),
            sha1_hex(b"viejo-b"): b.json(&env.server),
        })))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"nuevo-a").await;
    mount_file(&env.server, "b-2.exe", b"nuevo-b").await;
    assert_eq!(env.content.check_updates(&inst.id).await.unwrap().len(), 2);

    let mut backup = None;
    let err = env
        .content
        .apply_updates(&inst.id, false, &mut backup)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidPath(_)), "{err:?}");
    assert!(backup.is_none(), "backup antes de validar");
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-1.jar").is_file() && mods.join("b-1.jar").is_file());
    assert!(!mods.join("a-2.jar").exists());
}

/// A new version without a hash in the API is neither downloaded nor backed up:
/// there is nothing to check it against and the report has nowhere to warn.
#[tokio::test]
async fn actualizacion_sin_hash_se_rechaza_antes_del_backup() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let nueva = Ver::new("v2", "A", "a-2.jar", b"nuevo");
    let mut v = nueva.json(&env.server);
    v["files"][0]["hashes"] = json!({});
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ sha1_hex(b"viejo"): v })))
        .mount(&env.server)
        .await;
    // If it were requested, it would be installed without verification.
    Mock::given(method("GET"))
        .and(path("/files/a-2.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes("nuevo"))
        .expect(0)
        .mount(&env.server)
        .await;
    assert_eq!(env.content.check_updates(&inst.id).await.unwrap().len(), 1);

    let mut backup = None;
    let err = env
        .content
        .apply_updates(&inst.id, false, &mut backup)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("has no hash"), "{err}");
    assert!(backup.is_none());
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-1.jar").is_file() && !mods.join("a-2.jar").exists());
}

#[tokio::test]
async fn sin_actualizaciones_cuando_ya_es_la_ultima() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a.jar", b"actual").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let h = sha1_hex(b"actual");
    let same = Ver::new("v-A", "A", "a.jar", b"actual").json(&env.server);
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ h: same })))
        .mount(&env.server)
        .await;
    assert!(
        env.content
            .check_updates(&inst.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        env.content
            .update(&inst.id, "a.jar")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn identifica_archivos_desconocidos_por_sha1() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::write(game.join("mods/raro.jar"), b"conocido").unwrap();
    std::fs::write(game.join("mods/casero.jar.disabled"), b"hecho a mano").unwrap();

    let h = sha1_hex(b"conocido");
    let v = Ver::new("v9", "P9", "sodium.jar", b"conocido");
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .and(body_partial_json(json!({ "algorithm": "sha1" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ h.clone(): v.json(&env.server) })),
        )
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .and(query_param("ids", r#"["P9"]"#))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": "P9", "slug": "sodium", "title": "Sodium", "description": "",
            "project_type": "mod", "downloads": 1, "followers": 1, "categories": []
        }])))
        .mount(&env.server)
        .await;

    let report = env.content.identify(&inst.id).await.unwrap();
    assert_eq!(report.identified.len(), 1);
    assert_eq!(report.identified[0].project_name, "Sodium");
    assert_eq!(report.unmatched, ["casero.jar"]);
    let index = index_of(&env, &inst).await;
    let e = index.find("mod", "raro.jar").unwrap();
    assert_eq!(e.source, "modrinth");
    assert_eq!(e.project_id.as_deref(), Some("P9"));
    assert_eq!(e.sha1.as_deref(), Some(h.as_str()));
    assert!(index.find("mod", "casero.jar").is_none());
    let list = env.content.list(&inst.id).await.unwrap();
    assert!(list.iter().find(|c| c.file == "raro.jar").unwrap().tracked);
}

#[tokio::test]
async fn iconos_de_lo_instalado_por_proyecto_y_por_sha1_con_cache() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("mods")).unwrap();
    // One registered (resolved by project), one loose file that Modrinth knows
    // (by SHA-1) and one that nobody knows.
    std::fs::write(game.join("mods/registrado.jar"), b"registrado").unwrap();
    std::fs::write(game.join("mods/suelto.jar"), b"suelto").unwrap();
    std::fs::write(game.join("mods/casero.jar"), b"casero").unwrap();
    update_index(&env.content, &inst.id, |idx| {
        idx.upsert(ContentFile {
            kind: "mod".into(),
            file: "registrado.jar".into(),
            enabled: true,
            source: "modrinth".into(),
            project_id: Some("PA".into()),
            project_name: Some("A".into()),
            version_id: None,
            version_number: None,
            sha1: Some(sha1_hex(b"registrado")),
            url: None,
            category: None,
        });
        Ok(())
    })
    .await
    .unwrap();

    let h = sha1_hex(b"suelto");
    let v = Ver::new("vb", "PB", "b.jar", b"suelto");
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ h.clone(): v.json(&env.server) })),
        )
        // The second call comes from the SHA-1 cache.
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "PA", "slug": "a", "title": "A", "description": "", "project_type": "mod",
             "downloads": 1, "followers": 1, "categories": [],
             "icon_url": "https://cdn.modrinth.com/data/PA/icon.png"},
            {"id": "PB", "slug": "b", "title": "B", "description": "", "project_type": "mod",
             "downloads": 1, "followers": 1, "categories": [],
             "icon_url": "https://cdn.modrinth.com/data/PB/icon.png"},
        ])))
        .mount(&env.server)
        .await;

    for _ in 0..2 {
        let icons = env.content.icons(&inst.id).await.unwrap();
        let got: Vec<(&str, &str)> = icons
            .iter()
            .map(|i| (i.file.as_str(), i.icon_url.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "registrado.jar",
                    "https://cdn.modrinth.com/data/PA/icon.png"
                ),
                ("suelto.jar", "https://cdn.modrinth.com/data/PB/icon.png"),
            ]
        );
    }
    let cache = env.dir.path().join("cache/content-icons.json");
    assert!(cache.exists());
}

#[tokio::test]
async fn iconos_sin_red_no_fallan_ni_se_cachean_como_desconocidos() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::write(game.join("mods/suelto.jar"), b"suelto").unwrap();
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&env.server)
        .await;
    assert!(env.content.icons(&inst.id).await.unwrap().is_empty());
    // A failure leaves no trace: next time it is asked again.
    assert!(!env.dir.path().join("cache/content-icons.json").exists());
}

// ---- content.json ----

#[test]
fn content_json_conserva_el_formato() {
    let raw = r#"{
  "schema": 1,
  "files": [
    {
      "type": "mod",
      "file": "x.jar",
      "enabled": false,
      "source": "unknown",
      "project_id": null,
      "project_name": null,
      "version_number": null,
      "sha1": null,
      "url": null,
      "category": null
    }
  ]
}"#;
    let idx: ContentIndex = serde_json::from_str(raw).unwrap();
    assert_eq!(idx.files[0].kind, "mod");
    assert_eq!(idx.files[0].version_id, None);
    let back = serde_json::to_string_pretty(&idx).unwrap();
    assert_eq!(back, raw);
}

// ---- Modpacks de Modrinth ----

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        for (name, data) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

fn mr_file(path: &str, url: &str, data: &[u8], client: Option<&str>) -> Value {
    let mut f = json!({
        "path": path,
        "hashes": {"sha1": sha1_hex(data), "sha512": "x"},
        "downloads": [url],
        "fileSize": data.len(),
    });
    if let Some(c) = client {
        f["env"] = json!({"client": c, "server": "required"});
    }
    f
}

fn mr_index(files: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": "1.0",
        "name": "Mi pack",
        "files": files,
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.5"},
    }))
    .unwrap()
}

async fn serve_pack(env: &Env, name: &str, zip: Vec<u8>) -> String {
    Mock::given(method("GET"))
        .and(path(format!("/packs/{name}")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip))
        .mount(&env.server)
        .await;
    format!("{}/packs/{name}", env.server.uri())
}

#[tokio::test]
async fn modpack_con_loader_de_otro_minecraft_se_rechaza_sin_descargar_nada() {
    let env = env().await;
    // It would be requested if the pack ended up being installed.
    Mock::given(method("GET"))
        .and(path("/files/ok.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes("x"))
        .expect(0)
        .mount(&env.server)
        .await;
    let url = format!("{}/files/ok.jar", env.server.uri());
    let index = serde_json::to_vec(&json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1.0", "name": "Incoherente",
        "files": [mr_file("mods/ok.jar", &url, b"x", None)],
        // NeoForge 21.1.x es de 1.21.1, no de 1.21.4.
        "dependencies": {"minecraft": "1.21.4", "neoforge": "21.1.77"},
    }))
    .unwrap();
    let path = env.dir.path().join("incoherente.mrpack");
    std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();
    let err = env
        .content
        .install_modpack(path.to_str().unwrap(), None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "{err:?}");
    assert!(env.core.list_instances().await.unwrap().is_empty());
}

/// `install_modpack` rejects the pack: the preview gives the same error.
async fn preview_fails_like_the_install(env: &Env, index: &Value, name: Option<&str>) {
    let path = env.dir.path().join("refused.mrpack");
    let index = serde_json::to_vec(index).unwrap();
    std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();
    let source = path.to_str().unwrap();
    let real = env
        .content
        .install_modpack(source, name.map(str::to_owned))
        .await
        .unwrap_err();
    let preview = env
        .content
        .preview_modpack(source, name.map(str::to_owned))
        .await;
    match preview {
        Ok(p) => panic!("the preview says it would create {:?}: {real}", p.name),
        Err(e) => assert_eq!(e.to_string(), real.to_string()),
    }
}

#[tokio::test]
async fn preview_rejects_a_loader_for_another_minecraft() {
    let env = env().await;
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1.0", "name": "Casa", "files": [],
        "dependencies": {"minecraft": "1.21.1", "neoforge": "20.4.1"},
    });
    preview_fails_like_the_install(&env, &index, None).await;
}

#[tokio::test]
async fn preview_rejects_an_empty_name() {
    let env = env().await;
    let index: Value = serde_json::from_slice(&mr_index(vec![])).unwrap();
    preview_fails_like_the_install(&env, &index, Some("   ")).await;
}

#[tokio::test]
async fn preview_rejects_an_id_that_differs_only_in_case() {
    let env = env().await;
    std::fs::create_dir_all(env.dir.path().join("instances/Casa")).unwrap();
    let index: Value = serde_json::from_slice(&mr_index(vec![])).unwrap();
    preview_fails_like_the_install(&env, &index, Some("casa")).await;
}

#[tokio::test]
async fn curseforge_con_loader_de_otro_minecraft_se_rechaza_sin_crear_nada() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    let manifest = serde_json::to_vec(&json!({
        "minecraft": {"version": "1.21.4", "modLoaders": [
            {"id": "neoforge-21.1.77", "primary": true}
        ]},
        "manifestType": "minecraftModpack", "manifestVersion": 1,
        "name": "Incoherente", "overrides": "overrides", "files": [],
    }))
    .unwrap();
    let zip_path = env.dir.path().join("incoherente.zip");
    std::fs::write(&zip_path, build_zip(&[("manifest.json", &manifest)])).unwrap();
    let err = env
        .content
        .install_curseforge_pack(&zip_path, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "{err:?}");
    assert!(env.core.list_instances().await.unwrap().is_empty());
}

#[tokio::test]
async fn instala_un_mrpack_desde_url() {
    let env = env().await;
    let ok = b"mod bueno";
    let res = b"resource pack";
    mount_file(&env.server, "ok.jar", ok).await;
    mount_file(&env.server, "rp.zip", res).await;
    // It must not be requested: unsupported client.
    Mock::given(method("GET"))
        .and(path("/files/solo-servidor.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes("x"))
        .expect(0)
        .mount(&env.server)
        .await;
    let base = format!("{}/files", env.server.uri());
    let index = mr_index(vec![
        mr_file(
            "mods/ok.jar",
            &format!("{base}/ok.jar"),
            ok,
            Some("required"),
        ),
        mr_file("resourcepacks/rp.zip", &format!("{base}/rp.zip"), res, None),
        mr_file(
            "mods/solo-servidor.jar",
            &format!("{base}/solo-servidor.jar"),
            b"x",
            Some("unsupported"),
        ),
        // Server not allowed: skipped with a warning.
        mr_file(
            "mods/ajeno.jar",
            "https://evil.example.com/ajeno.jar",
            b"y",
            Some("required"),
        ),
    ]);
    let zip = build_zip(&[
        ("modrinth.index.json", &index),
        ("overrides/config/a.txt", b"base"),
        ("overrides/config/solo-base.txt", b"base"),
        ("client-overrides/config/a.txt", b"cliente"),
        ("overrides/../../escape.txt", b"zip-slip"),
    ]);
    // The malicious entry must really be in the zip for the test to be valid.
    let archive = zip::ZipArchive::new(std::io::Cursor::new(zip.clone())).unwrap();
    assert!(
        archive
            .file_names()
            .any(|n| n.is_ok_and(|n| n.contains("../..")))
    );
    let url = serve_pack(&env, "pack.mrpack", zip).await;

    let mut events = env.core.subscribe();
    let out = env.content.install_modpack(&url, None).await.unwrap();
    let inst = &out.instance;
    assert_eq!(inst.name, "Mi pack");
    assert_eq!(inst.game.mc, "1.21.1");
    assert_eq!(inst.game.loader, LoaderKind::Fabric);
    assert_eq!(inst.game.loader_version.as_deref(), Some("0.16.5"));
    assert_eq!(out.files_downloaded, 2);
    // The disallowed server and the pack downloaded from a URL (no hash to check).
    assert_eq!(out.warnings.len(), 2, "{:?}", out.warnings);
    assert!(
        out.warnings[0].message.contains("ajeno.jar"),
        "{:?}",
        out.warnings
    );
    assert!(
        out.warnings[1].message.starts_with("pack.mrpack: "),
        "{:?}",
        out.warnings
    );

    let game = game_dir(&env, inst);
    assert_eq!(std::fs::read(game.join("mods/ok.jar")).unwrap(), ok);
    assert_eq!(
        std::fs::read(game.join("resourcepacks/rp.zip")).unwrap(),
        res
    );
    assert!(!game.join("mods/solo-servidor.jar").exists());
    assert!(!game.join("mods/ajeno.jar").exists());
    // `client-overrides` pisa a `overrides`.
    assert_eq!(
        std::fs::read(game.join("config/a.txt")).unwrap(),
        b"cliente"
    );
    assert_eq!(
        std::fs::read(game.join("config/solo-base.txt")).unwrap(),
        b"base"
    );
    // Zip-slip: nothing outside the instance.
    assert!(!env.dir.path().join("escape.txt").exists());
    assert!(
        !env.core
            .instance_dir(&inst.id)
            .unwrap()
            .join("escape.txt")
            .exists()
    );
    assert!(!env.dir.path().join("instances/escape.txt").exists());

    let index = index_of(&env, inst).await;
    assert_eq!(index.files.len(), 2);
    let m = index.find("mod", "ok.jar").unwrap();
    assert_eq!(m.sha1.as_deref(), Some(sha1_hex(ok).as_str()));
    assert!(index.find("resourcepack", "rp.zip").is_some());
    // A copy was saved in the modpack cache.
    assert!(env.dir.path().join("cache/modpacks").is_dir());

    let mut seen = false;
    while let Ok(ev) = events.try_recv() {
        seen |= matches!(ev, Event::Progress { ref stage, .. } if stage == "modpack");
    }
    assert!(seen, "debe emitir progreso con stage modpack");
}

fn cached_packs(env: &Env) -> Vec<String> {
    match std::fs::read_dir(env.dir.path().join("cache/modpacks")) {
        Ok(rd) => rd
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[tokio::test]
async fn modpack_por_url_se_descarga_una_vez_y_no_se_queda_en_cache() {
    let env = env().await;
    let zip = build_zip(&[("modrinth.index.json", &mr_index(vec![]))]);
    Mock::given(method("GET"))
        .and(path("/packs/pack.mrpack"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip))
        .expect(1)
        .mount(&env.server)
        .await;
    let url = format!("{}/packs/pack.mrpack", env.server.uri());

    // The `--dry-run` that the skill asks for, and then the real installation.
    env.content.preview_modpack(&url, None).await.unwrap();
    env.content.install_modpack(&url, None).await.unwrap();
    assert_eq!(cached_packs(&env), Vec::<String>::new());
}

/// Serves a pack with a single config file at a link that is always the same, by a server that
/// answers 304 to who already has it.
async fn serve_pack_version(env: &Env, text: &str) -> String {
    let zip = build_zip(&[
        ("modrinth.index.json", &mr_index(vec![])),
        ("overrides/config/a.txt", text.as_bytes()),
    ]);
    let (etag, date) = (
        format!("\"{}\"", sha1_hex(&zip)),
        "Thu, 24 Dec 2026 10:00:00 GMT",
    );
    env.server.reset().await;
    Mock::given(path("/packs/pack.mrpack"))
        .and(header("if-none-match", etag.as_str()))
        // `header` splits a value at its commas.
        .and(move |r: &wiremock::Request| {
            r.headers
                .get("if-modified-since")
                .is_some_and(|v| v == date)
        })
        .respond_with(ResponseTemplate::new(304))
        .mount(&env.server)
        .await;
    Mock::given(path("/packs/pack.mrpack"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", etag)
                .insert_header("Last-Modified", date)
                .set_body_bytes(zip),
        )
        .mount(&env.server)
        .await;
    format!("{}/packs/pack.mrpack", env.server.uri())
}

/// The author corrects the pack and uploads it to the same link after somebody saw it with
/// `--dry-run`: what is installed is what the link serves now.
#[tokio::test]
async fn a_pack_corrected_at_the_same_link_after_a_dry_run_is_the_one_installed() {
    let env = env().await;
    let url = serve_pack_version(&env, "with the mistake").await;
    env.content.preview_modpack(&url, None).await.unwrap();

    serve_pack_version(&env, "corrected").await;
    let out = env.content.install_modpack(&url, None).await.unwrap();
    let config = game_dir(&env, &out.instance).join("config/a.txt");
    assert_eq!(std::fs::read_to_string(config).unwrap(), "corrected");

    // Looking again before installing does not change it.
    env.content.preview_modpack(&url, None).await.unwrap();
    serve_pack_version(&env, "corrected twice").await;
    env.content.preview_modpack(&url, None).await.unwrap();
    let out = env.content.install_modpack(&url, None).await.unwrap();
    let config = game_dir(&env, &out.instance).join("config/a.txt");
    assert_eq!(std::fs::read_to_string(config).unwrap(), "corrected twice");
    assert_eq!(cached_packs(&env), Vec::<String>::new());
}

/// The copy of the preview is still used if the link serves the same, and also if it cannot be
/// known: the server fails or there is no network.
#[tokio::test]
async fn the_pack_of_a_dry_run_is_not_downloaded_again_if_it_did_not_change() {
    let env = env().await;
    let url = serve_pack_version(&env, "same").await;
    env.content.preview_modpack(&url, None).await.unwrap();
    env.content.preview_modpack(&url, None).await.unwrap();
    env.content.install_modpack(&url, None).await.unwrap();
    let asked = env.server.received_requests().await.unwrap();
    let conditional = |r: &&wiremock::Request| r.headers.contains_key("if-none-match");
    assert_eq!(asked.iter().filter(conditional).count(), 2);
    assert_eq!(asked.len(), 3, "only the first one downloads it");

    env.content.preview_modpack(&url, None).await.unwrap();
    env.server.reset().await;
    Mock::given(path("/packs/pack.mrpack"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&env.server)
        .await;
    env.content.preview_modpack(&url, None).await.unwrap();

    let offline = Core::open(Options {
        data_dir: Some(env.dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    let out = offline.content().install_modpack(&url, None).await.unwrap();
    let config = game_dir(&env, &out.instance).join("config/a.txt");
    assert_eq!(std::fs::read_to_string(config).unwrap(), "same");
}

/// A name in Korean takes nine characters per letter once it is in a URL, but it is a normal
/// one on disk: the copy of the cache has to fit too.
#[tokio::test]
async fn a_modpack_with_a_long_non_latin_file_name_installs_from_its_url() {
    let env = env().await;
    let zip = build_zip(&[("modrinth.index.json", &mr_index(vec![]))]);
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip.clone()))
        .mount(&env.server)
        .await;
    let name = format!("{} 1.20.1.mrpack", "\u{ac00}".repeat(25));
    // The same file, downloaded by hand, installs.
    let local = env.dir.path().join(&name);
    std::fs::write(&local, zip).unwrap();
    let local = local.to_str().unwrap();
    env.content.install_modpack(local, None).await.unwrap();

    let url = url::Url::parse(&format!("{}/packs/{name}", env.server.uri())).unwrap();
    env.content
        .preview_modpack(url.as_str(), None)
        .await
        .expect("preview");
    env.content
        .install_modpack(url.as_str(), None)
        .await
        .expect("install");
}

/// `downloads` lists every address of the same file: one that is gone does not lose the pack.
#[tokio::test]
async fn a_mrpack_file_is_downloaded_from_its_second_address() {
    let env = env().await;
    // Only this one is served: `gone.jar` answers 404.
    mount_file(&env.server, "a.jar", b"mod").await;
    let base = format!("{}/files", env.server.uri());
    let mut file = mr_file("mods/a.jar", "", b"mod", None);
    file["downloads"] = json!([format!("{base}/gone.jar"), format!("{base}/a.jar")]);
    // The first one works, and the one of Modrinth says which mod it is.
    let mut known = mr_file("mods/b.jar", "", b"mod", None);
    known["downloads"] = json!([
        format!("{base}/a.jar"),
        "https://cdn.modrinth.com/data/AANobbMI/versions/ABCD1234/b.jar"
    ]);
    let zip = build_zip(&[("modrinth.index.json", &mr_index(vec![file, known]))]);
    let pack = env.dir.path().join("pack.mrpack");
    std::fs::write(&pack, zip).unwrap();

    let out = env
        .content
        .install_modpack(pack.to_str().unwrap(), None)
        .await
        .unwrap();
    let game = game_dir(&env, &out.instance);
    assert_eq!(std::fs::read(game.join("mods/a.jar")).unwrap(), b"mod");
    let mods = env.content.list(&out.instance.id).await.unwrap();
    let b = mods.iter().find(|m| m.file == "b.jar").unwrap();
    assert_eq!(b.project_id.as_deref(), Some("AANobbMI"));
}

/// A pack without a name gives its file's to the instance, also from a URL: the key of the
/// cache is internal.
#[tokio::test]
async fn a_nameless_modpack_from_a_url_is_named_like_its_file() {
    let env = env().await;
    let manifest = serde_json::to_vec(&json!({
        "minecraft": {"version": "1.21.1", "modLoaders": []},
        "manifestType": "minecraftModpack", "manifestVersion": 1,
        "overrides": "overrides", "files": [],
    }))
    .unwrap();
    let zip = build_zip(&[("manifest.json", &manifest)]);
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip.clone()))
        .mount(&env.server)
        .await;
    for name in ["MyPack", "My Pack+ 1.2", "\u{ac00}\u{b098}"] {
        let local = env.dir.path().join(format!("{name}.zip"));
        std::fs::write(&local, &zip).unwrap();
        let local = local.to_str().unwrap();
        let from_file = env.content.install_modpack(local, None).await.unwrap();
        assert_eq!(from_file.instance.name, name);

        let url = url::Url::parse(&format!("{}/packs/{name}.zip", env.server.uri())).unwrap();
        let from_url = env.content.install_modpack(url.as_str(), None).await;
        assert_eq!(from_url.unwrap().instance.name, name);
    }
    // Encoded, the last part of the URL can hold what a file name cannot.
    let url = format!("{}/packs/..%2F..%2Fup%3A.zip", env.server.uri());
    let odd = env.content.install_modpack(&url, None).await.unwrap();
    assert_eq!(odd.instance.name, "modpack");
}

/// The preview rejects the packs that the install rejects before downloading anything: a loader
/// of another Minecraft and an empty name.
#[tokio::test]
async fn the_preview_rejects_what_the_install_rejects() {
    let env = env().await;
    let index = |name: &str, mc: &str, loader: &str, version: &str| {
        serde_json::to_vec(&json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0", "name": name,
            "files": [], "dependencies": {"minecraft": mc, loader: version},
        }))
        .unwrap()
    };
    let packs = [
        ("neoforge", index("Pack", "1.21.4", "neoforge", "21.1.77")),
        ("nameless", index("", "1.21.1", "fabric-loader", "0.16.5")),
    ];
    for (case, index) in &packs {
        let path = env.dir.path().join(format!("{case}.mrpack"));
        std::fs::write(&path, build_zip(&[("modrinth.index.json", index)])).unwrap();
        let pack = path.to_str().unwrap();
        let install = env.content.install_modpack(pack, None).await.unwrap_err();
        assert!(
            matches!(install, Error::InvalidInput(_)),
            "{case}: {install}"
        );
        let preview = env.content.preview_modpack(pack, None).await;
        assert_eq!(
            preview.map(|p| p.warnings).map_err(|e| e.to_string()),
            Err(install.to_string()),
            "{case}"
        );
    }
}

/// A URL does not publish the pack's hash: whoever downloads it sees that in the
/// warnings (installation and preview); a local file does not warn.
#[tokio::test]
async fn modpack_por_url_avisa_de_que_no_se_pudo_verificar() {
    let env = env().await;
    let zip = build_zip(&[("modrinth.index.json", &mr_index(vec![]))]);
    Mock::given(method("GET"))
        .and(path("/packs/pack.mrpack"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip.clone()))
        .mount(&env.server)
        .await;
    let url = format!("{}/packs/pack.mrpack", env.server.uri());
    let esperado = |w: &crate::notice::Warnings| {
        let sin: Vec<_> = w.iter().filter(|w| w.kind == "pack_no_hash").collect();
        assert_eq!(sin.len(), 1, "{w:?}");
        assert!(sin[0].message.contains("could not verify"), "{w:?}");
        // The file name from the URL, not the internal name in the cache.
        assert!(sin[0].message.starts_with("pack.mrpack: "), "{w:?}");
        assert_eq!(sin[0].params["name"], "pack.mrpack", "{w:?}");
    };

    esperado(
        &env.content
            .preview_modpack(&url, None)
            .await
            .unwrap()
            .warnings,
    );
    esperado(
        &env.content
            .install_modpack(&url, None)
            .await
            .unwrap()
            .warnings,
    );

    let local = env.dir.path().join("local.mrpack");
    std::fs::write(&local, zip).unwrap();
    let local = local.to_str().unwrap();
    let p = env.content.preview_modpack(local, None).await.unwrap();
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    let i = env.content.install_modpack(local, None).await.unwrap();
    assert!(i.warnings.is_empty(), "{:?}", i.warnings);
}

/// With the SHA-1 that the API gives, a different body installs nothing and does
/// not stay in the cache; with the right one, the "no hash" warning does not appear.
#[tokio::test]
async fn modpack_por_url_con_sha1_se_verifica() {
    let env = env().await;
    let bueno = build_zip(&[("modrinth.index.json", &mr_index(vec![]))]);
    let hash = sha1_hex(&bueno);
    let cambiado = build_zip(&[
        ("modrinth.index.json", &mr_index(vec![])),
        ("overrides/config/malo.txt", b"malo"),
    ]);
    let url = serve_pack(&env, "pack.mrpack", cambiado).await;

    let err = env
        .content
        .install_modpack_sha1(&url, None, Some(&hash))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("does not match"), "{err}");
    assert!(env.core.list_instances().await.unwrap().is_empty());
    assert_eq!(cached_packs(&env), Vec::<String>::new());

    env.server.reset().await;
    let url = serve_pack(&env, "pack.mrpack", bueno).await;
    let out = env
        .content
        .install_modpack_sha1(&url, None, Some(&hash.to_uppercase()))
        .await
        .unwrap();
    assert!(
        out.warnings.iter().all(|w| w.kind != "pack_no_hash"),
        "{:?}",
        out.warnings
    );
    assert_eq!(env.core.list_instances().await.unwrap().len(), 1);
}

/// What a preview left in the cache is not reused if it does not match the SHA-1
/// from the API: it is discarded and downloaded again.
#[tokio::test]
async fn la_copia_de_cache_se_comprueba_con_el_sha1() {
    let env = env().await;
    let zip = build_zip(&[("modrinth.index.json", &mr_index(vec![]))]);
    let hash = sha1_hex(&zip);
    let url = serve_pack(&env, "pack.mrpack", zip).await;

    env.content.preview_modpack(&url, None).await.unwrap();
    let copia = cached_packs(&env);
    assert_eq!(copia.len(), 1, "{copia:?}");
    let copia = env.dir.path().join("cache/modpacks").join(&copia[0]);
    std::fs::write(&copia, b"cambiada en disco").unwrap();

    let out = env
        .content
        .install_modpack_sha1(&url, None, Some(&hash))
        .await
        .unwrap();
    assert!(
        out.warnings.iter().all(|w| w.kind != "pack_no_hash"),
        "{:?}",
        out.warnings
    );
    assert_eq!(env.core.list_instances().await.unwrap().len(), 1);
}

#[tokio::test]
async fn la_cache_de_modpacks_borra_lo_viejo() {
    let env = env().await;
    let dir = env.dir.path().join("cache/modpacks");
    std::fs::create_dir_all(&dir).unwrap();
    let old = dir.join("1234abcd-viejo.mrpack");
    std::fs::write(&old, b"x").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(2 * 86_400))
        .unwrap();
    let zip = build_zip(&[("modrinth.index.json", &mr_index(vec![]))]);
    let url = serve_pack(&env, "pack.mrpack", zip).await;

    env.content.preview_modpack(&url, None).await.unwrap();
    let left = cached_packs(&env);
    assert!(!left.iter().any(|n| n.contains("viejo")), "{left:?}");
}

#[tokio::test]
async fn mrpack_con_hash_incorrecto_falla_y_limpia() {
    let env = env().await;
    mount_file(&env.server, "bueno.jar", b"bueno").await;
    mount_file(&env.server, "malo.jar", b"contenido distinto").await;
    let base = format!("{}/files", env.server.uri());
    let index = mr_index(vec![
        mr_file(
            "mods/bueno.jar",
            &format!("{base}/bueno.jar"),
            b"bueno",
            None,
        ),
        mr_file(
            "mods/malo.jar",
            &format!("{base}/malo.jar"),
            b"el hash es de otro",
            None,
        ),
    ]);
    let zip = build_zip(&[("modrinth.index.json", &index), ("overrides/a.txt", b"a")]);
    let path = env.dir.path().join("malo.mrpack");
    std::fs::write(&path, zip).unwrap();

    let err = env
        .content
        .install_modpack(path.to_str().unwrap(), None)
        .await
        .unwrap_err();
    assert!(matches!(err, crate::Error::HashMismatch { .. }), "{err:?}");
    assert!(env.core.list_instances().await.unwrap().is_empty());
    let leftovers: Vec<_> = std::fs::read_dir(env.dir.path().join("instances"))
        .map(|d| d.map(|e| e.unwrap().file_name()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

/// Names in `instances/`, hidden ones included.
fn instance_folders(env: &Env) -> Vec<String> {
    std::fs::read_dir(env.dir.path().join("instances"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default()
}

/// A two-mod pack whose second file does not arrive until the sender says so.
async fn held_pack(env: &Env) -> (String, tokio::sync::oneshot::Sender<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (uno, dos) = (b"mod uno".as_slice(), b"mod dos".as_slice());
    mount_file(&env.server, "uno.jar", uno).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let held = format!("http://{}/dos.jar", listener.local_addr().unwrap());
    let (go, gate) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
        }
        if gate.await.is_ok() {
            let head = "HTTP/1.1 200 OK\r\ncontent-length: 7\r\nconnection: close\r\n\r\n";
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(dos).await.unwrap();
        }
    });
    let base = format!("{}/files", env.server.uri());
    let index = mr_index(vec![
        mr_file("mods/uno.jar", &format!("{base}/uno.jar"), uno, None),
        mr_file("mods/dos.jar", &held, dos, None),
    ]);
    let zip = build_zip(&[("modrinth.index.json", &index)]);
    (serve_pack(env, "lento.mrpack", zip).await, go)
}

async fn first_progress(rx: &mut tokio::sync::broadcast::Receiver<Event>) {
    while !matches!(rx.recv().await, Ok(Event::Progress { .. })) {}
}

/// While it downloads, and if the app closes halfway, there is no instance to play or delete:
/// only the hidden folder that a later start sweeps.
#[tokio::test]
async fn a_modpack_is_not_an_instance_until_it_is_complete() {
    let env = env().await;
    let (url, _held) = held_pack(&env).await;
    let mut rx = env.core.subscribe();
    tokio::select! {
        r = env.content.install_modpack(&url, None) => panic!("it should still download: {r:?}"),
        () = async {
            first_progress(&mut rx).await;
            let listed = env.core.list_instances().await.unwrap();
            assert!(listed.is_empty(), "{listed:?}");
        } => {}
    }
    assert!(env.core.list_instances().await.unwrap().is_empty());
    let left = instance_folders(&env);
    assert!(
        left.len() == 1 && left[0].starts_with(".importando-"),
        "{left:?}"
    );
}

/// A computer that slept for days halfway through: another process that opens then sweeps the
/// cut installs, and this one, still running, goes on with everything it had downloaded.
#[tokio::test]
async fn the_sweep_does_not_touch_a_modpack_being_installed() {
    let env = env().await;
    let (url, go) = held_pack(&env).await;
    let mut rx = env.core.subscribe();
    let (installed, ()) = tokio::join!(env.content.install_modpack(&url, None), async {
        first_progress(&mut rx).await;
        let days = 3 * 24 * 3600;
        env.core
            .purge_stale_imports(crate::fsutil::now_secs() + days)
            .await;
        go.send(()).unwrap();
    });
    let installed = installed.unwrap().instance;
    let mods = game_dir(&env, &installed).join("mods");
    assert!(mods.join("uno.jar").is_file() && mods.join("dos.jar").is_file());
    assert_eq!(instance_folders(&env), ["mi-pack"]);
}

/// An instance created with the same name during the download keeps its id and its folder.
#[tokio::test]
async fn a_modpack_does_not_write_into_an_instance_created_meanwhile() {
    let env = env().await;
    let (url, go) = held_pack(&env).await;
    let mut rx = env.core.subscribe();
    let (installed, other) = tokio::join!(env.content.install_modpack(&url, None), async {
        first_progress(&mut rx).await;
        let game = GameVersion {
            mc: "1.21.1".into(),
            loader: LoaderKind::Fabric,
            loader_version: None,
            extra: Default::default(),
        };
        let name = "Mi pack".into();
        let other = env.core.create_instance(NewInstance { name, game }).await;
        go.send(()).unwrap();
        other
    });
    let other = other.unwrap();
    let installed = installed.unwrap().instance;
    assert_eq!(other.id, "mi-pack");
    assert_eq!(installed.id, "mi-pack-2");
    let mods = game_dir(&env, &installed).join("mods");
    assert!(mods.join("uno.jar").is_file() && mods.join("dos.jar").is_file());
    assert_eq!(index_of(&env, &installed).await.files.len(), 2);
    assert!(!game_dir(&env, &other).join("mods").exists());
    let mut left = instance_folders(&env);
    left.sort();
    assert_eq!(left, ["mi-pack", "mi-pack-2"]);
}

#[tokio::test]
async fn un_modpack_sin_nombre_se_rechaza_sin_crear_nada() {
    let env = env().await;
    let (url, _held) = held_pack(&env).await;
    let err = env
        .content
        .install_modpack(&url, Some("  ".into()))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "{err:?}");
    let left = instance_folders(&env);
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test]
async fn mrpack_con_ruta_insegura_se_rechaza_sin_crear_nada() {
    let env = env().await;
    mount_file(&env.server, "evil.jar", b"evil").await;
    let base = format!("{}/files", env.server.uri());
    for bad in [
        "../evil.jar",
        "mods/../../evil.jar",
        "/etc/evil.jar",
        "mods\\..\\x.jar",
        "mods\\..\\..\\evil.jar",
        "mods/..\\../evil.jar",
        "\\evil.jar",
        "\\\\server\\share\\evil.jar",
        "C:\\evil.jar",
        "mods\\C:\\evil.jar",
        "mods/c:evil.jar",
    ] {
        let index = mr_index(vec![mr_file(
            bad,
            &format!("{base}/evil.jar"),
            b"evil",
            None,
        )]);
        let path = env.dir.path().join("evil.mrpack");
        std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();
        let err = env
            .content
            .install_modpack(path.to_str().unwrap(), None)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), "invalid_path", "{bad}: {err:?}");
        assert!(env.core.list_instances().await.unwrap().is_empty());
    }
    assert!(!env.dir.path().join("evil.jar").exists());
}

/// Some tools repeat a file in the index, and those of Windows write its separator.
#[tokio::test]
async fn mrpack_with_a_repeated_file_or_backslashes_is_installed_once() {
    let env = env().await;
    mount_file(&env.server, "a.jar", b"a").await;
    mount_file(&env.server, "b.jar", b"b").await;
    let a = format!("{}/files/a.jar", env.server.uri());
    let b = format!("{}/files/b.jar", env.server.uri());
    let index = mr_index(vec![
        mr_file("mods/a.jar", "https://example.com/a.jar", b"a", None),
        mr_file("mods/a.jar", &a, b"a", None),
        mr_file("mods\\a.jar", &a, b"a", None),
        mr_file("mods/./a.jar", &a, b"a", None),
        mr_file("mods/b.jar", &a, b"a", Some("unsupported")),
        mr_file("mods\\b.jar", &b, b"b", None),
    ]);
    let path = env.dir.path().join("repeated.mrpack");
    std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();
    let out = env
        .content
        .install_modpack(path.to_str().unwrap(), None)
        .await
        .unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let mods = game_dir(&env, &out.instance).join("mods");
    assert_eq!(std::fs::read(mods.join("a.jar")).unwrap(), b"a");
    assert_eq!(std::fs::read(mods.join("b.jar")).unwrap(), b"b");
    assert_eq!(std::fs::read_dir(&mods).unwrap().count(), 2);
    let mut files: Vec<_> = (index_of(&env, &out.instance).await.files.into_iter())
        .map(|f| f.file)
        .collect();
    files.sort();
    assert_eq!(files, ["a.jar", "b.jar"]);
}

/// Two different files for one path: nobody knows which one the pack wants.
#[tokio::test]
async fn mrpack_with_two_files_for_one_path_is_rejected() {
    let env = env().await;
    mount_file(&env.server, "a.jar", b"a").await;
    mount_file(&env.server, "b.jar", b"b").await;
    let a = format!("{}/files/a.jar", env.server.uri());
    let b = format!("{}/files/b.jar", env.server.uri());
    for other in ["mods/a.jar", "mods/./a.jar", "mods\\a.jar"] {
        let index = mr_index(vec![
            mr_file("mods/a.jar", &a, b"a", None),
            mr_file(other, &b, b"b", None),
        ]);
        let path = env.dir.path().join("two.mrpack");
        std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();
        let err = env
            .content
            .install_modpack(path.to_str().unwrap(), None)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), "invalid_input", "{other}: {err:?}");
        assert!(env.core.list_instances().await.unwrap().is_empty());
    }
}

/// `mods/` and `mods/.` pass `safe_join` but are the folder itself: the download
/// would leave a file named `mods` where the folder should be.
#[tokio::test]
async fn mrpack_con_ruta_que_nombra_una_carpeta_se_rechaza_sin_crear_nada() {
    let env = env().await;
    mount_file(&env.server, "a.jar", b"a").await;
    let base = format!("{}/files", env.server.uri());
    for bad in ["mods/", "mods/.", "mods//", "mods\\"] {
        let index = mr_index(vec![mr_file(bad, &format!("{base}/a.jar"), b"a", None)]);
        let path = env.dir.path().join("carpeta.mrpack");
        std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();
        let err = env
            .content
            .install_modpack(path.to_str().unwrap(), None)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), "invalid_path", "{bad}: {err:?}");
        assert!(env.core.list_instances().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn install_modpack_detecta_el_formato() {
    let env = env().await;
    let index = mr_index(vec![]);
    let path = env.dir.path().join("auto.zip");
    std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();
    let out = env
        .content
        .install_modpack(path.to_str().unwrap(), Some("Auto".into()))
        .await
        .unwrap();
    assert_eq!(out.instance.name, "Auto");
    assert_eq!(out.files_total, 0);

    std::fs::write(&path, build_zip(&[("otra-cosa.txt", b"x")])).unwrap();
    let err = env
        .content
        .install_modpack(path.to_str().unwrap(), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("is not a modpack"), "{err}");
    assert_eq!(env.core.list_instances().await.unwrap().len(), 1);
}

#[tokio::test]
async fn vista_previa_de_modpack_no_crea_nada() {
    let env = env().await;
    let base = format!("{}/files", env.server.uri());
    Mock::given(method("GET"))
        .and(path("/files/ok.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes("x"))
        .expect(0)
        .mount(&env.server)
        .await;
    let index = mr_index(vec![
        mr_file("mods/ok.jar", &format!("{base}/ok.jar"), b"x", None),
        mr_file(
            "mods/ajeno.jar",
            "https://evil.example.com/a.jar",
            b"y",
            None,
        ),
    ]);
    let path = env.dir.path().join("pack.mrpack");
    std::fs::write(&path, build_zip(&[("modrinth.index.json", &index)])).unwrap();

    let p = env
        .content
        .preview_modpack(path.to_str().unwrap(), None)
        .await
        .unwrap();
    assert!(p.dry_run);
    assert_eq!(p.format, PackFormat::Modrinth);
    assert_eq!(p.name, "Mi pack");
    assert_eq!(p.game.mc, "1.21.1");
    assert_eq!(p.files, ["mods/ok.jar"]);
    assert_eq!(p.warnings.len(), 1, "{:?}", p.warnings);
    assert!(env.core.list_instances().await.unwrap().is_empty());
}

#[tokio::test]
async fn mrpack_invalido_se_rechaza() {
    let env = env().await;
    let path = env.dir.path().join("x.mrpack");
    std::fs::write(&path, build_zip(&[("otra-cosa.txt", b"x")])).unwrap();
    let err = env
        .content
        .install_modpack(path.to_str().unwrap(), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("modrinth.index.json"), "{err}");

    let bad = serde_json::to_vec(&json!({
        "formatVersion": 2, "game": "minecraft", "files": [], "dependencies": {"minecraft": "1.21"}
    }))
    .unwrap();
    std::fs::write(&path, build_zip(&[("modrinth.index.json", &bad)])).unwrap();
    let err = env
        .content
        .install_modpack(path.to_str().unwrap(), Some("Nombre".into()))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("formatVersion"), "{err}");
    assert!(env.core.list_instances().await.unwrap().is_empty());
}

// ---- CurseForge ----

#[tokio::test]
async fn curseforge_sin_clave_da_error_claro() {
    let env = env().await;
    let err = env
        .content
        .search(&ContentQuery {
            source: Source::CurseForge,
            text: "jei".into(),
            ..ContentQuery::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(err, crate::Error::CurseForgeKeyMissing));
    assert_eq!(err.kind(), "curseforge_key_missing");
    assert!(!env.core.has_curseforge_key().await.unwrap());
    // A blank key does not count.
    assert!(env.core.set_curseforge_key("   ").await.is_err());
}

fn cf_file(id: u64, mod_id: u64, name: &str, url: Option<String>, data: &[u8]) -> Value {
    json!({
        "id": id, "modId": mod_id, "displayName": name, "fileName": name,
        "releaseType": 1, "fileDate": "2024-05-01T00:00:00Z", "fileLength": data.len(),
        "downloadUrl": url,
        "gameVersions": ["1.21.1", "Fabric"],
        "hashes": [{"value": sha1_hex(data), "algo": 1}, {"value": "md5", "algo": 2}],
        "dependencies": [{"modId": 999, "relationType": 3}, {"modId": 5, "relationType": 2}],
    })
}

#[tokio::test]
async fn curseforge_busca_con_la_clave_del_keyring() {
    let env = env().await;
    env.core
        .set_curseforge_key("  clave-de-prueba ")
        .await
        .unwrap();
    assert!(env.core.has_curseforge_key().await.unwrap());
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/search"))
        .and(header("x-api-key", "clave-de-prueba"))
        .and(query_param("gameId", "432"))
        .and(query_param("classId", "6"))
        .and(query_param("searchFilter", "jei"))
        .and(query_param("gameVersion", "1.21.1"))
        .and(query_param("modLoaderType", "4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{
                "id": 238222, "slug": "jei", "name": "JEI", "summary": "Items",
                "authors": [{"name": "mezz"}], "logo": {"url": "https://x/l.png"},
                "downloadCount": 1.5e8, "thumbsUpCount": 3, "classId": 6,
                "categories": [{"name": "Utilidades"}], "dateModified": "2024-01-01T00:00:00Z"
            }],
            "pagination": {"index": 0, "pageSize": 20, "resultCount": 1, "totalCount": 1}
        })))
        .expect(1)
        .mount(&env.server)
        .await;
    let page = env
        .content
        .search(&ContentQuery {
            source: Source::CurseForge,
            text: "jei".into(),
            mc: Some("1.21.1".into()),
            loader: Some(LoaderKind::Fabric),
            ..ContentQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.total, 1);
    let hit = &page.items[0];
    assert_eq!(hit.id, "238222");
    assert_eq!(hit.source, Source::CurseForge);
    assert_eq!(hit.kind, Some(ContentKind::Mod));
    assert_eq!(hit.author.as_deref(), Some("mezz"));
    assert_eq!(hit.downloads, 150_000_000);
}

#[tokio::test]
async fn curseforge_usa_la_url_del_cdn_si_falta_downloadurl() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/42/files"))
        .and(query_param("gameVersion", "1.21.1"))
        .and(query_param("modLoaderType", "4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                cf_file(5_123_456, 42, "sin-url.jar", None, b"a"),
                cf_file(5_123_457, 42, "con-url.jar", Some("https://mediafilez.forgecdn.net/x.jar".into()), b"b"),
            ],
            "pagination": {"index": 0, "pageSize": 50, "resultCount": 2, "totalCount": 2}
        })))
        .mount(&env.server)
        .await;
    let versions = env
        .content
        .versions(
            Source::CurseForge,
            "42",
            Some("1.21.1"),
            Some(LoaderKind::Fabric),
        )
        .await
        .unwrap();
    assert_eq!(versions.len(), 2);
    let f = &versions[0].files[0];
    assert_eq!(f.filename, "sin-url.jar");
    assert_eq!(
        f.url,
        "https://edge.forgecdn.net/files/5123/456/sin-url.jar"
    );
    assert!(f.fallback_url);
    assert_eq!(f.sha1.as_deref(), Some(sha1_hex(b"a").as_str()));
    let g = &versions[1].files[0];
    assert!(!g.fallback_url);
    assert_eq!(g.url, "https://mediafilez.forgecdn.net/x.jar");
    assert_eq!(versions[0].loaders, ["fabric"]);
    assert_eq!(versions[0].mc_versions, ["1.21.1"]);
    // Dependencias: 3 = obligatoria, 2 = opcional.
    assert_eq!(versions[0].required_dependencies().count(), 1);
    assert_eq!(
        versions[0].dependencies[0].project_id.as_deref(),
        Some("999")
    );
}

/// `GET /mods/{id}/files` as the official API answers it: newest first, at most 50 per
/// page, starting at `index`.
struct CfFilePages(Vec<Value>);

impl wiremock::Respond for CfFilePages {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let param = |name: &str| {
            req.url
                .query_pairs()
                .find(|(k, _)| k == name)
                .and_then(|(_, v)| v.parse::<usize>().ok())
        };
        let index = param("index").unwrap_or(0);
        let size = param("pageSize").unwrap_or(50).min(50);
        let data: Vec<_> = self.0.iter().skip(index).take(size).cloned().collect();
        ResponseTemplate::new(200).set_body_json(json!({
            "pagination": {
                "index": index, "pageSize": size,
                "resultCount": data.len(), "totalCount": self.0.len()
            },
            "data": data,
        }))
    }
}

/// A CurseForge project with 60 files for the same Minecraft and loader: the 55 newest are
/// betas and the 5 oldest, releases.
#[tokio::test]
async fn curseforge_lists_and_chooses_among_all_the_files_of_a_project() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let files: Vec<Value> = (0..60u64)
        .map(|n| {
            let id = 5_000_060 - n;
            let name = format!("mod-{id}.jar");
            let url = format!("{}/dl/{name}", env.server.uri());
            let mut f = cf_file(id, 42, &name, Some(url), b"jar");
            f["releaseType"] = json!(if n < 55 { 2 } else { 1 });
            f["fileDate"] = json!(format!("2024-05-01T00:{:02}:00Z", 59 - n));
            f["dependencies"] = json!([]);
            f
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/42/files"))
        .and(query_param("gameVersion", "1.21.1"))
        .and(query_param("modLoaderType", "4"))
        .respond_with(CfFilePages(files))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"id": 42, "slug": "mod", "name": "Mod", "classId": 6}
        })))
        .mount(&env.server)
        .await;

    let versions = env
        .content
        .versions(
            Source::CurseForge,
            "42",
            Some("1.21.1"),
            Some(LoaderKind::Fabric),
        )
        .await
        .unwrap();
    // What «Install» would put in the instance without choosing a version.
    let out = env
        .content
        .install_many(&inst.id, Source::CurseForge, &["42"], None, None, true)
        .await
        .unwrap();
    assert_eq!(
        (versions.len(), out.installed[0].file.as_str()),
        (60, "mod-5000005.jar"),
        "all the files, and the newest release"
    );
}

#[tokio::test]
async fn instala_un_modpack_de_curseforge() {
    let env = env().await;
    let manifest = |files: Value| {
        serde_json::to_vec(&json!({
            "minecraft": {"version": "1.20.1", "modLoaders": [
                {"id": "forge-47.2.0", "primary": true}
            ]},
            "manifestType": "minecraftModpack", "manifestVersion": 1,
            "name": "Pack CF", "overrides": "overrides", "files": files,
        }))
        .unwrap()
    };
    let files = json!([
        {"projectID": 10, "fileID": 100, "required": true},
        {"projectID": 20, "fileID": 200, "required": true},
        {"projectID": 30, "fileID": 300, "required": false},
    ]);
    let zip = build_zip(&[
        ("manifest.json", &manifest(files.clone())),
        ("overrides/options.txt", b"opciones"),
        ("overrides/../../escape.txt", b"zip-slip"),
    ]);
    let zip_path = env.dir.path().join("cf.zip");
    std::fs::write(&zip_path, &zip).unwrap();

    // No key: error before creating the instance.
    let err = env
        .content
        .install_curseforge_pack(&zip_path, None)
        .await
        .unwrap_err();
    assert!(matches!(err, crate::Error::CurseForgeKeyMissing));
    assert!(env.core.list_instances().await.unwrap().is_empty());

    env.core.set_curseforge_key("clave").await.unwrap();
    mount_file(&env.server, "mod.jar", b"mod").await;
    mount_file(&env.server, "pack.zip", b"rp").await;
    let url = |n: &str| Some(format!("{}/files/{n}", env.server.uri()));
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods/files"))
        .and(header("x-api-key", "clave"))
        .and(body_partial_json(json!({"fileIds": [100, 200, 300]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            cf_file(100, 10, "mod.jar", url("mod.jar"), b"mod"),
            cf_file(200, 20, "pack.zip", url("pack.zip"), b"rp"),
        ]})))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 10, "slug": "m", "name": "Mod", "summary": "", "classId": 6},
            {"id": 20, "slug": "r", "name": "Textures", "summary": "", "classId": 12},
        ]})))
        .mount(&env.server)
        .await;

    let out = env
        .content
        .install_curseforge_pack(&zip_path, None)
        .await
        .unwrap();
    let inst = &out.instance;
    assert_eq!(inst.name, "Pack CF");
    assert_eq!(inst.game.loader, LoaderKind::Forge);
    assert_eq!(inst.game.loader_version.as_deref(), Some("47.2.0"));
    assert_eq!(out.files_downloaded, 2);
    // File 300 is optional and no longer exists: only a warning.
    assert!(
        out.warnings
            .iter()
            .any(|w| w.kind == "pack_file_gone" && w.message.contains("300")),
        "{:?}",
        out.warnings
    );
    let game = game_dir(&env, inst);
    assert_eq!(std::fs::read(game.join("mods/mod.jar")).unwrap(), b"mod");
    assert_eq!(
        std::fs::read(game.join("resourcepacks/pack.zip")).unwrap(),
        b"rp"
    );
    assert_eq!(
        std::fs::read(game.join("options.txt")).unwrap(),
        b"opciones"
    );
    assert!(!env.dir.path().join("escape.txt").exists());
    let index = index_of(&env, inst).await;
    let e = index.find("mod", "mod.jar").unwrap();
    assert_eq!(e.source, "curseforge");
    assert_eq!(e.project_id.as_deref(), Some("10"));
    assert_eq!(e.version_id.as_deref(), Some("100"));
    assert!(index.find("resourcepack", "pack.zip").is_some());

    // If a required file is missing, it fails and leaves no instance.
    let before = env.core.list_instances().await.unwrap().len();
    let files = json!([{"projectID": 10, "fileID": 777, "required": true}]);
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods/files"))
        .and(body_partial_json(json!({"fileIds": [777]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
        .mount(&env.server)
        .await;
    std::fs::write(&zip_path, build_zip(&[("manifest.json", &manifest(files))])).unwrap();
    let err = env
        .content
        .install_curseforge_pack(&zip_path, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("777"), "{err}");
    // What the app looks for to say why.
    let gone = crate::notice::GONE_FROM_CURSEFORGE;
    assert!(matches!(&err, Error::InvalidInput(why) if why.contains(gone)));
    assert_eq!(env.core.list_instances().await.unwrap().len(), before);
}

/// A file from a CurseForge modpack without a hash in the API is downloaded without
/// being able to verify it: the user has to see it in the warnings, as when
/// installing loose content.
#[tokio::test]
async fn curseforge_sin_hash_avisa_de_que_no_se_pudo_verificar() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    mount_file(&env.server, "con.jar", b"con").await;
    mount_file(&env.server, "sin.jar", b"sin").await;
    let url = |n: &str| Some(format!("{}/files/{n}", env.server.uri()));
    let mut sin_hash = cf_file(200, 20, "sin.jar", url("sin.jar"), b"sin");
    sin_hash["hashes"] = json!([{"value": "md5", "algo": 2}]);
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            cf_file(100, 10, "con.jar", url("con.jar"), b"con"),
            sin_hash,
        ]})))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 10, "slug": "a", "name": "A", "summary": "", "classId": 6},
            {"id": 20, "slug": "b", "name": "B", "summary": "", "classId": 6},
        ]})))
        .mount(&env.server)
        .await;
    let manifest = serde_json::to_vec(&json!({
        "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.2.0", "primary": true}]},
        "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Pack CF",
        "files": [
            {"projectID": 10, "fileID": 100, "required": true},
            {"projectID": 20, "fileID": 200, "required": true},
        ],
    }))
    .unwrap();
    let zip_path = env.dir.path().join("cf.zip");
    std::fs::write(&zip_path, build_zip(&[("manifest.json", &manifest)])).unwrap();

    let out = env
        .content
        .install_curseforge_pack(&zip_path, None)
        .await
        .unwrap();
    let sin: Vec<_> = out
        .warnings
        .iter()
        .filter(|w| w.message.contains("could not verify"))
        .collect();
    assert_eq!(sin.len(), 1, "{:?}", out.warnings);
    assert!(sin[0].message.contains("sin.jar"), "{:?}", out.warnings);
    assert_eq!(sin[0].kind, "pack_file_no_hash");
}

#[tokio::test]
async fn curseforge_con_descarga_incorrecta_falla_y_limpia() {
    let env = env().await;
    env.core.set_curseforge_key("clave").await.unwrap();
    mount_file(&env.server, "bueno.jar", b"bueno").await;
    // It serves more bytes than the manifest announces.
    mount_file(&env.server, "malo.jar", b"contenido distinto").await;
    let url = |n: &str| Some(format!("{}/files/{n}", env.server.uri()));
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            cf_file(100, 10, "bueno.jar", url("bueno.jar"), b"bueno"),
            cf_file(200, 20, "malo.jar", url("malo.jar"), b"malo"),
        ]})))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 10, "slug": "a", "name": "A", "summary": "", "classId": 6},
            {"id": 20, "slug": "b", "name": "B", "summary": "", "classId": 6},
        ]})))
        .mount(&env.server)
        .await;
    let manifest = serde_json::to_vec(&json!({
        "minecraft": {"version": "1.20.1", "modLoaders": []},
        "manifestType": "minecraftModpack", "manifestVersion": 1,
        "name": "Pack CF", "overrides": "overrides",
        "files": [
            {"projectID": 10, "fileID": 100, "required": true},
            {"projectID": 20, "fileID": 200, "required": true},
        ],
    }))
    .unwrap();
    let zip_path = env.dir.path().join("cf.zip");
    std::fs::write(
        &zip_path,
        build_zip(&[("manifest.json", &manifest), ("overrides/a.txt", b"a")]),
    )
    .unwrap();

    let err = env
        .content
        .install_curseforge_pack(&zip_path, None)
        .await
        .unwrap_err();
    assert!(!err.to_string().is_empty());
    assert!(env.core.list_instances().await.unwrap().is_empty());
    let leftovers: Vec<_> = std::fs::read_dir(env.dir.path().join("instances"))
        .map(|d| d.map(|e| e.unwrap().file_name()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

// ---- Red real ----

async fn real_endpoints_core() -> (Core, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap();
    (core, dir)
}

#[tokio::test]
#[ignore = "usa la red (api.modrinth.com)"]
async fn red_real_busca_sodium() {
    let (core, _dir) = real_endpoints_core().await;
    let page = core
        .search_content(&ContentQuery {
            text: "sodium".into(),
            kind: ContentKind::Mod,
            mc: Some("1.21.1".into()),
            loader: Some(LoaderKind::Fabric),
            limit: 5,
            ..ContentQuery::default()
        })
        .await
        .unwrap();
    assert!(!page.items.is_empty());
    assert!(
        page.items.iter().any(|h| h.slug == "sodium"),
        "{:?}",
        page.items
    );
}

#[tokio::test]
#[ignore = "usa la red (api.modrinth.com, cdn.modrinth.com)"]
async fn red_real_instala_fabric_api() {
    let (core, dir) = real_endpoints_core().await;
    let inst = core
        .create_instance(NewInstance {
            name: "Fabric 1.21.1".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let out = core
        .install_content(&inst.id, Source::Modrinth, "fabric-api", None, None)
        .await
        .unwrap();
    assert_eq!(out.installed.len(), 1, "{out:?}");
    let mods = dir
        .path()
        .join("instances")
        .join(&inst.id)
        .join("game/mods");
    let jars: Vec<_> = std::fs::read_dir(&mods)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(jars.len(), 1, "{jars:?}");
    assert!(jars[0].starts_with("fabric-api"), "{jars:?}");
    let list = core.list_content(&inst.id).await.unwrap();
    assert!(list[0].tracked && list[0].source == "modrinth");
}

// --- Doctor: identification by hash -------------------------------------------

#[tokio::test]
async fn doctor_identifica_por_sha1_en_lote_y_luego_sin_red() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    for d in ["mods", "resourcepacks", "shaderpacks"] {
        std::fs::create_dir_all(game.join(d)).unwrap();
    }
    std::fs::write(game.join("mods/sodium.jar"), b"sodium").unwrap();
    std::fs::write(game.join("mods/casero.jar.disabled"), b"casero").unwrap();
    std::fs::write(game.join("resourcepacks/pack.zip"), b"pack").unwrap();
    std::fs::write(game.join("shaderpacks/sombras.zip"), b"sombras").unwrap();

    let mut sodium = Ver::new("vs", "PS", "sodium.jar", b"sodium");
    sodium.game = "1.21";
    let pack = Ver::new("vp", "PP", "pack.zip", b"pack");
    let shader = Ver::new("vh", "PH", "sombras.zip", b"sombras");
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .and(body_partial_json(json!({ "algorithm": "sha1" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            sha1_hex(b"sodium"): sodium.json(&env.server),
            sha1_hex(b"pack"): pack.json(&env.server),
            sha1_hex(b"sombras"): shader.json(&env.server),
        })))
        // A single batch query; the second pass comes from the cache.
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": "PS", "slug": "sodium", "title": "Sodium", "description": "",
            "project_type": "mod", "downloads": 1, "followers": 1, "categories": []
        }])))
        .mount(&env.server)
        .await;

    let first = env.content.identify_files(&inst.id, true).await.unwrap();
    assert!(!first.offline);
    assert_eq!(first.files.len(), 4);
    let s = first.by_file("sodium.jar").unwrap();
    let o = s.origin.as_ref().unwrap();
    assert_eq!((o.project_id.as_str(), o.version_id.as_str()), ("PS", "vs"));
    assert_eq!(o.project_name.as_deref(), Some("Sodium"));
    assert_eq!(o.mc_versions, ["1.21"]);
    assert!(!s.cached);
    assert!(first.by_file("casero.jar").unwrap().origin.is_none());
    assert!(first.by_file("pack.zip").unwrap().origin.is_some());
    assert!(first.by_file("sombras.zip").unwrap().origin.is_some());

    // No network: what was already seen stays identified; what is new stays unidentified.
    std::fs::write(game.join("mods/nuevo.jar"), b"nuevo").unwrap();
    let second = env.content.identify_files(&inst.id, false).await.unwrap();
    assert!(second.offline);
    let s = second.by_file("sodium.jar").unwrap();
    assert!(s.cached);
    assert_eq!(s.origin.as_ref().unwrap().project_id, "PS");
    assert!(second.by_file("nuevo.jar").unwrap().origin.is_none());
}

/// What belongs to a deleted instance comes from `cache/doctor-identity.json`.
#[tokio::test]
async fn doctor_la_cache_olvida_las_instancias_borradas() {
    let env = env().await;
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&env.server)
        .await;
    let a = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let b = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    for (inst, data) in [(&a, &b"de-a"[..]), (&b, &b"de-b"[..])] {
        let mods = game_dir(&env, inst).join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("m.jar"), data).unwrap();
        env.content.identify_files(&inst.id, true).await.unwrap();
    }
    let b_dir = game_dir(&env, &b).to_string_lossy().into_owned();
    env.core.delete_instance(&b.id).await.unwrap();
    env.content.identify_files(&a.id, true).await.unwrap();

    let cache: Value = serde_json::from_slice(
        &std::fs::read(env.dir.path().join("cache/doctor-identity.json")).unwrap(),
    )
    .unwrap();
    let hashes = cache["hashes"].as_object().unwrap();
    assert_eq!(hashes.len(), 1, "{hashes:?}");
    assert!(!hashes.keys().any(|k| k.starts_with(&b_dir)));
    let known = cache["known"].as_object().unwrap();
    assert!(known.contains_key(&sha1_hex(b"de-a")));
    assert!(!known.contains_key(&sha1_hex(b"de-b")), "{known:?}");
}

/// The candidates that the doctor downloaded more than a day ago are deleted.
#[tokio::test]
async fn doctor_borra_las_candidatas_viejas() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    std::fs::create_dir_all(game_dir(&env, &inst).join("mods")).unwrap();
    let dir = env.dir.path().join("cache/doctor-candidates");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("vieja.jar"), b"v").unwrap();
    std::fs::write(dir.join("nueva.jar"), b"n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(dir.join("vieja.jar"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 3600))
        .unwrap();

    env.content
        .resolve_content_fix(
            &inst.id,
            &crate::doctor::FixAction::DisableMod {
                file_name: "x.jar".into(),
            },
        )
        .await
        .unwrap();

    assert!(!dir.join("vieja.jar").exists());
    assert!(dir.join("nueva.jar").exists());
}

#[tokio::test]
async fn doctor_identifica_sin_red_lo_que_registro_shard() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::write(game.join("mods/a.jar"), b"a").unwrap();
    std::fs::write(game.join("mods/b.jar"), b"b-cambiado").unwrap();
    update_index(&env.content, &inst.id, |idx| {
        for (file, data) in [("a.jar", &b"a"[..]), ("b.jar", &b"b"[..])] {
            idx.upsert(ContentFile {
                kind: "mod".into(),
                file: file.into(),
                enabled: true,
                source: "modrinth".into(),
                project_id: Some(format!("P{file}")),
                project_name: None,
                version_id: Some("v".into()),
                version_number: None,
                sha1: Some(sha1_hex(data)),
                url: None,
                category: None,
            });
        }
        Ok(())
    })
    .await
    .unwrap();
    let out = env.content.identify_files(&inst.id, false).await.unwrap();
    assert_eq!(
        out.by_file("a.jar")
            .unwrap()
            .origin
            .as_ref()
            .unwrap()
            .project_id,
        "Pa.jar"
    );
    // What is registered is no longer that file: it is not taken as good.
    assert!(out.by_file("b.jar").unwrap().origin.is_none());
}

#[tokio::test]
async fn doctor_pregunta_a_curseforge_solo_con_clave() {
    let env = env().await;
    let inst = instance(&env, "1.20.1", LoaderKind::Forge).await;
    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::write(game.join("mods/jei.jar"), b"jei de cf").unwrap();
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&env.server)
        .await;
    let fp = curseforge::fingerprint(b"jei de cf");
    let mut file = cf_file(77, 238222, "jei.jar", None, b"jei de cf");
    file["fileFingerprint"] = json!(fp);
    Mock::given(method("POST"))
        .and(path("/cf/v1/fingerprints/432"))
        .and(header("x-api-key", "clave"))
        .and(body_partial_json(json!({ "fingerprints": [fp] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {
            "exactMatches": [{"id": 238222, "file": file, "latestFiles": []}],
        }})))
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 238222, "slug": "jei", "name": "Just Enough Items", "summary": "", "classId": 6},
        ]})))
        .mount(&env.server)
        .await;

    // With no key, CurseForge is not asked (the mock expects a single call).
    let out = env.content.identify_files(&inst.id, true).await.unwrap();
    assert!(out.by_file("jei.jar").unwrap().origin.is_none());

    env.core.set_curseforge_key("clave").await.unwrap();
    // What is unknown is asked again only when it expires: the cache is deleted.
    std::fs::remove_file(env.dir.path().join("cache/doctor-identity.json")).unwrap();
    let out = env.content.identify_files(&inst.id, true).await.unwrap();
    let o = out.by_file("jei.jar").unwrap().origin.clone().unwrap();
    assert_eq!(o.source, Source::CurseForge);
    assert_eq!(o.project_id, "238222");
    assert_eq!(o.version_id, "77");
    assert_eq!(o.project_name.as_deref(), Some("Just Enough Items"));
}

#[test]
fn huella_de_curseforge_ignora_espacios() {
    // Values computed with an independent implementation (Python) of MurmurHash2 with
    // seed 1.
    assert_eq!(curseforge::fingerprint(b"hello world"), 2824650221);
    assert_eq!(curseforge::fingerprint(b"helloworld"), 2824650221);
    assert_eq!(curseforge::fingerprint(b"Shard\tdoctor\r\n jar"), 523299404);
    assert_eq!(curseforge::fingerprint(b""), 1540447798);
}

// --- Doctor: correct version from Modrinth ------------------------------------------

/// A Modrinth version whose file is a real Fabric jar.
struct Cand {
    id: &'static str,
    project: &'static str,
    file: &'static str,
    date: &'static str,
    beta: bool,
    jar: Vec<u8>,
}

impl Cand {
    fn json(&self, server: &MockServer) -> Value {
        let mut v = Ver::new(self.id, self.project, self.file, &self.jar);
        v.date = self.date;
        v.game = "26.3";
        let mut j = v.json(server);
        if self.beta {
            j["version_type"] = json!("beta");
        }
        j
    }
}

fn fabric_mod(id: &str, version: &str, extra: Value) -> Vec<u8> {
    let mut meta = json!({"schemaVersion": 1, "id": id, "version": version});
    meta.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    crate::doctor::metadata::tests::fabric_jar(meta)
}

#[tokio::test]
async fn doctor_resuelve_el_caso_real_sodium_iris_en_bloque() {
    let env = env().await;
    let inst = instance(&env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();

    let sodium_now = fabric_mod(
        "sodium",
        "0.9.4-beta.2+mc26.3",
        json!({"breaks": {"iris": "<=1.12.0"}}),
    );
    let extra_now = fabric_mod(
        "sodium-extra",
        "0.9.6-beta.3",
        json!({"depends": {"sodium": "=0.9.4-beta.2"}}),
    );
    let iris = fabric_mod(
        "iris",
        "1.11.7+mc26.3",
        json!({"depends": {"sodium": ">=0.9.3-beta.3"}}),
    );
    std::fs::write(mods.join("sodium-now.jar"), &sodium_now).unwrap();
    std::fs::write(mods.join("extra-now.jar"), &extra_now).unwrap();
    std::fs::write(mods.join("iris.jar"), &iris).unwrap();

    let sodium = [
        Cand {
            id: "s-b2",
            project: "PS",
            file: "sodium-now.jar",
            date: "2026-11-20T00:00:00Z",
            beta: true,
            jar: sodium_now.clone(),
        },
        // The release also breaks Iris 1.11.7: it is not valid even though it is a release.
        Cand {
            id: "s-rel",
            project: "PS",
            file: "sodium-0.9.3.jar",
            date: "2026-11-10T00:00:00Z",
            beta: false,
            jar: fabric_mod("sodium", "0.9.3", json!({"breaks": {"iris": "<=1.11.7"}})),
        },
        Cand {
            id: "s-b5",
            project: "PS",
            file: "sodium-0.9.3-beta.5.jar",
            date: "2026-11-05T00:00:00Z",
            beta: true,
            jar: fabric_mod(
                "sodium",
                "0.9.3-beta.5",
                json!({"breaks": {"iris": "<=1.12.0"}}),
            ),
        },
        Cand {
            id: "s-b3",
            project: "PS",
            file: "sodium-0.9.3-beta.3.jar",
            date: "2026-11-01T00:00:00Z",
            beta: true,
            jar: fabric_mod("sodium", "0.9.3-beta.3", json!({})),
        },
    ];
    let extra = [
        Cand {
            id: "e-b3",
            project: "PE",
            file: "extra-now.jar",
            date: "2026-11-20T00:00:00Z",
            beta: true,
            jar: extra_now.clone(),
        },
        Cand {
            id: "e-b2",
            project: "PE",
            file: "extra-0.9.6-beta.2.jar",
            date: "2026-11-02T00:00:00Z",
            beta: true,
            jar: fabric_mod(
                "sodium-extra",
                "0.9.6-beta.2",
                json!({"depends": {"sodium": "=0.9.3-beta.3"}}),
            ),
        },
    ];
    let iris_v = Cand {
        id: "i-1",
        project: "PI",
        file: "iris.jar",
        date: "2026-10-01T00:00:00Z",
        beta: false,
        jar: iris.clone(),
    };

    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            sha1_hex(&sodium_now): sodium[0].json(&env.server),
            sha1_hex(&extra_now): extra[0].json(&env.server),
            sha1_hex(&iris): iris_v.json(&env.server),
        })))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;
    for (project, list) in [("PS", &sodium[..]), ("PE", &extra[..])] {
        let body: Vec<Value> = list.iter().map(|c| c.json(&env.server)).collect();
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{project}/version")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&env.server)
            .await;
        for c in list {
            mount_file(&env.server, c.file, &c.jar).await;
            Mock::given(method("GET"))
                .and(path(format!("/v2/version/{}", c.id)))
                .respond_with(ResponseTemplate::new(200).set_body_json(c.json(&env.server)))
                .mount(&env.server)
                .await;
        }
    }

    let fix = crate::doctor::FixAction::UpdateMod {
        mod_id: "sodium".into(),
        file_name: Some("sodium-now.jar".into()),
    };
    let plan = env
        .content
        .resolve_content_fix(&inst.id, &fix)
        .await
        .unwrap();
    let got: Vec<(Option<&str>, &str)> = plan
        .iter()
        .map(|c| (c.replaces.as_deref(), c.version_id.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (Some("sodium-now.jar"), "s-b3"),
            (Some("extra-now.jar"), "e-b2")
        ]
    );

    let msg = env
        .content
        .apply_content_fix_with_backup(&inst.id, &fix, &mut None)
        .await
        .unwrap();
    assert!(msg.contains("sodium-0.9.3-beta.3.jar"), "{msg}");
    let mut on_disk: Vec<String> = std::fs::read_dir(&mods)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    assert_eq!(
        on_disk,
        [
            "extra-0.9.6-beta.2.jar",
            "iris.jar",
            "sodium-0.9.3-beta.3.jar"
        ]
    );
}

#[tokio::test]
async fn doctor_instala_la_dependencia_que_falta_por_su_slug() {
    let env = env().await;
    let inst = instance(&env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("modmenu.jar"),
        fabric_mod(
            "modmenu",
            "17.0.0",
            json!({"depends": {"fabric-screen-api-v1": "*"}}),
        ),
    )
    .unwrap();
    let api = Cand {
        id: "fa-1",
        project: "P7dR8mSH",
        file: "fabric-api.jar",
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: fabric_mod(
            "fabric-api",
            "0.140.0",
            json!({"provides": ["fabric-screen-api-v1"]}),
        ),
    };
    // The module id is not a project: it is tested with the slug fabric-api.
    Mock::given(method("GET"))
        .and(path("/v2/project/fabric-api/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([api.json(&env.server)])))
        .mount(&env.server)
        .await;
    mount_file(&env.server, api.file, &api.jar).await;
    let fix = crate::doctor::FixAction::InstallDependency {
        mod_id: "fabric-screen-api-v1".into(),
    };
    let plan = env
        .content
        .resolve_content_fix(&inst.id, &fix)
        .await
        .unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].replaces, None);
    assert_eq!(plan[0].version_id, "fa-1");
}

/// On Forge 1.12.2 neither the `mods.toml` of the candidate (for 1.17.1 and later) nor the
/// version asked for in that of another mod rule out the version that Modrinth gives.
#[tokio::test]
async fn doctor_installs_a_universal_jar_on_old_forge() {
    use crate::doctor::metadata::tests::{jar, toml_for};
    let env = env().await;
    let inst = instance(&env, "1.12.2", LoaderKind::Forge).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    // It asks for `somelib [2,)`.
    let universal = |id: &str| {
        jar(&[
            ("mcmod.info", b"[]"),
            ("META-INF/mods.toml", toml_for(id, "[1.17.1,)").as_bytes()),
        ])
    };
    std::fs::write(mods.join("other.jar"), universal("other")).unwrap();
    let lib = Cand {
        id: "sl-1",
        project: "PLIB",
        file: "somelib.jar",
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: universal("somelib"),
    };
    Mock::given(method("GET"))
        .and(path("/v2/project/somelib/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([lib.json(&env.server)])))
        .mount(&env.server)
        .await;
    mount_file(&env.server, lib.file, &lib.jar).await;
    let fix = crate::doctor::FixAction::InstallDependency {
        mod_id: "somelib".into(),
    };
    let plan = env
        .content
        .resolve_content_fix(&inst.id, &fix)
        .await
        .unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].version_id, "sl-1");
}

/// JEI asks for `mezz_config` and no project is called like that: it is the one that JEI's
/// version declares on Modrinth.
#[tokio::test]
async fn doctor_installs_the_dependency_that_the_mod_declares() {
    let env = env().await;
    let inst = instance(&env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let jei = Cand {
        id: "jei-1",
        project: "PJEI",
        file: "jei.jar",
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: fabric_mod(
            "jei",
            "15.0.0",
            json!({"depends": {"mezz_config": ">=0.6.10"}}),
        ),
    };
    std::fs::write(mods.join(jei.file), &jei.jar).unwrap();
    let cand = |id, project, file, mod_id, version| Cand {
        id,
        project,
        file,
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: fabric_mod(mod_id, version, json!({})),
    };
    // Another one that JEI requires, which is not `mezz_config`.
    let other = cand("ot-1", "POTHER", "other.jar", "other", "1.0.0");
    let lib = cand("mc-1", "PCONF", "config.jar", "mezz_config", "0.6.12");
    let mut version = jei.json(&env.server);
    version["dependencies"] = json!([
        {"project_id": "POPT", "version_id": null, "dependency_type": "optional"},
        {"project_id": "POTHER", "version_id": null, "dependency_type": "required"},
        {"project_id": "PCONF", "version_id": null, "dependency_type": "required"},
    ]);
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({sha1_hex(&jei.jar): version.clone()})),
        )
        .mount(&env.server)
        .await;
    for (project, v) in [
        ("PJEI", version),
        ("POTHER", other.json(&env.server)),
        ("PCONF", lib.json(&env.server)),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{project}/version")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
            .mount(&env.server)
            .await;
    }
    for c in [&other, &lib] {
        mount_file(&env.server, c.file, &c.jar).await;
    }
    let fix = crate::doctor::FixAction::InstallDependency {
        mod_id: "mezz_config".into(),
    };
    let plan = env
        .content
        .resolve_content_fix(&inst.id, &fix)
        .await
        .unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].version_id, "mc-1");
}

/// Instance with a mod that is missing `libx`, and the fix to install it.
/// With `proyecto`, Modrinth has `libx`; with `version`, `GET /version/{id}` also
/// works, which the fix requests when applied.
async fn falta_libx(
    env: &Env,
    proyecto: bool,
    version: bool,
) -> (Instance, crate::doctor::FixAction) {
    let inst = instance(env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("usa-libx.jar"),
        fabric_mod("usa-libx", "1.0.0", json!({"depends": {"libx": "*"}})),
    )
    .unwrap();
    let libx = Cand {
        id: "lx-1",
        project: "PLIBX",
        file: "libx.jar",
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: fabric_mod("libx", "1.0.0", json!({})),
    };
    if proyecto {
        mount_project(&env.server, "PLIBX", "mod").await;
        Mock::given(method("GET"))
            .and(path("/v2/project/libx/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([libx.json(&env.server)])))
            .mount(&env.server)
            .await;
        mount_file(&env.server, libx.file, &libx.jar).await;
    }
    if version {
        Mock::given(method("GET"))
            .and(path("/v2/version/lx-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(libx.json(&env.server)))
            .mount(&env.server)
            .await;
    }
    let fix = crate::doctor::FixAction::InstallDependency {
        mod_id: "libx".into(),
    };
    (inst, fix)
}

#[tokio::test]
async fn arreglo_de_contenido_hace_un_solo_backup_y_lo_devuelve() {
    let env = env().await;
    let (inst, fix) = falta_libx(&env, true, true).await;
    let mut backup = None;
    let msg = env
        .content
        .apply_content_fix_with_backup(&inst.id, &fix, &mut backup)
        .await
        .unwrap();
    assert!(msg.contains("libx.jar"), "{msg}");
    assert!(game_dir(&env, &inst).join("mods/libx.jar").is_file());
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backup.expect("backup").id, backups[0].id);
}

/// Without a version to install there is nothing to back up.
#[tokio::test]
async fn arreglo_de_contenido_sin_version_que_instalar_no_hace_backup() {
    let env = env().await;
    let (inst, fix) = falta_libx(&env, false, false).await;
    let mut backup = None;
    env.content
        .apply_content_fix_with_backup(&inst.id, &fix, &mut backup)
        .await
        .unwrap_err();
    assert!(backup.is_none());
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
}

/// If it fails on apply, with the backup already made, the backup stays in `backup`.
#[tokio::test]
async fn arreglo_de_contenido_que_falla_despues_del_backup_lo_deja_en_backup() {
    let env = env().await;
    let (inst, fix) = falta_libx(&env, true, false).await;
    let mut backup = None;
    env.content
        .apply_content_fix_with_backup(&inst.id, &fix, &mut backup)
        .await
        .unwrap_err();
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backup.expect("backup").id, backups[0].id);
}

/// With a backup already made (the caller's), another is not made.
#[tokio::test]
async fn arreglo_de_contenido_con_backup_ya_hecho_no_hace_otro() {
    let env = env().await;
    let (inst, fix) = falta_libx(&env, true, true).await;
    let previo = env
        .core
        .create_backup(&inst.id, crate::backup::BackupRequest::default())
        .await
        .unwrap();
    let mut backup = Some(previo.clone());
    env.content
        .apply_content_fix_with_backup(&inst.id, &fix, &mut backup)
        .await
        .unwrap();
    assert_eq!(backup.unwrap().id, previo.id);
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn doctor_identifica_y_arregla_con_backup_y_deshacer() {
    let env = env().await;
    let inst = instance(&env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("modmenu.jar"),
        fabric_mod(
            "modmenu",
            "17.0.0",
            json!({"depends": {"fabric-screen-api-v1": "*"}}),
        ),
    )
    .unwrap();
    std::fs::write(
        mods.join("lithium-0.15.jar"),
        fabric_mod("lithium", "0.15.0", json!({})),
    )
    .unwrap();
    std::fs::write(
        mods.join("lithium-0.16.jar"),
        fabric_mod("lithium", "0.16.0", json!({})),
    )
    .unwrap();

    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&env.server)
        .await;
    let api = Cand {
        id: "fa-1",
        project: "P7dR8mSH",
        file: "fabric-api.jar",
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: fabric_mod(
            "fabric-api",
            "0.140.0",
            json!({"provides": ["fabric-screen-api-v1"]}),
        ),
    };
    Mock::given(method("GET"))
        .and(path("/v2/project/fabric-api/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([api.json(&env.server)])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/project/P7dR8mSH/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([api.json(&env.server)])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/version/fa-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(api.json(&env.server)))
        .mount(&env.server)
        .await;
    mount_project(&env.server, "P7dR8mSH", "mod").await;
    mount_file(&env.server, api.file, &api.jar).await;

    // 1. Plan only: changes nothing.
    let plan = env.content.identify_and_fix(&inst.id, true).await.unwrap();
    let kinds: Vec<&str> = plan.actions.iter().map(|a| a.kind.as_str()).collect();
    assert!(kinds.contains(&"missing_dependency"), "{kinds:?}");
    assert!(kinds.contains(&"duplicate_mods"), "{kinds:?}");
    let install = plan
        .actions
        .iter()
        .find(|a| a.kind == "missing_dependency")
        .unwrap();
    assert_eq!(install.error, None);
    assert_eq!(install.changes[0].version_id, "fa-1");
    assert!(plan.backup.is_none() && plan.results.is_empty());
    let before = {
        let mut v: Vec<String> = std::fs::read_dir(&mods)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        before,
        ["lithium-0.15.jar", "lithium-0.16.jar", "modmenu.jar"]
    );

    // 2. Apply: backup, Fabric API installed and the old duplicate disabled.
    let plan = env.content.identify_and_fix(&inst.id, false).await.unwrap();
    assert!(plan.backup.is_some());
    assert!(plan.results.iter().all(|r| r.ok), "{:?}", plan.results);
    // A single backup for the whole plan, not one per fix.
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
    assert!(mods.join("fabric-api.jar").exists());
    assert!(mods.join("lithium-0.15.jar.disabled").exists());
    assert!(env.core.doctor_undo_info(&inst.id).await.unwrap().is_some());
    let after = env.core.diagnose(&inst.id).await.unwrap();
    assert!(after.healthy, "{:?}", after.diagnoses);

    // 3. Undo: the mods go back to how they were.
    env.core.undo_doctor_fix(&inst.id).await.unwrap();
    assert!(!mods.join("fabric-api.jar").exists());
    assert!(mods.join("lithium-0.15.jar").exists());
    assert!(env.core.doctor_undo_info(&inst.id).await.unwrap().is_none());
}

// ---- Invariant: there is a backup before touching mods, config or options.txt ----

/// Instance with the mods `a-1.jar` and `b-1.jar` from Modrinth, both with a new
/// version available, and `config/` and `options.txt` seeded.
async fn instancia_con_dos_actualizaciones(env: &Env) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    let mut respuesta = serde_json::Map::new();
    for (p, viejo, nuevo) in [("A", "a-1.jar", "a-2.jar"), ("B", "b-1.jar", "b-2.jar")] {
        mount_simple(&env.server, p, "mod", viejo, viejo.as_bytes()).await;
        env.content
            .install(&inst.id, Source::Modrinth, p, None, None)
            .await
            .unwrap();
        let id = format!("{p}2");
        let mut v = Ver::new(&id, p, nuevo, nuevo.as_bytes());
        v.number = "2.0.0";
        respuesta.insert(sha1_hex(viejo.as_bytes()), v.json(&env.server));
        mount_file(&env.server, nuevo, nuevo.as_bytes()).await;
    }
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(Value::Object(respuesta)))
        .mount(&env.server)
        .await;
    let game = game_dir(env, &inst);
    std::fs::create_dir_all(game.join("config")).unwrap();
    std::fs::write(game.join("config/a.toml"), "a = 1\n").unwrap();
    std::fs::write(game.join("options.txt"), "fov:70\n").unwrap();
    inst
}

fn nombres_del_zip(env: &Env, inst: &Instance, backup: &str) -> Vec<String> {
    let zip = std::fs::File::open(
        env.dir
            .path()
            .join("backups")
            .join(&inst.id)
            .join(format!("{backup}.zip")),
    )
    .unwrap();
    zip::ZipArchive::new(zip)
        .unwrap()
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect()
}

#[tokio::test]
async fn actualizar_un_archivo_deja_un_backup_con_lo_anterior() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let game = game_dir(&env, &inst);
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());

    env.content
        .update(&inst.id, "a-1.jar")
        .await
        .unwrap()
        .expect("había actualización");

    assert!(game.join("mods/a-2.jar").is_file() && !game.join("mods/a-1.jar").exists());
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1, "falta el backup previo");
    let nombres = nombres_del_zip(&env, &inst, &backups[0].id);
    for rel in [
        "mods/a-1.jar",
        "mods/b-1.jar",
        "config/a.toml",
        "options.txt",
    ] {
        assert!(
            nombres.iter().any(|n| n.ends_with(rel)),
            "{rel} en {nombres:?}"
        );
    }
}

/// «Update» pressed on a mod while another one is still updating: each backup holds both mods, in
/// whichever version they had then.
#[tokio::test(flavor = "multi_thread")]
async fn two_updates_at_once_leave_every_mod_in_both_backups() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    // What a pack has before `mods/`: the copy takes a while to get to them.
    let config = game_dir(&env, &inst).join("config");
    for i in 0..60u8 {
        std::fs::write(config.join(format!("{i}.bin")), vec![i; 1 << 20]).unwrap();
    }
    // The download of a mod is not instant.
    for file in ["a-2.jar", "b-2.jar"] {
        Mock::given(method("GET"))
            .and(path(format!("/files/{file}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(file.as_bytes().to_vec())
                    .set_delay(Duration::from_millis(100)),
            )
            .with_priority(1)
            .mount(&env.server)
            .await;
    }

    let (a, b) = tokio::join!(
        env.content.update(&inst.id, "a-1.jar"),
        env.content.update(&inst.id, "b-1.jar"),
    );
    a.unwrap().expect("there was an update");
    b.unwrap().expect("there was an update");

    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 2);
    for backup in &backups {
        let mods: Vec<String> = nombres_del_zip(&env, &inst, &backup.id)
            .into_iter()
            .filter(|n| n.contains("mods/") && n.ends_with(".jar"))
            .collect();
        for one in ["mods/a-", "mods/b-"] {
            assert!(
                mods.iter().any(|n| n.contains(one)),
                "{one}*.jar is missing in the backup {}: {mods:?}",
                backup.id
            );
        }
    }
}

/// The switch of a mod or a datapack does not wait for a backup that is being written: the copy has
/// it, on or off.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_switched_during_the_backup_is_in_it() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let packs = game_dir(&env, &inst).join("saves/World/datapacks");
    for pack in ["folder/data", ".disabled/back/data"] {
        std::fs::create_dir_all(packs.join(pack)).unwrap();
        std::fs::write(packs.join(pack).join("a.json"), "{}").unwrap();
    }
    std::fs::write(packs.join("dp.zip"), "zip").unwrap();
    let backups = env.dir.path().join("backups").join(&inst.id);
    let (listed, go_on) = crate::backup::tests::pause_at(&backups);
    let switch = async {
        // The backup stops with the files to copy already listed and none of them copied.
        tokio::task::spawn_blocking(move || listed.recv())
            .await
            .unwrap()
            .unwrap();
        for (file, enabled) in [
            ("b-1.jar", false),
            ("World/dp.zip", false),
            ("World/folder", false),
            ("World/back", true),
        ] {
            let switched = env.content.set_enabled(&inst.id, file, enabled);
            tokio::time::timeout(Duration::from_secs(30), switched)
                .await
                .expect("it waits for the backup")
                .unwrap();
        }
        go_on.send(()).unwrap();
    };
    let (updated, ()) = tokio::join!(env.content.update(&inst.id, "a-1.jar"), switch);
    updated.unwrap().expect("there was an update");

    let made = env.core.list_backups(&inst.id).await.unwrap();
    let names = nombres_del_zip(&env, &inst, &made[0].id);
    let mods: Vec<_> = names.iter().filter(|n| n.contains("mods/b-")).collect();
    assert_eq!(mods, ["game/mods/b-1.jar.disabled"]);
    let mut packs: Vec<_> = names
        .iter()
        .filter_map(|n| n.strip_prefix("game/saves/World/datapacks/"))
        .filter(|n| !["", ".disabled/"].contains(n))
        .collect();
    packs.sort_unstable();
    assert_eq!(
        packs,
        [
            ".disabled/dp.zip",
            ".disabled/folder/data/a.json",
            "back/data/a.json",
        ]
    );
}

#[tokio::test]
async fn sin_actualizacion_no_hace_backup() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    // It is already up to date: the server returns the same version.
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .with_priority(1)
        .mount(&env.server)
        .await;
    assert!(
        env.content
            .update(&inst.id, "a-1.jar")
            .await
            .unwrap()
            .is_none()
    );
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn actualizar_con_el_juego_abierto_falla_sin_tocar_nada() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let game = game_dir(&env, &inst);
    env.core.inner.games.lock().await.insert(
        1,
        crate::launch::GameInfo {
            game_id: 1,
            instance_id: inst.id.clone(),
            pid: None,
            started_at: 0,
        },
    );

    let e = env.content.update(&inst.id, "a-1.jar").await.unwrap_err();

    assert_eq!(e.kind(), "instance_running", "{e}");
    assert_eq!(
        std::fs::read(game.join("mods/a-1.jar")).unwrap(),
        b"a-1.jar"
    );
    assert!(!game.join("mods/a-2.jar").exists());
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn actualizar_varios_archivos_comparte_un_solo_backup() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let game = game_dir(&env, &inst);

    let mut backup = None;
    for f in ["a-1.jar", "b-1.jar"] {
        env.content
            .update_with_backup(&inst.id, f, &[], &mut backup)
            .await
            .unwrap()
            .expect("había actualización");
    }

    assert!(game.join("mods/a-2.jar").is_file() && game.join("mods/b-2.jar").is_file());
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(
        backups.len(),
        1,
        "un backup por actualización llena el disco"
    );
    // It is the one from before the first: it brings the two old jars.
    let nombres = nombres_del_zip(&env, &inst, &backups[0].id);
    for rel in ["mods/a-1.jar", "mods/b-1.jar"] {
        assert!(
            nombres.iter().any(|n| n.ends_with(rel)),
            "{rel} en {nombres:?}"
        );
    }
}

// ---- The same for the doctor fixes that download files ----

/// Bytes of the file `rel` inside the backup zip.
fn bytes_del_zip(env: &Env, inst: &Instance, backup: &str, rel: &str) -> Vec<u8> {
    use std::io::Read;
    let zip = std::fs::File::open(
        env.dir
            .path()
            .join("backups")
            .join(&inst.id)
            .join(format!("{backup}.zip")),
    )
    .unwrap();
    let mut zip = zip::ZipArchive::new(zip).unwrap();
    let nombre = zip
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .find(|n| n.ends_with(rel))
        .unwrap_or_else(|| panic!("{rel} no está en el backup"));
    let mut bytes = Vec::new();
    zip.by_name(&nombre)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

/// The files of `mods/` with their content.
fn mods_con_bytes(env: &Env, inst: &Instance) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(game_dir(env, inst).join("mods"))
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).unwrap(),
            )
        })
        .collect()
}

fn con_el_juego_abierto(env: &Env, inst: &Instance) {
    env.core.inner.games.try_lock().unwrap().insert(
        1,
        crate::launch::GameInfo {
            game_id: 1,
            instance_id: inst.id.clone(),
            pid: None,
            started_at: 0,
        },
    );
}

/// Does `change` while `update` is downloading the new version of `a-1.jar`.
async fn update_a_while<T>(
    env: &Env,
    update: impl Future<Output = T>,
    change: impl Future<Output = ()>,
) -> T {
    Mock::given(method("GET"))
        .and(path("/files/a-2.jar"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(b"a-2.jar")
                .set_delay(Duration::from_millis(300)),
        )
        .with_priority(1)
        .mount(&env.server)
        .await;
    let (updated, ()) = tokio::join!(update, async {
        wait_for_request(env, "/files/a-2.jar").await;
        change.await;
    });
    updated
}

async fn wait_for_request(env: &Env, wanted: &str) {
    let asked = async || {
        let all = env.server.received_requests().await.unwrap();
        all.iter().any(|r| r.url.path() == wanted)
    };
    while !asked().await {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Updating a mod starts with a backup of the whole instance: there is time to turn it off
/// meanwhile, and it does not come back turned on.
#[tokio::test]
async fn a_mod_turned_off_while_it_is_updated_stays_off() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let updated = update_a_while(&env, env.content.update(&inst.id, "a-1.jar"), async {
        env.content
            .set_enabled(&inst.id, "a-1.jar", false)
            .await
            .unwrap();
    })
    .await;
    assert_eq!(updated.unwrap().unwrap().file, "a-2.jar");
    let mods = game_dir(&env, &inst).join("mods");
    let mut names: Vec<_> = std::fs::read_dir(&mods)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["a-2.jar.disabled", "b-1.jar"]);
    let index = index_of(&env, &inst).await;
    assert!(!index.find("mod", "a-2.jar").unwrap().enabled);
}

/// The same with a mod that is removed meanwhile: it is not installed again.
#[tokio::test]
async fn a_mod_removed_while_it_is_updated_stays_removed() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let updated = update_a_while(&env, env.content.update(&inst.id, "a-1.jar"), async {
        env.content.remove(&inst.id, "a-1.jar").await.unwrap();
    })
    .await;
    let list = env.content.list(&inst.id).await.unwrap();
    let files: Vec<_> = list.iter().map(|c| c.file.as_str()).collect();
    assert_eq!(files, ["b-1.jar"], "the update gave {updated:?}");
    assert!(updated.is_err());
}

/// The game is opened when the backup is already made and the first mod is on its way: the next
/// one is not replaced, as when they are updated one by one.
#[tokio::test]
async fn updating_everything_stops_when_the_game_opens() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let mut backup = None;
    let update = env.content.apply_updates(&inst.id, false, &mut backup);
    let report = update_a_while(&env, update, async { con_el_juego_abierto(&env, &inst) }).await;
    let mods = mods_con_bytes(&env, &inst);
    assert!(
        mods.contains_key("b-1.jar") && !mods.contains_key("b-2.jar"),
        "b was replaced with the game open"
    );
    assert_eq!(report.unwrap_err().kind(), "instance_running");
}

/// `modmenu.jar` requires `fabric-screen-api-v1` and Fabric API is on the server.
async fn instancia_con_dependencia_por_instalar(
    env: &Env,
) -> (Instance, crate::doctor::FixAction, Vec<u8>) {
    let inst = instance(env, "26.3", LoaderKind::Fabric).await;
    let mods = game_dir(env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let modmenu = fabric_mod(
        "modmenu",
        "17.0.0",
        json!({"depends": {"fabric-screen-api-v1": "*"}}),
    );
    std::fs::write(mods.join("modmenu.jar"), &modmenu).unwrap();
    std::fs::create_dir_all(game_dir(env, &inst).join("config")).unwrap();
    std::fs::write(game_dir(env, &inst).join("config/a.toml"), "a = 1\n").unwrap();
    std::fs::write(game_dir(env, &inst).join("options.txt"), "fov:70\n").unwrap();
    let api = Cand {
        id: "fa-1",
        project: "P7dR8mSH",
        file: "fabric-api.jar",
        date: "2026-11-01T00:00:00Z",
        beta: false,
        jar: fabric_mod(
            "fabric-api",
            "0.140.0",
            json!({"provides": ["fabric-screen-api-v1"]}),
        ),
    };
    Mock::given(method("GET"))
        .and(path("/v2/project/fabric-api/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([api.json(&env.server)])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/version/fa-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(api.json(&env.server)))
        .mount(&env.server)
        .await;
    mount_project(&env.server, "P7dR8mSH", "mod").await;
    mount_file(&env.server, api.file, &api.jar).await;
    let fix = crate::doctor::FixAction::InstallDependency {
        mod_id: "fabric-screen-api-v1".into(),
    };
    (inst, fix, modmenu)
}

/// Sodium beta 2 breaks Iris: the fix downloads it to beta 3.
async fn instancia_con_mod_por_bajar(env: &Env) -> (Instance, crate::doctor::FixAction, Vec<u8>) {
    let inst = instance(env, "26.3", LoaderKind::Fabric).await;
    let game = game_dir(env, &inst);
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::create_dir_all(game.join("config")).unwrap();
    std::fs::write(game.join("config/a.toml"), "a = 1\n").unwrap();
    std::fs::write(game.join("options.txt"), "fov:70\n").unwrap();
    let sodium_now = fabric_mod(
        "sodium",
        "0.9.4-beta.2+mc26.3",
        json!({"breaks": {"iris": "<=1.12.0"}}),
    );
    let iris = fabric_mod(
        "iris",
        "1.11.7+mc26.3",
        json!({"depends": {"sodium": ">=0.9.3-beta.3"}}),
    );
    std::fs::write(game.join("mods/sodium-now.jar"), &sodium_now).unwrap();
    std::fs::write(game.join("mods/iris.jar"), &iris).unwrap();
    let sodium = [
        Cand {
            id: "s-b2",
            project: "PS",
            file: "sodium-now.jar",
            date: "2026-11-20T00:00:00Z",
            beta: true,
            jar: sodium_now.clone(),
        },
        Cand {
            id: "s-b3",
            project: "PS",
            file: "sodium-0.9.3-beta.3.jar",
            date: "2026-11-01T00:00:00Z",
            beta: true,
            jar: fabric_mod("sodium", "0.9.3-beta.3", json!({})),
        },
    ];
    let iris_v = Cand {
        id: "i-1",
        project: "PI",
        file: "iris.jar",
        date: "2026-10-01T00:00:00Z",
        beta: false,
        jar: iris,
    };
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            sha1_hex(&sodium_now): sodium[0].json(&env.server),
            sha1_hex(&iris_v.jar): iris_v.json(&env.server),
        })))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;
    let body: Vec<Value> = sodium.iter().map(|c| c.json(&env.server)).collect();
    Mock::given(method("GET"))
        .and(path("/v2/project/PS/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&env.server)
        .await;
    for c in &sodium {
        mount_file(&env.server, c.file, &c.jar).await;
        Mock::given(method("GET"))
            .and(path(format!("/v2/version/{}", c.id)))
            .respond_with(ResponseTemplate::new(200).set_body_json(c.json(&env.server)))
            .mount(&env.server)
            .await;
    }
    let fix = crate::doctor::FixAction::UpdateMod {
        mod_id: "sodium".into(),
        file_name: Some("sodium-now.jar".into()),
    };
    (inst, fix, sodium_now)
}

#[tokio::test]
async fn el_arreglo_que_instala_una_dependencia_deja_un_backup_con_lo_anterior() {
    let env = env().await;
    let (inst, fix, modmenu) = instancia_con_dependencia_por_instalar(&env).await;
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());

    let msg = env
        .core
        .apply_fix_with(&env.content, &inst.id, &fix, &mut None)
        .await;

    let msg = msg.unwrap();
    assert!(game_dir(&env, &inst).join("mods/fabric-api.jar").is_file());
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1, "falta el backup previo");
    assert!(msg.contains(&backups[0].id), "{msg}");
    assert_eq!(
        bytes_del_zip(&env, &inst, &backups[0].id, "mods/modmenu.jar"),
        modmenu
    );
    assert_eq!(
        bytes_del_zip(&env, &inst, &backups[0].id, "options.txt"),
        b"fov:70\n"
    );
    // The backup is from before: it does not have the new mod.
    assert!(
        !nombres_del_zip(&env, &inst, &backups[0].id)
            .iter()
            .any(|n| n.ends_with("fabric-api.jar"))
    );
}

#[tokio::test]
async fn el_arreglo_que_actualiza_un_mod_deja_un_backup_con_el_jar_viejo() {
    let env = env().await;
    let (inst, fix, viejo) = instancia_con_mod_por_bajar(&env).await;
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());

    let msg = env
        .core
        .apply_fix_with(&env.content, &inst.id, &fix, &mut None)
        .await
        .unwrap();

    let mods = game_dir(&env, &inst).join("mods");
    assert!(
        mods.join("sodium-0.9.3-beta.3.jar").is_file() && !mods.join("sodium-now.jar").exists()
    );
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1, "falta el backup previo");
    assert!(msg.contains(&backups[0].id), "{msg}");
    assert_eq!(
        bytes_del_zip(&env, &inst, &backups[0].id, "mods/sodium-now.jar"),
        viejo
    );
    assert_eq!(
        bytes_del_zip(&env, &inst, &backups[0].id, "config/a.toml"),
        b"a = 1\n"
    );
}

#[tokio::test]
async fn con_el_juego_abierto_los_arreglos_que_bajan_archivos_no_tocan_nada() {
    for con_dependencia in [true, false] {
        let env = env().await;
        let (inst, fix, _) = if con_dependencia {
            instancia_con_dependencia_por_instalar(&env).await
        } else {
            instancia_con_mod_por_bajar(&env).await
        };
        con_el_juego_abierto(&env, &inst);
        let antes = mods_con_bytes(&env, &inst);

        let e = env
            .core
            .apply_fix_with(&env.content, &inst.id, &fix, &mut None)
            .await
            .unwrap_err();

        assert_eq!(e.kind(), "instance_running", "{fix:?}: {e}");
        assert_eq!(mods_con_bytes(&env, &inst), antes, "{fix:?}: tocó mods/");
        assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    }
}

// ---- Enabling or disabling renames: exception, never makes a backup ----

/// Not even the instance's backups folder exists: "without touching backups/".
fn sin_carpeta_de_backups(env: &Env, inst: &Instance) {
    let dir = env.dir.path().join("backups").join(&inst.id);
    assert!(!dir.exists(), "creó {}", dir.display());
}

/// Updating a disabled datapack leaves it disabled in the same form it was in:
/// `.disabled/` (the current one) or `<nombre>.disabled` (the old one).
#[tokio::test]
async fn actualizar_un_datapack_desactivado_lo_deja_en_su_forma() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    let mut respuesta = serde_json::Map::new();
    for (p, v1, v2, mundo) in [("D", "D1", "D2", "Uno"), ("E", "E1", "E2", "Dos")] {
        std::fs::create_dir_all(game.join("saves").join(mundo)).unwrap();
        let viejo = format!("{}-1.zip", p.to_lowercase());
        let nuevo = format!("{}-2.zip", p.to_lowercase());
        mount_project(&env.server, p, "datapack").await;
        let mut v = Ver::new(v1, p, &viejo, viejo.as_bytes());
        v.loader = "datapack";
        mount_versions(&env.server, p, vec![v.json(&env.server)]).await;
        mount_file(&env.server, &viejo, viejo.as_bytes()).await;
        env.content
            .install(&inst.id, Source::Modrinth, p, None, Some(mundo))
            .await
            .unwrap();
        let mut v = Ver::new(v2, p, &nuevo, nuevo.as_bytes());
        v.loader = "datapack";
        v.number = "2.0.0";
        respuesta.insert(sha1_hex(viejo.as_bytes()), v.json(&env.server));
        mount_file(&env.server, &nuevo, nuevo.as_bytes()).await;
    }
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(Value::Object(respuesta)))
        .mount(&env.server)
        .await;
    env.content
        .set_enabled(&inst.id, "Uno/d-1.zip", false)
        .await
        .unwrap();
    let uno = game.join("saves/Uno/datapacks");
    assert!(uno.join(".disabled/d-1.zip").is_file());
    let dos = game.join("saves/Dos/datapacks");
    std::fs::rename(dos.join("e-1.zip"), dos.join("e-1.zip.disabled")).unwrap();

    for (viejo, nuevo) in [
        ("Uno/d-1.zip", "Uno/d-2.zip"),
        ("Dos/e-1.zip", "Dos/e-2.zip"),
    ] {
        let done = env.content.update(&inst.id, viejo).await.unwrap().unwrap();
        assert_eq!(done.file, nuevo);
    }
    assert!(uno.join(".disabled/d-2.zip").is_file());
    assert!(!uno.join(".disabled/d-1.zip").exists());
    assert!(dos.join("e-2.zip.disabled").is_file());
    assert!(!dos.join("e-1.zip.disabled").exists());
    let vista: Vec<_> = env
        .content
        .list(&inst.id)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.file, c.enabled))
        .collect();
    assert_eq!(
        vista,
        [
            ("Dos/e-2.zip".to_owned(), false),
            ("Uno/d-2.zip".to_owned(), false)
        ]
    );
}

/// A datapack disabled in `.disabled/` is still installed: requesting it again does
/// not treat it as an orphan entry nor install it again.
#[tokio::test]
async fn un_datapack_desactivado_sigue_instalado() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    std::fs::create_dir_all(game_dir(&env, &inst).join("saves/Uno")).unwrap();
    mount_project(&env.server, "D", "datapack").await;
    let mut v = Ver::new("D1", "D", "d.zip", b"d.zip");
    v.loader = "datapack";
    mount_versions(&env.server, "D", vec![v.json(&env.server)]).await;
    mount_file(&env.server, "d.zip", b"d.zip").await;
    let instalar = || {
        env.content
            .install(&inst.id, Source::Modrinth, "D", None, Some("Uno"))
    };
    instalar().await.unwrap();
    env.content
        .set_enabled(&inst.id, "Uno/d.zip", false)
        .await
        .unwrap();

    let otra = instalar().await.unwrap();
    assert!(otra.installed.is_empty(), "{:?}", otra.installed);
    assert_eq!(otra.skipped.len(), 1, "{:?}", otra.skipped);
    let packs = game_dir(&env, &inst).join("saves/Uno/datapacks");
    assert!(!packs.join("d.zip").exists());
    assert!(packs.join(".disabled/d.zip").is_file());
    let files = index_of(&env, &inst).await.files;
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(!files[0].enabled);
}

/// A folder `<n>.disabled/` is another active datapack: installing or updating `<n>`
/// does not collide with it (as in Worlds).
#[tokio::test]
async fn una_carpeta_con_sufijo_no_bloquea_instalar_ni_actualizar() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    let packs = game.join("saves/Uno/datapacks");
    for n in ["d-1.zip.disabled", "d-2.zip.disabled"] {
        std::fs::create_dir_all(packs.join(n).join("data")).unwrap();
        std::fs::write(packs.join(n).join("pack.mcmeta"), b"{}").unwrap();
    }
    mount_project(&env.server, "D", "datapack").await;
    let mut v = Ver::new("D1", "D", "d-1.zip", b"d-1.zip");
    v.loader = "datapack";
    mount_versions(&env.server, "D", vec![v.json(&env.server)]).await;
    mount_file(&env.server, "d-1.zip", b"d-1.zip").await;
    env.content
        .install(&inst.id, Source::Modrinth, "D", None, Some("Uno"))
        .await
        .unwrap();
    let mut v = Ver::new("D2", "D", "d-2.zip", b"d-2.zip");
    v.loader = "datapack";
    v.number = "2.0.0";
    let respuesta = serde_json::json!({ sha1_hex(b"d-1.zip"): v.json(&env.server) });
    mount_file(&env.server, "d-2.zip", b"d-2.zip").await;
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(respuesta))
        .mount(&env.server)
        .await;

    let done = env.content.update(&inst.id, "Uno/d-1.zip").await.unwrap();
    assert_eq!(done.unwrap().file, "Uno/d-2.zip");
    assert_eq!(std::fs::read(packs.join("d-2.zip")).unwrap(), b"d-2.zip");
    let mut vista: Vec<_> = env
        .content
        .list(&inst.id)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.file, c.enabled))
        .collect();
    vista.sort();
    let esperado = [
        "Uno/d-1.zip.disabled",
        "Uno/d-2.zip",
        "Uno/d-2.zip.disabled",
    ];
    assert_eq!(vista, esperado.map(|f| (f.to_owned(), true)));
}

#[tokio::test]
async fn activar_o_desactivar_un_mod_no_hace_backup() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let game = game_dir(&env, &inst);
    let antes = std::fs::read(game.join("mods/a-1.jar")).unwrap();

    env.content
        .set_enabled(&inst.id, "a-1.jar", false)
        .await
        .unwrap();
    assert!(game.join("mods/a-1.jar.disabled").is_file());
    assert!(!game.join("mods/a-1.jar").exists());

    env.content
        .set_enabled(&inst.id, "a-1.jar", true)
        .await
        .unwrap();
    // Reversible and lossless: the same content comes back.
    assert_eq!(std::fs::read(game.join("mods/a-1.jar")).unwrap(), antes);
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    sin_carpeta_de_backups(&env, &inst);
}

#[tokio::test]
async fn activar_o_desactivar_sin_cambio_ni_con_error_no_toca_backups() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let game = game_dir(&env, &inst);
    std::fs::write(game.join("mods/off.jar.disabled"), b"o").unwrap();

    env.content
        .set_enabled(&inst.id, "a-1.jar", true)
        .await
        .unwrap();
    env.content
        .set_enabled(&inst.id, "off.jar", false)
        .await
        .unwrap();
    // A file that does not exist leaves nothing either.
    let e = env
        .content
        .set_enabled(&inst.id, "no-esta.jar", false)
        .await
        .unwrap_err();

    assert_eq!(e.kind(), "invalid_input", "{e}");
    sin_carpeta_de_backups(&env, &inst);
}

#[tokio::test]
async fn si_ya_existe_el_destino_no_desactiva_ni_deja_backup() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let game = game_dir(&env, &inst);
    std::fs::write(game.join("mods/a-1.jar.disabled"), b"otro").unwrap();
    let antes = mods_con_bytes(&env, &inst);

    let e = env
        .content
        .set_enabled(&inst.id, "a-1.jar", false)
        .await
        .unwrap_err();

    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert_eq!(mods_con_bytes(&env, &inst), antes);
    sin_carpeta_de_backups(&env, &inst);
}

/// As before requiring backups: renaming does not require the game to be closed (it
/// would be a full backup of several GB per click) and leaves no backup.
#[tokio::test]
async fn con_el_juego_abierto_se_activa_y_se_desactiva_sin_backup() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let game = game_dir(&env, &inst);
    con_el_juego_abierto(&env, &inst);

    env.content
        .set_enabled(&inst.id, "a-1.jar", false)
        .await
        .unwrap();
    assert!(game.join("mods/a-1.jar.disabled").is_file());
    assert!(!game.join("mods/a-1.jar").exists());

    env.content
        .set_enabled(&inst.id, "a-1.jar", true)
        .await
        .unwrap();
    assert!(game.join("mods/a-1.jar").is_file());
    sin_carpeta_de_backups(&env, &inst);
}

/// A datapack is in a world: while the game has it open it is not deleted, as in the Worlds tab
/// (`Core::remove_datapack`). There is no backup or trash to get it back from.
#[tokio::test]
async fn a_datapack_of_an_open_world_is_not_deleted_from_content() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let packs = game_dir(&env, &inst).join("saves/w1/datapacks");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(packs.join("dp.zip"), b"pack").unwrap();
    con_el_juego_abierto(&env, &inst);

    let worlds = env.core.remove_datapack(&inst.id, "w1", "dp.zip").await;
    assert_eq!(worlds.unwrap_err().kind(), "instance_running");
    let content = env.content.remove(&inst.id, "w1/dp.zip").await;
    assert_eq!(
        content.err().map(|e| e.kind()),
        Some("instance_running"),
        "Worlds refuses it and Content deletes it"
    );
    assert_eq!(std::fs::read(packs.join("dp.zip")).unwrap(), b"pack");
}

/// The error for a modpack given to `content install` can be followed: `modpack install` reads the
/// name of the project as a file and the URL of its page as the modpack, so it says which file and
/// which URL it takes.
#[tokio::test]
async fn the_error_of_installing_a_modpack_as_content_says_what_modpack_install_takes() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "cozy", "modpack", "cozy-1.0.mrpack", b"pack").await;
    let err = env
        .content
        .install(&inst.id, Source::Modrinth, "cozy", None, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let said = err.to_string();
    // What the person has at hand does not work there: the name and the page of the project.
    env.content.preview_modpack("cozy", None).await.unwrap_err();
    mount_file(&env.server, "cozy", b"<!DOCTYPE html><title>Cozy</title>").await;
    let page = format!("{}/files/cozy", env.server.uri());
    env.content.preview_modpack(&page, None).await.unwrap_err();
    for what in [".mrpack", "download URL", "not its page"] {
        assert!(said.contains(what), "{what}: {said:?}");
    }
}

/// With the backup already made, the check that the game is closed is not skipped:
/// the game may have opened between the backup and the change.
#[tokio::test]
async fn con_un_backup_ya_hecho_y_el_juego_abierto_no_se_actualiza_nada() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let mut backup = Some(env.content.backup_before(&inst.id, "previo").await.unwrap());
    con_el_juego_abierto(&env, &inst);
    let antes = mods_con_bytes(&env, &inst);

    let e = env
        .content
        .update_with_backup(&inst.id, "a-1.jar", &[], &mut backup)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "instance_running", "{e}");

    assert_eq!(mods_con_bytes(&env, &inst), antes, "tocó mods/");
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
}

/// A pack or a shader does not live in `mods/`, `config/` or `options.txt`:
/// enabling or disabling it (the most frequent action) does not copy the instance.
#[tokio::test]
async fn activar_y_desactivar_un_pack_o_un_shader_no_deja_backup() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    for (dir, f) in [("resourcepacks", "p.zip"), ("shaderpacks", "s.zip")] {
        std::fs::create_dir_all(game.join(dir)).unwrap();
        std::fs::write(game.join(dir).join(f), b"zip").unwrap();
    }

    for (clave, ruta) in [
        ("resourcepack/p.zip", "resourcepacks/p.zip"),
        ("shader/s.zip", "shaderpacks/s.zip"),
    ] {
        env.content
            .set_enabled(&inst.id, clave, false)
            .await
            .unwrap();
        assert!(game.join(format!("{ruta}.disabled")).is_file(), "{ruta}");
        env.content
            .set_enabled(&inst.id, &format!("{clave}.disabled"), true)
            .await
            .unwrap();
        assert!(game.join(ruta).is_file(), "{ruta}");
    }
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn actualizar_un_archivo_invalido_falla_antes_del_backup() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo-a").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let a = Ver::new("va2", "A", "a-2.exe", b"nuevo-a");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"viejo-a"): a.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.exe", b"nuevo-a").await;

    let mut backup = None;
    let err = env
        .content
        .update_with_backup(&inst.id, "a-1.jar", &[], &mut backup)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::InvalidPath(_)), "{err:?}");
    assert!(backup.is_none(), "backup antes de validar");
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    assert!(game_dir(&env, &inst).join("mods/a-1.jar").is_file());
}

// ---- A fix that fails before touching anything leaves no backup ----

/// Through `Core` (CLI, MCP): if the fix fails after the backup is made, `backup`
/// carries it, and the backup warning is not lost.
#[tokio::test]
async fn el_arreglo_del_doctor_que_falla_tras_el_backup_lo_deja_en_backup() {
    let env = env().await;
    let (inst, fix) = falta_libx(&env, true, false).await;

    let mut backup = None;
    env.core
        .apply_fix_with(&env.content, &inst.id, &fix, &mut backup)
        .await
        .unwrap_err();

    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backup.expect("backup").id, backups[0].id);
}

#[tokio::test]
async fn un_arreglo_de_contenido_que_no_se_puede_resolver_no_deja_backup() {
    let env = env().await;
    let (inst, _, _) = instancia_con_mod_por_bajar(&env).await;
    let antes = mods_con_bytes(&env, &inst);
    let fix = crate::doctor::FixAction::UpdateMod {
        mod_id: "sodium".into(),
        file_name: Some("no-esta.jar".into()),
    };

    let e = env
        .core
        .apply_fix_with(&env.content, &inst.id, &fix, &mut None)
        .await
        .unwrap_err();

    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert_eq!(mods_con_bytes(&env, &inst), antes);
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
}

/// The task of an install ends once: cut halfway, on failure and on success.
#[tokio::test]
async fn a_content_install_closes_its_task_once() {
    use crate::testutil::{closes, drop_at_first_progress, vaciar};
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "LIB", "mod", "lib.jar", b"lib").await;
    mount_project(&env.server, "X", "mod").await;
    let mut v = Ver::new("v-X", "X", "x.jar", b"x");
    v.deps = vec![("LIB", "required")];
    mount_versions(&env.server, "X", vec![v.json(&env.server)]).await;
    let slow = Mock::given(method("GET"))
        .and(path("/files/x.jar"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(b"x")
                .set_delay(Duration::from_secs(60)),
        )
        .mount_as_scoped(&env.server)
        .await;
    let install = || {
        env.content
            .install(&inst.id, Source::Modrinth, "X", None, None)
    };

    let events = drop_at_first_progress(&env.core, install()).await;
    assert_eq!(closes(&events), [(false, None)]);

    drop(slow);
    let mut rx = env.core.subscribe();
    let error = install().await.unwrap_err().to_string();
    assert_eq!(closes(&vaciar(&mut rx)), [(false, Some(error))]);

    mount_file(&env.server, "x.jar", b"x").await;
    install().await.unwrap();
    assert_eq!(closes(&vaciar(&mut rx)), [(true, None)]);
}

/// The record of where each mod came from is lost, not the mods: they are listed as they are
/// without a `content.json`, and the damaged file is set aside like `backups.json`.
#[tokio::test]
async fn a_damaged_content_json_does_not_hide_the_mods() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("sodium.jar"), b"jar").unwrap();
    let dir = env.core.instance_dir(&inst.id).unwrap();
    let damaged = r#"{"schema":1,"fil"#;
    std::fs::write(dir.join("content.json"), damaged).unwrap();

    let list = env
        .content
        .list(&inst.id)
        .await
        .unwrap_or_else(|e| panic!("the mods are not listed: {e}"));
    let seen: Vec<_> = list
        .iter()
        .map(|c| (c.file.as_str(), c.source.as_str()))
        .collect();
    assert_eq!(seen, [("sodium.jar", "unknown")]);
    env.content
        .set_enabled(&inst.id, "sodium.jar", false)
        .await
        .unwrap();
    assert!(mods.join("sodium.jar.disabled").is_file());
    let kept = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("content.json"))
        .any(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t == damaged));
    assert!(kept, "the damaged content.json is gone");
}

mod actualizar_cortado;
mod after_changing_minecraft;
mod capital_zip;
mod curseforge_opcionales;
mod curseforge_projects;
mod cut_install;
mod datapack_as_mod;
mod datapack_two_worlds;
mod datapack_zip;
mod dependencia_puesta_a_mano;
mod disabled_dependency;
mod disabled_ida_y_vuelta;
mod doctor_dependencia_desactivada;
mod en_paralelo;
#[cfg(target_os = "linux")]
mod half_copied;
mod hash_instalado;
mod horizon_registro;
mod indice_huerfano;
mod instalar_a_la_vez;
#[cfg(unix)]
mod linked_datapack;
mod lista_grande;
mod missing_dependencies;
mod neoforge_1_20_1;
mod no_bajar_canal;
#[cfg(target_os = "linux")]
mod non_utf8_names;
mod old_copy_kept;
mod old_jar_held_open;
mod old_loader;
mod origen;
mod props;
mod props_backups;
mod props_tareas;
mod quitar_shader_horizon;
mod same_modpack_at_once;
mod stale_dependency;
mod stale_identity;
mod tamano_declarado;
mod two_processes;
mod unavailable_dependency;
mod update_changes_only_case;
mod update_followed_choice;
mod update_new_dependency;
mod upgrade;
mod while_updating;
