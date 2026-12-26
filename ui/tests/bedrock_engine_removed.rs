//! Play on a Bedrock instance whose engine was removed: the card says that it is not installed. With
//! the real core and a fake `bedrock-on-linux` in the `PATH`.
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

#[test]
fn an_engine_that_was_removed_is_told_as_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("bedrock-on-linux");
    std::fs::write(
        &exe,
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 'BedrockOnLinux 3.0.4'\n",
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
    let engine = || {
        rt.block_on(core.bedrock_engines())
            .into_iter()
            .find(|e| e.id == EngineId::BedrockOnLinux)
            .unwrap()
    };
    assert!(engine().detected.is_some());
    std::fs::remove_file(&exe).unwrap();
    assert!(engine().detected.is_none());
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
    assert!(f.tech.contains("is not installed"), "{}", f.tech);
    assert!(
        f.detail.contains("installed"),
        "the engine is missing and the card says «{}» / «{}» (details: {})",
        f.title,
        f.detail,
        f.tech
    );
}
