//! Propiedades de «una respuesta asíncrona vieja no pisa el estado nuevo» de
//! la Papelera, con la UI de verdad (backend de pruebas de Slint). Las acciones
//! del usuario son clics sobre los controles y las respuestas del núcleo las
//! entrega el test en cualquier orden; las aserciones son sobre lo que se ve.
//!
//! Un binario por pantalla y un solo `#[test]`: el backend de pruebas de Slint
//! se inicia una vez por proceso, y así cada binario tarda unos pocos segundos.

// Cada binario usa solo parte de lo común.
#[allow(dead_code)]
#[path = "prop_asincronas/comun.rs"]
mod comun;
#[path = "prop_asincronas/papelera.rs"]
mod papelera;

#[test]
fn papelera_asincrona() {
    comun::iniciar_backend();
    papelera::dos_borrados_y_respuesta_vieja();
    papelera::lista_de_la_ultima_lectura();
}
