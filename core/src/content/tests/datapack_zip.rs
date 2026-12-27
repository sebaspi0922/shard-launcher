//! Versions that are both a mod and a datapack: Modrinth gives the `.jar` as their primary file and
//! the datapack's `.zip` as another one, or no `.zip` at all. The game ignores a `.jar` in a world.

use super::*;

/// A version of `H` for datapacks and mod loaders: its `.jar` first and, with `zip`, its datapack.
fn version(env: &Env, id: &str, date: &str, zip: bool) -> Value {
    let name = |ext: &str| format!("{id}.{ext}");
    let file = |name: String, primary: bool| {
        json!({
            "hashes": {"sha1": sha1_hex(name.as_bytes())},
            "url": format!("{}/files/{name}", env.server.uri()),
            "filename": name,
            "primary": primary,
            "size": name.len(),
        })
    };
    let jar = name("jar");
    let mut v = Ver::new(id, "H", &jar, jar.as_bytes()).json(&env.server);
    v["date_published"] = json!(date);
    v["loaders"] = json!(["datapack", "fabric", "forge"]);
    v["files"] = json!([file(jar, true)]);
    if zip {
        let files = v["files"].as_array_mut().unwrap();
        files.push(file(name("zip"), false));
    }
    v
}

const OLD: &str = "2024-01-01T00:00:00Z";
const MID: &str = "2024-02-01T00:00:00Z";
const NEW: &str = "2024-03-01T00:00:00Z";

/// An instance with a world, and `H` with those versions: (id, date, does it have a `.zip`?).
async fn setup(versions: &[(&str, &str, bool)]) -> (Env, Instance) {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    std::fs::create_dir_all(game_dir(&env, &inst).join("saves/World")).unwrap();
    Mock::given(method("GET"))
        .and(path("/v2/project/H"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "H", "slug": "h", "title": "Ruins", "description": "d",
            "project_type": "mod", "loaders": ["datapack", "fabric", "forge"],
        })))
        .mount(&env.server)
        .await;
    let mut all = Vec::new();
    for (id, date, zip) in versions {
        let v = version(&env, id, date, *zip);
        Mock::given(method("GET"))
            .and(path(format!("/v2/version/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(&v))
            .mount(&env.server)
            .await;
        for ext in ["jar", "zip"] {
            let name = format!("{id}.{ext}");
            mount_file(&env.server, &name, name.as_bytes()).await;
        }
        all.push(v);
    }
    mount_versions(&env.server, "H", all).await;
    (env, inst)
}

/// What Modrinth answers for the installed `h1.zip`: which version it is and the `latest` one.
async fn mount_latest(env: &Env, latest: Value) {
    let hash = sha1_hex(b"h1.zip");
    for (route, v) in [
        ("/v2/version_files", version(env, "h1", OLD, true)),
        ("/v2/version_files/update", latest),
    ] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ hash.as_str(): v })))
            .mount(&env.server)
            .await;
    }
}

async fn install(
    env: &Env,
    inst: &Instance,
    version: Option<&str>,
    world: Option<&str>,
    dry_run: bool,
) -> Result<Vec<String>> {
    env.content
        .install_many(&inst.id, Source::Modrinth, &["H"], version, world, dry_run)
        .await
        .map(|o| o.installed.into_iter().map(|i| i.file).collect())
}

/// The files in the world's `datapacks/`.
fn packs(env: &Env, inst: &Instance) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(game_dir(env, inst).join("saves/World/datapacks")) else {
        return Vec::new();
    };
    let mut names: Vec<_> = dir
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn the_zip_of_the_version_goes_to_the_world() {
    for asked in [None, Some("h1")] {
        let (env, inst) = setup(&[("h1", OLD, true)]).await;
        let planned = install(&env, &inst, asked, Some("World"), true).await;
        assert_eq!(planned.unwrap(), ["World/h1.zip"], "{asked:?}");
        install(&env, &inst, asked, Some("World"), false)
            .await
            .unwrap();
        assert_eq!(packs(&env, &inst), ["h1.zip"], "{asked:?}");
        let list = env.content.list(&inst.id).await.unwrap();
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].file, "World/h1.zip");
    }
}

#[tokio::test]
async fn without_a_world_the_mod_is_still_the_jar() {
    let (env, inst) = setup(&[("h1", OLD, true)]).await;
    let files = install(&env, &inst, None, None, false).await.unwrap();
    assert_eq!(files, ["h1.jar"]);
}

