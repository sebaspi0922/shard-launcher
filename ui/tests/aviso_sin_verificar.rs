//! Una descarga que el Maven no deja verificar (`Event::Notice`) se ve como
//! una línea en la tarjeta de Inicio mientras la instancia se prepara, en el
//! idioma de la app, y desaparece al pasar a «Iniciando».
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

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

    // «Iniciando»: la preparación acabó y la línea se va.
    ctl.launch_done(&id, Ok(5));
    assert_eq!(heroe().launch.notice, "");
}
