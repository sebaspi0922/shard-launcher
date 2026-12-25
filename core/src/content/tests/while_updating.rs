//! What happens to the instance during the download of an update, which can take minutes: the
//! person removes the file or turns it off, or the game opens.

use super::*;

/// Serves the new `file` slowly.
async fn slow_download(env: &Env, file: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/files/{file}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(file.as_bytes())
                .set_delay(Duration::from_millis(1500)),
        )
        .with_priority(1)
        .mount(&env.server)
        .await;
}

/// Returns when the download of `file` has begun.
async fn downloading(env: &Env, file: &str) {
    let wanted = format!("/files/{file}");
    loop {
        let requests = env.server.received_requests().await.unwrap();
        if requests.iter().any(|r| r.url.path() == wanted) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn mod_names(env: &Env, inst: &Instance) -> Vec<String> {
    mods_con_bytes(env, inst).into_keys().collect()
}

#[tokio::test]
async fn a_mod_turned_off_meanwhile_stays_off_and_alone() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    slow_download(&env, "a-2.jar").await;

    let (updated, ()) = tokio::join!(env.content.update(&inst.id, "a-1.jar"), async {
        downloading(&env, "a-2.jar").await;
        env.content
            .set_enabled(&inst.id, "a-1.jar", false)
            .await
            .unwrap();
    });

    assert_eq!(updated.unwrap_err().kind(), "invalid_input");
    assert_eq!(mod_names(&env, &inst), ["a-1.jar.disabled", "b-1.jar"]);
    let list = env.content.list(&inst.id).await.unwrap();
    let a = list.iter().find(|c| c.file == "a-1.jar").unwrap();
    assert!(!a.enabled && a.source == "modrinth");
}

#[tokio::test]
async fn a_mod_removed_meanwhile_does_not_come_back() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    slow_download(&env, "a-2.jar").await;

    let (updated, ()) = tokio::join!(env.content.update(&inst.id, "a-1.jar"), async {
        downloading(&env, "a-2.jar").await;
        env.content.remove(&inst.id, "a-1.jar").await.unwrap();
    });

    assert_eq!(updated.unwrap_err().kind(), "invalid_input");
    assert_eq!(mod_names(&env, &inst), ["b-1.jar"]);
}

#[tokio::test]
async fn update_all_stops_when_the_game_opens() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    slow_download(&env, "a-2.jar").await;

    let mut backup = None;
    let (report, ()) = tokio::join!(
        env.content.apply_updates(&inst.id, false, &mut backup),
        async {
            downloading(&env, "a-2.jar").await;
            con_el_juego_abierto(&env, &inst);
        }
    );

    assert_eq!(report.unwrap_err().kind(), "instance_running");
    assert!(backup.is_some());
    assert_eq!(mod_names(&env, &inst), ["a-2.jar", "b-1.jar"]);
}
