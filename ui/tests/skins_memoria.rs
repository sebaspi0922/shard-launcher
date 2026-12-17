//! Al salir de Skins la interfaz suelta el búfer de profundidad del visor
//! (hasta 32 MB en el hilo de la UI); al volver, la imagen sale igual.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
use comun::NoActions;

use shard_ui::controller::Controller;
use shard_ui::fixtures;
use shard_ui::skin::sample_skin;
use shard_ui::skin_mesh::{DEFAULT_CAMERA, profundidad_retenida, render_buffer};
use shard_ui::{MainWindow, Route};

fn pintar() -> Vec<u8> {
    let textura = sample_skin();
    render_buffer(
        &textura,
        None,
        false,
        DEFAULT_CAMERA,
        300.0,
        420.0,
        2.0,
        true,
    )
    .as_bytes()
    .to_vec()
}

fn ir_a(ui: &MainWindow, ruta: Route) {
    ui.set_route(ruta);
    ui.invoke_route_changed(ruta);
}

#[test]
fn salir_de_skins_suelta_la_profundidad_y_la_imagen_no_cambia() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let _ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));

    ir_a(&ui, Route::Skins);
    let con_skins = pintar();
    assert!(
        profundidad_retenida() > 0,
        "el visor debe guardar el búfer entre fotogramas"
    );

    // Seguir en Skins no lo suelta.
    let antes = profundidad_retenida();
    ir_a(&ui, Route::Skins);
    assert_eq!(profundidad_retenida(), antes);

    for ruta in [
        Route::Home,
        Route::Instances,
        Route::Content,
        Route::Settings,
    ] {
        ir_a(&ui, Route::Skins);
        pintar();
        assert!(profundidad_retenida() > 0);
        ir_a(&ui, ruta);
        assert_eq!(
            profundidad_retenida(),
            0,
            "al salir de Skins no debe quedar nada reservado"
        );
    }

    // Al volver se reserva otra vez y se pinta lo mismo, píxel a píxel.
    ir_a(&ui, Route::Skins);
    assert!(
        pintar() == con_skins,
        "la imagen cambió tras soltar el búfer"
    );
}
