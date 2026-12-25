//! What an agent (through `shard mcp`) or the `shard` command creates, renames or deletes
//! is seen in the window that is already open, also in the page of the instance. The other process is a second real core on the
//! same temporary folder. A single `#[test]` (Slint's test backend starts once per process).

mod comun;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use comun::*;
use lcore::instance::{LoaderKind, NewInstance};
use lcore::{Core, Options};
use shard_ui::backend::{Backend, CoreActions, EXTERNAL_GAMES_INTERVAL};
use shard_ui::controller::Controller;
use shard_ui::fixtures;
use shard_ui::inst_settings::{CoreInstSettings, InstSettings};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::{InstSettingsState, InstanceTab, MainWindow};
use slint::ComponentHandle;

#[test]
fn the_window_shows_the_instances_another_process_changed() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let open = || {
        rt.block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap()
    };
    let core = open();
    let create = |core: &Core, name: &str| {
        rt.block_on(core.create_instance(NewInstance {
            name: name.into(),
            game: game(LoaderKind::Vanilla, "1.21.5", None),
        }))
        .unwrap()
        .id
    };
    let (renamed, deleted) = (create(&core, "Renamed"), create(&core, "Deleted"));

    let ui = MainWindow::new().unwrap();
    ui.set_animate_background(false);
    let backend = Backend::new(core.clone(), rt.handle().clone());
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(|| fixtures::NOW),
        Box::new(CoreActions(backend.clone())),
    );
    shard_ui::backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let _settings = InstSettings::new(&ui, &detail, Box::new(CoreInstSettings(backend.clone())));
    ui.show().unwrap();
    backend.load();
    backend.pump_events();
    let c = ctl.clone();
    wait("the two instances", move || c.model.borrow().all.len() == 2);
    detail.open(&renamed, Some(InstanceTab::Settings));
    let w = ui.as_weak();
    wait("the form", move || {
        w.unwrap().global::<InstSettingsState>().get_ready()
    });

    // The agent, in its own process.
    let agent = open();
    let created = create(&agent, "Created by the agent");
    rt.block_on(agent.update_instance(&renamed, |i| {
        i.name = "New name".into();
        i.java.memory_mb = Some(3072);
        i.game.mc = "1.21.8".into();
    }))
    .unwrap();
    rt.block_on(agent.delete_instance(&deleted)).unwrap();

    let c = ctl.clone();
    wait("(created, renamed, deleted)", move || {
        let m = c.model.borrow();
        let name = |id: &str| m.by_id(id).map(|r| r.name.clone());
        name(&created).as_deref() == Some("Created by the agent")
            && name(&renamed).as_deref() == Some("New name")
            && name(&deleted).is_none()
    });
    let (w, d) = (ui.as_weak(), detail.clone());
    wait("the open page (name, memory, version)", move || {
        let ui = w.unwrap();
        let form = ui.global::<InstSettingsState>();
        form.get_name() == "New name"
            && form.get_memory_mb() == 3072
            && d.detail().is_some_and(|d| d.instance.game.mc == "1.21.8")
    });

    // With nothing new on disk the window is left alone: it can be in the tray for days.
    let refreshes = Rc::new(Cell::new(0));
    let n = refreshes.clone();
    ctl.on_refresh(move |_| n.set(n.get() + 1));
    refreshes.set(0);
    let start = Instant::now();
    wait("another check", move || {
        start.elapsed() > EXTERNAL_GAMES_INTERVAL + Duration::from_secs(1)
    });
    assert_eq!(refreshes.get(), 0, "refreshes with nothing changed");
}
