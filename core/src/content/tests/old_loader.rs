//! The loader of an instance stays fixed (#399): a mod that asks for a newer build of it is a
//! required dependency that does not fit, and the result says so.

use super::*;

/// (loader, its version in the instance, the versions that the mod asks for, does it say so?).
type Case = (LoaderKind, Option<&'static str>, &'static str, bool);
const CASES: [Case; 7] = [
    (LoaderKind::Fabric, Some("0.16.10"), ">=0.17.2", true),
    (LoaderKind::Fabric, Some("0.17.2"), ">=0.17.2", false),
    // Never opened: the first launch takes the latest.
    (LoaderKind::Fabric, None, ">=0.17.2", false),
    // It cannot be read.
    (LoaderKind::Fabric, Some("0.16.10"), "newest", false),
    (LoaderKind::NeoForge, Some("21.1.100"), "[21.1.200,)", true),
    (LoaderKind::NeoForge, Some("21.1.200"), "[21.1.200,)", false),
    // For another Minecraft: a newer loader does not solve it.
    (LoaderKind::NeoForge, Some("21.1.100"), "[21.4.1,)", false),
];

fn mod_jar(loader: LoaderKind, needs: &str) -> Vec<u8> {
    if loader == LoaderKind::Fabric {
        return fabric_mod("a", "2.0.0", json!({"depends": {"fabricloader": needs}}));
    }
    let toml = format!(
        "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\nlicense=\"MIT\"\n[[mods]]\nmodId=\"a\"\nversion=\"2.0.0\"\n[[dependencies.a]]\nmodId=\"neoforge\"\ntype=\"required\"\nversionRange=\"{needs}\"\nordering=\"NONE\"\nside=\"BOTH\"\n"
    );
    crate::doctor::metadata::tests::jar(&[("META-INF/neoforge.mods.toml", toml.as_bytes())])
}

/// The instance of `case`, and A in Modrinth, without dependencies: only 2.0.0 asks for a loader.
async fn mount((loader, version, needs, _): Case) -> (Env, Instance) {
    let env = env().await;
    let inst = instance(&env, "1.21.1", loader).await;
    env.core
        .update_instance(&inst.id, |i| {
            i.game.loader_version = version.map(str::to_owned);
        })
        .await
        .unwrap();
    let new = mod_jar(loader, needs);
    let mut versions = Vec::new();
    for (id, file, number, jar) in [
        ("a-2", "a-2.jar", "2.0.0", new.as_slice()),
        ("a-1", "a-1.jar", "1.0.0", b"old a"),
    ] {
        let mut v = Ver::new(id, "A", file, jar);
        (v.loader, v.number) = (loader.as_str(), number);
        if id == "a-2" {
            v.date = "2026-06-01T00:00:00Z";
        }
        let v = v.json(&env.server);
        Mock::given(method("GET"))
            .and(path(format!("/v2/version/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(&v))
            .mount(&env.server)
            .await;
        mount_file(&env.server, file, jar).await;
        versions.push(v);
    }
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"old a"): versions[0].clone() })),
        )
        .mount(&env.server)
        .await;
    mount_project(&env.server, "A", "mod").await;
    mount_versions(&env.server, "A", versions).await;
    (env, inst)
}

async fn install(env: &Env, inst: &Instance, version: Option<&str>) -> InstallOutcome {
    env.content
        .install(&inst.id, Source::Modrinth, "A", version, None)
        .await
        .unwrap()
}

fn assert_said(case: Case, missing: usize, warnings: &[String]) {
    let said = usize::from(case.3);
    assert_eq!((missing, warnings.len()), (said, said), "{case:?}");
    let named = |w: &String| w.contains(case.1.unwrap()) && w.contains(case.2);
    assert!(warnings.iter().all(named), "{case:?}: {warnings:?}");
}

#[tokio::test]
async fn installing_says_that_the_loader_is_too_old_for_the_mod() {
    for case in CASES {
        let (env, inst) = mount(case).await;
        let out = install(&env, &inst, None).await;
        assert!(game_dir(&env, &inst).join("mods/a-2.jar").is_file());
        assert_said(case, out.missing_dependencies, &out.warnings);
        // It is only said: the loader stays as it was.
        let now = env.core.find_instance(&inst.id).await.unwrap();
        assert_eq!(now.game.loader_version.as_deref(), case.1);
    }
}

#[tokio::test]
async fn updating_says_that_the_loader_is_too_old_for_the_mod() {
    for case in CASES {
        let (env, inst) = mount(case).await;
        install(&env, &inst, Some("a-1")).await;
        let report = env
            .content
            .apply_updates(&inst.id, false, &mut None)
            .await
            .unwrap();
        assert_eq!(report.applied.len(), 1);
        assert_said(
            case,
            report.applied[0].missing_dependencies,
            &report.warnings,
        );
    }
}

/// The window updates one file or several with these, and shows the count.
#[tokio::test]
async fn the_updates_of_the_window_count_the_loader_that_is_too_old_for_the_mod() {
    for all in [false, true] {
        let (env, inst) = mount(CASES[0]).await;
        install(&env, &inst, Some("a-1")).await;
        let done = if all {
            let files = ["mod/a-1.jar".to_owned()];
            let mut done = env.content.update_files(&inst.id, &files).await.unwrap();
            done.remove(0).unwrap()
        } else {
            env.content.update(&inst.id, "a-1.jar").await.unwrap()
        };
        assert_eq!(done.unwrap().missing_dependencies, 1);
    }
}

