//! Animated backgrounds (Grafito and Sebaspi): they run on their own clock at a few frames
//! per second, follow the same path as the still scene at the same instant and stay still
//! with the window hidden or without focus, or after 60 s without input (until the first
//! mouse, keyboard or focus event). Grafito's rings only move when something turns their
//! clock on: the app leaves them still. Shard's background is plain: no shapes and no clock.
//!
//! A single `#[test]` because the Slint test backend starts once per process; each case
//! uses a new window.

mod comun;
use comun::NoActions;

use std::cell::RefCell;
use std::rc::Rc;

use lcore::settings::CloseBehavior;
use shard_ui::controller::Controller;
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::Style;
use shard_ui::window::{Shell, apply_window_event};
use shard_ui::{Backdrop, BackdropKind, MainWindow, Route, backdrop, fixtures};
use slint::ComponentHandle;
use slint::winit_030::winit::dpi::PhysicalPosition;
use slint::winit_030::winit::event::{DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent as Ev};

const GRAFITO_MS: u64 = 100;

fn sphere_ms() -> u64 {
    1000 / backdrop::SPHERE_FPS as u64
}

/// 1280 × 800 window on Instances with the given style, as the app leaves it.
fn window_as_app(style: Style) -> (MainWindow, std::rc::Rc<Controller>) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ctl.appearance.set_prefs(UiPrefs {
        style,
        ..UiPrefs::default()
    });
    ctl.appearance.resized(1280.0, 800.0);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    (ui, ctl)
}

/// The same window with Grafito's clock on (`animate`) or off (still at `still-at`).
fn window(style: Style, animate: bool) -> (MainWindow, std::rc::Rc<Controller>) {
    let (ui, ctl) = window_as_app(style);
    ui.set_animate_background(animate);
    (ui, ctl)
}

/// Advances the simulated clock `ms` in steps of `step` (repeating timers fire at most once
/// per step). First it runs the pending change notifications, like the event loop (the
/// `Timer` objects start).
fn advance(ms: u64, step: u64) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    for _ in 0..ms / step {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(step);
    }
}

fn snap(ui: &MainWindow) -> Vec<u8> {
    ui.window()
        .take_snapshot()
        .expect("captura")
        .as_bytes()
        .to_vec()
}

/// Grafito still at `ms` (what the scenes and the goldens paint).
fn grafito_still(ms: u64) -> Vec<u8> {
    let (ui, _ctl) = window(Style::Graphite, false);
    ui.set_background_still_at(ms as i64);
    advance(1000, 100);
    let s = snap(&ui);
    ui.hide().unwrap();
    s
}

/// Sebaspi with the sphere still at `ms`.
fn sebaspi_still(ms: u64) -> Vec<u8> {
    let (ui, ctl) = window(Style::Sebaspi, false);
    ctl.appearance.set_sphere_time(Some(ms as f64 / 1000.0));
    advance(1000, 100);
    let s = snap(&ui);
    ui.hide().unwrap();
    s
}

/// Time until the next timer of the process wants to run (`None` = no timer).
fn next_timer() -> Option<std::time::Duration> {
    slint::platform::duration_until_next_timer_update()
}

/// Shard paints the page colour and nothing else: no background clock wakes the app and
/// the window does not change with time, even with the animated background turned on.
fn shard_plano_sin_reloj() {
    // Control: Grafito's rings tick every 100 ms.
    let (ui, _ctl) = window(Style::Graphite, true);
    advance(1000, GRAFITO_MS);
    assert!(
        next_timer().is_some_and(|d| d.as_millis() <= GRAFITO_MS as u128),
        "control: Grafito's clock is running"
    );
    ui.hide().unwrap();
    drop(ui);
    advance(0, 1);

    let (ui, _ctl) = window(Style::Shard, true);
    assert_eq!(ui.global::<Backdrop>().get_kind(), BackdropKind::Plain);
    advance(1000, GRAFITO_MS);
    let start = snap(&ui);
    assert!(
        next_timer().is_none_or(|d| d.as_secs() >= 1),
        "Shard runs no background clock (next timer in {:?})",
        next_timer()
    );
    assert!(!ui.window().has_active_animations());
    advance(5000, GRAFITO_MS);
    assert!(snap(&ui) == start, "Shard's background does not move");
    ui.hide().unwrap();
}

