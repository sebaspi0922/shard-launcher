//! Ayudas compartidas por los tests de `ui/tests/` (`mod comun;`).

#![allow(dead_code)]

pub mod teclado;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use i_slint_backend_testing::{ElementHandle, ElementRoot};
use shard_ui::MainWindow;
use shard_ui::controller::Actions;
use slint::ComponentHandle;
use slint::platform::{PointerEventButton, WindowEvent};

/// `Actions` que no hace nada, para los tests que no miran estas acciones.
pub struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

/// Corre el bucle de eventos hasta que `cond` se cumpla (10 s como mucho).
pub fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    wait_hasta(what, 10, cond);
}

/// Como [`wait`], con `secs` segundos de tope.
pub fn wait_hasta(what: &str, secs: u64, cond: impl Fn() -> bool + 'static) {
    let start = Instant::now();
    let timer = slint::Timer::default();
    let ok = Rc::new(Cell::new(false));
    let ok2 = ok.clone();
    let done = Rc::new(Cell::new(false));
    let done_tick = done.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(10),
        move || {
            // Un solo `quit` por espera: con la máquina lenta el timer puede
            // saltar otra vez antes de que el bucle salga, y ese `quit` de más
            // haría volver al instante la siguiente espera.
            if done_tick.get() {
                return;
            }
            if cond() {
                done_tick.set(true);
                ok2.set(true);
                let _ = slint::quit_event_loop();
            } else if start.elapsed() > Duration::from_secs(secs) {
                done_tick.set(true);
                let _ = slint::quit_event_loop();
            }
        },
    );
    // Y si llega un `quit` de otra espera, se vuelve a esperar: esta solo
    // termina cuando su propio timer lo decide.
    while !done.get() {
        slint::run_event_loop().unwrap();
    }
    assert!(ok.get(), "no llegó: {what}");
}

/// Los elementos accesibles con ese id, en orden de aparición.
pub fn by_id(ui: &MainWindow, id: &str) -> Vec<ElementHandle> {
    let id = id.to_owned();
    ui.root_element()
        .query_descendants()
        .match_predicate(move |e| e.accessible_id().as_deref() == Some(id.as_str()))
        .find_all()
}

/// El primer elemento con esa etiqueta accesible.
pub fn by_label(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay «{label}»"))
}

pub fn click(e: &ElementHandle) {
    e.mock_single_click(PointerEventButton::Left);
}

/// Como [`click`], y deja pasar un [`settle`] (lo que hacían la mayoría de
/// los `click` locales de los tests).
pub fn click_y_settle(e: &ElementHandle) {
    click(e);
    settle();
}

/// Deja pasar 500 ms de reloj simulado (animaciones, avisos, temporizadores).
pub fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);
}

/// Pulsa y suelta una tecla (o un carácter) sobre el foco de la ventana.
pub fn key(ui: &MainWindow, text: slint::SharedString) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

/// Teclea `text` carácter a carácter y deja pasar un [`settle`].
pub fn type_text(ui: &MainWindow, text: &str) {
    for ch in text.chars() {
        key(ui, ch.to_string().into());
    }
    settle();
}

/// Teclea `text` y Intro, carácter a carácter, sobre el foco de la ventana.
pub fn type_line(ui: &MainWindow, text: &str) {
    for ch in text.chars().chain(['\n']) {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}
