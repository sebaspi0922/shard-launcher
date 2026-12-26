//! Shard is closed while an install downloads: no mod may be left in `mods/` without the ones it
//! needs, because the game would not open.

use super::*;

/// Project whose version requires `deps`, with its file.
async fn mount_needing(env: &Env, id: &str, file: &str, deps: &[&str]) {
    mount_project(&env.server, id, "mod").await;
    let vid = format!("v-{id}");
    let mut v = Ver::new(&vid, id, file, id.as_bytes());
    v.deps = deps.iter().map(|d| (*d, "required")).collect();
    mount_versions(&env.server, id, vec![v.json(&env.server)]).await;
    mount_file(&env.server, file, id.as_bytes()).await;
}

/// The file of `CORE` never finishes.
async fn mount_slow_core(env: &Env) {
    Mock::given(method("GET"))
        .and(path("/files/core.jar"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
        .mount(&env.server)
        .await;
    mount_needing(env, "CORE", "core.jar", &[]).await;
}

/// Drops `work`, as closing Shard does, while it downloads `CORE`. Returns the jars in `mods/`.
async fn cut_at_core<T>(env: &Env, inst: &Instance, work: impl Future<Output = T>) -> Vec<String> {
    let downloading = async {
        loop {
            let asked = env.server.received_requests().await.unwrap();
            if asked.iter().any(|r| r.url.path() == "/files/core.jar") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Time for any other file to arrive.
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    tokio::select! {
        _ = work => panic!("CORE is still downloading"),
        () = downloading => {}
    }
    let Ok(mods) = std::fs::read_dir(game_dir(env, inst).join("mods")) else {
        return Vec::new();
    };
    mods.map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".jar"))
        .collect()
}

/// `Y` needs `LIB` and `CORE`, and `LIB` needs `CORE` too.
#[tokio::test]
async fn an_install_cut_halfway_leaves_no_mod_without_its_dependency() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_slow_core(&env).await;
    mount_needing(&env, "LIB", "lib.jar", &["CORE"]).await;
    mount_needing(&env, "Y", "y.jar", &["LIB", "CORE"]).await;
    let install = env
        .content
        .install(&inst.id, Source::Modrinth, "Y", None, None);
    let left = cut_at_core(&env, &inst, install).await;
    assert!(left.is_empty(), "without CORE, which they need: {left:?}");
}

/// Both were requested, so neither is there as a dependency.
#[tokio::test]
async fn a_requested_mod_that_another_requested_one_needs_goes_first() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_slow_core(&env).await;
    mount_needing(&env, "Y", "y.jar", &["CORE"]).await;
    let (content, both) = (&env.content, ["Y", "CORE"]);
    let install = content.install_many(&inst.id, Source::Modrinth, &both, None, None, false);
    let left = cut_at_core(&env, &inst, install).await;
    assert!(left.is_empty(), "without CORE, which it needs: {left:?}");
}

/// The new version of `Y` needs `LIB`, which needs `CORE`.
#[tokio::test]
async fn an_update_cut_halfway_leaves_no_new_dependency_without_its_own() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_needing(&env, "Y", "y.jar", &[]).await;
    env.content
        .install(&inst.id, Source::Modrinth, "Y", None, None)
        .await
        .unwrap();
    mount_slow_core(&env).await;
    mount_needing(&env, "LIB", "lib.jar", &["CORE"]).await;
    let mut new = Ver::new("v2", "Y", "y-2.jar", b"new");
    new.deps = vec![("LIB", "required")];
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"Y"): new.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "y-2.jar", b"new").await;
    let left = cut_at_core(&env, &inst, env.content.update(&inst.id, "y.jar")).await;
    assert_eq!(left, ["y.jar"], "LIB needs CORE");
}

/// `A` and `B` need each other, but `CORE` does not need them.
#[tokio::test]
async fn two_mods_that_need_each_other_go_after_what_they_need() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_slow_core(&env).await;
    mount_needing(&env, "A", "a.jar", &["B", "CORE"]).await;
    mount_needing(&env, "B", "b.jar", &["A"]).await;
    mount_needing(&env, "Y", "y.jar", &["CORE", "A"]).await;
    let install = env
        .content
        .install(&inst.id, Source::Modrinth, "Y", None, None);
    let left = cut_at_core(&env, &inst, install).await;
    assert!(left.is_empty(), "without CORE, which A needs: {left:?}");
}

/// Two mods that need each other are installed too, and the progress counts all the files together.
#[tokio::test]
async fn the_progress_counts_the_mod_and_its_dependencies_together() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_needing(&env, "Y", "y.jar", &["LIB"]).await;
    mount_needing(&env, "LIB", "lib.jar", &["CORE"]).await;
    mount_needing(&env, "CORE", "core.jar", &["LIB"]).await;
    let mut events = env.core.subscribe();
    env.content
        .install(&inst.id, Source::Modrinth, "Y", None, None)
        .await
        .unwrap();
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let Event::Progress { done, total, .. } = event {
            seen.push((done, total));
        }
    }
    assert_eq!(seen, [(1, 3), (2, 3), (3, 3)]);
}
