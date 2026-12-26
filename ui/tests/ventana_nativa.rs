//! On macOS the window keeps the native frame (`Chrome.native`): the system draws the
//! traffic lights, the resize edges and fullscreen, so Shard hides its own window buttons
//! and edges and leaves the top-left corner free for the traffic lights. Linux and Windows
//! keep Shard's own title bar.
//!
//! What winit does with the frame (transparent title bar, fullsize content, fullscreen in
//! its own Space) is only seen on a real Mac; it was checked by hand there. Here: what Shard
//! draws in each mode.
//!
//! One `#[test]` with the Slint test backend (it starts once per process), plus one for the
//! fullscreen shortcut, which needs no window.
mod comun;
use comun::{by_id, settle};

use i_slint_backend_testing::ElementHandle;
use shard_ui::{Chrome, MainWindow};
use slint::ComponentHandle;

const BOTONES: [&str; 3] = ["Minimizar", "Maximizar", "Cerrar"];

fn botones_propios(ui: &MainWindow) -> usize {
    BOTONES
        .iter()
        .filter(|b| {
            ElementHandle::find_by_accessible_label(ui, b)
                .next()
                .is_some()
        })
        .count()
}

/// Top edge of the Shard mark in the rail.
fn marca_y(ui: &MainWindow) -> f32 {
    let marca = ElementHandle::find_by_accessible_label(ui, "Shard")
        .find(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Image))
        .expect("la marca de Shard en el raíl");
    marca.absolute_position().y
}

/// Left edge of "Saltar asistente" in the first-run wizard.
fn saltar_x(ui: &MainWindow) -> f32 {
    by_id(ui, "text-btn")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some("Saltar asistente"))
        .expect("Saltar asistente")
        .absolute_position()
        .x
}

#[test]
fn marco_del_sistema_solo_en_macos() {
    assert_eq!(
        shard_ui::window::native_frame(),
        cfg!(target_os = "macos"),
        "solo macOS conserva el marco del sistema"
    );

    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    shard_ui::i18n::select("es");
    ui.show().unwrap();
    settle();

    // Own frame (Linux, Windows): Shard's buttons and edges.
    ui.global::<Chrome>().set_native(false);
    settle();
    assert_eq!(botones_propios(&ui), 3, "barra propia con sus tres botones");
    let marca_propia = marca_y(&ui);

    // Native frame (macOS): no own buttons, the mark below the traffic lights.
    ui.global::<Chrome>().set_native(true);
    settle();
    assert_eq!(
        botones_propios(&ui),
        0,
        "en macOS los botones son los del sistema"
    );
    let marca_nativa = marca_y(&ui);
    assert!(
        marca_nativa >= marca_propia + 28.0,
        "la marca baja bajo los semáforos: {marca_propia} → {marca_nativa}"
    );

    // First run: "Saltar asistente" moves right of the traffic lights.
    ui.set_first_run(true);
    ui.global::<Chrome>().set_native(false);
    settle();
    let saltar_propio = saltar_x(&ui);
    ui.global::<Chrome>().set_native(true);
    settle();
    let saltar_nativo = saltar_x(&ui);
    assert!(
        saltar_nativo >= 80.0 && saltar_nativo >= saltar_propio + 80.0,
        "Saltar asistente queda a la derecha de los semáforos: {saltar_propio} → {saltar_nativo}"
    );
}

#[test]
fn ctrl_cmd_f_y_nada_mas_pide_pantalla_completa() {
    use shard_ui::window::is_fullscreen_shortcut as atajo;
    use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState as M, PhysicalKey};
    let f = PhysicalKey::Code(KeyCode::KeyF);
    let ctrl_cmd = M::CONTROL | M::SUPER;
    assert!(atajo(ctrl_cmd, true, false, f));
    // Released, repeated, another key or other modifiers: no.
    assert!(!atajo(ctrl_cmd, false, false, f));
    assert!(!atajo(ctrl_cmd, true, true, f));
    assert!(!atajo(
        ctrl_cmd,
        true,
        false,
        PhysicalKey::Code(KeyCode::KeyG)
    ));
    assert!(!atajo(M::SUPER, true, false, f), "Cmd+F es buscar");
    assert!(!atajo(M::CONTROL, true, false, f));
    assert!(!atajo(ctrl_cmd | M::SHIFT, true, false, f));
    assert!(!atajo(ctrl_cmd | M::ALT, true, false, f));
}
