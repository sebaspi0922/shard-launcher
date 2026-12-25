//! After "Change version", "Update" offers the release for the new Minecraft, although it came
//! out before the installed build, which is for another Minecraft.

use super::*;

/// `A` for the Minecraft `game`.
fn build(env: &Env, id: &str, game: &str, channel: &str, date: &str) -> Value {
    let file = format!("{id}.jar");
    let mut v = Ver::new(id, "A", &file, id.as_bytes());
    (v.number, v.date, v.game) = (id, date, game);
    let mut j = v.json(&env.server);
    j["version_type"] = json!(channel);
    j
}

/// Back to an older Minecraft: its last release came out before the installed build, and its
/// newest build is a beta.
#[tokio::test]
async fn the_release_for_an_older_minecraft_is_offered() {
    let env = env().await;
    let installed = build(&env, "v5", "1.21.4", "release", "2024-12-10T00:00:00Z");
    let beta = build(&env, "v6", "1.21.1", "beta", "2024-12-20T00:00:00Z");
    let release = build(&env, "v2", "1.21.1", "release", "2024-08-01T00:00:00Z");
    let inst = instance(&env, "1.21.4", LoaderKind::Fabric).await;
    mount_project(&env.server, "A", "mod").await;
    Mock::given(method("GET"))
        .and(path("/v2/version/v5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&installed))
        .mount(&env.server)
        .await;
    for id in ["v5", "v2"] {
        mount_file(&env.server, &format!("{id}.jar"), id.as_bytes()).await;
    }
    env.content
        .install(&inst.id, Source::Modrinth, "A", Some("v5"), None)
        .await
        .unwrap();

    env.core
        .update_instance(&inst.id, |i| i.game.mc = "1.21.1".into())
        .await
        .unwrap();
    // The newest first, as Modrinth gives them.
    mount_versions(&env.server, "A", vec![beta.clone(), release]).await;
    for (route, answer) in [
        ("/v2/version_files", installed),
        ("/v2/version_files/update", beta),
    ] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ sha1_hex(b"v5"): answer })),
            )
            .mount(&env.server)
            .await;
    }
    env.content
        .apply_updates(&inst.id, false, &mut None)
        .await
        .unwrap();
    let mods: Vec<_> = std::fs::read_dir(game_dir(&env, &inst).join("mods"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(mods, ["v2.jar"]);
}
