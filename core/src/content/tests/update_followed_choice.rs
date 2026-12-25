//! An update changes the name of almost every pack: the game's settings, which choose the
//! shader and the resource packs by file name, follow it to the new one.

use super::*;

const IRIS: &str = "config/iris.properties";
const OCULUS: &str = "config/oculus.properties";
const OPTIFINE: &str = "optionsshaders.txt";

/// Installs `old`, which can be updated to `new`, and leaves the game's settings as in `settings`.
async fn old_pack(
    env: &Env,
    ptype: &str,
    [old, new]: [&str; 2],
    settings: &[(&str, &str)],
) -> Instance {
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
    inst
}

/// `old_pack`, updated. Returns the game folder.
async fn update_pack(
    env: &Env,
    ptype: &str,
    [old, new]: [&str; 2],
    settings: &[(&str, &str)],
) -> PathBuf {
    let inst = old_pack(env, ptype, [old, new], settings).await;
    let done = env.content.update(&inst.id, old).await.unwrap();
    assert_eq!(done.unwrap().file, new);
    game_dir(env, &inst)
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

/// Iris, Oculus and OptiFine keep what the person tuned in a shader in `<its file>.txt`. Also of
/// one that is off, or that is not the chosen one.
#[tokio::test]
async fn updating_a_shader_keeps_the_options_that_were_tuned() {
    let tuned = "SHADOW_QUALITY=3\nWATER_STYLE=1\n";
    for (chosen, on) in [("s-1.zip", true), ("other.zip", true), ("s-1.zip", false)] {
        let env = env().await;
        let iris = format!("shaderPack={chosen}\n");
        let settings = [(IRIS, &iris[..]), ("shaderpacks/s-1.zip.txt", tuned)];
        let inst = old_pack(&env, "shader", ["s-1.zip", "s-2.zip"], &settings).await;
        if !on {
            let off = env.content.set_enabled(&inst.id, "s-1.zip", false).await;
            off.unwrap();
        }
        env.content.update(&inst.id, "s-1.zip").await.unwrap();
        let packs = game_dir(&env, &inst).join("shaderpacks");
        assert_eq!(packs.join("s-2.zip").exists(), on);
        let options = std::fs::read_to_string(packs.join("s-2.zip.txt")).ok();
        assert_eq!(options.as_deref(), Some(tuned), "{chosen} {on}");
        assert!(!packs.join("s-1.zip.txt").exists());
    }
}

#[tokio::test]
async fn updating_a_shader_does_not_replace_the_options_of_the_new_name() {
    let env = env().await;
    let (old, own) = ("SHADOW_QUALITY=3\n", "SHADOW_QUALITY=1\n");
    let settings = [
        ("shaderpacks/s-1.zip.txt", old),
        ("shaderpacks/s-2.zip.txt", own),
    ];
    let game = update_pack(&env, "shader", ["s-1.zip", "s-2.zip"], &settings).await;
    assert_eq!(read(&game, "shaderpacks/s-2.zip.txt"), own);
    assert_eq!(read(&game, "shaderpacks/s-1.zip.txt"), old);
}

/// The new name fits on the disk, but not with `.txt` after it.
#[tokio::test]
async fn a_shader_is_updated_even_if_its_options_cannot_follow_it() {
    let env = env().await;
    let new = format!("{}.zip", "s".repeat(249));
    let settings = [
        (IRIS, "shaderPack=s-1.zip\n"),
        ("shaderpacks/s-1.zip.txt", "SHADOW_QUALITY=3\n"),
    ];
    let inst = old_pack(&env, "shader", ["s-1.zip", &new], &settings).await;
    let done = env.content.apply_updates(&inst.id, false, &mut None).await;
    let done = done.unwrap();
    assert_eq!(done.applied[0].file, new);
    assert!(
        done.warnings.len() == 1 && done.warnings[0].contains("s-1.zip.txt"),
        "{:?}",
        done.warnings
    );
    let game = game_dir(&env, &inst);
    assert_eq!(read(&game, IRIS), format!("shaderPack={new}\n"));
    assert!(game.join("shaderpacks/s-1.zip.txt").is_file());
}

/// The settings of the game cannot be written: the new file is already there, so it is a warning
/// and not a failed update.
#[cfg(unix)]
#[tokio::test]
async fn a_shader_is_updated_even_if_the_choice_cannot_follow_it() {
    use std::os::unix::fs::PermissionsExt;
    let env = env().await;
    let settings = [(IRIS, "shaderPack=s-1.zip\n")];
    let inst = old_pack(&env, "shader", ["s-1.zip", "s-2.zip"], &settings).await;
    let game = game_dir(&env, &inst);
    let config = game.join("config");
    let mode = |m| std::fs::set_permissions(&config, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let is_root = std::fs::write(config.join("probe"), "").is_ok();
    let done = env.content.apply_updates(&inst.id, false, &mut None).await;
    mode(0o755);
    if is_root {
        return; // permissions do not stop it.
    }
    let done = done.unwrap();
    assert_eq!(done.applied[0].file, "s-2.zip");
    assert!(
        done.warnings.len() == 1 && done.warnings[0].contains("s-1.zip"),
        "{:?}",
        done.warnings
    );
    assert!(game.join("shaderpacks/s-2.zip").is_file());
}
