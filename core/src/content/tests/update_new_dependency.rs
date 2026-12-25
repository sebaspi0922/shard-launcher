//! An update that needs a library the installed version did not need brings it too, as
//! `change_version` does.

use super::*;

/// A 1.0.0, installed without dependencies; its update 2.0.0 requires B.
async fn with_update(env: &Env) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"old").await;
    mount_simple(&env.server, "B", "mod", "b.jar", b"lib").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let mut new = Ver::new("v2", "A", "a-2.jar", b"new");
    new.number = "2.0.0";
    new.deps = vec![("B", "required")];
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"old"): new.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"new").await;
    inst
}

#[tokio::test]
async fn updating_a_mod_brings_its_new_dependency() {
    let env = env().await;
    let inst = with_update(&env).await;
    env.content
        .update(&inst.id, "a-1.jar")
        .await
        .unwrap()
        .unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar").is_file());
    assert!(mods.join("b.jar").is_file(), "the required B is missing");
}

#[tokio::test]
async fn updating_everything_brings_the_new_dependencies() {
    let env = env().await;
    let inst = with_update(&env).await;
    let report = env
        .content
        .apply_updates(&inst.id, false, &mut None)
        .await
        .unwrap();
    assert_eq!(report.applied.len(), 1);
    assert_eq!(report.dependencies[0].file, "b.jar");
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar").is_file());
    assert!(mods.join("b.jar").is_file(), "the required B is missing");
}

/// The game does not load a disabled mod, so nothing is missing.
#[tokio::test]
async fn updating_a_disabled_mod_adds_nothing_else() {
    let env = env().await;
    let inst = with_update(&env).await;
    env.content
        .set_enabled(&inst.id, "a-1.jar", false)
        .await
        .unwrap();
    env.content.update(&inst.id, "a-1.jar").await.unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar.disabled").is_file());
    assert!(!mods.join("b.jar").exists());
}

/// A jar that `provides` the library (Quilted Fabric API gives `fabric-api`) stands for it: with
/// both, the loader finds the same id twice. A library that a mod only carries inside does not.
#[tokio::test]
async fn updating_does_not_add_a_library_that_another_jar_replaces() {
    for replaces in [true, false] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Quilt).await;
        let jar = |version| fabric_mod("a", version, json!({"depends": {"fabric-api": "*"}}));
        let (old, new) = (jar("1.0.0"), jar("2.0.0"));
        mount_simple(&env.server, "A", "mod", "a-1.jar", &old).await;
        env.content
            .install(&inst.id, Source::Modrinth, "A", None, None)
            .await
            .unwrap();
        let library = fabric_mod("fabric-api", "0.116.0", json!({}));
        mount_simple(&env.server, "FAPI", "mod", "fabric-api.jar", &library).await;
        let mut v2 = Ver::new("v2", "A", "a-2.jar", &new);
        v2.deps = vec![("FAPI", "required")];
        let latest = json!({ sha1_hex(&old): v2.json(&env.server) });
        Mock::given(method("POST"))
            .and(path("/v2/version_files/update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(latest))
            .mount(&env.server)
            .await;
        mount_file(&env.server, "a-2.jar", &new).await;

        let mut loader = json!({"id": "quilted_fabric_api", "version": "11.0.0"});
        if replaces {
            loader["provides"] = json!([{"id": "fabric-api", "version": "0.115.0"}]);
        } else {
            loader["jars"] = json!(["inner.jar"]);
        }
        let meta = json!({"schema_version": 1, "quilt_loader": loader}).to_string();
        let mods = game_dir(&env, &inst).join("mods");
        let other = [
            ("quilt.mod.json", meta.as_bytes()),
            ("inner.jar", &library[..]),
        ];
        std::fs::write(mods.join("other.jar"), build_zip(&other)).unwrap();

        let done = env.content.update(&inst.id, "a-1.jar").await.unwrap();
        assert_eq!(done.unwrap().missing_dependencies, 0);
        assert_eq!(mods.join("fabric-api.jar").exists(), !replaces);
    }
}
