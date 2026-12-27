//! An update cut (the app closes, the computer turns off) between placing the new jar and
//! deleting the old one: updating again finishes it.

use super::*;

/// Both copies of the mod are in `mods/`, so the game does not start ("Duplicate mod").
#[tokio::test]
async fn an_update_cut_before_deleting_the_old_jar_can_be_finished() {
    for suffix in ["", ".disabled"] {
        let env = env().await;
        let inst = instancia_con_dos_actualizaciones(&env).await;
        let mods = game_dir(&env, &inst).join("mods");
        let old = mods.join(format!("a-1.jar{suffix}"));
        let new = mods.join(format!("a-2.jar{suffix}"));
        let enabled = suffix.is_empty();
        env.content
            .set_enabled(&inst.id, "a-1.jar", enabled)
            .await
            .unwrap();
        std::fs::write(&new, b"a-2.jar").unwrap();

        let done = env.content.update(&inst.id, "a-1.jar").await;
        assert!(
            done.as_ref().is_ok_and(Option::is_some),
            "the update cannot be finished: {done:?}"
        );
        assert!(new.is_file() && !old.exists());
        let index = index_of(&env, &inst).await;
        assert!(index.find("mod", "a-1.jar").is_none());
        let e = index.find("mod", "a-2.jar").expect("recorded");
        assert_eq!(e.version_number.as_deref(), Some("2.0.0"));
        assert_eq!(e.enabled, enabled);
    }
}

/// Any other copy with the name of the new version is the user's: it is not replaced.
#[tokio::test]
async fn an_update_does_not_replace_another_file_with_its_name() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let mods = game_dir(&env, &inst).join("mods");
    for (file, content) in [
        ("a-2.jar", "mine"),
        ("a-2.jar.disabled", "mine"),
        // The same version, but disabled on purpose.
        ("a-2.jar.disabled", "a-2.jar"),
    ] {
        std::fs::write(mods.join(file), content).unwrap();
        let err = env.content.update(&inst.id, "a-1.jar").await.unwrap_err();
        assert_eq!(err.cause(), Some("already_exists"), "{err}");
        assert_eq!(std::fs::read(mods.join(file)).unwrap(), content.as_bytes());
        assert!(mods.join("a-1.jar").is_file());
        std::fs::remove_file(mods.join(file)).unwrap();
    }
}
