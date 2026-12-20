//! Properties of "an old async response does not overwrite the new state" for Skins, with
//! the real UI (Slint's test backend). The user's actions are clicks on the controls and the
//! core's responses are delivered by the test in any order; the assertions are on what is
//! seen.
//!
//! One binary per screen and a single `#[test]`: Slint's test backend starts once per
//! process, and this way each binary takes a few seconds.

// Each binary uses only part of the common code.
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
