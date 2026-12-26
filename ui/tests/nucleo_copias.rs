//! F3 copias
//! The Copias tab against the real core (`lcore` in a temporary folder): real clicks and
//! keyboard, the work in tokio (`CoreBackups`, `CoreInstance`) and the results coming back
//! through `invoke_from_event_loop`. It checks the effect on disk: the zip and
//! `backups.json`, the game folder after restoring, and `instance.json`.
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and
//! real time so the event loop runs.

mod comun;
use comun::*;

use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use lcore::instance::{BackupSettings, GameVersion, INSTANCE_SCHEMA, Instance, LoaderKind};
use lcore::{Core, Options};
use shard_ui::backend::Backend;
use shard_ui::backups::{Backups, CoreBackups};
use shard_ui::controller::Controller;
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::instances::Record;
use shard_ui::{BackupsState, InstanceState, InstanceTab, MainWindow, Route, SelectMenu};
use slint::{ComponentHandle, Model};

const ID: &str = "prueba";

/// Like `comun::wait`, but with a 20 s limit.
fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    comun::wait_hasta(what, 20, cond);
}

fn last_label(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .last()
        .unwrap_or_else(|| panic!("no hay «{label}»"))
}

/// Waits for the UI to have `n` backups.
fn wait_items(ui: &MainWindow, n: usize) {
    let w = ui.as_weak();
    wait(&format!("{n} copias"), move || {
        w.unwrap().global::<BackupsState>().get_items().row_count() == n
    });
}

