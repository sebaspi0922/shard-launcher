//! A required library that is already there, but is for another Minecraft or loader or is not the
//! version that the new mod asks for, is not enough: it stays, and the result says so.

use super::*;

/// (version id, file, Minecraft, loader, mod version).
type Lib = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);
const OLD_MC: Lib = ("lib-1", "lib-1.20.1.jar", "1.20.1", "fabric", "0.110.0");
const FORGE: Lib = ("lib-1", "lib-forge.jar", "1.21.1", "forge", "0.116.0");
const OLDER: Lib = ("lib-1", "lib-0.92.jar", "1.21.1", "fabric", "0.92.2");
const RIGHT: Lib = ("lib-2", "lib-0.116.jar", "1.21.1", "fabric", "0.116.0");

fn lib_jar((_, _, game, loader, number): Lib) -> Vec<u8> {
    if loader == "fabric" {
        return fabric_mod("lib", number, json!({"depends": {"minecraft": game}}));
    }
    let toml = format!(
        "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\nlicense=\"MIT\"\n[[mods]]\nmodId=\"lib\"\nversion=\"{number}\"\n"
    );
    crate::doctor::metadata::tests::jar(&[("META-INF/mods.toml", toml.as_bytes())])
}

async fn mount_version(env: &Env, id: &str, version: &Value) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/version/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(version))
        .mount(&env.server)
        .await;
}

/// `latest`: the newest version for each SHA-1.
async fn mount_updates(env: &Env, latest: Value) {
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(latest))
        .mount(&env.server)
        .await;
}

/// LIB in its versions `old` and right, and A 2.0.0 (1.21.1, Fabric), which asks for LIB 0.110 or
/// newer. Returns that version of A.
async fn mount(env: &Env, old: Lib) -> Value {
    mount_project(&env.server, "LIB", "mod").await;
    let mut versions = Vec::new();
    for lib in [RIGHT, old] {
        let (id, file, game, loader, number) = lib;
        let jar = lib_jar(lib);
        let mut v = Ver::new(id, "LIB", file, &jar);
        (v.game, v.loader, v.number) = (game, loader, number);
        let v = v.json(&env.server);
        mount_version(env, id, &v).await;
        mount_file(&env.server, file, &jar).await;
        versions.push(v);
    }
    mount_versions(&env.server, "LIB", versions).await;

    let jar = fabric_mod("a", "2.0.0", json!({"depends": {"lib": ">=0.110.0"}}));
    let mut a = Ver::new("a-2", "A", "a-2.jar", &jar);
    a.number = "2.0.0";
    a.deps = vec![("LIB", "required")];
    let a = a.json(&env.server);
    mount_project(&env.server, "A", "mod").await;
    mount_versions(&env.server, "A", vec![a.clone()]).await;
    mount_file(&env.server, "a-2.jar", &jar).await;
    a
}

/// An instance of the game of `lib`, with it installed and, with `old_a`, A 1.0.0. Then «Change
/// version» to Minecraft 1.21.1 with Fabric.
async fn changed_instance(env: &Env, lib: Lib, old_a: bool) -> Instance {
    let inst = instance(env, lib.2, LoaderKind::parse(lib.3).unwrap()).await;
    let mut projects = vec![("LIB", lib.0)];
    if old_a {
        let mut a = Ver::new("a-1", "A", "a-1.jar", b"old a");
        a.game = lib.2;
        mount_version(env, "a-1", &a.json(&env.server)).await;
        mount_file(&env.server, "a-1.jar", b"old a").await;
        projects.push(("A", "a-1"));
    }
    for (project, version) in projects {
        env.content
            .install(&inst.id, Source::Modrinth, project, Some(version), None)
            .await
            .unwrap();
    }
    let game = GameVersion {
        mc: "1.21.1".into(),
        loader: LoaderKind::Fabric,
        loader_version: None,
        extra: Default::default(),
    };
    env.core
        .change_instance_version(&inst.id, game, None)
        .await
        .unwrap();
    inst
}

/// Installs A where LIB is `lib`; returns the warnings.
async fn install_a(lib: Lib) -> Vec<String> {
    let env = env().await;
    mount(&env, lib).await;
    let inst = changed_instance(&env, lib, false).await;
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar").is_file() && mods.join(lib.1).is_file());
    assert_eq!(out.missing_dependencies, out.warnings.len(), "{out:?}");
    out.warnings
}

