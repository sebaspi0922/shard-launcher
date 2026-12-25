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
    mount_jars(env, old, [&lib_jar(old), &lib_jar(RIGHT)]).await
}

/// `mount` with the jars of the old version and the right one.
async fn mount_jars(env: &Env, old: Lib, [old_jar, right_jar]: [&[u8]; 2]) -> Value {
    mount_project(&env.server, "LIB", "mod").await;
    let mut versions = Vec::new();
    for (lib, jar) in [(RIGHT, right_jar), (old, old_jar)] {
        let (id, file, game, loader, number) = lib;
        let mut v = Ver::new(id, "LIB", file, jar);
        (v.game, v.loader, v.number) = (game, loader, number);
        let v = v.json(&env.server);
        mount_version(env, id, &v).await;
        mount_file(&env.server, file, jar).await;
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

/// How LIB is updated: alone, choosing its version, or with everything else.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    One,
    Version,
    All,
    AllInWindow,
}
use How::*;

/// (id, its jar, the jar of its new version if it has one; an empty one cannot be downloaded).
type Other<'a> = (&'a str, &'a [u8], Option<&'a [u8]>);

/// LIB 0.92.2, which has 0.116.0, installed with `mods`. Updates it and returns the warnings, if
/// they can be seen, and the count of the window.
async fn update_lib(how: How, mods: &[Other<'_>]) -> (Vec<String>, usize) {
    update_lib_jars(how, [&lib_jar(OLDER), &lib_jar(RIGHT)], mods).await
}

/// `update_lib` with the jars of 0.92.2 and 0.116.0.
async fn update_lib_jars(
    how: How,
    [old, new]: [&[u8]; 2],
    mods: &[Other<'_>],
) -> (Vec<String>, usize) {
    let env = env().await;
    mount_jars(&env, OLDER, [old, new]).await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let mut lib = Ver::new(RIGHT.0, "LIB", RIGHT.1, new);
    lib.number = RIGHT.4;
    let mut latest = serde_json::Map::new();
    latest.insert(sha1_hex(old), lib.json(&env.server));
    let mut files = vec![format!("mod/{}", OLDER.1)];
    let mut install = vec![("LIB".to_owned(), OLDER.0.to_owned())];
    for (id, old, new) in mods {
        let project = id.to_uppercase();
        mount_project(&env.server, &project, "mod").await;
        for (number, jar) in [("1", Some(*old)), ("2", *new)] {
            let Some(jar) = jar else { continue };
            let (version, file) = (format!("{id}-{number}"), format!("{id}-{number}.jar"));
            let mut v = Ver::new(&version, &project, &file, jar);
            v.number = number;
            v.deps = vec![("LIB", "required")];
            let v = v.json(&env.server);
            mount_version(&env, &version, &v).await;
            if !jar.is_empty() {
                mount_file(&env.server, &file, jar).await;
            }
            latest.insert(sha1_hex(old), v);
        }
        files.push(format!("mod/{id}-1.jar"));
        install.push((project, format!("{id}-1")));
    }
    files.sort();
    mount_updates(&env, latest.into()).await;
    for (project, version) in &install {
        env.content
            .install(&inst.id, Source::Modrinth, project, Some(version), None)
            .await
            .unwrap();
    }
    let (content, id) = (&env.content, &inst.id);
    let mut warnings = Vec::new();
    let done = match how {
        One => vec![content.update(id, OLDER.1).await.unwrap().unwrap()],
        Version => vec![(content.change_version(id, OLDER.1, RIGHT.0).await.unwrap()).0],
        All => {
            let report = content.apply_updates(id, false, &mut None).await.unwrap();
            warnings = report.warnings;
            report.applied
        }
        AllInWindow => {
            let done = content.update_files(id, &files).await.unwrap();
            done.into_iter().filter_map(|d| d.ok().flatten()).collect()
        }
    };
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join(RIGHT.1).is_file() && !mods.join(OLDER.1).exists());
    (warnings, done.iter().map(|d| d.missing_dependencies).sum())
}

/// Sodium goes past what Iris accepts, and Iris has nothing newer: the game would not open.
#[tokio::test]
async fn updating_a_library_says_which_mods_no_longer_accept_it() {
    for (rules, said) in [
        (json!({"depends": {"lib": "<0.110.0"}}), 1),
        (json!({"depends": {"lib": "<0.200.0"}}), 0),
        (json!({"breaks": {"lib": ">=0.110.0"}}), 1),
        (json!({"conflicts": {"lib": ">=0.110.0"}}), 0),
        // It was already wrong: it is not because of the update.
        (json!({"depends": {"lib": ">=0.120.0"}}), 0),
        (json!({"depends": {"lib": "<0.90.0"}}), 0),
        (json!({"breaks": {"lib": ">=0.90.0"}}), 0),
    ] {
        let b = fabric_mod("b", "1.0.0", rules.clone());
        for how in [One, Version, All, AllInWindow] {
            let (warnings, missing) = update_lib(how, &[("b", &b, None)]).await;
            assert_eq!(missing, said, "{how:?} {rules}");
            if how == All {
                assert_eq!(warnings.len(), said, "{rules}: {warnings:?}");
                let named = |w: &String| w.contains("'b'") && w.contains("0.116.0");
                assert!(warnings.iter().all(named), "{warnings:?}");
            }
        }
    }
    let (_, missing) = update_lib(One, &[("b", b"not a jar", None)]).await;
    assert_eq!(missing, 0, "what cannot be read says nothing");
}

/// B is updated before LIB and Z after it.
#[tokio::test]
async fn updating_everything_judges_the_other_mods_by_their_new_version() {
    let jar = |id, version, lib| fabric_mod(id, version, json!({"depends": {"lib": lib}}));
    let (b, z) = (jar("b", "1.0.0", "<0.110.0"), jar("z", "1.0.0", "<0.110.0"));
    let fits = (jar("b", "2.0.0", ">=0.110.0"), jar("z", "2.0.0", "*"));
    let not = (jar("b", "2.0.0", "<0.111.0"), jar("z", "2.0.0", "<0.111.0"));
    for (new_b, new_z, said) in [
        (Some(&fits.0[..]), Some(&fits.1[..]), 0),
        (Some(&not.0), Some(&not.1), 2),
        (Some(&fits.0), Some(&not.1), 1),
        (Some(&not.0), Some(&fits.1), 1),
        (None, None, 2),
    ] {
        for how in [All, AllInWindow] {
            let mods = [("b", &b[..], new_b), ("z", &z[..], new_z)];
            let (warnings, missing) = update_lib(how, &mods).await;
            if how == All {
                assert_eq!(warnings.len(), said, "once for each mod: {warnings:?}");
            }
            assert_eq!(missing, said.min(1), "LIB is one dependency");
        }
    }
    // Its update fails: the old one is still there.
    let mods = [("z", &z[..], Some(&b""[..]))];
    assert_eq!(update_lib(AllInWindow, &mods).await.1, 1);
}

/// The other way round: it is the new version that does not accept a mod that was there.
#[tokio::test]
async fn updating_says_which_mods_the_new_version_does_not_accept() {
    let b = fabric_mod("b", "1.0.0", json!({}));
    let picky = fabric_mod("b", "1.0.0", json!({"depends": {"lib": "<0.110.0"}}));
    let no_extra = fabric_mod("b", "1.0.0", json!({"breaks": {"extra": "*"}}));
    let lib = |version, rules: &Value| fabric_mod("lib", version, rules.clone());
    let (none, extra) = (json!({}), json!({"provides": ["extra"]}));
    for (old, new, b, said) in [
        (&none, json!({"breaks": {"b": "<2"}}), &b, 1),
        (&none, json!({"depends": {"b": ">=2"}}), &b, 1),
        (&none, json!({"breaks": {"b": ">=2"}}), &b, 0),
        // It was already wrong.
        (
            &json!({"breaks": {"b": "*"}}),
            json!({"breaks": {"b": "<2"}}),
            &b,
            0,
        ),
        // Neither accepts the other.
        (&none, json!({"breaks": {"b": "<2"}}), &picky, 2),
        // B does not work with something that nobody had.
        (&none, extra.clone(), &no_extra, 1),
        (&extra, extra.clone(), &no_extra, 0),
    ] {
        let jars = [lib(OLDER.4, old), lib(RIGHT.4, &new)];
        for how in [One, Version, All, AllInWindow] {
            let jars = [&jars[0][..], &jars[1][..]];
            let (warnings, missing) = update_lib_jars(how, jars, &[("b", b, None)]).await;
            assert_eq!(missing, said, "{how:?} {new}");
            if how == All {
                assert_eq!(warnings.len(), said, "{new}: {warnings:?}");
            }
        }
    }
}

/// AA carries an older copy of LIB, and its file goes before in the list: B used the real one.
#[tokio::test]
async fn updating_a_library_that_another_jar_also_has_says_which_mods_no_longer_accept_it() {
    let aa = fabric_mod("aa", "1.0.0", json!({"provides": ["lib"]}));
    let b = fabric_mod("b", "1.0.0", json!({"depends": {"lib": "~0.92.0"}}));
    for how in [One, Version, All, AllInWindow] {
        let (warnings, missing) = update_lib(how, &[("aa", &aa, None), ("b", &b, None)]).await;
        assert_eq!(missing, 1, "{how:?}");
        assert_eq!(warnings.len(), usize::from(how == All), "{warnings:?}");
    }
}

/// The new version of LIB no longer has something that another mod needs.
#[tokio::test]
async fn updating_a_library_says_which_mods_miss_what_it_no_longer_has() {
    let b = fabric_mod("b", "1.0.0", json!({"depends": {"extra": "*"}}));
    let old = fabric_mod("lib", OLDER.4, json!({"provides": ["extra"]}));
    for (old, said) in [
        (old, 1),
        // It was already missing.
        (lib_jar(OLDER), 0),
    ] {
        for how in [One, Version, All, AllInWindow] {
            let jars = [&old[..], &lib_jar(RIGHT)];
            let (warnings, missing) = update_lib_jars(how, jars, &[("b", &b, None)]).await;
            assert_eq!(missing, said, "{how:?}");
            if how == All {
                assert_eq!(warnings.len(), said, "{warnings:?}");
                assert!(warnings.iter().all(|w| w.contains("'extra'")));
            }
        }
    }
}

/// A 1.0.0 carries LIB inside and A 2.0.0 needs it apart: what the site says of LIB is enough, and
/// if the site says nothing, the Doctor does.
#[tokio::test]
async fn updating_a_mod_that_no_longer_carries_its_library_says_it_once() {
    for (listed, game, said) in [
        (true, "1.21.1", "is disabled"),
        (true, "1.20.1", "has no version"),
        (false, "1.20.1", "is not installed"),
    ] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        let lib = lib_jar(RIGHT);
        let mut v = Ver::new("lib-1", "LIB", "lib-1.jar", &lib);
        v.game = game;
        mount_project(&env.server, "LIB", "mod").await;
        mount_versions(&env.server, "LIB", vec![v.json(&env.server)]).await;
        mount_file(&env.server, "lib-1.jar", &lib).await;
        let old = fabric_mod("a", "1.0.0", json!({"provides": ["lib"]}));
        mount_mod(&env, "a", "1.0.0", &old).await;
        let new = fabric_mod("a", "2.0.0", json!({"depends": {"lib": "*"}}));
        let mut a = Ver::new("a-2", "A", "a-2.jar", &new);
        a.number = "2.0.0";
        if listed {
            a.deps = vec![("LIB", "required")];
        }
        mount_file(&env.server, "a-2.jar", &new).await;
        mount_updates(&env, json!({ sha1_hex(&old): a.json(&env.server) })).await;
        let (content, id) = (&env.content, &inst.id);
        let install = |project| content.install(id, Source::Modrinth, project, None, None);
        install("A").await.unwrap();
        if game == "1.21.1" {
            install("LIB").await.unwrap();
            content.set_enabled(id, "lib-1.jar", false).await.unwrap();
        }
        let report = content.apply_updates(id, false, &mut None).await.unwrap();
        let warnings = report.warnings;
        assert!(
            warnings.len() == 1 && warnings[0].contains(said),
            "{said}: {warnings:?}"
        );
        assert_eq!(report.applied[0].missing_dependencies, 1, "{said}");
    }
}

