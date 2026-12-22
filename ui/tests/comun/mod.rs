//! Helpers shared by the tests in `ui/tests/` (`mod comun;`).

#![allow(dead_code)]

pub mod teclado;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use i_slint_backend_testing::{ElementHandle, ElementRoot};
use lcore::instance::{GameVersion, LoaderKind};
use shard_ui::controller::Actions;
use shard_ui::instances::Record;
use shard_ui::trash::Trashed;
use shard_ui::{MainWindow, fixtures};
use slint::ComponentHandle;
use slint::platform::{PointerEventButton, WindowEvent};

/// `Actions` that does nothing, for the tests that do not look at these actions.
pub struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

/// Runs the event loop until `cond` holds (10 s at most).
pub fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    wait_hasta(what, 10, cond);
}

/// Like [`wait`], with a cap of `secs` seconds.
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
            // A single `quit` per wait: with a slow machine the timer may fire again before the
            // loop exits, and that extra `quit` would make the next wait return instantly.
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
    // And if a `quit` from another wait arrives, it waits again: this one ends only when its
    // own timer decides.
    while !done.get() {
        slint::run_event_loop().unwrap();
    }
    assert!(ok.get(), "no llegó: {what}");
}

/// The accessible elements with that id, in order of appearance.
pub fn by_id(ui: &MainWindow, id: &str) -> Vec<ElementHandle> {
    let id = id.to_owned();
    ui.root_element()
        .query_descendants()
        .match_predicate(move |e| e.accessible_id().as_deref() == Some(id.as_str()))
        .find_all()
}

/// The first element with that accessible label.
pub fn by_label(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay «{label}»"))
}

pub fn click(e: &ElementHandle) {
    e.mock_single_click(PointerEventButton::Left);
}

/// Like [`click`], and lets a [`settle`] pass (what most of the tests' local `click`
/// helpers did).
pub fn click_y_settle(e: &ElementHandle) {
    click(e);
    settle();
}

/// Deja pasar 500 ms de reloj simulado (animaciones, avisos, temporizadores).
pub fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);
}

/// Presses and releases a key (or a character) on the window's focus.
pub fn key(ui: &MainWindow, text: slint::SharedString) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

/// Types `text` character by character and lets a [`settle`] pass.
pub fn type_text(ui: &MainWindow, text: &str) {
    for ch in text.chars() {
        key(ui, ch.to_string().into());
    }
    settle();
}

/// Types `text` and Enter, character by character, on the window's focus.
pub fn type_line(ui: &MainWindow, text: &str) {
    for ch in text.chars().chain(['\n']) {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

pub fn game(loader: LoaderKind, mc: &str, loader_version: Option<&str>) -> GameVersion {
    GameVersion {
        mc: mc.into(),
        loader,
        loader_version: loader_version.map(Into::into),
        extra: Default::default(),
    }
}

/// The game that [`mixta`] sets on its two instances that are not Java.
pub fn juego_de(id: &str) -> Option<GameVersion> {
    match id {
        "survival-amigos" => Some(game(
            LoaderKind::Bedrock,
            "latest",
            Some("bedrock_on_linux"),
        )),
        "skyblock-tecnico" => Some(game(
            LoaderKind::Horizon,
            "26.3",
            Some("nightly-2026-12-13-7ec3f5b"),
        )),
        _ => None,
    }
}

/// Three Java (Create, Vanilla puro, Pruebas de shaders), a Bedrock with BedrockOnLinux
/// (Survival con amigos) and a Horizon with a nightly (Skyblock técnico).
pub fn mixta() -> Vec<Record> {
    fixtures::sample_instances()
        .into_iter()
        .map(|r| match juego_de(&r.id) {
            Some(g) => {
                let mut d = fixtures::detail::sample_detail(&r.id).unwrap();
                d.instance.game = g;
                Record::from(d.instance)
            }
            None => r,
        })
        .collect()
}

/// Trash with one instance of each edition, taken from [`mixta`], most recent first: Java with
/// 27 days left, Horizon with 2 and Bedrock with none.
pub fn papelera_mixta() -> Vec<Trashed> {
    let library = mixta();
    [
        ("create-aeronautica", 3),
        ("skyblock-tecnico", 28),
        ("survival-amigos", 30),
    ]
    .map(|(id, days)| {
        let deleted_at = fixtures::NOW - days * 86_400;
        Trashed {
            trash_id: format!("{id}~{deleted_at}"),
            instance: library.iter().find(|r| r.id == id).unwrap().clone(),
            deleted_at,
        }
    })
    .into()
}
