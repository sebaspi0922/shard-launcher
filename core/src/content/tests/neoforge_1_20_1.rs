//! NeoForge 1.20.1 (47.1.x) was still a fork of Forge and loads its mods.

use super::*;

/// Answers a version list as Modrinth does: only what has one of the loaders asked for.
async fn mount_versions_by_loader(server: &MockServer, project: &str, versions: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{project}/version")))
        .respond_with(move |req: &wiremock::Request| {
            let asked: Option<Vec<String>> = req
                .url
                .query_pairs()
                .find(|(k, _)| k == "loaders")
                .map(|(_, v)| serde_json::from_str(&v).unwrap());
            let served: Vec<&Value> = versions
                .iter()
                .filter(|v| {
                    asked.as_ref().is_none_or(|asked| {
                        v["loaders"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|l| asked.iter().any(|a| l == a))
                    })
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(served)
        })
        .mount(server)
        .await;
}

/// A library that is only published for Forge works there. From 1.20.2 on it does not.
#[tokio::test]
async fn it_installs_the_library_that_is_only_tagged_forge() {
    for (mc, expected) in [
        ("1.20.1", vec!["root.jar", "lib.jar"]),
        ("1.21.1", vec!["root.jar"]),
    ] {
        let env = env().await;
        let inst = instance(&env, mc, LoaderKind::NeoForge).await;
        let mut root = Ver::new("r1", "root", "root.jar", b"root");
        root.game = mc;
        root.deps = vec![("lib", "required")];
        let mut root = root.json(&env.server);
        root["loaders"] = json!(["forge", "neoforge"]);
        let mut lib = Ver::new("l1", "lib", "lib.jar", b"lib");
        lib.game = mc;
        lib.loader = "forge";
        mount_project(&env.server, "root", "mod").await;
        mount_project(&env.server, "lib", "mod").await;
        mount_versions_by_loader(&env.server, "root", vec![root]).await;
        mount_versions_by_loader(&env.server, "lib", vec![lib.json(&env.server)]).await;
        mount_file(&env.server, "root.jar", b"root").await;
        mount_file(&env.server, "lib.jar", b"lib").await;

        let out = env
            .content
            .install(&inst.id, Source::Modrinth, "root", None, None)
            .await
            .unwrap();
        let names: Vec<_> = out.installed.iter().map(|i| i.file.as_str()).collect();
        assert_eq!(names, expected, "{mc}: {:?}", out.warnings);
    }
}

/// The Forge mods of an instance also have updates.
#[tokio::test]
async fn it_finds_the_update_of_a_forge_mod() {
    let env = env().await;
    let inst = instance(&env, "1.20.1", LoaderKind::NeoForge).await;
    let mut old = Ver::new("v1", "A", "a-1.jar", b"old");
    (old.game, old.loader) = ("1.20.1", "forge");
    let mut new = Ver::new("v2", "A", "a-2.jar", b"new");
    (new.game, new.loader, new.number) = ("1.20.1", "forge", "2.0.0");
    let (old, new) = (old.json(&env.server), new.json(&env.server));
    mount_project(&env.server, "A", "mod").await;
    Mock::given(method("GET"))
        .and(path("/v2/version/v1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&old))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-1.jar", b"old").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", Some("v1"), None)
        .await
        .unwrap();

    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(move |req: &wiremock::Request| {
            let body: Value = req.body_json().unwrap();
            let forge = body["loaders"]
                .as_array()
                .unwrap()
                .contains(&json!("forge"));
            let latest = if forge {
                json!({ sha1_hex(b"old"): new })
            } else {
                json!({})
            };
            ResponseTemplate::new(200).set_body_json(latest)
        })
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ sha1_hex(b"old"): old })))
        .mount(&env.server)
        .await;
    let updates = env.content.check_updates(&inst.id).await.unwrap();
    let found: Vec<_> = updates.iter().map(|u| &*u.latest.version_number).collect();
    assert_eq!(found, ["2.0.0"]);
}

/// A project with both: the newest is only for Forge, and may ask for one later than the 47.1 that
/// NeoForge 1.20.1 is. The one made for NeoForge is installed, and is not replaced by the other.
#[tokio::test]
async fn it_prefers_the_version_made_for_neoforge() {
    let env = env().await;
    let inst = instance(&env, "1.20.1", LoaderKind::NeoForge).await;
    let version = |id, loader, file, bytes, date| {
        let mut v = Ver::new(id, "A", file, bytes);
        (v.game, v.loader, v.number) = ("1.20.1", loader, id);
        let mut v = v.json(&env.server);
        v["date_published"] = json!(date);
        v
    };
    let v1 = version("1", "neoforge", "a-1.jar", b"one", "2026-01-01T00:00:00Z");
    let v2 = version("2", "neoforge", "a-2.jar", b"two", "2026-02-01T00:00:00Z");
    let v3 = version("3", "forge", "a-3.jar", b"three", "2026-03-01T00:00:00Z");
    mount_project(&env.server, "A", "mod").await;
    mount_versions_by_loader(&env.server, "A", vec![v1.clone(), v3.clone()]).await;
    mount_file(&env.server, "a-1.jar", b"one").await;
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert_eq!(out.installed[0].file, "a-1.jar");

    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ sha1_hex(b"one"): v1 })))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(move |req: &wiremock::Request| {
            let body: Value = req.body_json().unwrap();
            let forge = body["loaders"]
                .as_array()
                .unwrap()
                .contains(&json!("forge"));
            let latest = if forge { &v3 } else { &v2 };
            ResponseTemplate::new(200).set_body_json(json!({ sha1_hex(b"one"): latest }))
        })
        .mount(&env.server)
        .await;
    let updates = env.content.check_updates(&inst.id).await.unwrap();
    let found: Vec<_> = updates.iter().map(|u| &*u.latest.version_number).collect();
    assert_eq!(found, ["2"]);
}
