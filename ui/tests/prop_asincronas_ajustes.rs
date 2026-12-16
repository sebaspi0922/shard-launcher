//! Propiedades de «una respuesta asíncrona vieja no pisa el estado nuevo» de
//! Ajustes, con la UI de verdad (backend de pruebas de Slint). Las acciones del
//! usuario son clics sobre los controles y las respuestas del núcleo las
//! entrega el test en cualquier orden; las aserciones son sobre lo que se ve.
//!
//! Un binario por pantalla y un solo `#[test]`: el backend de pruebas de Slint
//! se inicia una vez por proceso, y así cada binario tarda unos pocos segundos.

// Cada binario usa solo parte de lo común.
#[path = "prop_asincronas/ajustes.rs"]
mod ajustes;
#[allow(dead_code)]
#[path = "prop_asincronas/comun.rs"]
mod comun;

#[test]
fn ajustes_asincronos() {
    comun::iniciar_backend();
    ajustes::lecturas_y_guardados_viejos();
}
