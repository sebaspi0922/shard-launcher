//! Instances whose id differs only in case (`Mundo` and `mundo`, copied by hand onto a disk
//! that tells them apart): the list brings both and the UI warns once, with the ids, against
//! the real core in a temporary folder.
//!
//! A single `#[test]` (Slint's test backend starts once per process).

mod comun;
use comun::*;

use lcore::{Core, Options};
use shard_ui::MainWindow;
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use slint::ComponentHandle;

/// `instance.json` made by hand in `instances/<carpeta>`; `false` if the folder already
/// exists (on a case-insensitive disk, another variant of the name).
fn a_mano(data: &std::path::Path, carpeta: &str) -> bool {
    let dir = data.join("instances").join(carpeta);
    if dir.exists() {
        return false;
    }
    std::fs::create_dir_all(&dir).unwrap();
    let json = format!(
        r#"{{"schema":1,"id":"{carpeta}","name":"{carpeta}","game":{{"mc":"1.21.1","loader":"vanilla"}},"created_at":0}}"#
    );
    std::fs::write(dir.join("instance.json"), json).unwrap();
    true
}

#[test]
fn la_lista_avisa_de_ids_que_solo_cambian_en_mayusculas() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert!(a_mano(dir.path(), "Mundo"));
    if !a_mano(dir.path(), "mundo") {
        return; // Case-insensitive disk: both do not fit.
    }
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
    let backend = Backend::new(core, rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
    shard_ui::backend::install(ctl.clone());
    ui.show().unwrap();
    backend.load();
    let w = ui.as_weak();
    wait_hasta("las dos instancias", 20, move || {
        w.unwrap().global::<shard_ui::InstancesState>().get_total() == 2
    });
    let w = ui.as_weak();
    wait_hasta("aviso", 20, move || w.unwrap().get_toast_shown());
    let aviso = ui.get_toast_message().to_string();
    assert!(aviso.contains("Mundo / mundo"), "{aviso}");
    assert!(aviso.contains("mayúsculas"), "{aviso}");
    assert!(!ui.get_toast_error());

    // A stale read (`seq` 0: earlier than all) changes neither the list nor the notice.
    let viejos = vec![vec!["Otra".to_owned(), "otra".to_owned()]];
    ctl.set_instances_read(0, Vec::new(), viejos);
    assert_eq!(ui.global::<shard_ui::InstancesState>().get_total(), 2);
    let aviso = ui.get_toast_message().to_string();
    assert!(
        aviso.contains("Mundo / mundo") && !aviso.contains("Otra"),
        "{aviso}"
    );

    // A damaged `settings.json` is said too: the app opens, but without those settings.
    std::fs::write(dir.path().join("settings.json"), "{").unwrap();
    backend.warn_damaged_settings();
    let w = ui.as_weak();
    wait_hasta("aviso de los ajustes", 20, move || {
        w.unwrap().get_toast_message().contains("settings.json")
    });
    assert!(ui.get_toast_shown() && ui.get_toast_error());
}