#[test]
fn copias_con_el_nucleo_real() {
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
            ..Default::default()
        }))
        .unwrap();
    let instance = Instance {
        schema: INSTANCE_SCHEMA,
        id: ID.into(),
        name: "Prueba".into(),
        game: GameVersion {
            mc: "1.21.4".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        },
        created_at: 0,
        last_played: None,
        playtime_seconds: 0,
        java: Default::default(),
        window: Default::default(),
        backups: Default::default(),
        dev_console: false,
        imported_from: None,
        extra: Default::default(),
    };
    rt.block_on(core.save_instance(&instance)).unwrap();
    let game = core.instance_game_dir(ID).unwrap();
    let level = game.join("saves/Mundo/level.dat");
    let options = game.join("options.txt");
    std::fs::create_dir_all(level.parent().unwrap()).unwrap();
    std::fs::write(&level, "mundo v1").unwrap();
    std::fs::write(&options, "opciones v1").unwrap();
    let backend = Backend::new(core.clone(), rt.handle().clone());

    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    let ctl = Controller::new(&ui, "es", Box::new(now), Box::new(NoActions));
    ctl.set_instances(vec![Record {
        id: ID.into(),
        name: "Prueba".into(),
        mc: "1.21.4".into(),
        loader: "vanilla".into(),
        edition: "java".into(),
        meta: "1.21.4 · Vanilla".into(),
        created_at: 0,
        last_played: None,
        playtime_seconds: 0,
    }]);
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let _b = Backups::new(
        &ui,
        detail.clone(),
        Box::new(CoreBackups::new(backend.clone())),
    );
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Backups));
    let w = ui.as_weak();
    wait("lista y ajustes", move || {
        let ui = w.unwrap();
        let st = ui.global::<BackupsState>();
        !st.get_loading() && st.get_settings_ready()
    });
    assert_eq!(by_id(&ui, "empty").len(), 1);
    assert!(!ui.global::<BackupsState>().get_auto());

    // Create with a label (Enter in the field).
    click(&by_id(&ui, "create-play")[0]);
    let w = ui.as_weak();
    wait("diálogo de crear", move || {
        w.unwrap().global::<BackupsState>().get_create_open()
    });
    type_line(&ui, "Base");
    let w = ui.as_weak();
    wait("copia creada", move || {
        w.unwrap().get_toast_message() == "Copia creada"
    });
    wait_items(&ui, 1);
    let list = rt.block_on(core.list_backups(ID)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].label.as_deref(), Some("Base"));
    assert!(!list[0].automatic && !list[0].pinned);
    assert!(
        dir.path()
            .join("backups")
            .join(ID)
            .join(format!("{}.zip", list[0].id))
            .is_file()
    );
    let base = list[0].id.clone();

    // Fijar.
    click(&by_id(&ui, "pin")[0]);
    let w = ui.as_weak();
    wait("fijada", move || {
        w.unwrap()
            .global::<BackupsState>()
            .get_items()
            .row_data(0)
            .is_some_and(|i| i.pinned)
    });
    assert!(rt.block_on(core.list_backups(ID)).unwrap()[0].pinned);

    // The game changes and only the worlds are restored, with a previous backup.
    std::fs::write(&level, "mundo v2").unwrap();
    std::fs::write(&options, "opciones v2").unwrap();
    click(&by_id(&ui, "restore")[0]);
    let w = ui.as_weak();
    wait("diálogo de restaurar", move || {
        w.unwrap().global::<BackupsState>().get_restore_open()
    });
    click(&by_id(&ui, "mode")[1]);
    click(&by_id(&ui, "filled-play")[0]);
    let w = ui.as_weak();
    wait("restaurada", move || {
        w.unwrap().get_toast_message() == "Copia «Base» restaurada"
    });
    assert!(!ui.global::<BackupsState>().get_restore_open());
    assert_eq!(std::fs::read_to_string(&level).unwrap(), "mundo v1");
    assert_eq!(std::fs::read_to_string(&options).unwrap(), "opciones v2");
    wait_items(&ui, 2);
    let list = rt.block_on(core.list_backups(ID)).unwrap();
    assert_eq!(
        list.iter()
            .filter(|b| b.label.as_deref() == Some("Antes de restaurar"))
            .count(),
        1
    );

    // Restore everything without a previous backup: options.txt also comes back.
    click(&by_id(&ui, "restore")[1]);
    let w = ui.as_weak();
    wait("diálogo de restaurar", move || {
        w.unwrap().global::<BackupsState>().get_restore_open()
    });
    assert_eq!(
        ui.global::<BackupsState>().get_restore_item().id,
        base.as_str()
    );
    click(&by_id(&ui, "safety")[0]);
    click(&by_id(&ui, "filled-play")[0]);
    let w = ui.as_weak();
    wait("restaurada todo", move || {
        !w.unwrap().global::<BackupsState>().get_restore_open()
    });
    assert_eq!(std::fs::read_to_string(&options).unwrap(), "opciones v1");
    assert_eq!(rt.block_on(core.list_backups(ID)).unwrap().len(), 2);

    // Automatic backups: turning on and choosing weekly ends up in instance.json.
    click(&by_id(&ui, "auto-switch")[0]);
    let (c, r) = (core.clone(), rt.handle().clone());
    wait("automáticas encendidas", move || {
        r.block_on(c.get_instance(ID)).unwrap().backups.auto
    });
    click(&by_id(&ui, "interval")[0]);
    let w = ui.as_weak();
    wait("menú de la frecuencia", move || {
        w.unwrap().global::<SelectMenu>().get_open()
    });
    click(&last_label(&ui, "Semanal"));
    let (c, r) = (core.clone(), rt.handle().clone());
    wait("semanal", move || {
        r.block_on(c.get_instance(ID))
            .unwrap()
            .backups
            .interval_hours
            == Some(168)
    });

    // With the tab open the CLI asks to keep 30: only what is changed here is saved, also when a
    // value goes back to what it was while its first save is on its way.
    let of_the_cli = BackupSettings {
        auto: true,
        interval_hours: Some(168),
        max_count: Some(30),
        extra: Default::default(),
    };
    rt.block_on(core.update_backup_settings(ID, of_the_cli))
        .unwrap();
    let st = ui.global::<BackupsState>();
    st.invoke_set_interval(6);
    st.invoke_set_interval(168);
    st.invoke_set_auto(false);
    let (c, r) = (core.clone(), rt.handle().clone());
    wait("automatic backups off", move || {
        !r.block_on(c.get_instance(ID)).unwrap().backups.auto
    });
    let s = rt.block_on(core.get_instance(ID)).unwrap().backups;
    assert_eq!((s.interval_hours, s.max_count), (Some(168), Some(30)));

    // Change label and delete from the ⋮ menu.
    click(&by_id(&ui, "dots")[1]);
    click(&last_label(&ui, "Cambiar etiqueta"));
    let w = ui.as_weak();
    wait("diálogo de etiqueta", move || {
        w.unwrap().global::<BackupsState>().get_rename_open()
    });
    type_line(&ui, "Inicial");
    let (c, r, b) = (core.clone(), rt.handle().clone(), base.clone());
    wait("etiqueta nueva", move || {
        r.block_on(c.list_backups(ID))
            .unwrap()
            .iter()
            .any(|x| x.id == b && x.label.as_deref() == Some("Inicial"))
    });
    click(&by_id(&ui, "dots")[1]);
    click(&last_label(&ui, "Eliminar"));
    let w = ui.as_weak();
    wait("confirmación", move || {
        w.unwrap().global::<BackupsState>().get_delete_open()
    });
    click(&last_label(&ui, "Eliminar"));
    wait_items(&ui, 1);
    let list = rt.block_on(core.list_backups(ID)).unwrap();
    assert!(list.iter().all(|x| x.id != base));
    assert!(
        !dir.path()
            .join("backups")
            .join(ID)
            .join(format!("{base}.zip"))
            .exists()
    );

    // Restore an automatic backup (the «antes de restaurar» one that remains) with the limit
    // full: the new previous backup does not prune it and the restore finishes.
    let auto = list
        .iter()
        .find(|x| x.automatic)
        .expect("la copia previa es automática")
        .id
        .clone();
    rt.block_on(core.update_backup_settings(
        ID,
        BackupSettings {
            auto: true,
            interval_hours: Some(168),
            max_count: Some(1),
            extra: Default::default(),
        },
    ))
    .unwrap();
    std::fs::write(&options, "opciones v3").unwrap();
    click(&by_id(&ui, "restore")[0]);
    let w = ui.as_weak();
    wait("diálogo de restaurar", move || {
        w.unwrap().global::<BackupsState>().get_restore_open()
    });
    assert_eq!(
        ui.global::<BackupsState>().get_restore_item().id,
        auto.as_str()
    );
    click(&by_id(&ui, "filled-play")[0]);
    let w = ui.as_weak();
    wait("restaurada la automática", move || {
        !w.unwrap().global::<BackupsState>().get_restore_open()
    });
    assert_eq!(std::fs::read_to_string(&options).unwrap(), "opciones v2");
    let list = rt.block_on(core.list_backups(ID)).unwrap();
    assert!(list.iter().any(|x| x.id == auto), "{list:?}");
    assert!(
        dir.path()
            .join("backups")
            .join(ID)
            .join(format!("{auto}.zip"))
            .is_file()
    );
    assert_eq!(
        list.iter().filter(|x| x.id != auto && x.automatic).count(),
        1,
        "{list:?}"
    );

    opening_backups_shows_the_settings_on_disk(&ui, &detail, &core, &rt);
    the_open_tab_shows_the_automatic_backup_just_made(&ui, &backend);
    the_dialog_does_not_show_the_backup_of_another_instance(&ui, &backend, &instance);
    // `opening_backups_shows_the_settings_on_disk` turned them off.
    let auto = BackupSettings {
        auto: true,
        ..Default::default()
    };
    rt.block_on(core.update_backup_settings(ID, auto)).unwrap();
    shard_ui::backend::install(ctl.clone());
    a_failed_automatic_backup_is_said(&ui, &backend);
    let other = Instance {
        id: "otra".into(),
        name: "Otra".into(),
        ..instance
    };
    rt.block_on(core.save_instance(&other)).unwrap();
    all_the_failed_automatic_backups_are_said(&ui, &backend);
}

