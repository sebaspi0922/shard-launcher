//! «Abrir instancia» on finishing installing a modpack leads to the detail of the created
//! instance. The app is assembled like the real one (with `InstanceDetail`, which registers
//! the Controller's `opener`): with only a `Recorder` the button seemed to work even though
//! `Actions::open_instance` does nothing in the app.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::{by_id, by_label, click, settle};

use std::rc::Rc;

use shard_ui::content::{Content, ModpackDone};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::{ContentState, InstanceState, MainWindow, ModpackPhase, Route};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";

struct App {
    ui: MainWindow,
    content: Rc<Content>,
}

fn app() -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let _detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    ui.show().unwrap();
    settle();
    App { ui, content }
}

/// Installs a modpack from the dialog and marks it as finished.
fn modpack_instalado(a: &App) {
    click(&by_label(&a.ui, "Content"));
    assert_eq!(a.ui.get_route(), Route::Content);
    a.content
        .open_modpack(Some("https://x.net/p.mrpack".into()), "Pack");
    settle();
    click(by_id(&a.ui, "filled").last().unwrap());
    let instance = fixtures::sample_instances()
        .into_iter()
        .find(|r| r.id == ID)
        .unwrap();
    // A new `Content` is on attempt 1.
    a.content.modpack_done(
        1,
        Ok(ModpackDone {
            instance,
            files_total: 1,
            files_downloaded: 1,
            warnings: vec![],
        }),
    );
    settle();
    assert_eq!(
        a.ui.global::<ContentState>().get_modpack_phase(),
        ModpackPhase::Done
    );
}

#[test]
fn abrir_instancia_del_modpack() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let a = app();
    modpack_instalado(&a);
    click(by_id(&a.ui, "filled").last().unwrap());
    assert!(!a.ui.global::<ContentState>().get_modpack_open());
    assert_eq!(a.ui.get_route(), Route::Instances);
    assert_eq!(a.ui.global::<InstanceState>().get_id(), ID);
}
