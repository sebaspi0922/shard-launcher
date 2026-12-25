//! The same modpack URL installed twice at once (an MCP client that gives up waiting and asks
//! again, or the app and the CLI): one that ends does not take the downloaded pack from the other.

use super::*;

/// Serves a pack with one file, which reaches the first that asks for it late and the others at
/// once.
async fn serve_slow_then_fast(env: &Env) -> String {
    for (delay, times) in [(1500, 1), (0, 9)] {
        Mock::given(method("GET"))
            .and(path("/files/one.jar"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(b"one")
                    .set_delay(Duration::from_millis(delay)),
            )
            .up_to_n_times(times)
            .mount(&env.server)
            .await;
    }
    let url = format!("{}/files/one.jar", env.server.uri());
    let index = mr_index(vec![mr_file("mods/one.jar", &url, b"one", None)]);
    let pack = build_zip(&[
        ("modrinth.index.json", &index),
        ("overrides/options.txt", b"fov:70"),
    ]);
    serve_pack(env, "p.mrpack", pack).await
}

/// Until the first install is waiting for the file of the pack.
async fn first_is_downloading(env: &Env) {
    loop {
        let requests = env.server.received_requests().await.unwrap();
        if requests.iter().any(|r| r.url.path() == "/files/one.jar") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn an_install_that_ends_does_not_break_another_of_the_same_url() {
    let env = env().await;
    let url = serve_slow_then_fast(&env).await;
    let (first, second) = tokio::join!(env.content.install_modpack(&url, None), async {
        first_is_downloading(&env).await;
        env.content.install_modpack(&url, None).await
    });
    second.unwrap();
    assert!(first.is_ok(), "the first install broke: {first:?}");
    assert_eq!(env.core.list_instances().await.unwrap().len(), 2);
    assert_eq!(cached_packs(&env), Vec::<String>::new());
}

#[tokio::test]
async fn a_dropped_install_leaves_no_pack_in_the_cache() {
    let env = env().await;
    let url = serve_slow_then_fast(&env).await;
    tokio::select! {
        _ = env.content.install_modpack(&url, None) => {}
        () = first_is_downloading(&env) => {}
    }
    assert_eq!(cached_packs(&env), Vec::<String>::new());
}
