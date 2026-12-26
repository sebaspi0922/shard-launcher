//! The instance page shows what Doctor changed while it was open over it: the memory in
//! Settings, also when undone, the mod it turned off in Content and its backup in Backups. With
//! the real core in a temporary folder.
//! A single `#[test]` (Slint's test backend starts once per process).

mod comun;

use std::sync::Arc;

use comun::*;
use lcore::instance::{LoaderKind, NewInstance};
use lcore::{Core, Options};
use shard_ui::backend::{Backend, CoreActions};
use shard_ui::backups::{Backups, CoreBackups};
use shard_ui::controller::Controller;
use shard_ui::doctor::{CoreDoctor, Doctor};
use shard_ui::fixtures;
use shard_ui::inst_content::{CoreContent, InstContent};
use shard_ui::inst_settings::{CoreInstSettings, InstSettings};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::{
    BackupsState, DoctorState, InstContentState, InstSettingsState, InstanceState, InstanceTab,
    LoadState, MainWindow, Route,
};
use slint::{ComponentHandle, Model};

/// Doctor is open with its diagnosis and nothing under way.
fn diagnosed(ui: &MainWindow) -> impl Fn() -> bool + 'static {
    let w = ui.as_weak();
    move || {
        let ui = w.unwrap();
        let d = ui.global::<DoctorState>();
        d.get_open() && d.get_state() == LoadState::Ready && !d.get_applying()
    }
}

/// Opens Doctor from the page.
fn open_doctor(ui: &MainWindow) {
    ui.global::<InstanceState>().invoke_diagnose();
    wait("the diagnosis", diagnosed(ui));
}

/// Applies the fix of `diagnosis` from the page and closes Doctor.
fn fix_from_the_page(ui: &MainWindow, diagnosis: &str) {
    open_doctor(ui);
    let d = ui.global::<DoctorState>();
    let found = d.get_diagnoses().iter().find(|x| x.id == diagnosis);
    let found = found.unwrap_or_else(|| {
        let all: Vec<_> = d.get_diagnoses().iter().map(|x| x.id).collect();
        panic!("no {diagnosis} in {all:?}")
    });
    assert_ne!(found.fix, "", "{diagnosis} has a fix");
    ui.set_toast_message("".into());
    d.invoke_apply(diagnosis.into());
    let w = ui.as_weak();
    wait("the fix", move || w.unwrap().get_toast_message() != "");
    wait("the second diagnosis", diagnosed(ui));
    click(&by_label(ui, "Cerrar"));
    assert!(!d.get_open());
}