/// The app leaves Grafito's rings still: no 100 ms clock and the window does not change.
fn grafito_quieto_en_la_app() {
    let (ui, _ctl) = window_as_app(Style::Graphite);
    assert_eq!(ui.global::<Backdrop>().get_kind(), BackdropKind::Atmosphere);
    assert!(!ui.get_animate_background());
    advance(1000, GRAFITO_MS);
    let start = snap(&ui);
    assert!(
        next_timer().is_none_or(|d| d.as_secs() >= 1),
        "Grafito runs no background clock (next timer in {:?})",
        next_timer()
    );
    advance(5000, GRAFITO_MS);
    assert!(snap(&ui) == start, "Grafito's rings do not move");
    ui.hide().unwrap();
}

/// Grafito does not request a frame per vsync: after painting there are no active
/// animations (with `animation-tick()` there always were).
fn grafito_sin_animacion_continua() {
    let (ui, _ctl) = window(Style::Graphite, false);
    advance(1000, 100);
    snap(&ui);
    assert!(
        !ui.window().has_active_animations(),
        "control: con el fondo quieto no hay nada animado"
    );
    ui.hide().unwrap();

    let (ui, _ctl) = window(Style::Graphite, true);
    advance(1000, 100);
    snap(&ui);
    assert!(
        !ui.window().has_active_animations(),
        "Grafito no debe redibujar en cada vuelta"
    );
    ui.hide().unwrap();
}

/// Same path as a function of time: after 3.7 s of clock the animated background is
/// identical to the still one at 3.7 s.
fn grafito_mismo_recorrido() {
    // The process clock already goes elsewhere: the window's counts.
    advance(1250, 250);
    let (ui, _ctl) = window(Style::Graphite, true);
    let start = snap(&ui);
    advance(3700, GRAFITO_MS);
    let moved = snap(&ui);
    ui.hide().unwrap();
    assert_ne!(start, moved, "el fondo se mueve");
    assert!(
        moved == grafito_still(3700),
        "a 3,7 s el fondo animado coincide con el quieto en 3,7 s"
    );
}

/// The sphere advances with its own clock: after 15 steps it is at 15 × 66 ms.
fn sebaspi_mismo_recorrido() {
    let (ui, _ctl) = window(Style::Sebaspi, true);
    let start = snap(&ui);
    advance(15 * sphere_ms(), sphere_ms());
    let moved = snap(&ui);
    ui.hide().unwrap();
    assert_ne!(start, moved, "la esfera gira");
    assert!(
        moved == sebaspi_still(15 * sphere_ms()),
        "la esfera va por 15 pasos de su reloj"
    );
}

