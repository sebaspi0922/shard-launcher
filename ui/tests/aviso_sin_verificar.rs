//! A download that Maven does not let be verified (`Event::Notice`) is seen as a line on the
//! Home card while the instance is getting ready, in the app's language, and disappears on
//! moving to «Iniciando».
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::NoActions;

use lcore::events::{Event, NoticeKind};
use shard_ui::controller::Controller;
use shard_ui::fixtures::sample_instances;
use shard_ui::{HomeState, MainWindow};
use slint::ComponentHandle;

fn aviso(target: &str) -> Event {
    Event::Notice {
        task_id: 7,
        stage: "libraries".into(),
        kind: NoticeKind::UnverifiedDownload,
        target: target.into(),
    }
}

#[test]
fn el_aviso_de_descarga_sin_verificar_sale_en_la_tarjeta() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| 1_700_000_000), Box::new(NoActions));
    ctl.set_instances(sample_instances());
    let heroe = || ui.global::<HomeState>().get_hero();
    let id = heroe().id.to_string();
    assert_eq!(heroe().launch.notice, "", "sin lanzar no hay línea");

    ctl.play(&id);
    ctl.on_event(&aviso("https://maven.ejemplo/org/q/lib-1.jar"));
    assert_eq!(
        heroe().launch.notice,
        "No se pudo verificar lib-1.jar: Maven no publica su SHA-1."
    );

    ctl.on_event(&aviso("https://maven.ejemplo/org/q/otra-2.jar"));
    ctl.on_event(&aviso("https://maven.ejemplo/org/q/mas-3.jar"));
    assert_eq!(
        heroe().launch.notice,
        "No se pudo verificar lib-1.jar y 2 más: Maven no publica su SHA-1."
    );

    ctl.set_language("en");
    ctl.on_event(&aviso("https://maven.ejemplo/org/q/mas-4.jar"));
    assert_eq!(
        heroe().launch.notice,
        "Couldn’t verify lib-1.jar and 3 more: Maven doesn’t publish its SHA-1."
    );

    // «Iniciando»: the preparation finished and the line goes away.
    ctl.launch_done(&id, Ok(5));
    assert_eq!(heroe().launch.notice, "");
}
