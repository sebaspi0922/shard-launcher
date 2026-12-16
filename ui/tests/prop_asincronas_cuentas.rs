//! Propiedades de «una respuesta asíncrona vieja no pisa el estado nuevo» de
//! las cuentas, con la UI de verdad (backend de pruebas de Slint). Las acciones del
//! usuario son clics sobre los controles y las respuestas del núcleo las
//! entrega el test en cualquier orden; las aserciones son sobre lo que se ve.
//!
//! Un binario por pantalla y un solo `#[test]`: el backend de pruebas de Slint
//! se inicia una vez por proceso, y así cada binario tarda unos pocos segundos.

// Cada binario usa solo parte de lo común.
#[allow(dead_code)]
#[path = "prop_asincronas/comun.rs"]
mod comun;
#[path = "prop_asincronas/cuentas.rs"]
mod cuentas;

#[test]
fn cuentas_asincronas() {
    comun::iniciar_backend();
    cuentas::alta_offline_viejas();
    cuentas::login_caducar_no_aborta();
}