/// The switch stays on and the list only lacks a backup: without a notice, whoever trusts it finds
/// out the day they need one.
fn a_failed_automatic_backup_is_said(ui: &MainWindow, backend: &Backend) {
    // A file where the folder of its backups goes: the backup cannot be written.
    let folder = backend.core.paths().backups_dir().join(ID);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, b"").unwrap();
    ui.set_toast_message("".into());
    ui.set_toast_error(false);
    backend.programar_mantenimiento(Duration::ZERO, Duration::from_secs(3600));
    let w = ui.as_weak();
    wait("the notice of the backup that failed", move || {
        let ui = w.unwrap();
        ui.get_toast_error() && ui.get_toast_message().contains("«Prueba»")
    });
}

/// They all fail at once with a full disk, and there is room for a single notice.
fn all_the_failed_automatic_backups_are_said(ui: &MainWindow, backend: &Backend) {
    let core = backend.core.clone();
    let auto = BackupSettings {
        auto: true,
        ..Default::default()
    };
    backend
        .rt
        .block_on(core.update_backup_settings("otra", auto))
        .unwrap();
    std::fs::write(core.paths().backups_dir().join("otra"), b"").unwrap();
    ui.set_toast_message("".into());
    backend.programar_mantenimiento(Duration::ZERO, Duration::from_secs(3600));
    let w = ui.as_weak();
    wait("the notice with both names", move || {
        let said = w.unwrap().get_toast_message();
        said.contains("Prueba") && said.contains("otra")
    });
}