#[tokio::test]
async fn a_version_without_a_zip_is_not_a_datapack() {
    let (env, inst) = setup(&[("h2", NEW, false), ("h1", OLD, true)]).await;
    // Asked for by its id, nothing else is installed in its place.
    let err = install(&env, &inst, Some("h2"), Some("World"), false).await;
    let err = err.unwrap_err().to_string();
    assert!(err.contains(".zip"), "{err}");
    assert!(packs(&env, &inst).is_empty());
    let files = install(&env, &inst, None, Some("World"), false).await;
    assert_eq!(files.unwrap(), ["World/h1.zip"]);
}

#[tokio::test]
async fn a_project_without_any_zip_says_so_and_installs_nothing() {
    let (env, inst) = setup(&[("h1", OLD, false)]).await;
    let err = install(&env, &inst, None, Some("World"), false).await;
    let err = err.unwrap_err().to_string();
    assert!(err.contains(".zip"), "{err}");
    assert!(packs(&env, &inst).is_empty());
}

/// The version that a datapack needs may have no `.zip`: another one of its project does.
#[tokio::test]
async fn a_datapack_that_needs_another_gets_its_zip() {
    let (env, inst) = setup(&[("h2", NEW, false), ("h1", OLD, true)]).await;
    mount_project(&env.server, "D", "datapack").await;
    let mut v = Ver::new("d1", "D", "d.zip", b"d");
    v.loader = "datapack";
    let mut v = v.json(&env.server);
    v["dependencies"] =
        json!([{"project_id": "H", "version_id": "h2", "dependency_type": "required"}]);
    mount_versions(&env.server, "D", vec![v]).await;
    mount_file(&env.server, "d.zip", b"d").await;
    env.content
        .install(&inst.id, Source::Modrinth, "D", None, Some("World"))
        .await
        .unwrap();
    assert_eq!(packs(&env, &inst), ["d.zip", "h1.zip"]);
}

/// Updates an installed `h1.zip` when the newest version is `h3`; what is left in the world.
async fn updated(versions: &[(&str, &str, bool)]) -> Vec<String> {
    let (env, inst) = setup(versions).await;
    install(&env, &inst, Some("h1"), Some("World"), false)
        .await
        .unwrap();
    let (_, date, zip) = versions[0];
    mount_latest(&env, version(&env, "h3", date, zip)).await;
    let offered = env.content.check_updates(&inst.id).await.unwrap();
    let done = env.content.update(&inst.id, "World/h1.zip").await.unwrap();
    assert_eq!(offered.len(), usize::from(done.is_some()), "{offered:?}");
    // With nothing to update there is no copy of the instance.
    let backups = env.core.list_backups(&inst.id).await.unwrap();
    assert_eq!(backups.len(), offered.len());
    packs(&env, &inst)
}

#[tokio::test]
async fn an_update_takes_the_zip() {
    let left = updated(&[("h3", NEW, true), ("h1", OLD, true)]).await;
    assert_eq!(left, ["h3.zip"]);
}

#[tokio::test]
async fn an_update_skips_the_versions_without_a_zip() {
    let left = updated(&[("h3", NEW, false), ("h2", MID, true), ("h1", OLD, true)]).await;
    assert_eq!(left, ["h2.zip"]);
    // Nor does it go back to an older one.
    let left = updated(&[
        ("h3", NEW, false),
        ("h1", OLD, true),
        ("h0", "2023-01-01T00:00:00Z", true),
    ])
    .await;
    assert_eq!(left, ["h1.zip"]);
}

#[tokio::test]
async fn changing_the_version_takes_the_zip_or_leaves_what_was() {
    let (env, inst) = setup(&[("h3", NEW, false), ("h2", MID, true), ("h1", OLD, true)]).await;
    install(&env, &inst, Some("h1"), Some("World"), false)
        .await
        .unwrap();
    let change = |file, version| env.content.change_version(&inst.id, file, version);
    let err = change("World/h1.zip", "h3").await.unwrap_err().to_string();
    assert!(err.contains(".zip"), "{err}");
    assert_eq!(packs(&env, &inst), ["h1.zip"]);
    assert!(env.core.list_backups(&inst.id).await.unwrap().is_empty());
    change("World/h1.zip", "h2").await.unwrap();
    assert_eq!(packs(&env, &inst), ["h2.zip"]);
}
