//! Fondos animados (Grafito y Sebaspi): van con un reloj propio a pocos
//! fotogramas por segundo, siguen el mismo recorrido que la escena quieta en
//! el mismo instante y se quedan quietos con la ventana oculta o sin foco, o
//! tras 60 s sin entrada (hasta el primer evento de ratón, teclado o foco).
//!
//! Un solo `#[test]` porque el backend de pruebas de Slint se inicia una vez
//! por proceso; cada caso usa una ventana nueva.

mod comun;
use comun::NoActions;

use std::cell::RefCell;
use std::rc::Rc;

use lcore::settings::CloseBehavior;
use shard_ui::controller::Controller;
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::Style;
use shard_ui::window::{Shell, apply_window_event};
use shard_ui::{Backdrop, MainWindow, Route, backdrop, fixtures};
use slint::ComponentHandle;
use slint::winit_030::winit::dpi::PhysicalPosition;
use slint::winit_030::winit::event::{DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent as Ev};

const GRAFITO_MS: u64 = 100;

fn sphere_ms() -> u64 {
    1000 / backdrop::SPHERE_FPS as u64
}

/// Ventana de 1280 × 800 en Instancias con el estilo dado. `animate` =
/// fondo con reloj (si no, quieto en `still-at`).
fn window(style: Style, animate: bool) -> (MainWindow, std::rc::Rc<Controller>) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ctl.appearance.set_prefs(UiPrefs {
        style,
        ..UiPrefs::default()
    });
    ctl.appearance.resized(1280.0, 800.0);
    // Después de las preferencias, que lo encienden (como en las escenas).
    ui.set_animate_background(animate);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    (ui, ctl)
}

/// Avanza el reloj simulado `ms` en pasos de `step` (los temporizadores
/// repetidos saltan como mucho una vez por paso). Antes corre los avisos de
/// cambios pendientes, como el bucle de eventos (arrancan los `Timer`).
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

/// Grafito quieto en `ms` (lo que pintan las escenas y los goldens).
fn grafito_still(ms: u64) -> Vec<u8> {
    let (ui, _ctl) = window(Style::Graphite, false);
    ui.set_background_still_at(ms as i64);
    advance(1000, 100);
    let s = snap(&ui);
    ui.hide().unwrap();
    s
}

/// Sebaspi con la esfera quieta en `ms`.
fn sebaspi_still(ms: u64) -> Vec<u8> {
    let (ui, ctl) = window(Style::Sebaspi, false);
    ctl.appearance.set_sphere_time(Some(ms as f64 / 1000.0));
    advance(1000, 100);
    let s = snap(&ui);
    ui.hide().unwrap();
    s
}

/// Grafito no pide un fotograma por vsync: después de pintar no quedan
/// animaciones activas (con `animation-tick()` las había siempre).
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

/// Mismo recorrido en función del tiempo: tras 3,7 s de reloj el fondo
/// animado es idéntico al quieto en 3,7 s.
fn grafito_mismo_recorrido() {
    // El reloj del proceso ya va por otro lado: cuenta el de la ventana.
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

/// La esfera avanza con su propio reloj: tras 15 pasos va por 15 × 66 ms.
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

/// Sin foco (detrás del juego, minimizada) u oculta en la bandeja, Grafito
/// se queda donde estaba; al volver sigue desde ahí.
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

    // Perdió el foco, se ocultó y vuelve sin que el sistema le dé el foco
    // (Windows, Wayland): se anima igual.
    ctl.appearance.set_focused(false);
    ctl.appearance.set_hidden(true);
    advance(1000, GRAFITO_MS);
    ctl.appearance.set_hidden(false);
    advance(300, GRAFITO_MS);
    // 700 + 1000 que avanzó grafito_still(700) con esta ventana animándose.
    let frozen = snap(&ui);
    assert!(
        frozen == grafito_still(2000),
        "al volver de la bandeja se anima aunque no tenga el foco"
    );

    // Tapada por completo (macOS, X11 sin compositor): también quieta.
    let (ui, ctl) = window(Style::Graphite, true);
    advance(500, GRAFITO_MS);
    ctl.appearance.set_occluded(true);
    advance(1000, GRAFITO_MS);
    ctl.appearance.set_occluded(false);
    advance(100, GRAFITO_MS);
    assert!(snap(&ui) == grafito_still(600), "tapada no avanza");
    ui.hide().unwrap();
}

