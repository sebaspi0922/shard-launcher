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

/// The old jar has two mods, and the new version moved the second one to a project of its own: the
/// copy in the jar that is about to be replaced does not count.
#[tokio::test]
async fn a_library_that_the_old_jar_had_inside_is_kept() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Forge).await;
    let jar = |mods: &[&str]| {
        let mut toml = String::from("modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n");
        for id in mods {
            toml += &format!("[[mods]]\nmodId=\"{id}\"\nversion=\"1.0\"\n");
        }
        crate::doctor::metadata::tests::jar(&[("META-INF/mods.toml", toml.as_bytes())])
    };
    let (old, new, library) = (jar(&["a", "alib"]), jar(&["a"]), jar(&["alib"]));
    let mut v1 = Ver::new("v1", "A", "a-1.jar", &old);
    let mut v2 = Ver::new("v2", "A", "a-2.jar", &new);
    let mut lib = Ver::new("v-LIB", "LIB", "alib.jar", &library);
    v2.deps = vec![("LIB", "required")];
    for v in [&mut v1, &mut v2, &mut lib] {
        v.loader = "forge";
        mount_file(&env.server, v.file, v.data).await;
    }
    for v in [&v1, &lib] {
        mount_project(&env.server, v.project, "mod").await;
        mount_versions(&env.server, v.project, vec![v.json(&env.server)]).await;
    }
    let latest = json!({ sha1_hex(&old): v2.json(&env.server) });
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(latest))
        .mount(&env.server)
        .await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();

    env.content.update(&inst.id, "a-1.jar").await.unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar").is_file() && !mods.join("a-1.jar").exists());
    assert!(
        mods.join("alib.jar").is_file(),
        "the required LIB is missing"
    );
}

/// A resource pack 1.0.0 whose update 2.0.0 lists the mod M as required.
async fn with_pack_update(env: &Env, kind: &str) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "P", kind, "p-1.zip", b"old").await;
    mount_simple(&env.server, "M", "mod", "m.jar", b"mod").await;
    env.content
        .install(&inst.id, Source::Modrinth, "P", None, None)
        .await
        .unwrap();
    let mut new = Ver::new("v2", "P", "p-2.zip", b"new");
    new.number = "2.0.0";
    new.deps = vec![("M", "required")];
    let new = new.json(&env.server);
    let latest = json!({ sha1_hex(b"old"): new });
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(latest))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/version/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(new))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "p-2.zip", b"new").await;
    inst
}

/// The pack already worked without the mods that its page asks for: updating it adds none.
#[tokio::test]
async fn updating_a_pack_or_a_shader_installs_no_mods() {
    for (kind, folder) in [("resourcepack", "resourcepacks"), ("shader", "shaderpacks")] {
        for all in [false, true] {
            let env = env().await;
            let inst = with_pack_update(&env, kind).await;
            if all {
                let done = env.content.apply_updates(&inst.id, false, &mut None).await;
                assert!(done.unwrap().dependencies.is_empty());
            } else {
                env.content.update(&inst.id, "p-1.zip").await.unwrap();
            }
            let game = game_dir(&env, &inst);
            assert!(game.join(folder).join("p-2.zip").is_file());
            assert!(!game.join("mods/m.jar").exists(), "{kind}, all: {all}");
        }
    }
}

/// Whoever chooses the version of a pack gets what that version asks for, as when installing it.
#[tokio::test]
async fn choosing_the_version_of_a_pack_still_installs_its_mods() {
    let env = env().await;
    let inst = with_pack_update(&env, "resourcepack").await;
    let changed = env.content.change_version(&inst.id, "p-1.zip", "v2").await;
    assert_eq!(changed.unwrap().1[0].file, "m.jar");
    assert!(game_dir(&env, &inst).join("mods/m.jar").is_file());
}

/// `mods/` after updating A in a Forge instance that has `by_hand` in `lib-old.jar`. The new A
/// requires LIB, whose file is `lib-new.jar`.
async fn update_on_forge(mc: &str, a: [&[u8]; 2], by_hand: &[u8], library: &[u8]) -> Vec<String> {
    let env = env().await;
    let inst = instance(&env, mc, LoaderKind::Forge).await;
    let mut v1 = Ver::new("v1", "A", "a-1.jar", a[0]);
    let mut v2 = Ver::new("v2", "A", "a-2.jar", a[1]);
    let mut lib = Ver::new("v-LIB", "LIB", "lib-new.jar", library);
    v2.deps = vec![("LIB", "required")];
    for v in [&mut v1, &mut v2, &mut lib] {
        (v.loader, v.game) = ("forge", mc);
        mount_file(&env.server, v.file, v.data).await;
    }
    for v in [&v1, &lib] {
        mount_project(&env.server, v.project, "mod").await;
        mount_versions(&env.server, v.project, vec![v.json(&env.server)]).await;
    }
    let latest = json!({ sha1_hex(a[0]): v2.json(&env.server) });
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(latest))
        .mount(&env.server)
        .await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::write(mods.join("lib-old.jar"), by_hand).unwrap();
    env.content.update(&inst.id, "a-1.jar").await.unwrap();
    let mut names: Vec<String> = std::fs::read_dir(&mods)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Forge up to 1.12.2 does not open with two copies of a mod, and its jars only say their id in