#[test]
fn the_page_shows_what_doctor_changed() {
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
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let id = rt
        .block_on(core.create_instance(NewInstance {
            name: "A".into(),
            game: game(LoaderKind::Fabric, "1.21.1", Some("0.16.9")),
        }))
        .unwrap()
        .id;
    rt.block_on(core.update_instance(&id, |i| i.java.memory_mb = Some(1024)))
        .unwrap();
    let game_dir = core.instance_game_dir(&id).unwrap();
    std::fs::create_dir_all(game_dir.join("crash-reports")).unwrap();
    std::fs::write(
        game_dir.join("crash-reports/crash-2026-12-20_10.00.00-client.txt"),
        "---- Minecraft Crash Report ----\n\nTime: 2026-12-20 10:00:00\n\
         Description: Initializing game\n\njava.lang.OutOfMemoryError: Java heap space\n",
    )
    .unwrap();

    let backend = Backend::new(core.clone(), rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(|| fixtures::NOW),
        Box::new(CoreActions(backend.clone())),
    );
    ui.set_animate_background(false);
    shard_ui::backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let _settings = InstSettings::new(&ui, &detail, Box::new(CoreInstSettings(backend.clone())));
    let _content = InstContent::new(&ui, &detail, Box::new(CoreContent(backend.clone())));
    let backups = Backups::new(
        &ui,
        detail.clone(),
        Box::new(CoreBackups::new(backend.clone())),
    );
    let _doctor = Doctor::new(
        &ui,
        ctl.clone(),
        Box::new(CoreDoctor {
            backend: backend.clone(),
            lang: "es".into(),
        }),
    );
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    backend.load();
    backend.pump_events();
    let (c, i) = (ctl.clone(), id.clone());
    wait("the instance", move || c.instance_item(&i).is_some());

    detail.open(&id, Some(InstanceTab::Settings));
    let w = ui.as_weak();
    wait("the form", move || {
        w.unwrap().global::<InstSettingsState>().get_ready()
    });
    let form = ui.global::<InstSettingsState>();
    assert_eq!(form.get_memory_mb(), 1024);

    fix_from_the_page(&ui, "out_of_memory");
    let on_disk = rt.block_on(core.get_instance(&id)).unwrap().java.memory_mb;
    let on_disk = on_disk.unwrap() as i32;
    assert!(on_disk > 1024, "Doctor gave it more memory: {on_disk}");
    let memory = |mb: i32| {
        let w = ui.as_weak();
        move || w.unwrap().global::<InstSettingsState>().get_memory_mb() == mb
    };
    wait("the new memory in Settings", memory(on_disk));
    detail.select_tab(InstanceTab::Logs);
    detail.select_tab(InstanceTab::Settings);
    assert_eq!(form.get_memory_mb(), on_disk, "coming back to the tab");

    // A damaged mod, turned off with Content behind.
    std::fs::create_dir_all(game_dir.join("mods")).unwrap();
    std::fs::write(game_dir.join("mods/broken.jar"), b"half a download").unwrap();
    detail.select_tab(InstanceTab::Content);
    let row = {
        let w = ui.as_weak();
        move || {
            let ui = w.unwrap();
            let rows = ui.global::<InstContentState>().get_rows();
            rows.iter().find(|r| r.name.contains("broken"))
        }
    };
    let r = row.clone();
    wait("the mod in Content", move || r().is_some_and(|r| r.enabled));
    fix_from_the_page(&ui, "corrupted_archive");
    assert!(!game_dir.join("mods/broken.jar").exists(), "turned off");
    wait("the mod off in Content", move || {
        row().is_some_and(|r| !r.enabled)
    });

    // Another one, with Backups behind: the backup made before turning it off.
    detail.select_tab(InstanceTab::Backups);
    let w = ui.as_weak();
    wait("the backups", move || {
        !w.unwrap().global::<BackupsState>().get_loading()
    });
    let before = backups.list().len();
    std::fs::write(game_dir.join("mods/broken2.jar"), b"half a download").unwrap();
    fix_from_the_page(&ui, "corrupted_archive");
    let list = backups.clone();
    wait("the new backup in Backups", move || {
        list.list().len() == before + 1
    });

    // One that fails after its backup: the backup stays, and Backups shows it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mods = game_dir.join("mods");
        let mode = |m| std::fs::set_permissions(&mods, std::fs::Permissions::from_mode(m)).unwrap();
        std::fs::write(mods.join("broken3.jar"), b"half a download").unwrap();
        mode(0o555);
        // Root writes there anyway.
        let fails = std::fs::write(mods.join("probe"), b"").is_err();
        if fails {
            let before = backups.list().len();
            fix_from_the_page(&ui, "corrupted_archive");
            assert!(mods.join("broken3.jar").exists());
            let list = backups.clone();
            wait("the backup of the fix that failed", move || {
                list.list().len() == before + 1
            });
        }
        mode(0o755);
        std::fs::remove_file(mods.join("broken3.jar")).unwrap();
    }

    // "Identify and fix", and undone.
    detail.select_tab(InstanceTab::Settings);
    open_doctor(&ui);
    let d = ui.global::<DoctorState>();
    d.invoke_auto_fix();
    let w = ui.as_weak();
    wait("the plan", move || {
        w.unwrap().global::<DoctorState>().get_auto_stage() == 2
    });
    d.invoke_auto_apply();
    let w = ui.as_weak();
    wait("the plan applied", move || {
        w.unwrap().global::<DoctorState>().get_auto_stage() == 4
    });
    wait("the diagnosis after applying it", diagnosed(&ui));
    let again = rt.block_on(core.get_instance(&id)).unwrap().java.memory_mb;
    let again = again.unwrap() as i32;
    assert!(again > on_disk, "more memory again: {again}");
    wait("the memory of the plan in Settings", memory(again));
    d.invoke_undo();
    wait("the memory from before in Settings", memory(on_disk));
}