/// La esfera de Sebaspi tampoco gira sin foco u oculta, y sigue después.
fn sebaspi_quieta_sin_foco_u_oculta() {
    let ms = sphere_ms();
    // Antes: pintarlas también avanza el reloj simulado.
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
    // Volver a pintar el fondo con la ventana oculta no la pone en marcha.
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

/// Un evento de winit que llega a la ventana, como lo manda `pause_background`.
fn evento(ctl: &Controller, ev: Ev) {
    apply_window_event(&ctl.appearance, &ev, || None);
}

/// Lo que hace el usuario con la ventana: mover el ratón, pulsar, rueda.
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

/// Grafito con la ventana enfocada y sin tocar nada se queda quieto a los
/// 60 s; el primer evento lo reanuda y vuelve a contar 60 s desde ahí.
fn grafito_quieto_sin_entrada() {
    for (nombre, ev) in entradas() {
        let (ui, ctl) = window(Style::Graphite, true);
        // Aún no: a los 59 s el fondo sigue moviéndose.
        advance(SIN_ENTRADA_MS - 1000, GRAFITO_MS);
        let antes = snap(&ui);
        advance(500, GRAFITO_MS);
        assert!(!quieto(&ui) && snap(&ui) != antes, "{nombre}: a los 59 s el fondo aún se mueve");
        // Pasado el minuto se para y no vuelve solo.
        advance(2000, GRAFITO_MS);
        assert!(quieto(&ui), "{nombre}: tras 60 s sin entrada el fondo está pausado");
        let parado = snap(&ui);
        advance(5000, GRAFITO_MS);
        assert!(snap(&ui) == parado, "{nombre}: pausado no se mueve");
        // El primer evento lo reanuda.
        evento(&ctl, ev.clone());
        assert!(!quieto(&ui), "{nombre}: un evento reanuda el fondo");
        advance(1000, GRAFITO_MS);
        assert!(snap(&ui) != parado, "{nombre}: reanudado se mueve");
        // Sigue contando desde el último evento: a los 50 s aún se mueve.
        advance(50_000, GRAFITO_MS);
        assert!(!quieto(&ui), "{nombre}: 50 s después del evento aún no se pausa");
        advance(11_000, GRAFITO_MS);
        assert!(quieto(&ui), "{nombre}: 60 s después del último evento se pausa otra vez");
        ui.hide().unwrap();
    }

    // Cada evento reinicia la cuenta: con uno cada 30 s no se pausa nunca.
    let (ui, ctl) = window(Style::Graphite, true);
    for _ in 0..4 {
        advance(30_000, GRAFITO_MS);
        evento(&ctl, entradas().remove(0).1);
        assert!(!quieto(&ui), "con entrada cada 30 s el fondo no se pausa");
    }
    // Lo que no es entrada del usuario no reinicia la cuenta.
    advance(40_000, GRAFITO_MS);
    evento(&ctl, Ev::Occluded(false));
    evento(&ctl, Ev::CursorLeft { device_id: DeviceId::dummy() });
    advance(21_000, GRAFITO_MS);
    assert!(quieto(&ui), "ni salir del ratón ni destapar la ventana cuentan como entrada");
    // Volver a enfocar sí.
    evento(&ctl, Ev::Focused(true));
    assert!(!quieto(&ui), "recuperar el foco reanuda el fondo");
    ui.hide().unwrap();
}

/// La esfera de Sebaspi también para su reloj a los 60 s sin entrada.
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

/// La ventana avisa al ocultarse en la bandeja (lo que pausa el fondo).
fn bandeja_avisa_al_ocultar() {
    // SAFETY: un solo hilo de test.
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
    grafito_sin_animacion_continua();
    grafito_mismo_recorrido();
    sebaspi_mismo_recorrido();
    grafito_quieto_sin_foco_u_oculto();
    sebaspi_quieta_sin_foco_u_oculta();
    grafito_quieto_sin_entrada();
    sebaspi_quieta_sin_entrada();
    bandeja_avisa_al_ocultar();
}
