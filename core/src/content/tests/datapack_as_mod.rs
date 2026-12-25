//! Modrinth's v2 API has no `datapack` project type: such a project comes as `mod`, with
//! `datapack` among its loaders.

use super::*;

async fn mount_datapack(env: &Env) {
    Mock::given(method("GET"))
        .and(path("/v2/project/DP"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "DP", "slug": "dp", "title": "Data pack", "description": "d",
            "project_type": "mod", "loaders": ["datapack"], "game_versions": ["1.21.1"],
            "downloads": 5, "followers": 1, "categories": ["worldgen"], "icon_url": null,
        })))
        .mount(&env.server)
        .await;
    let mut v = Ver::new("v-dp", "DP", "dp.zip", b"dp");
    v.loader = "datapack";
    mount_versions(&env.server, "DP", vec![v.json(&env.server)]).await;
    mount_file(&env.server, "dp.zip", b"dp").await;
}

async fn installs_into_the_world(loader: LoaderKind) {
    let env = env().await;
    let inst = instance(&env, "1.21.1", loader).await;
    mount_datapack(&env).await;
    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("saves/World")).unwrap();
    let r = env
        .content
        .install(&inst.id, Source::Modrinth, "DP", None, Some("World"))
        .await;
    assert!(r.is_ok(), "{}", r.unwrap_err());
    assert!(game.join("saves/World/datapacks/dp.zip").is_file());
}

#[tokio::test]
async fn a_modrinth_datapack_goes_to_the_world_on_fabric() {
    installs_into_the_world(LoaderKind::Fabric).await;
}

#[tokio::test]
async fn a_modrinth_datapack_goes_to_the_world_on_vanilla() {
    installs_into_the_world(LoaderKind::Vanilla).await;
}

/// As Terralith: one project with a `.zip` for datapacks and, newer, a `.jar` for the loaders.
async fn mount_mod_and_datapack(env: &Env) {
    Mock::given(method("GET"))
        .and(path("/v2/project/BOTH"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "BOTH", "slug": "both", "title": "Both", "description": "d",
            "project_type": "mod", "loaders": ["datapack", "fabric", "forge"],
        })))
        .mount(&env.server)
        .await;
    let mut pack = Ver::new("v-zip", "BOTH", "both.zip", b"zip");
    pack.loader = "datapack";
    let mut jar = Ver::new("v-jar", "BOTH", "both.jar", b"jar");
    jar.date = "2024-07-01T00:00:00Z";
    let versions = vec![jar.json(&env.server), pack.json(&env.server)];
    for v in &versions {
        let id = v["id"].as_str().unwrap();
        Mock::given(method("GET"))
            .and(path(format!("/v2/version/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(v))
            .mount(&env.server)
            .await;
    }
    mount_versions(&env.server, "BOTH", versions).await;
    mount_file(&env.server, "both.zip", b"zip").await;
    mount_file(&env.server, "both.jar", b"jar").await;
}

/// What `BOTH` installs in a new Fabric instance: the paths of its files, or the error.
async fn install_both(version: Option<&str>, world: Option<&str>) -> Result<Vec<String>> {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_mod_and_datapack(&env).await;
    let game = game_dir(&env, &inst);
    std::fs::create_dir_all(game.join("saves/World")).unwrap();
    env.content
        .install(&inst.id, Source::Modrinth, "BOTH", version, world)
        .await?;
    let files = ["mods/both.jar", "saves/World/datapacks/both.zip"];
    let there = files.into_iter().filter(|f| game.join(f).is_file());
    Ok(there.map(str::to_owned).collect())
}

#[tokio::test]
async fn with_a_world_a_mod_that_is_also_a_datapack_is_the_datapack() {
    for version in [None, Some("v-zip")] {
        let files = install_both(version, Some("World")).await.unwrap();
        assert_eq!(files, ["saves/World/datapacks/both.zip"], "{version:?}");
    }
}

#[tokio::test]
async fn without_a_world_a_mod_that_is_also_a_datapack_is_the_mod() {
    assert_eq!(install_both(None, None).await.unwrap(), ["mods/both.jar"]);
    // Its datapack version does not go to `mods/`.
    let err = install_both(Some("v-zip"), None).await.unwrap_err();
    assert!(err.to_string().contains("--world"), "{err}");
    // Nor the mod version, asked for by its id, to the world.
    let files = install_both(Some("v-jar"), Some("World")).await.unwrap();
    assert_eq!(files, ["mods/both.jar"]);
}

/// Its datapack in a world is not the mod: a mod that needs it gets the jar, and so does whoever asks
/// for it without a world.
#[tokio::test]
async fn the_datapack_in_a_world_does_not_count_as_the_mod() {
    for asked in ["A", "BOTH"] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        mount_mod_and_datapack(&env).await;
        mount_project(&env.server, "A", "mod").await;
        let mut a = Ver::new("v-A", "A", "a.jar", b"a");
        a.deps = vec![("BOTH", "required")];
        mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
        mount_file(&env.server, "a.jar", b"a").await;
        let game = game_dir(&env, &inst);
        std::fs::create_dir_all(game.join("saves/World")).unwrap();
        let install = |project, world| {
            env.content
                .install(&inst.id, Source::Modrinth, project, None, world)
        };
        install("BOTH", Some("World")).await.unwrap();
        let out = install(asked, None).await.unwrap();
        assert!(game.join("mods/both.jar").is_file(), "{asked}: {out:?}");
        assert!(game.join("saves/World/datapacks/both.zip").is_file());
    }
}

/// A project that is only a datapack has nothing else to install: in any world, it is there.
#[tokio::test]
async fn a_datapack_that_a_mod_needs_can_be_in_any_world() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_datapack(&env).await;
    mount_project(&env.server, "A", "mod").await;
    let mut a = Ver::new("v-A", "A", "a.jar", b"a");
    a.deps = vec![("DP", "required")];
    mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
    mount_file(&env.server, "a.jar", b"a").await;
    std::fs::create_dir_all(game_dir(&env, &inst).join("saves/World")).unwrap();
    for (project, world) in [("DP", Some("World")), ("A", None)] {
        let out = env
            .content
            .install(&inst.id, Source::Modrinth, project, None, world)
            .await
            .unwrap();
        assert_eq!(out.missing_dependencies, 0, "{out:?}");
    }
}

/// What Explore uses to ask for a world.
#[tokio::test]
async fn a_datapack_search_gives_datapacks() {
    let env = env().await;
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "hits": [{
                "project_id": "DP", "slug": "dp", "project_type": "mod", "title": "Data pack",
                "description": "d", "author": "x", "downloads": 5, "follows": 1,
                "categories": ["worldgen", "datapack"],
            }],
            "offset": 0, "limit": 20, "total_hits": 1,
        })))
        .mount(&env.server)
        .await;
    let page = env
        .content
        .search(&ContentQuery {
            kind: ContentKind::Datapack,
            ..ContentQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.items[0].kind, Some(ContentKind::Datapack));
}
