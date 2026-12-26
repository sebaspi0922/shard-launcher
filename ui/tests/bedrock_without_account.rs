//! Play on a Bedrock instance from the window with no account in Shard: its engine signs in
//! by itself, so it opens. If the engine needs its own account to download the game, the open
//! instance offers the sign-in. With the real core and a fake `bedrock-on-linux` in the `PATH`.
//! A single `#[test]` (Slint's test backend starts once per process).
#![cfg(target_os = "linux")]

mod comun;
use comun::wait_hasta;

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use lcore::bedrock::EngineId;
use lcore::{Core, Options};
use shard_ui::backend::{self, Backend, CoreActions};
use shard_ui::controller::Controller;
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::launch::Phase;
use shard_ui::{InstanceState, MainWindow};
use slint::ComponentHandle;

#[test]
fn bedrock_opens_without_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let played = dir.path().join("played");
    let exe = bin.join("bedrock-on-linux");
    std::fs::write(
        &exe,
        format!(
            r#"#!/bin/sh
case "$1" in
  --version) echo 'BedrockOnLinux 3.0.2';;
  versions) exit 1;;
  setup) echo 'info   Sign in with:  bedrock-on-linux store-login'; exit 1;;
  play) echo yes > '{}';;
esac
"#,
            played.display()
        ),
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
    let create = |name, build| {
        rt.block_on(core.create_bedrock_instance(name, EngineId::BedrockOnLinux, build))
            .unwrap()
            .id
    };
    let id = create("Bedrock", None);
    let preview = create("Preview", Some(lcore::bedrock::PREVIEW));
    let ui = MainWindow::new().unwrap();
    let backend = Backend::new(core.clone(), rt.handle().clone());
    let ctl = Controller::new(
        &ui,
        "en",
        Box::new(|| 0),
        Box::new(CoreActions(backend.clone())),
    );
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    backend::install(ctl.clone());
    backend.load();
    backend.pump_events();
    let (c, i, j) = (ctl.clone(), id.clone(), preview.clone());
    wait_hasta("the instances in the list", 30, move || {
        let m = c.model.borrow();
        m.by_id(&i).is_some() && m.by_id(&j).is_some()
    });

    ctl.play(&id);
    let (c, i, p) = (ctl.clone(), id.clone(), played.clone());
    wait_hasta("the launch to end", 30, move || {
        p.exists() || c.launch_failure(&i).present
    });
    let f = ctl.launch_failure(&id);
    assert!(
        played.exists(),
        "Bedrock did not open: {} / {} / {}",
        f.title,
        f.detail,
        f.tech
    );

    // Shard opens one game at a time.
    let (c, i) = (ctl.clone(), id.clone());
    wait_hasta("the first game to close", 30, move || {
        c.model.borrow().launches.phase(&i) == Phase::Idle
    });
    detail.open(&preview, None);
    let d = detail.clone();
    wait_hasta("the open instance", 30, move || d.detail().is_some());
    let state = ui.as_weak();
    let signed_out = move || {
        state
            .unwrap()
            .global::<InstanceState>()
            .get_xbox_signed_out()
    };
    assert!(!signed_out());
    ctl.play(&preview);
    wait_hasta("the sign-in to Xbox on the instance", 30, signed_out);
}
