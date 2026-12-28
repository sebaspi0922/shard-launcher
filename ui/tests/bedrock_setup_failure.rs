//! Play on a Bedrock instance whose engine has to download the game first and cannot: the person
//! entered nothing, so the card cannot blame what they entered. With the real core and a fake
//! `bedrock-on-linux` in the `PATH`.
//! A single `#[test]` (Slint's test backend starts once per process).
#![cfg(target_os = "linux")]

mod comun;
use comun::wait_hasta;

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use lcore::bedrock::EngineId;
use lcore::{Core, Options};
use shard_ui::MainWindow;
use shard_ui::backend::{self, Backend, CoreActions};
use shard_ui::controller::Controller;
use shard_ui::i18n;

#[test]
fn a_game_that_cannot_be_downloaded_is_not_told_as_invalid_input() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("bedrock-on-linux");
    // What 3.0.4 prints without a connection, with its exit codes.
    std::fs::write(
        &exe,
        r#"#!/bin/sh
case "$1" in
  --version) echo 'BedrockOnLinux 3.0.4';;
  versions)
    [ "$2" = --installed ] || exit 1
    echo 'info   No Minecraft build is installed.';;
  setup)
    echo 'error  Could not read the list of Minecraft builds (<urlopen error [Errno -3] Temporary failure in name resolution>).'
    exit 1;;
  *) exit 2;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: nothing else runs yet in this process.
    unsafe {
        std::env::set_var("PATH", &bin);
        std::env::set_var("HOME", dir.path().join("home"));
        std::env::set_var("XDG_DATA_HOME", dir.path().join("home/.local/share"));
    }
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().join("data")),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let id = rt
        .block_on(core.create_bedrock_instance("Bedrock", EngineId::BedrockOnLinux, None))
        .unwrap()
        .id;
    let ui = MainWindow::new().unwrap();
    let backend = Backend::new(core.clone(), rt.handle().clone());
    let ctl = Controller::new(
        &ui,
        "en",
        Box::new(|| 0),
        Box::new(CoreActions(backend.clone())),
    );
    backend::install(ctl.clone());
    backend.load();
    backend.pump_events();
    let (c, i) = (ctl.clone(), id.clone());
    wait_hasta("the instance in the list", 30, move || {
        c.model.borrow().by_id(&i).is_some()
    });

    ctl.play(&id);
    let (c, i) = (ctl.clone(), id.clone());
    wait_hasta("the launch to fail", 30, move || {
        c.launch_failure(&i).present
    });
    let f = ctl.launch_failure(&id);
    assert!(f.tech.contains("name resolution"), "{}", f.tech);
    assert_eq!(
        f.detail,
        i18n::text("en", "errNetInterrupted"),
        "{}",
        f.tech
    );
}