/// `mcmod.info`, in any of its two forms.
#[tokio::test]
async fn updating_on_old_forge_keeps_the_library_put_by_hand() {
    let jar = |info: Value| build_zip(&[("mcmod.info", info.to_string().as_bytes())]);
    let one = |id: &str, version: &str| jar(json!([{"modid": id, "version": version}]));
    let a = [&one("a", "1.0")[..], &one("a", "2.0")];
    let library = one("lib", "12.8");
    let list = json!({"modListVersion": 2, "modList": [{"modid": "lib", "version": "8.9"}]});
    for by_hand in [one("lib", "8.9"), jar(list)] {
        for mc in ["1.12.2", "1.7.10"] {
            let mods = update_on_forge(mc, a, &by_hand, &library).await;
            assert_eq!(mods, ["a-2.jar", "lib-old.jar"], "{mc}");
        }
    }
    let both = ["a-2.jar", "lib-new.jar", "lib-old.jar"];
    let mods = update_on_forge("1.12.2", a, &one("other", "1.0"), &library).await;
    assert_eq!(mods, both, "another mod is no copy");
    // Many authors left the id of the Forge template there.
    let template = one("examplemod", "1.0");
    let mods = update_on_forge("1.12.2", a, &template, &template).await;
    assert_eq!(mods, both, "the id of the template says nothing");
}

/// `mods/` after updating A, on Quilt, to a version that asks for `needs` and requires Quilted
/// Fabric API, with Fabric API already there.
async fn update_next_to_fabric_api(needs: &str) -> Vec<String> {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Quilt).await;
    let old = fabric_mod("a", "1.0.0", json!({}));
    let new = fabric_mod("a", "2.0.0", json!({"depends": {needs: "*"}}));
    mount_simple(&env.server, "A", "mod", "a-1.jar", &old).await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let quilted = json!({"schema_version": 1, "quilt_loader": {
        "id": "quilted_fabric_api", "version": "7.7.0",
        "provides": [{"id": "fabric-api", "version": "0.92.2"}],
        "depends": ["quilted_fabric_api_base"],
        "jars": ["base.jar"],
    }});
    let base = json!({"schema_version": 1, "quilt_loader": {
        "id": "quilted_fabric_api_base", "version": "7.7.0",
        "provides": [{"id": "fabric-api-base", "version": "0.4.32"}],
    }});
    let base = build_zip(&[("quilt.mod.json", base.to_string().as_bytes())]);
    let quilted = build_zip(&[
        ("quilt.mod.json", quilted.to_string().as_bytes()),
        ("base.jar", &base),
    ]);
    mount_simple(&env.server, "QFAPI", "mod", "qfapi.jar", &quilted).await;
    let mut v2 = Ver::new("v2", "A", "a-2.jar", &new);
    v2.deps = vec![("QFAPI", "required")];
    let latest = json!({ sha1_hex(&old): v2.json(&env.server) });
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(latest))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", &new).await;

    let mods = game_dir(&env, &inst).join("mods");
    let meta = json!({"schemaVersion": 1, "id": "fabric-api", "version": "0.92.13",
        "jars": [{"file": "base.jar"}]});
    let fabric_api = build_zip(&[
        ("fabric.mod.json", meta.to_string().as_bytes()),
        (
            "base.jar",
            &fabric_mod("fabric-api-base", "0.4.32", json!({})),
        ),
    ]);
    std::fs::write(mods.join("fabric-api.jar"), fabric_api).unwrap();
    env.content.update(&inst.id, "a-1.jar").await.unwrap();
    let mut names: Vec<String> = std::fs::read_dir(&mods)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Quilt does not open with Fabric API next to Quilted Fabric API, which gives the same id. The
/// one that is there is enough, unless the mod asks for something that only the other one has.
#[tokio::test]
async fn updating_does_not_add_a_replacement_of_a_library_that_is_there() {
    for needs in ["fabric-api", "fabric-api-base"] {
        let mods = update_next_to_fabric_api(needs).await;
        assert_eq!(mods, ["a-2.jar", "fabric-api.jar"], "{needs}");
    }
    let mods = update_next_to_fabric_api("quilted_fabric_api").await;
    assert_eq!(mods, ["a-2.jar", "fabric-api.jar", "qfapi.jar"]);
}