/// Mounts a project with a single version, `id`-1, whose jar is `jar`.
async fn mount_mod(env: &Env, id: &str, number: &str, jar: &[u8]) {
    let (project, file) = (id.to_uppercase(), format!("{id}-1.jar"));
    let version = format!("{id}-1");
    let mut v = Ver::new(&version, &project, &file, jar);
    v.number = number;
    mount_project(&env.server, &project, "mod").await;
    mount_versions(&env.server, &project, vec![v.json(&env.server)]).await;
    mount_file(&env.server, &file, jar).await;
}

/// Iris from Explore, where the Sodium that is there says that it does not work with it, or the
/// other way round.
#[tokio::test]
async fn installing_says_which_mods_do_not_go_with_the_new_one() {
    let none = json!({});
    for (old, new, said) in [
        (json!({"breaks": {"new": "<=1.12.0"}}), none.clone(), 1),
        (none.clone(), json!({"breaks": {"old": "<=0.9.4"}}), 1),
        // The site does not say that it needs it.
        (none.clone(), json!({"depends": {"old": ">=1.0.0"}}), 1),
        // Another version: they go together.
        (json!({"breaks": {"new": "<=1.0.0"}}), none.clone(), 0),
        (json!({"conflicts": {"new": "<=1.12.0"}}), none.clone(), 0),
    ] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        for (id, number, rules, said) in [
            ("old", "0.9.4", &old, 0),
            ("new", "1.11.7", &new, said),
            // It is not because of this one.
            ("other", "1.0.0", &none, 0),
        ] {
            mount_mod(&env, id, number, &fabric_mod(id, number, rules.clone())).await;
            let project = id.to_uppercase();
            let out = env
                .content
                .install(&inst.id, Source::Modrinth, &project, None, None)
                .await
                .unwrap();
            assert_eq!(out.installed.len(), 1);
            assert_eq!(
                (out.warnings.len(), out.missing_dependencies),
                (said, said),
                "{id}, {old} {new}: {:?}",
                out.warnings
            );
        }
    }
}

/// The new version of A needs LIB, which B says that it does not work with.
#[tokio::test]
async fn updating_says_which_mods_do_not_go_with_a_library_that_it_brings() {
    for (breaks, said) in [(">=0.110.0", 1), ("<0.110.0", 0)] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        let a = mount(&env, OLD_MC).await;
        let b = fabric_mod("b", "1.0.0", json!({"breaks": {"lib": breaks}}));
        mount_mod(&env, "b", "1.0.0", &b).await;
        mount_version(
            &env,
            "a-1",
            &Ver::new("a-1", "A", "a-1.jar", b"old a").json(&env.server),
        )
        .await;
        mount_file(&env.server, "a-1.jar", b"old a").await;
        mount_updates(&env, json!({ sha1_hex(b"old a"): a })).await;
        for (project, version) in [("B", None), ("A", Some("a-1"))] {
            env.content
                .install(&inst.id, Source::Modrinth, project, version, None)
                .await
                .unwrap();
        }
        let done = env.content.update(&inst.id, "a-1.jar").await.unwrap();
        assert_eq!(done.unwrap().missing_dependencies, said, "{breaks}");
    }
}
