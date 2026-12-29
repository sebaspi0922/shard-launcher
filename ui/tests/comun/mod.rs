//! Helpers shared by the tests in `ui/tests/` (`mod comun;`).

#![allow(dead_code)]

pub mod teclado;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use lcore::instance::{GameVersion, LoaderKind};
use proptest::test_runner::{Config, RngSeed};
use shard_ui::controller::{Actions, Controller};
use shard_ui::create_instance::{Engine, EngineInstall};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::{Phase, Record};
use shard_ui::trash::Trashed;
use shard_ui::{InstanceTab, MainWindow, Route};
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

/// Test backend with the real software renderer, simulated time and no threads.
pub fn plataforma() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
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

/// The elements with that accessible label, in order of appearance.
pub fn all_by_label(ui: &MainWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label).collect()
}

/// The first element with that accessible label.
pub fn by_label(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay «{label}»"))
}

/// Chooses `name` in the language selector, that of Settings or that of the first run.
pub fn pick_language(ui: &MainWindow, name: &str) {
    let labels = shard_ui::i18n::LANGS.map(|l| shard_ui::i18n::text(l, "settingsLanguage"));
    let button = by_id(ui, "select")
        .into_iter()
        .chain(by_id(ui, "choice"))
        .find(|e| {
            labels
                .iter()
                .any(|l| e.accessible_label().as_deref() == Some(l))
        })
        .expect("the language selector");
    button.mock_single_click(PointerEventButton::Left);
    let option = by_id(ui, "select-option")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some(name))
        .unwrap_or_else(|| panic!("no language «{name}»"));
    // As a screen reader does: the menu may have it under its scroll.
    option.invoke_accessible_default_action();
    settle();
}

/// The button with that text in the open dialog.
pub fn boton_del_dialogo(ui: &MainWindow, texto: &str) -> ElementHandle {
    by_id(ui, "dialog")
        .first()
        .expect("un diálogo abierto")
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some(texto))
        .unwrap_or_else(|| panic!("no hay botón «{texto}» en el diálogo"))
}

/// `id` running, from the instances of one edition: its card, its header and the title bar
/// say Parar, and accepting asks to stop that one.
pub fn la_partida_se_para(lista: Vec<Record>, id: &str) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let k = lista.iter().position(|r| r.id == id).expect("la instancia");
    let nombre = lista[k].name.clone();
    // BedrockOnLinux may close it without saving: the question does not promise otherwise.
    let aviso = match lista[k].edition.as_str() {
        "bedrock" => "stopBodyBedrock",
        _ => "stopBody",
    };
    ctl.set_instances(lista);
    ctl.set_phase(id, Phase::Running);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    settle();
    assert_eq!(ui.get_activity().name, nombre);
    let abre = by_id(&ui, "pill-open")[0].accessible_label().unwrap();
    assert!(abre.starts_with(&nombre), "{abre}");
    let texto = |boton: &str, k: usize| by_id(&ui, boton)[k].accessible_label().unwrap();
    // The sample list is already in the order of the cards.
    assert_eq!(texto("card-play", k), "Parar");
    detail.open(id, Some(InstanceTab::Settings));
    settle();
    assert_eq!(texto("header-play", 0), "Parar");
    rec.take();
    for boton in ["header-play", "pill-stop"] {
        click_y_settle(&by_id(&ui, boton)[0]);
        assert!(rec.take().is_empty(), "{boton}: antes pregunta");
        by_label(&ui, &shard_ui::i18n::text("es", aviso));
        click_y_settle(&boton_del_dialogo(&ui, "Parar"));
        assert_eq!(rec.take(), [format!("stop {id}")], "{boton}");
        assert_eq!(texto(boton, 0), "Parando…");
        ctl.stop_done(id, Ok(false));
        settle();
    }
    ui.hide().unwrap();
}

pub fn click(e: &ElementHandle) {
    e.mock_single_click(PointerEventButton::Left);
}

/// Moves the pointer to (`x`, `y`) and clicks.
pub fn click_at(ui: &MainWindow, (x, y): (f32, f32)) {
    let position = slint::LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        ui.window().dispatch_event(event);
    }
}

/// Two clicks on the same point, 450 ms apart, and a [`settle`]: a slow double click, that Windows
/// still counts as one (up to 500 ms).
pub fn double_click_at(ui: &MainWindow, point: (f32, f32)) {
    click_at(ui, point);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(450);
    click_at(ui, point);
    settle();
}

