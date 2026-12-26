//! An update that cannot delete the old jar (on Windows, another program holds it open) must not
//! say it is done with the two versions active and the old one forgotten.

use super::*;

/// It fails with the old copy as the only one, still recorded: it can be tried again.
async fn assert_stays_old(env: &Env, inst: &Instance, done: Result<Option<UpdatedContent>>) {
    let mods = game_dir(env, inst).join("mods");
    assert!(mods.join("a-1.jar").exists(), "the old copy was not held");
    assert!(done.is_err(), "said to be updated: {done:?}");
    assert!(!mods.join("a-2.jar").exists(), "two versions are left");
    let index = index_of(env, inst).await;
    assert!(index.find("mod", "a-1.jar").is_some());
    assert!(index.find("mod", "a-2.jar").is_none());
}

/// The old copy becomes something `remove_file` cannot delete on any system while the new
/// version is on its way.
#[tokio::test]
async fn an_update_that_cannot_delete_the_old_jar_leaves_it_as_it_was() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let old = game_dir(&env, &inst).join("mods/a-1.jar");
    Mock::given(method("GET"))
        .and(path("/files/a-2.jar"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(b"a-2.jar")
                .set_delay(Duration::from_millis(300)),
        )
        .with_priority(1)
        .mount(&env.server)
        .await;
    let (done, ()) = tokio::join!(env.content.update(&inst.id, "a-1.jar"), async {
        loop {
            let asked = env.server.received_requests().await.unwrap();
            if asked.iter().any(|r| r.url.path() == "/files/a-2.jar") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        std::fs::remove_file(&old).unwrap();
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("held"), "").unwrap();
    });
    assert_stays_old(&env, &inst, done).await;
}

/// The real case: a program (an archive viewer, Java) has the jar open without letting others
/// delete it.
#[cfg(windows)]
#[tokio::test]
async fn an_update_with_the_old_jar_open_in_another_program_leaves_it_as_it_was() {
    use std::os::windows::fs::OpenOptionsExt;
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE, as Java opens a jar.
    let _held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(game_dir(&env, &inst).join("mods/a-1.jar"))
        .unwrap();
    let done = env.content.update(&inst.id, "a-1.jar").await;
    assert_stays_old(&env, &inst, done).await;
}