/// The automatic backups run while the app is open: the one they make shows in the open tab.
fn the_open_tab_shows_the_automatic_backup_just_made(ui: &MainWindow, backend: &Backend) {
    let before = ui.global::<BackupsState>().get_items().row_count();
    backend.pump_events();
    let automatic = lcore::backup::BackupRequest {
        automatic: true,
        ..Default::default()
    };
    backend
        .rt
        .block_on(backend.core.create_backup(ID, automatic))
        .unwrap();
    wait_items(ui, before + 1);
}

/// The backups of two instances can be made at once: the dialog only shows the progress of its own.
fn the_dialog_does_not_show_the_backup_of_another_instance(
    ui: &MainWindow,
    backend: &Backend,
    base: &Instance,
) {
    let core = &backend.core;
    let other = Instance {
        id: "vecina".into(),
        name: "Vecina".into(),
        ..base.clone()
    };
    backend.rt.block_on(core.save_instance(&other)).unwrap();
    let saves = core.instance_game_dir(&other.id).unwrap().join("saves/m");
    std::fs::create_dir_all(&saves).unwrap();
    for i in 0..100 {
        std::fs::write(saves.join(format!("{i}.mca")), "x").unwrap();
    }
    // As long as another process has the turn of this instance, its own backup has not started.
    let locks = core.paths().root().join("locks");
    let turn = std::fs::File::create(locks.join(format!("backup-{ID}.lock"))).unwrap();
    turn.lock().unwrap();
    let before = ui.global::<BackupsState>().get_items().row_count();
    click(&by_id(ui, "create-play")[0]);
    let w = ui.as_weak();
    wait("the dialog", move || {
        w.unwrap().global::<BackupsState>().get_create_open()
    });
    type_line(ui, "Mine");
    let st = ui.global::<BackupsState>();
    assert!(st.get_create_busy());
    let made = backend.rt.spawn({
        let core = core.clone();
        async move { core.create_backup("vecina", Default::default()).await }
    });
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let (w, log, ended) = (ui.as_weak(), seen.clone(), std::cell::Cell::new(0));
    wait("the backup of the other instance", move || {
        let text = w.unwrap().global::<BackupsState>().get_progress_text();
        if !text.is_empty() && log.borrow().last().is_none_or(|t| t != text.as_str()) {
            log.borrow_mut().push(text.into());
        }
        // Some turns more, for what is still on its way to the window.
        ended.set(ended.get() + u32::from(made.is_finished()));
        ended.get() > 20
    });
    assert!(st.get_create_busy(), "its own backup still waits");
    drop(turn);
    wait_items(ui, before + 1);
    assert!(
        seen.borrow().is_empty(),
        "the dialog shows the progress of another backup: {:?}",
        seen.borrow()
    );
}

/// The CLI changes the automatic backups while another tab is open: opening Backups shows them as
/// they are on disk.
fn opening_backups_shows_the_settings_on_disk(
    ui: &MainWindow,
    detail: &InstanceDetail,
    core: &Core,
    rt: &tokio::runtime::Runtime,
) {
    // Another entry to the instance, as from the list, and Backups not seen yet.
    detail.close();
    detail.open(ID, Some(InstanceTab::Logs));
    let w = ui.as_weak();
    wait("the instance", move || {
        !w.unwrap().global::<InstanceState>().get_id().is_empty()
    });
    detail.select_tab(InstanceTab::Backups);
    let w = ui.as_weak();
    wait("the settings", move || {
        let ui = w.unwrap();
        let st = ui.global::<BackupsState>();
        !st.get_loading() && st.get_settings_ready() && st.get_keep() == 1
    });
    detail.select_tab(InstanceTab::Logs);

    rt.block_on(core.update_backup_settings(
        ID,
        BackupSettings {
            auto: false,
            interval_hours: Some(6),
            max_count: Some(12),
            extra: Default::default(),
        },
    ))
    .unwrap();
    detail.select_tab(InstanceTab::Backups);
    let w = ui.as_weak();
    wait("Backups shows what is on disk", move || {
        let ui = w.unwrap();
        let st = ui.global::<BackupsState>();
        !st.get_auto() && st.get_interval() == 6 && st.get_keep() == 12
    });
}
