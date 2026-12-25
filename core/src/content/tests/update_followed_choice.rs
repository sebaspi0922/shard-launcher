//! An update changes the name of almost every pack: the game's settings, which choose the
//! shader and the resource packs by file name, follow it to the new one.

use super::*;

const IRIS: &str = "config/iris.properties";
const OCULUS: &str = "config/oculus.properties";
const OPTIFINE: &str = "optionsshaders.txt";

/// Installs `old`, leaves the game's settings as in `settings`, updates it to `new` and
/// returns the game folder.
async fn update_pack(
    env: &Env,
    ptype: &str,
    [old, new]: [&str; 2],
    settings: &[(&str, &str)],
) -> PathBuf {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    let loader = if ptype == "shader" {
        "iris"
    } else {
        "minecraft"
    };
    mount_project(&env.server, "S", ptype).await;
    let mut v1 = Ver::new("v1", "S", old, b"uno");
    v1.loader = loader;
    mount_versions(&env.server, "S", vec![v1.json(&env.server)]).await;
    mount_file(&env.server, old, b"uno").await;
    env.content
        .install(&inst.id, Source::Modrinth, "S", None, None)
        .await
        .unwrap();
    let mut v2 = Ver::new("v2", "S", new, b"dos");
    v2.loader = loader;
    v2.number = "2.0.0";
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"uno"): v2.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, new, b"dos").await;
    let game = game_dir(env, &inst);
    std::fs::create_dir_all(game.join("config")).unwrap();
    for (rel, text) in settings {
        std::fs::write(game.join(rel), text).unwrap();
    }
    let done = env.content.update(&inst.id, old).await.unwrap();
    assert_eq!(done.unwrap().file, new);
    game
}

fn read(game: &std::path::Path, rel: &str) -> String {
    std::fs::read_to_string(game.join(rel)).unwrap()
}

#[tokio::test]
async fn updating_the_chosen_shader_keeps_it_chosen() {
    let env = env().await;
    let game = update_pack(
        &env,
        "shader",
        ["s-1.zip", "s-2.zip"],
        &[
            (IRIS, "enableShaders=true\r\nshaderPack=s-1.zip\r\n"),
            (OCULUS, "shaderPack=s-1.zip\n"),
            (OPTIFINE, "shaderPack=s-1.zip\nantialiasingLevel=0\n"),
        ],
    )
    .await;
    assert!(!game.join("shaderpacks/s-1.zip").exists());
    assert_eq!(
        read(&game, IRIS),
        "enableShaders=true\r\nshaderPack=s-2.zip\r\n"
    );
    assert_eq!(read(&game, OCULUS), "shaderPack=s-2.zip\n");
    assert_eq!(
        read(&game, OPTIFINE),
        "shaderPack=s-2.zip\nantialiasingLevel=0\n"
    );
}

#[tokio::test]
async fn updating_a_shader_that_is_not_the_chosen_one_changes_no_settings() {
    let env = env().await;
    let iris = "shaderPack=other-s-1.zip\n";
    let game = update_pack(&env, "shader", ["s-1.zip", "s-2.zip"], &[(IRIS, iris)]).await;
    assert_eq!(read(&game, IRIS), iris);
    assert!(!game.join(OPTIFINE).exists());
}

#[tokio::test]
async fn updating_an_enabled_resource_pack_keeps_it_enabled_and_in_its_place() {
    let env = env().await;
    let game = update_pack(
        &env,
        "resourcepack",
        ["s-1.zip", "s-2.zip"],
        &[(
            "options.txt",
            "fov:0.0\nresourcePacks:[\"vanilla\",\"file/s-1.zip\",\"file/top.zip\"]\nincompatibleResourcePacks:[\"file/s-1.zip\"]\nlang:es_es\n",
        )],
    )
    .await;
    assert!(!game.join("resourcepacks/s-1.zip").exists());
    assert_eq!(
        read(&game, "options.txt"),
        "fov:0.0\nresourcePacks:[\"vanilla\",\"file/s-2.zip\",\"file/top.zip\"]\nincompatibleResourcePacks:[\"file/s-2.zip\"]\nlang:es_es\n"
    );
}

/// Up to 1.12 the game writes the packs without `file/`.
#[tokio::test]
async fn an_old_games_resource_pack_is_followed_too() {
    let env = env().await;
    let game = update_pack(
        &env,
        "resourcepack",
        ["s-1.zip", "s-2.zip"],
        &[("options.txt", "resourcePacks:[\"s-1.zip\"]\n")],
    )
    .await;
    assert_eq!(read(&game, "options.txt"), "resourcePacks:[\"s-2.zip\"]\n");
}