/// A pack can change what its mods ask for: Fabric starts, so there is nothing to say.
#[tokio::test]
async fn a_loader_that_the_pack_no_longer_asks_for_is_not_too_old() {
    for update in [false, true] {
        let (env, inst) = mount(CASES[0]).await;
        let config = game_dir(&env, &inst).join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("fabric_loader_dependencies.json"),
            r#"{"version": 1, "overrides": {"a": {"-depends": {"fabricloader": ""}}}}"#,
        )
        .unwrap();
        let missing = if update {
            install(&env, &inst, Some("a-1")).await;
            let done = env.content.update(&inst.id, "a-1.jar").await.unwrap();
            done.unwrap().missing_dependencies
        } else {
            install(&env, &inst, None).await.missing_dependencies
        };
        assert_eq!(missing, 0, "update: {update}");
    }
}

/// What the 2.0.0 of A, B and C ask for: a newer loader than the one there is, or LIB, which has no
/// update and is disabled or too old.
#[derive(Clone, Copy, Debug)]
enum Asks {
    Loader,
    DisabledLib,
    OldLib,
}
const ASKS: [Asks; 3] = [Asks::Loader, Asks::DisabledLib, Asks::OldLib];

/// A, B and C installed, and their 2.0.0.
async fn mount_three(asks: Asks) -> (Env, Instance) {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    env.core
        .update_instance(&inst.id, |i| {
            i.game.loader_version = Some("0.16.10".into());
        })
        .await
        .unwrap();
    let (depends, deps) = match asks {
        Asks::Loader => (json!({"fabricloader": ">=0.17.2"}), vec![]),
        Asks::DisabledLib => (json!({"lib": "*"}), vec![("LIB", "required")]),
        Asks::OldLib => (json!({"lib": ">=2"}), vec![("LIB", "required")]),
    };
    if !deps.is_empty() {
        let lib = fabric_mod("lib", "1.0.0", json!({}));
        mount_simple(&env.server, "LIB", "mod", "lib.jar", &lib).await;
        env.content
            .install(&inst.id, Source::Modrinth, "LIB", None, None)
            .await
            .unwrap();
        let on = !matches!(asks, Asks::DisabledLib);
        env.content
            .set_enabled(&inst.id, "lib.jar", on)
            .await
            .unwrap();
    }
    let mut updates = serde_json::Map::new();
    for id in ["A", "B", "C"] {
        mount_simple(
            &env.server,
            id,
            "mod",
            &format!("{id}-1.jar"),
            id.as_bytes(),
        )
        .await;
        env.content
            .install(&inst.id, Source::Modrinth, id, None, None)
            .await
            .unwrap();
        let new = fabric_mod(&id.to_lowercase(), "2.0.0", json!({"depends": depends}));
        let (vid, file) = (format!("{id}-2"), format!("{id}-2.jar"));
        let mut v = Ver::new(&vid, id, &file, &new);
        v.deps = deps.clone();
        updates.insert(sha1_hex(id.as_bytes()), v.json(&env.server));
        // Time for a test to touch the old file.
        let slow = ResponseTemplate::new(200).set_delay(Duration::from_millis(300));
        Mock::given(method("GET"))
            .and(path(format!("/files/{file}")))
            .respond_with(slow.set_body_bytes(new))
            .mount(&env.server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(updates))
        .mount(&env.server)
        .await;
    (env, inst)
}

/// It is one problem, not one for each mod.
#[tokio::test]
async fn several_updates_that_need_the_same_say_it_once() {
    for asks in ASKS {
        let (env, inst) = mount_three(asks).await;
        let report = env.content.apply_updates(&inst.id, false, &mut None).await;
        let report = report.unwrap();
        assert_eq!(report.applied.len(), 3);
        assert_eq!(report.warnings.len(), 1, "{asks:?}: {:?}", report.warnings);
    }
}

/// The first one fails, because its old file cannot be deleted, and its count is lost.
#[tokio::test]
async fn the_window_counts_the_same_problem_once_in_the_first_update_that_is_done() {
    for asks in ASKS {
        let (env, inst) = mount_three(asks).await;
        let files = ["A", "B", "C"].map(|id| format!("mod/{id}-1.jar"));
        let old = game_dir(&env, &inst).join("mods/A-1.jar");
        let (done, ()) = tokio::join!(env.content.update_files(&inst.id, &files), async {
            loop {
                let asked = env.server.received_requests().await.unwrap();
                if asked.iter().any(|r| r.url.path() == "/files/A-2.jar") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            std::fs::remove_file(&old).unwrap();
            std::fs::create_dir(&old).unwrap();
            std::fs::write(old.join("held"), "").unwrap();
        });
        let missing: Vec<_> = (done.unwrap().into_iter())
            .map(|d| d.ok().map(|d| d.unwrap().missing_dependencies))
            .collect();
        assert_eq!(missing, [None, Some(1), Some(0)], "{asks:?}");
    }
}