/// Without focus (behind the game, minimized) or hidden in the tray, Grafito stays where it
/// was; on return it continues from there.
fn grafito_quieto_sin_foco_u_oculto() {
    advance(1250, 250);
    let (ui, ctl) = window(Style::Graphite, true);
    advance(1000, GRAFITO_MS);
    ctl.appearance.set_focused(false);
    let paused = snap(&ui);
    advance(2000, GRAFITO_MS);
    assert!(snap(&ui) == paused, "sin foco el fondo no se mueve");
    ctl.appearance.set_focused(true);
    advance(300, GRAFITO_MS);
    assert!(
        snap(&ui) == grafito_still(1300),
        "con el foco sigue desde donde estaba"
    );

    let (ui, ctl) = window(Style::Graphite, true);
    advance(500, GRAFITO_MS);
    ctl.appearance.set_hidden(true);
    let paused = snap(&ui);
    advance(2000, GRAFITO_MS);
    assert!(
        snap(&ui) == paused,
        "oculta en la bandeja el fondo no se mueve"
    );
    ctl.appearance.set_hidden(false);
    advance(200, GRAFITO_MS);
    assert!(
        snap(&ui) == grafito_still(700),
        "al volver de la bandeja sigue desde donde estaba"
    );

    // It lost the focus, was hidden and comes back without the system giving it the focus
    // (Windows, Wayland): it animates all the same.
    ctl.appearance.set_focused(false);
    ctl.appearance.set_hidden(true);
    advance(1000, GRAFITO_MS);
    ctl.appearance.set_hidden(false);
    advance(300, GRAFITO_MS);
    // 700 + 1000 that grafito_still(700) advanced with this window animating.
    let frozen = snap(&ui);
    assert!(
        frozen == grafito_still(2000),
        "al volver de la bandeja se anima aunque no tenga el foco"
    );

    // Fully covered (macOS, X11 without a compositor): also still.
    let (ui, ctl) = window(Style::Graphite, true);
    advance(500, GRAFITO_MS);
    ctl.appearance.set_occluded(true);
    advance(1000, GRAFITO_MS);
    ctl.appearance.set_occluded(false);
    advance(100, GRAFITO_MS);
    assert!(snap(&ui) == grafito_still(600), "tapada no avanza");
    ui.hide().unwrap();
}

/// The Sebaspi sphere does not spin without focus or hidden either, and continues after.
fn sebaspi_quieta_sin_foco_u_oculta() {
    let ms = sphere_ms();
    // Before: painting them also advances the simulated clock.
    let [s15, s16, s17] = [15, 16, 17].map(|n| sebaspi_still(n * ms));
    let (ui, ctl) = window(Style::Sebaspi, true);
    advance(10 * ms, ms);
    ctl.appearance.set_focused(false);
    let paused = snap(&ui);
    advance(1000, ms);
    assert!(snap(&ui) == paused, "sin foco la esfera no gira");
    ctl.appearance.set_focused(true);
    advance(5 * ms, ms);
    assert!(snap(&ui) == s15, "con el foco sigue desde donde estaba");

    ctl.appearance.set_hidden(true);
    advance(1000, ms);
    ctl.appearance.set_hidden(false);
    advance(ms, ms);
    assert!(snap(&ui) == s16, "oculta no gira");
    // Painting the background again with the window hidden does not start it.
    ctl.appearance.set_hidden(true);
    ctl.appearance.set_prefs(UiPrefs {
        style: Style::Sebaspi,
        ..UiPrefs::default()
    });
    advance(1000, ms);
    ctl.appearance.set_hidden(false);
    advance(ms, ms);
    assert!(snap(&ui) == s17, "oculta no gira ni al repintar el fondo");
    ui.hide().unwrap();
}

/// A winit event that reaches the window, as `pause_background` sends it.
fn evento(ctl: &Controller, ev: Ev) {
    apply_window_event(&ctl.appearance, &ev, || None);
}

/// What the user does with the window: move the mouse, press, wheel.
fn entradas() -> Vec<(&'static str, Ev)> {
    let device_id = DeviceId::dummy();
    vec![
        ("mover el ratón", Ev::CursorMoved { device_id, position: PhysicalPosition::new(40.0, 40.0) }),
        ("pulsar", Ev::MouseInput { device_id, state: ElementState::Pressed, button: MouseButton::Left }),
        ("rueda", Ev::MouseWheel { device_id, delta: MouseScrollDelta::LineDelta(0.0, 1.0), phase: TouchPhase::Moved }),
    ]
}

const SIN_ENTRADA_MS: u64 = 60_000;

fn quieto(ui: &MainWindow) -> bool {
    ui.global::<Backdrop>().get_paused()
}

