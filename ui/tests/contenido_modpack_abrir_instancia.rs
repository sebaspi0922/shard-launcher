//! «Abrir instancia» al terminar de instalar un modpack lleva al detalle de la
//! instancia creada. Se monta la app como la real (con `InstanceDetail`, que
//! registra el `opener` del Controller): con solo un `Recorder` el botón
//! parecía funcionar aunque `Actions::open_instance` no haga nada en la app.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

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

/// Instala un modpack desde el diálogo y lo da por terminado.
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
    // Un `Content` nuevo está en el intento 1.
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
