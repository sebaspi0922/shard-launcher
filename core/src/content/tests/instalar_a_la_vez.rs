//! Two installs into the same instance at the same time (two cards of the UI, or the app and
//! the CLI): what one of them leaves recorded is not deleted by the other when it fails.

use super::*;

/// `X` and `Y` need `LIB`. The file of `X` takes `x`, and that of `Y` gives a 404 after `y`.
/// `X` starts when `LIB`, which `Y` downloads, is already on disk. Returns what `X` gave.
async fn install_x_while_y_fails(
    env: &Env,
    inst: &Instance,
    x: Duration,
    y: Duration,
) -> InstallOutcome {
    let lib = game_dir(env, inst).join("mods/lib.jar");
    mount_simple(&env.server, "LIB", "mod", "lib.jar", b"lib").await;
    for (id, file) in [("X", "x.jar"), ("Y", "y.jar")] {
        mount_project(&env.server, id, "mod").await;
        let vid = format!("v-{id}");
        let mut v = Ver::new(&vid, id, file, id.as_bytes());
        v.deps = vec![("LIB", "required")];
        mount_versions(&env.server, id, vec![v.json(&env.server)]).await;
    }
    for (file, response) in [
        ("x.jar", ResponseTemplate::new(200).set_body_bytes(b"X")),
        ("y.jar", ResponseTemplate::new(404)),
    ] {
        let delay = if file == "x.jar" { x } else { y };
        Mock::given(method("GET"))
            .and(path(format!("/files/{file}")))
            .respond_with(response.set_delay(delay))
            .mount(&env.server)
            .await;
    }

    let install = |id| {
        env.content
            .install(&inst.id, Source::Modrinth, id, None, None)
    };
    let (failed, installed) = tokio::join!(install("Y"), async {
        while !lib.is_file() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        install("X").await
    });
    assert!(failed.is_err(), "the file of Y gives a 404");
    installed.unwrap()
}

async fn x_is_whole(env: &Env, inst: &Instance, outcome: &InstallOutcome) {
    let mods = game_dir(env, inst).join("mods");
    assert_eq!(outcome.installed.len(), 2, "X and its dependency");
    assert!(index_of(env, inst).await.find("mod", "lib.jar").is_some());
    assert!(!mods.join("y.jar").exists());
    assert!(mods.join("x.jar").is_file());
    assert!(
        mods.join("lib.jar").is_file(),
        "the failed install of Y deleted the dependency that X installed"
    );
}

/// `Y` fails when `X` is already installed and recorded.
#[tokio::test]
async fn a_failed_install_keeps_the_dependency_that_another_install_recorded() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let (x, y) = (Duration::ZERO, Duration::from_secs(1));
    let outcome = install_x_while_y_fails(&env, &inst, x, y).await;
    x_is_whole(&env, &inst, &outcome).await;
}

/// `Y` fails while `X` still downloads its own file, and takes `LIB` with it.
#[tokio::test]
async fn an_install_puts_back_the_dependency_that_a_failed_one_deleted() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let (x, y) = (Duration::from_secs(1), Duration::from_millis(400));
    let outcome = install_x_while_y_fails(&env, &inst, x, y).await;
    x_is_whole(&env, &inst, &outcome).await;
}

/// `Y` and `LIB` were deleted by hand, so their entries are still in `content.json`, and installing
/// them again fails halfway. Those entries are not another install's: with its file left there, `Y`
/// would pass for installed and the next try would skip it, without its dependency.
#[tokio::test]
async fn a_failed_reinstall_leaves_no_file_for_its_old_entry() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_project(&env.server, "Y", "mod").await;
    let mut y = Ver::new("v-Y", "Y", "y.jar", b"Y");
    y.deps = vec![("LIB", "required")];
    mount_versions(&env.server, "Y", vec![y.json(&env.server)]).await;
    mount_file(&env.server, "y.jar", b"Y").await;
    // The second time, `LIB` gives a 404 when the file of `Y` is already on disk.
    Mock::given(method("GET"))
        .and(path("/files/lib.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"lib"))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/lib.jar"))
        .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_millis(300)))
        .mount(&env.server)
        .await;
    mount_simple(&env.server, "LIB", "mod", "lib.jar", b"lib").await;
    let install = || {
        env.content
            .install(&inst.id, Source::Modrinth, "Y", None, None)
    };
    install().await.unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    for jar in ["y.jar", "lib.jar"] {
        std::fs::remove_file(mods.join(jar)).unwrap();
    }

    assert!(install().await.is_err(), "the file of LIB gives a 404");
    let left = std::fs::read_dir(&mods).unwrap().count();
    assert_eq!(left, 0, "the failed install left its file");
}