/// Grafito with the window focused and nothing touched stops at 60 s; the first event
/// resumes it and it counts 60 s again from there.
fn grafito_quieto_sin_entrada() {
    for (nombre, ev) in entradas() {
        let (ui, ctl) = window(Style::Graphite, true);
        // Not yet: at 59 s the background is still moving.
        advance(SIN_ENTRADA_MS - 1000, GRAFITO_MS);
        let antes = snap(&ui);
        advance(500, GRAFITO_MS);
        assert!(!quieto(&ui) && snap(&ui) != antes, "{nombre}: a los 59 s el fondo aún se mueve");
        // After the minute it stops and does not come back by itself.
        advance(2000, GRAFITO_MS);
        assert!(quieto(&ui), "{nombre}: tras 60 s sin entrada el fondo está pausado");
        let parado = snap(&ui);
        advance(5000, GRAFITO_MS);
        assert!(snap(&ui) == parado, "{nombre}: pausado no se mueve");
        // The first event resumes it.
        evento(&ctl, ev.clone());
        assert!(!quieto(&ui), "{nombre}: un evento reanuda el fondo");
        advance(1000, GRAFITO_MS);
        assert!(snap(&ui) != parado, "{nombre}: reanudado se mueve");
        // It keeps counting from the last event: at 50 s it still moves.
        advance(50_000, GRAFITO_MS);
        assert!(!quieto(&ui), "{nombre}: 50 s después del evento aún no se pausa");
        advance(11_000, GRAFITO_MS);
        assert!(quieto(&ui), "{nombre}: 60 s después del último evento se pausa otra vez");
        ui.hide().unwrap();
    }

    // Each event restarts the count: with one every 30 s it never pauses.
    let (ui, ctl) = window(Style::Graphite, true);
    for _ in 0..4 {
        advance(30_000, GRAFITO_MS);
        evento(&ctl, entradas().remove(0).1);
        assert!(!quieto(&ui), "con entrada cada 30 s el fondo no se pausa");
    }
    // What is not user input does not restart the count.
    advance(40_000, GRAFITO_MS);
    evento(&ctl, Ev::Occluded(false));
    evento(&ctl, Ev::CursorLeft { device_id: DeviceId::dummy() });
    advance(21_000, GRAFITO_MS);
    assert!(quieto(&ui), "ni salir del ratón ni destapar la ventana cuentan como entrada");
    // Focusing again does.
    evento(&ctl, Ev::Focused(true));
    assert!(!quieto(&ui), "recuperar el foco reanuda el fondo");
    ui.hide().unwrap();
}

/// The Sebaspi sphere also stops its clock after 60 s without input.
fn sebaspi_quieta_sin_entrada() {
    let ms = sphere_ms();
    let (ui, ctl) = window(Style::Sebaspi, true);
    advance(SIN_ENTRADA_MS - 1000, ms);
    let antes = snap(&ui);
    advance(10 * ms, ms);
    assert!(snap(&ui) != antes, "a los 59 s la esfera aún gira");
    advance(2000, ms);
    let parada = snap(&ui);
    advance(3000, ms);
    assert!(snap(&ui) == parada, "tras 60 s sin entrada la esfera no gira");
    evento(&ctl, entradas().remove(0).1);
    advance(5 * ms, ms);
    assert!(snap(&ui) != parada, "un evento la hace girar de nuevo");
    ui.hide().unwrap();
}

/// The window notifies when hiding in the tray (what pauses the background).
fn bandeja_avisa_al_ocultar() {
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("SHARD_TRAY", "1") };
    let (ui, _ctl) = window(Style::Graphite, true);
    let shell = Shell::new(&ui, CloseBehavior::Tray, None);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    shell.on_shown(move |shown| s.borrow_mut().push(shown));
    ui.invoke_close_requested();
    assert!(!ui.window().is_visible());
    assert_eq!(*seen.borrow(), [false]);
    drop(shell);
}

#[test]
fn fondos_animados() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    shard_plano_sin_reloj();
    grafito_quieto_en_la_app();
    grafito_sin_animacion_continua();
    grafito_mismo_recorrido();
    sebaspi_mismo_recorrido();
    grafito_quieto_sin_foco_u_oculto();
    sebaspi_quieta_sin_foco_u_oculta();
    grafito_quieto_sin_entrada();
    sebaspi_quieta_sin_entrada();
    bandeja_avisa_al_ocultar();
}