#[tokio::test]
async fn installing_says_that_a_library_already_there_does_not_fit() {
    for lib in [OLD_MC, FORGE, OLDER] {
        let warnings = install_a(lib).await;
        assert!(
            warnings.len() == 1 && warnings[0].contains(lib.1),
            "{lib:?}: {warnings:?}"
        );
    }
    assert_eq!(install_a(RIGHT).await, [""; 0]);
}

#[tokio::test]
async fn updating_says_that_a_library_already_there_does_not_fit() {
    for lib in [OLD_MC, OLDER, RIGHT] {
        let env = env().await;
        let a = mount(&env, lib).await;
        let inst = changed_instance(&env, lib, true).await;
        mount_updates(&env, json!({ sha1_hex(b"old a"): a })).await;
        let done = env.content.update(&inst.id, "a-1.jar").await.unwrap();
        let missing = usize::from(lib != RIGHT);
        assert_eq!(done.unwrap().missing_dependencies, missing, "{lib:?}");
    }
}

/// "Update all" gets to the library after the mod that needs it.
#[tokio::test]
async fn updating_everything_does_not_complain_of_a_library_about_to_be_updated() {
    for one_by_one in [false, true] {
        let env = env().await;
        let a = mount(&env, OLD_MC).await;
        let inst = changed_instance(&env, OLD_MC, true).await;
        let new = lib_jar(RIGHT);
        let mut lib = Ver::new(RIGHT.0, "LIB", RIGHT.1, &new);
        lib.number = RIGHT.4;
        let lib = lib.json(&env.server);
        let old = sha1_hex(&lib_jar(OLD_MC));
        mount_updates(&env, json!({ sha1_hex(b"old a"): a, old: lib })).await;
        if one_by_one {
            let files = ["mod/a-1.jar".to_owned(), format!("mod/{}", OLD_MC.1)];
            let mut backup = None;
            for f in &files {
                let done = env
                    .content
                    .update_with_backup(&inst.id, f, &files, &mut backup)
                    .await
                    .unwrap();
                assert_eq!(done.unwrap().missing_dependencies, 0, "{f}");
            }
        } else {
            let done = env
                .content
                .apply_updates(&inst.id, false, &mut None)
                .await
                .unwrap();
            assert_eq!((done.applied.len(), done.warnings), (2, vec![]));
        }
        let mods = game_dir(&env, &inst).join("mods");
        assert!(mods.join(RIGHT.1).is_file() && !mods.join(OLD_MC.1).exists());
    }
}

/// `content updates` only looks at the files of Modrinth (and Horizon): for any other, the warning
/// says something that works.
#[tokio::test]
async fn the_warning_about_a_curseforge_library_does_not_send_to_the_updates() {
    let env = env().await;
    env.core.set_curseforge_key("k").await.unwrap();
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let lib = fabric_mod("lib", "1.0.0", json!({}));
    let a = fabric_mod("a", "1.0.0", json!({"depends": {"lib": ">=2.0.0"}}));
    for (id, name, data, deps) in [
        (1, "lib.jar", &lib, json!([])),
        (2, "a.jar", &a, json!([{"modId": 1, "relationType": 3}])),
    ] {
        let project = json!({"id": id, "slug": name, "name": name, "summary": "", "classId": 6});
        let url = format!("{}/files/{name}", env.server.uri());
        let mut file = cf_file(id, id, name, Some(url), data);
        file["dependencies"] = deps;
        let page = json!({"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1});
        for (path_, body) in [
            (format!("/cf/v1/mods/{id}"), json!({ "data": project })),
            (
                format!("/cf/v1/mods/{id}/files"),
                json!({"data": [file], "pagination": page}),
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(path_))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&env.server)
                .await;
        }
        mount_file(&env.server, name, data).await;
    }
    let install = |id| {
        env.content
            .install(&inst.id, Source::CurseForge, id, None, None)
    };
    install("1").await.unwrap();
    let warnings = install("2").await.unwrap().warnings;
    assert!(
        warnings.len() == 1
            && warnings[0].contains("lib.jar")
            && warnings[0].contains("content remove")
            && !warnings[0].contains("content updates"),
        "{warnings:?}"
    );
}
