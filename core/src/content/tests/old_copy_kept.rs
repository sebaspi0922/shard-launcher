//! The old copy of a mod kept next to the new one, with one of them turned off, to be able to go
//! back.

use super::*;

/// The newest version is already in `mods/`: there is nothing to update, and the other mods
/// still get their updates.
#[tokio::test]
async fn an_old_copy_kept_next_to_the_new_one_does_not_block_the_other_updates() {
    for off in ["a-1.jar", "a-2.jar"] {
        let env = env().await;
        let inst = instancia_con_dos_actualizaciones(&env).await;
        // The person downloads the new A from its page and turns off one of the two.
        let mods = game_dir(&env, &inst).join("mods");
        std::fs::write(mods.join("a-2.jar"), b"a-2.jar").unwrap();
        env.content.set_enabled(&inst.id, off, false).await.unwrap();

        let updated = env
            .content
            .apply_updates(&inst.id, false, &mut None)
            .await
            .map(|r| r.applied.into_iter().map(|u| u.file).collect::<Vec<_>>())
            .map_err(|e| e.to_string());
        assert_eq!(updated, Ok(vec!["b-2.jar".to_owned()]), "{off} is off");
        let mut left: Vec<_> = std::fs::read_dir(&mods)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut expected = ["a-1.jar", "a-2.jar", "b-2.jar"].map(|f| match f == off {
            true => format!("{f}.disabled"),
            false => f.to_owned(),
        });
        expected.sort();
        assert_eq!(left, expected);
    }
}
