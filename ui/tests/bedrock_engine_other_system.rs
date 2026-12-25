//! Play on a Bedrock instance made on Windows, with the data folder now on Linux: the card says why,
//! not that some input is wrong. With the real core.
//! A single `#[test]` (Slint's test backend starts once per process).
#![cfg(target_os = "linux")]

mod comun;
use comun::wait_hasta;

use std::sync::Arc;

use lcore::bedrock::EngineId;
use lcore::{Core, Options};
use shard_ui::backend::{self, Backend, CoreActions};
use shard_ui::controller::Controller;
use shard_ui::{MainWindow, i18n};

#[test]
fn an_engine_of_another_system_is_not_told_as_wrong_input() {
    let dir = tempfile::tempdir().unwrap();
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
        .block_on(core.create_bedrock_instance("Bedrock", EngineId::WindowsStore, None))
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
    assert!(
        f.tech.contains("does not work on this system"),
        "{}",
        f.tech
    );
    assert_eq!(
        f.detail.as_str(),
        i18n::text("en", "errBedrockOtherSystem"),
        "the engine is of another system and the card says «{}» / «{}» (details: {})",
        f.title,
        f.detail,
        f.tech
    );
}
