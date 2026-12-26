//! CurseForge: the search on Quilt and the projects given by their slug.

use super::*;

/// Quilt also runs Fabric mods: the search has to offer them, as Modrinth's does.
/// `modLoaderTypes` is a list and overrides `modLoaderType`.
#[tokio::test]
async fn a_search_on_quilt_includes_fabric_mods() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/search"))
        .and(query_param("modLoaderTypes", "[5,4]"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": 42, "slug": "only-fabric", "name": "Only Fabric", "classId": 6}],
            "pagination": {"index": 0, "pageSize": 20, "resultCount": 1, "totalCount": 1}
        })))
        .mount(&env.server)
        .await;
    let page = env
        .content
        .search(&ContentQuery {
            source: Source::CurseForge,
            loader: Some(LoaderKind::Quilt),
            ..ContentQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.items[0].id, "42");
}

/// `content versions <slug> --source curseforge`: `/mods/{id}/files` only takes a numeric id.
#[tokio::test]
async fn versions_accept_the_slug() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/search"))
        .and(query_param("slug", "jei"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": 42, "slug": "jei", "name": "JEI", "summary": "", "classId": 6}],
            "pagination": {"index": 0, "pageSize": 1, "resultCount": 1, "totalCount": 1}
        })))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/42/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [cf_file(1, 42, "jei.jar", Some("https://mediafilez.forgecdn.net/jei.jar".into()), b"j")],
            "pagination": {"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1}
        })))
        .mount(&env.server)
        .await;
    let versions = env
        .content
        .versions(
            Source::CurseForge,
            "jei",
            Some("1.21.1"),
            Some(LoaderKind::Fabric),
        )
        .await;
    assert!(versions.is_ok(), "{}", versions.unwrap_err());
    assert_eq!(versions.unwrap().len(), 1);
}

/// A slug is only unique inside a class: "worldedit" is a Bukkit plugin and a mod.
#[tokio::test]
async fn a_slug_shared_with_a_plugin_installs_the_mod() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/search"))
        .and(query_param("slug", "worldedit"))
        .respond_with(|req: &wiremock::Request| {
            let q = |n: &str| {
                req.url
                    .query_pairs()
                    .find(|(k, _)| k == n)
                    .and_then(|(_, v)| v.parse::<u64>().ok())
            };
            let data: Vec<Value> = [(31043, 5, "WorldEdit for Bukkit"), (225608, 6, "WorldEdit")]
                .into_iter()
                .filter(|(_, class, _)| q("classId").is_none_or(|c| c == *class))
                .take(q("pageSize").unwrap_or(50) as usize)
                .map(|(id, class, name)| {
                    json!({"id": id, "slug": "worldedit", "name": name, "summary": "",
                           "classId": class})
                })
                .collect();
            let n = data.len();
            ResponseTemplate::new(200).set_body_json(json!({
                "data": data,
                "pagination": {"index": 0, "pageSize": 50, "resultCount": n, "totalCount": n}
            }))
        })
        .mount(&env.server)
        .await;
    let mut file = cf_file(
        1,
        225608,
        "worldedit.jar",
        Some(format!("{}/files/worldedit.jar", env.server.uri())),
        b"we",
    );
    file["dependencies"] = json!([]);
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/225608/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [file],
            "pagination": {"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1}
        })))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "worldedit.jar", b"we").await;
    let out = env
        .content
        .install(&inst.id, Source::CurseForge, "worldedit", None, None)
        .await;
    assert!(out.is_ok(), "{}", out.unwrap_err());
    assert!(game_dir(&env, &inst).join("mods/worldedit.jar").is_file());
}

/// With a world, the slug shared by a mod and a data pack is the data pack; without one, the mod.
#[tokio::test]
async fn a_slug_shared_with_a_datapack_is_the_datapack_in_a_world() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let project = |id: u64, class: u64| json!({"id": id, "slug": "both", "name": "Both", "summary": "", "classId": class});
    let page = json!({"index": 0, "pageSize": 50, "resultCount": 2, "totalCount": 2});
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/search"))
        .and(query_param("slug", "both"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [project(1, 6), project(2, 6945)], "pagination": page
        })))
        .mount(&env.server)
        .await;
    for (id, name) in [(1, "both.jar"), (2, "both.zip")] {
        let url = format!("{}/files/{name}", env.server.uri());
        let mut file = cf_file(id, id, name, Some(url), name.as_bytes());
        file["dependencies"] = json!([]);
        Mock::given(method("GET"))
            .and(path(format!("/cf/v1/mods/{id}/files")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [file],
                "pagination": {"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1}
            })))
            .mount(&env.server)
            .await;
        mount_file(&env.server, name, name.as_bytes()).await;
    }
    std::fs::create_dir_all(game_dir(&env, &inst).join("saves/World")).unwrap();
    for (world, file) in [(Some("World"), "World/both.zip"), (None, "both.jar")] {
        let out = env
            .content
            .install(&inst.id, Source::CurseForge, "both", None, world)
            .await
            .unwrap();
        assert_eq!(out.installed[0].file, file);
    }
}
