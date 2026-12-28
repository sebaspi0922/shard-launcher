//! A backup from another Minecraft version, restored from its tab against the real core.

mod comun;

/// Restoring a whole backup can bring back another Minecraft: the instance list, which feeds
/// the header, the cards and the Content filter, is read again.
#[test]
fn a_restored_version_reaches_the_instance_list() {
    use comun::*;
    use lcore::instance::{LoaderKind, NewInstance};
    use shard_ui::backend::{self, Backend};
    use shard_ui::backups::{Backups, CoreBackups};
    use shard_ui::controller::Controller;
    use shard_ui::instance::{CoreInstance, InstanceDetail};
    use shard_ui::{BackupsState, InstanceState, InstanceTab, MainWindow, Route};
    use slint::{ComponentHandle, Model};

    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let core = rt
        .block_on(lcore::Core::open(lcore::Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            ..Default::default()
        }))
        .unwrap();
    // «Cambiar versión» from 1.21.5 to 1.21.8, with its backup.
    let new = NewInstance {
        name: "Survival".into(),
        game: game(LoaderKind::Vanilla, "1.21.5", None),
    };
    let id = rt.block_on(core.create_instance(new)).unwrap().id;
    let to = game(LoaderKind::Vanilla, "1.21.8", None);
    rt.block_on(core.change_instance_version(&id, to, Some("Antes".into())))
        .unwrap();
    let b = Backend::new(core.clone(), rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
    backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(b.clone())));
    let backups = Box::new(CoreBackups::new(b.clone()));
    let _backups = Backups::new(&ui, detail.clone(), backups);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    b.load();
    let (c, i) = (ctl.clone(), id.clone());
    wait("the list", move || c.model.borrow().by_id(&i).is_some());
    detail.open(&id, Some(InstanceTab::Backups));
    let w = ui.as_weak();
    wait("the backup", move || {
        let ui = w.unwrap();
        let st = ui.global::<BackupsState>();
        st.get_items().row_count() == 1 && st.get_settings_ready()
    });
    let meta = |ui: &MainWindow| ui.global::<InstanceState>().get_item().meta.to_string();
    assert!(meta(&ui).contains("1.21.8"), "{}", meta(&ui));

    // Restore everything.
    click(&by_id(&ui, "restore")[0]);
    let w = ui.as_weak();
    wait("the dialog", move || {
        w.unwrap().global::<BackupsState>().get_restore_open()
    });
    click(&by_id(&ui, "filled-play")[0]);
    let w = ui.as_weak();
    wait("restored", move || {
        w.unwrap().get_toast_message() == "Copia «Antes» restaurada"
    });
    let on_disk = rt.block_on(core.get_instance(&id)).unwrap().game.mc;
    assert_eq!(on_disk, "1.21.5");
    let d = detail.clone();
    wait("the detail", move || {
        d.detail().is_some_and(|d| d.instance.game.mc == "1.21.5")
    });

    let (c, i) = (ctl.clone(), id.clone());
    wait("1.21.5 in the instance list", move || {
        c.model.borrow().by_id(&i).unwrap().mc == "1.21.5"
    });
    assert!(meta(&ui).contains("1.21.5"), "{}", meta(&ui));
}
