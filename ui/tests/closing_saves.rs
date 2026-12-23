//! Closing Shard does not lose what was just changed. Sliders and texts wait half a second before
//! they are saved, and every save is a task that dies with the runtime: closing has to write what
//! waits and let what is on its way finish.
//!
//! Each session mounts the window as `main` does, changes something, quits in the same instant and
//! drops everything in the same order. A single `#[test]`: the Slint test backend starts once per
//! process.

mod comun;

use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use comun::{NoActions, wait};
use lcore::instance::Instance;
use lcore::settings::{CloseBehavior, Settings as Saved};
use lcore::{Core, Options};
use shard_ui::backend::{self, Backend};
use shard_ui::backups::{Backups, CoreBackups};
use shard_ui::controller::Controller;
use shard_ui::first_run::{CoreFirstRun, FirstRunActions};
use shard_ui::fixtures;
use shard_ui::inst_settings::{CoreInstSettings, Fields, InstSettingsActions, Values};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::prefs::{self, UiPrefs};
use shard_ui::settings::Settings;
use shard_ui::settings_backend::CoreSettings;
use shard_ui::window::Shell;
use shard_ui::{BackupsState, InstanceTab, LoadState, MainWindow, SettingsState};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";
const WORKERS: usize = 2;

async fn open(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_owned()),
        offline: true,
        secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
        ..Default::default()
    })
    .await
    .unwrap()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .enable_all()
        .build()
        .unwrap()
}

/// Opens Shard with the backups of an instance on screen (and Settings loaded, with `settings`),
/// does `change`, which ends quitting, and closes like `main`. With `busy`, no save can start until
/// 200 ms later. Returns what the next start reads.
fn session(
    settings: bool,
    busy: bool,
    change: impl FnOnce(&MainWindow, &Backend) + 'static,
) -> (Saved, UiPrefs, Instance) {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let core = rt.block_on(open(dir.path()));
    rt.block_on(fixtures::seed(&core)).unwrap();
    rt.block_on(core.update_settings(|s| s.close_behavior = CloseBehavior::Ask))
        .unwrap();
    let backend = Backend::new(core.clone(), rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_prefs(backend.load_ui_prefs(|| false));
    ui.set_animate_background(false);
    backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let backups = Backups::new(
        &ui,
        detail.clone(),
        Box::new(CoreBackups::new(backend.clone())),
    );
    let shell = Shell::new(&ui, CloseBehavior::Ask, Some(backend.clone()));
    let page = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(CoreSettings::new(backend.clone(), "es")),
        16384,
        "",
        "0.1.0",
    );
    backend.load();
    let c = ctl.clone();
    wait("instances", move || c.instance_item(ID).is_some());
    detail.open(ID, Some(InstanceTab::Backups));
    if settings {
        page.open();
    }
    let w = ui.as_weak();
    wait("settings and backups", move || {
        let ui = w.unwrap();
        let loaded = ui.global::<SettingsState>().get_state() == LoadState::Ready;
        loaded == settings && ui.global::<BackupsState>().get_settings_ready()
    });
    if busy {
        let started = Arc::new(Barrier::new(WORKERS + 1));
        for _ in 0..WORKERS {
            let started = started.clone();
            rt.spawn(async move {
                started.wait();
                std::thread::sleep(Duration::from_millis(200));
            });
        }
        started.wait();
    }
    let (w, b) = (ui.as_weak(), backend.clone());
    slint::Timer::single_shot(Duration::ZERO, move || change(&w.unwrap(), &b));
    slint::run_event_loop_until_quit().unwrap();
    // The end of `main`: the runtime goes last.
    drop((shell, page, backups, detail, ctl));
    drop(ui);
    drop((backend, core));
    drop(rt);

    let rt = runtime();
    let core = rt.block_on(open(dir.path()));
    (
        rt.block_on(core.settings()),
        prefs::load(dir.path(), || false),
        rt.block_on(core.get_instance(ID)).unwrap(),
    )
}

#[test]
fn quitting_keeps_what_was_just_changed() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let mut lost = Vec::new();
    let mut check = |kept: bool, what: String| {
        if !kept {
            lost.push(what);
        }
    };

    // What waits for its timer.
    let (s, p, i) = session(true, false, |ui, _| {
        ui.global::<SettingsState>().invoke_memory_changed(8192);
        ui.global::<SettingsState>().invoke_blur_changed(0.5);
        ui.global::<BackupsState>().invoke_set_keep(15);
        ui.invoke_close_chosen(true, false);
    });
    let (memory, keep) = (s.default_memory_mb, i.backups.max_count);
    check(memory == 8192, format!("memory: {memory} MB"));
    check(p.blur == 20.0, format!("blur: {}", p.blur));
    check(keep == Some(15), format!("backups to keep: {keep:?}"));

    // What has been requested but has not started: «Salir» with «Recordar».
    let (s, _, _) = session(true, true, |ui, _| ui.invoke_close_chosen(true, true));
    let close = s.close_behavior;
    check(
        close == CloseBehavior::Quit,
        format!("on close, with Settings loaded: {close:?}"),
    );

    // The same without Settings, where the window saves on its own, and the other saves of settings:
    // the language of the wizard and «Guardar» in those of an instance.
    let (s, _, i) = session(false, true, |ui, b| {
        let wizard = CoreFirstRun {
            backend: b.clone(),
            lang: "es".into(),
        };
        wizard.save_language(Some("en".into()));
        let values = Values {
            name: "Renamed".into(),
            memory_mb: None,
            jvm_args: None,
            width: None,
            height: None,
            fullscreen: false,
        };
        CoreInstSettings(b.clone()).save(ID, &values, Fields::NAME);
        ui.invoke_close_chosen(true, true);
    });
    let (close, language) = (s.close_behavior, s.language);
    check(close == CloseBehavior::Quit, format!("on close: {close:?}"));
    check(
        language.as_deref() == Some("en"),
        format!("language: {language:?}"),
    );
    check(i.name == "Renamed", format!("name: {}", i.name));

    assert!(lost.is_empty(), "lost on closing: {lost:#?}");
}
