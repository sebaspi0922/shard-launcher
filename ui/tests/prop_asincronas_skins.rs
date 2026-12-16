//! Propiedades de «una respuesta asíncrona vieja no pisa el estado nuevo» de
//! Skins, con la UI de verdad (backend de pruebas de Slint). Las acciones del
//! usuario son clics sobre los controles y las respuestas del núcleo las
//! entrega el test en cualquier orden; las aserciones son sobre lo que se ve.
//!
//! Un binario por pantalla y un solo `#[test]`: el backend de pruebas de Slint
//! se inicia una vez por proceso, y así cada binario tarda unos pocos segundos.

// Cada binario usa solo parte de lo común.
#[allow(dead_code)]
#[path = "prop_asincronas/comun.rs"]
mod comun;
#[path = "prop_asincronas/skins.rs"]
mod skins;

#[test]
fn skins_asincronas() {
    comun::iniciar_backend();
    skins::respuestas_viejas();
    skins::texturas_que_fallaron();
    skins::huella_del_visor();
}
