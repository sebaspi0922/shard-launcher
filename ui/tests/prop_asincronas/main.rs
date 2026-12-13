//! Propiedades de «una respuesta asíncrona vieja no pisa el estado nuevo» con
//! la UI de verdad (backend de pruebas de Slint). Las acciones del usuario son
//! clics sobre los controles y las respuestas del núcleo las entrega el test en
//! cualquier orden; las aserciones son sobre lo que se ve.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por proceso.

mod ajustes;
mod comun;
mod contenido;
mod cuentas;
mod doctor;
mod skins;

#[test]
fn respuestas_asincronas() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    cuentas::alta_offline_viejas();
    cuentas::login_caducar_no_aborta();
    skins::respuestas_viejas();
    skins::texturas_que_fallaron();
    skins::huella_del_visor();
    doctor::respuestas_viejas();
    contenido::versiones_de_la_ficha();
    ajustes::lecturas_y_guardados_viejos();
}
