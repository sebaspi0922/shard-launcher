//! "An old async response does not overwrite the new state" for Mundos and Capturas, with the
//! real UI (Slint's test backend). The core's answers are delivered by the test out of order;
//! the assertions are on what is seen.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

// Each binary uses only part of the common code.
#[allow(dead_code)]
#[path = "prop_asincronas/comun.rs"]
mod comun;
#[path = "prop_asincronas/mundos_capturas.rs"]
mod mundos_capturas;

#[test]
fn mundos_y_capturas_asincronas() {
    comun::iniciar_backend();
    mundos_capturas::mundos_respuesta_vieja();
    mundos_capturas::capturas_respuesta_vieja();
    let worlds = std::panic::catch_unwind(mundos_capturas::mundos_lectura_anterior_al_cambio);
    let shots = std::panic::catch_unwind(mundos_capturas::capturas_lectura_anterior_al_borrado);
    assert!(worlds.is_ok() && shots.is_ok());
}