/// Presses at `from`, moves 14 px every 15 ms up to `to` and releases, as a hand does.
pub fn drag(ui: &MainWindow, from: (f32, f32), to: (f32, f32)) {
    let button = PointerEventButton::Left;
    let position = slint::LogicalPosition::new(from.0, from.1);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let steps = (dx.hypot(dy) / 14.0).ceil();
    for i in 1..=steps as i32 {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(15);
        let t = i as f32 / steps;
        let position = slint::LogicalPosition::new(from.0 + dx * t, from.1 + dy * t);
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
    }
    let position = slint::LogicalPosition::new(to.0, to.1);
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    settle();
}

/// Left, top, right and bottom.
pub fn edges(e: &ElementHandle) -> [f32; 4] {
    let (p, s) = (e.absolute_position(), e.size());
    [p.x, p.y, p.x + s.width, p.y + s.height]
}

/// The middle of what two boxes share.
pub fn shared_point(a: [f32; 4], b: [f32; 4]) -> Option<(f32, f32)> {
    let (x0, y0) = (a[0].max(b[0]), a[1].max(b[1]));
    let (x1, y1) = (a[2].min(b[2]), a[3].min(b[3]));
    (x1 - x0 > 4.0 && y1 - y0 > 4.0).then(|| ((x0 + x1) / 2.0, (y0 + y1) / 2.0))
}

/// Like [`click`], and lets a [`settle`] pass (what most of the tests' local `click`
/// helpers did).
pub fn click_y_settle(e: &ElementHandle) {
    click(e);
    settle();
}

/// The whole element is inside the window.
#[track_caller]
pub fn assert_in_window(ui: &MainWindow, e: &ElementHandle, what: &str) {
    let window = ui.window().size().to_logical(ui.window().scale_factor());
    let (p, s) = (e.absolute_position(), e.size());
    let (right, bottom) = (p.x + s.width, p.y + s.height);
    assert!(
        p.x >= 0.0 && p.y >= 0.0 && right <= window.width && bottom <= window.height,
        "{what}: from ({}, {}) to ({right}, {bottom}), out of the window of {} x {}",
        p.x,
        p.y,
        window.width,
        window.height
    );
}

/// Turns the wheel over the centre of the element: a negative `delta_y` goes down.
pub fn wheel(ui: &MainWindow, e: &ElementHandle, delta_y: f32) {
    let (p, s) = (e.absolute_position(), e.size());
    let position = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position,
        delta_x: 0.0,
        delta_y,
    });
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

/// Fixed seed and no persistence: deterministic CI.
pub fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Saves a screenshot of the window as PNG.
pub fn snap(ui: &MainWindow, path: &Path) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    // Another turn for the deferred landscape (0 ms Timer).
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    let buf = ui.window().take_snapshot().expect("captura");
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(buf.as_bytes())
        .unwrap();
}

/// A Bedrock engine as the backend would report it.
pub fn engine(id: &str, name: &str, available: bool, version: Option<&str>) -> Engine {
    Engine {
        id: id.into(),
        name: name.into(),
        available,
        installed: version.is_some(),
        version: version.filter(|v| !v.is_empty()).map(str::to_owned),
        install: match id {
            "windows_store" => EngineInstall::Store("ms-windows-store://pdp/?productid=x".into()),
            "bedrock_on_linux" | "blockintosh" => EngineInstall::Verified,
            _ => EngineInstall::Page("https://example.invalid".into()),
        },
        chooses_version: id == "bedrock_on_linux",
        warning: None,
        version_warning: None,
    }
}

/// What Linux sees; `bol` = installed version of BedrockOnLinux.
pub fn linux(bol: Option<&str>) -> Vec<Engine> {
    vec![
        engine("windows_store", "Microsoft Store", false, None),
        engine("bedrock_on_linux", "BedrockOnLinux", true, bol),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", true, None),
    ]
}

/// What Windows sees with the Store game.
pub fn windows() -> Vec<Engine> {
    vec![
        engine(
            "windows_store",
            "Microsoft Store",
            true,
            Some("1.21.13004.0"),
        ),
        engine("bedrock_on_linux", "BedrockOnLinux", false, None),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", false, None),
    ]
}
