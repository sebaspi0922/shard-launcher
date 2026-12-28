//! Registros tab (fase 3): real clicks and keyboard on the console and assertions on the UI
//! state (`ConsoleState`, visible rows, notice). It includes the PLAN's performance
//! measurement: 5000 lines loaded, scrolling and new lines arriving without exceeding the
//! time of one frame.
//!
//!   cargo test -p shard-ui --test instancia_registros -- --nocapture
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::*;

use std::rc::Rc;
use std::time::{Duration, Instant};

use i_slint_backend_testing::{ElementHandle, ElementRoot};
use i_slint_core::input::{BackendMouseEvent, TouchPhase};
use i_slint_core::lengths::LogicalPoint;
use shard_ui::console::{CAPACITY, Console, RawLine};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::{ConsoleState, InstanceState, InstanceTab, LogGroup, MainWindow, Route};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    console: Rc<Console>,
}

fn app() -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ui.set_animate_background(false);
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let console = Console::new(&ui, &detail);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    settle();
    App {
        ui,
        ctl,
        detail,
        console,
    }
}

fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(300);
}

fn has_label(ui: &MainWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .is_some()
}

fn click(e: &ElementHandle) {
    e.mock_single_click(PointerEventButton::Left);
    settle();
}

fn type_text(ui: &MainWindow, text: &str) {
    for ch in text.chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
    settle();
}

fn backspace(ui: &MainWindow, n: usize) {
    let t: slint::SharedString = slint::platform::Key::Backspace.into();
    for _ in 0..n {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t.clone() });
    }
    settle();
}

fn rows(ui: &MainWindow) -> Vec<(i32, String, LogGroup)> {
    let m = ui.global::<ConsoleState>().get_rows();
    (0..m.row_count())
        .filter_map(|i| m.row_data(i))
        .map(|r| (r.number, r.text.to_string(), r.level))
        .collect()
}

fn counts(ui: &MainWindow) -> Vec<i32> {
    ui.global::<ConsoleState>().get_counts().iter().collect()
}

/// Texts of the lines the list has created (the visible ones).
fn shown_lines(ui: &MainWindow) -> Vec<String> {
    // The list creates its rows when painting.
    ui.window().take_snapshot().expect("captura");
    ui.root_element()
        .query_descendants()
        .match_predicate(|e| e.accessible_id().as_deref() == Some("line"))
        .find_all()
        .into_iter()
        .filter_map(|e| e.accessible_label().map(|s| s.to_string()))
        .collect()
}

fn scroll(ui: &MainWindow, dy: f32) {
    let p = LogicalPosition::new(600.0, 560.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: p });
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: p,
        delta_x: 0.0,
        delta_y: dy,
    });
    settle();
}

fn line(i: usize) -> RawLine {
    let level = ["INFO", "INFO", "WARN", "DEBUG", "ERROR"][i % 5];
    RawLine::new(
        format!(
            "[18:{:02}:{:02}] [Render thread/{level}]: línea {i} con algo de texto para llenar la fila",
            i / 60 % 60,
            i % 60
        ),
        false,
    )
}

/// Median time to paint a full frame (software renderer, 1280 × 800) after `before`.
fn frame_ms(ui: &MainWindow, mut before: impl FnMut(usize)) -> f64 {
    let mut times: Vec<f64> = (0..15)
        .map(|i| {
            before(i);
            let t = Instant::now();
            let snap = ui.window().take_snapshot().expect("captura");
            std::hint::black_box(snap);
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// Turns the wheel of a mouse one notch and paints while the list moves, as the app does.
/// `PointerScrolled` jumps to the new position: what winit sends for a mouse starts an animation.
fn wheel_notch(ui: &MainWindow, dy: f32) {
    wheel_turned(ui, dy);
    frames(ui);
}

fn wheel_turned(ui: &MainWindow, dy: f32) {
    let p = LogicalPosition::new(600.0, 560.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: p });
    ui.window()
        .dispatch_event(WindowEvent::internal(BackendMouseEvent::Wheel {
            position: LogicalPoint::new(p.x, p.y),
            delta_x: 0.0,
            delta_y: dy,
            phase: TouchPhase::Moved,
        }));
}

fn frames(ui: &MainWindow) {
    for _ in 0..30 {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(16);
        ui.window().take_snapshot().expect("captura");
    }
}

/// A game with `n` lines on screen, with the list at the end.
fn with_lines(n: usize) -> App {
    let a = app();
    open_logs(&a);
    a.console.started(1, "survival-amigos");
    a.console.lines(1, (0..n).map(line).collect());
    settle();
    shown_lines(&a.ui);
    settle();
    let last = format!("línea {} ", n - 1);
    assert!(shown_lines(&a.ui).iter().any(|l| l.contains(&last)));
    a
}

/// One notch up from the end leaves the end: the list stays where the person put it.
fn wheel_up_stops_following() {
    let a = with_lines(300);
    let st = a.ui.global::<ConsoleState>();
    assert!(st.get_follow());
    wheel_notch(&a.ui, 60.0);
    assert!(!st.get_follow(), "one notch up still follows the end");
    let shown = shown_lines(&a.ui);
    assert!(
        !shown.iter().any(|l| l.contains("línea 299 ")),
        "the list went back to the end"
    );
}

/// With «Seguir al final» turned off by its button, a notch up does not turn it on.
fn wheel_up_does_not_turn_following_on() {
    let a = with_lines(300);
    let st = a.ui.global::<ConsoleState>();
    click(&by_label(&a.ui, "Seguir al final"));
    assert!(!st.get_follow());
    wheel_notch(&a.ui, 60.0);
    assert!(!st.get_follow(), "a notch up turned following on");
}

/// A log that still fits has nowhere to go up to: it goes on following.
fn wheel_on_a_short_log_keeps_following() {
    let a = with_lines(5);
    wheel_notch(&a.ui, 60.0);
    a.console.lines(1, (5..300).map(line).collect());
    settle();
    assert!(a.ui.global::<ConsoleState>().get_follow());
    assert!(shown_lines(&a.ui).iter().any(|l| l.contains("línea 299 ")));
}

/// A click on the bar goes there: up it stops following, and at the bottom it resumes, also
/// after new lines.
fn clicks_on_the_bar_stop_and_resume_following() {
    let a = with_lines(300);
    let st = a.ui.global::<ConsoleState>();
    let list = &by_id(&a.ui, "lines")[0];
    let (at, size) = (list.absolute_position(), list.size());
    let click_bar = |y: f32| {
        let position = LogicalPosition::new(at.x + size.width - 5.0, at.y + y);
        let button = PointerEventButton::Left;
        for event in [
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerPressed { position, button },
            WindowEvent::PointerReleased { position, button },
        ] {
            a.ui.window().dispatch_event(event);
        }
        settle();
        shown_lines(&a.ui);
    };
    click_bar(20.0);
    assert!(!st.get_follow());
    a.console.lines(1, (300..320).map(line).collect());
    settle();
    shown_lines(&a.ui);
    assert!(!st.get_follow());
    click_bar(size.height - 2.0);
    assert!(st.get_follow());
    assert!(shown_lines(&a.ui).iter().any(|l| l.contains("línea 319 ")));
}

/// The game keeps writing while the wheel turns: the new lines do not undo it.
fn new_lines_do_not_undo_the_wheel() {
    let a = with_lines(300);
    let st = a.ui.global::<ConsoleState>();
    wheel_turned(&a.ui, 60.0);
    a.console.lines(1, (300..310).map(line).collect());
    frames(&a.ui);
    assert!(!st.get_follow(), "the new lines took the list to the end");
    // At the end, turning the wheel down keeps following, also the last lines of the game.
    click(&by_label(&a.ui, "Seguir al final"));
    settle();
    wheel_turned(&a.ui, -60.0);
    a.console.lines(1, (310..330).map(line).collect());
    frames(&a.ui);
    assert!(st.get_follow());
    assert!(shown_lines(&a.ui).iter().any(|l| l.contains("línea 329 ")));
}

/// With the console full, each new line drops the oldest one: what is being read stays put.
fn full_console_does_not_move_what_is_read() {
    // Also with lines that take two or more rows.
    let line = |i: usize| match i % 7 {
        0 => RawLine::new(format!("línea {i} {}", "larga ".repeat(60)), false),
        _ => line(i),
    };
    let a = with_lines(1);
    a.console.lines(1, (1..CAPACITY).map(line).collect());
    settle();
    let st = a.ui.global::<ConsoleState>();
    // Several notches in a row, without painting, leave the end.
    for _ in 0..5 {
        scroll(&a.ui, 600.0);
    }
    assert!(!st.get_follow());
    let first = || shown_lines(&a.ui).remove(0);
    let reading = first();
    settle();
    assert_eq!(first(), reading, "the list was still moving");
    a.console
        .lines(1, (CAPACITY..CAPACITY + 40).map(line).collect());
    settle();
    assert!(!st.get_follow());
    assert_eq!(first(), reading, "the line being read moved");
    // The numbers are those of the lines that are left.
    let numbers: Vec<_> = rows(&a.ui).iter().map(|r| r.0).collect();
    assert_eq!(numbers, (1..=CAPACITY as i32).collect::<Vec<_>>());
    // Following again goes to the end.
    click(&by_label(&a.ui, "Seguir al final"));
    settle();
    a.console
        .lines(1, (CAPACITY + 40..CAPACITY + 80).map(line).collect());
    settle();
    let last = format!("línea {} ", CAPACITY + 79);
    assert!(shown_lines(&a.ui).iter().any(|l| l.contains(&last)));
}

/// Only the person scrolling down to the end resumes following: a list that gets shorter, or a
/// taller window, does not.
fn a_shorter_list_does_not_turn_following_on() {
    // Reading near the end after a small movement down, which does not reach it.
    let reading = || {
        let a = with_lines(300);
        scroll(&a.ui, 1200.0);
        frames(&a.ui);
        wheel_notch(&a.ui, -60.0);
        assert!(!a.ui.global::<ConsoleState>().get_follow());
        a
    };
    let still_off = |a: &App, what: &str| {
        frames(&a.ui);
        let st = a.ui.global::<ConsoleState>();
        assert!(!st.get_follow(), "{what} turned following on");
        a.console.lines(1, (300..310).map(line).collect());
        frames(&a.ui);
        assert!(!st.get_follow(), "{what} turned following on afterwards");
    };

    let a = reading();
    click(&by_id(&a.ui, "filter")[0]);
    type_text(&a.ui, "línea 12");
    still_off(&a, "a search");
    backspace(&a.ui, 8);
    still_off(&a, "clearing the search");
    // Scrolling down to the end still resumes it.
    scroll(&a.ui, -20000.0);
    frames(&a.ui);
    assert!(a.ui.global::<ConsoleState>().get_follow());

    let a = reading();
    click(&by_id(&a.ui, "chip")[2]);
    still_off(&a, "hiding a level");

    let a = reading();
    a.console.started(2, "survival-amigos");
    a.console.lines(2, (0..100).map(line).collect());
    frames(&a.ui);
    assert!(
        !a.ui.global::<ConsoleState>().get_follow(),
        "a new game turned following on"
    );

    let a = reading();
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 2400.0));
    still_off(&a, "a taller window");
}

/// A game opened outside Shard does not show the lines of the previous one as its own.
fn outside_game_after_one_of_shard() {
    let a = app();
    open_logs(&a);
    a.console.started(1, "survival-amigos");
    a.console.lines(1, fixtures::logs::sample_log());
    settle();
    assert_eq!(a.ui.global::<ConsoleState>().get_total(), 21);
    a.ctl.sync_external_games(&["survival-amigos".into()]);
    settle();
    assert!(
        has_label(&a.ui, "Sin registros de esta partida"),
        "the lines of the previous game pass for those of this one"
    );
}

#[test]
fn registros() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    let a = app();
    vacio_y_partida(&a);
    filtro_y_niveles(&a);
    seguir_copiar_y_limpiar(&a);
    otra_pestana_y_partida_nueva(&a);
    rendimiento(&a);
    drop(a);
    wheel_up_stops_following();
    wheel_up_does_not_turn_following_on();
    wheel_on_a_short_log_keeps_following();
    clicks_on_the_bar_stop_and_resume_following();
    new_lines_do_not_undo_the_wheel();
    full_console_does_not_move_what_is_read();
    a_shorter_list_does_not_turn_following_on();
    outside_game_after_one_of_shard();
}

fn open_logs(a: &App) {
    a.detail.open("survival-amigos", Some(InstanceTab::Logs));
    a.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settle();
}

fn vacio_y_partida(a: &App) {
    open_logs(a);
    let st = a.ui.global::<ConsoleState>();
    assert_eq!(st.get_total(), 0);
    assert!(has_label(&a.ui, "Aún no hay registros"));
    // A game that this session did not open writes nothing here: it does not ask to launch it.
    a.ctl.sync_external_games(&["survival-amigos".into()]);
    settle();
    assert!(has_label(&a.ui, "Sin registros de esta partida"));
    assert!(!has_label(&a.ui, "Aún no hay registros"));
    a.ctl.sync_external_games(&[]);
    settle();
    assert!(has_label(&a.ui, "Aún no hay registros"));
    // Lines from another instance do not reach this console.
    a.console.started(7, "create-aeronautica");
    a.console
        .lines(7, vec![RawLine::new("[main/INFO]: otra", false)]);
    settle();
    assert_eq!(st.get_total(), 0);
    a.console.started(1, "survival-amigos");
    a.console.lines(1, fixtures::logs::sample_log());
    settle();
    assert_eq!(st.get_total(), 21);
    assert!(!has_label(&a.ui, "Aún no hay registros"));
    assert_eq!(counts(&a.ui), [4, 2, 14, 1]);
    assert_eq!(
        by_id(&a.ui, "txt-lines")[0].accessible_label().unwrap(),
        "21 líneas"
    );
    let r = rows(&a.ui);
    assert_eq!(r.len(), 21);
    assert_eq!(
        r[5],
        (
            6,
            fixtures::logs::SAMPLE_LOG[5].0.to_owned(),
            LogGroup::Warn
        )
    );
    assert_eq!(r[12].2, LogGroup::Error, "el stack trace hereda el error");
    assert_eq!(r[8].2, LogGroup::Debug);
    assert_eq!(shown_lines(&a.ui).len(), 21, "caben todas");
    // One more batch is appended at the end.
    a.console.lines(
        1,
        vec![RawLine::new("[Server thread/INFO]: Saving chunks", false)],
    );
    settle();
    assert_eq!(rows(&a.ui).last().unwrap().0, 22);
    assert_eq!(
        by_id(&a.ui, "txt-lines")[0].accessible_label().unwrap(),
        "22 líneas"
    );
}

fn filtro_y_niveles(a: &App) {
    let st = a.ui.global::<ConsoleState>();
    click(&by_id(&a.ui, "filter")[0]);
    type_text(&a.ui, "CAPE");
    assert_eq!(
        rows(&a.ui).iter().map(|r| r.0).collect::<Vec<_>>(),
        [1, 2],
        "numeradas en lo que se ve"
    );
    assert_eq!(st.get_total(), 22, "«N líneas» cuenta todas");
    // Hide the errors with their chip: none remain.
    click(&by_label(&a.ui, "Errores"));
    assert_eq!(st.get_hidden().row_data(0), Some(true));
    assert!(rows(&a.ui).is_empty());
    assert_eq!(by_id(&a.ui, "no-matches").len(), 1);
    assert_eq!(by_label(&a.ui, "Errores").accessible_checked(), Some(false));
    backspace(&a.ui, 4);
    assert_eq!(rows(&a.ui).len(), 22 - 4);
    click(&by_label(&a.ui, "Info"));
    click(&by_label(&a.ui, "Avisos"));
    assert_eq!(
        rows(&a.ui).iter().map(|r| r.2).collect::<Vec<_>>(),
        [LogGroup::Debug]
    );
    for chip in ["Errores", "Info", "Avisos"] {
        click(&by_label(&a.ui, chip));
    }
    assert_eq!(rows(&a.ui).len(), 22);
    assert_eq!(
        counts(&a.ui),
        [4, 2, 15, 1],
        "la cuenta no depende del filtro"
    );
}

fn seguir_copiar_y_limpiar(a: &App) {
    let st = a.ui.global::<ConsoleState>();
    // Copy: the visible lines and the notice with how many there are.
    click(&by_id(&a.ui, "filter")[0]);
    type_text(&a.ui, "load texture");
    assert_eq!(
        a.console.copy_text(),
        (fixtures::logs::SAMPLE_LOG[10].0.to_owned(), 1)
    );
    click(&by_label(&a.ui, "Copiar"));
    assert_eq!(a.ui.get_toast_message(), "1 línea copiada");
    backspace(&a.ui, 12);
    click(&by_label(&a.ui, "Copiar"));
    assert_eq!(a.ui.get_toast_message(), "22 líneas copiadas");
    // Follow the end: the button turns it off and on.
    let follow = by_label(&a.ui, "Seguir al final");
    assert!(st.get_follow());
    click(&follow);
    assert!(!st.get_follow());
    click(&follow);
    assert!(st.get_follow());
    // Clear: empties the view, but the running game keeps writing.
    click(&by_label(&a.ui, "Limpiar"));
    assert_eq!(st.get_total(), 0);
    assert!(has_label(&a.ui, "Aún no hay registros"));
    assert_eq!(by_label(&a.ui, "Copiar").accessible_enabled(), Some(false));
    assert_eq!(by_label(&a.ui, "Limpiar").accessible_enabled(), Some(false));
    a.console.lines(
        1,
        vec![RawLine::new("[Render thread/INFO]: después", false)],
    );
    settle();
    assert_eq!(
        rows(&a.ui),
        [(
            1,
            "[Render thread/INFO]: después".to_owned(),
            LogGroup::Info
        )]
    );
}

fn otra_pestana_y_partida_nueva(a: &App) {
    let st = a.ui.global::<ConsoleState>();
    click(&by_id(&a.ui, "filter")[0]);
    type_text(&a.ui, "zzz");
    click(&by_label(&a.ui, "Errores"));
    // When returning to the tab, filter and levels start from scratch; the lines are still
    // there.
    a.ui.global::<InstanceState>()
        .invoke_select_tab(InstanceTab::Settings);
    settle();
    a.ui.global::<InstanceState>()
        .invoke_select_tab(InstanceTab::Logs);
    settle();
    assert_eq!(st.get_query(), "");
    assert_eq!(st.get_hidden().row_data(0), Some(false));
    assert_eq!(rows(&a.ui).len(), 1);
    // New game session of the instance: empty console.
    a.console.started(2, "survival-amigos");
    settle();
    assert_eq!(st.get_total(), 0);
    a.console
        .lines(1, vec![RawLine::new("de la partida vieja", false)]);
    settle();
    assert_eq!(
        st.get_total(),
        0,
        "la partida 1 ya no es de nadie que se vea"
    );
    assert_eq!(a.console.buffer("create-aeronautica").unwrap().len(), 1);
}

/// PLAN §4 (fase 3): console with 5000 lines without dropping below 60 fps. The full frame
/// of the software renderer (1280 × 800) is measured with the console full: still,
/// scrolling and receiving batches of 200 lines (which discard the old ones). The 60 fps
/// limit is verified with `--release`.
fn rendimiento(a: &App) {
    let st = a.ui.global::<ConsoleState>();
    a.ui.global::<InstanceState>()
        .invoke_select_tab(InstanceTab::Logs);
    a.console.started(3, "survival-amigos");
    settle();
    let empty = frame_ms(&a.ui, |_| a.ui.window().request_redraw());
    let t = Instant::now();
    a.console.lines(3, (0..CAPACITY).map(line).collect());
    let load = t.elapsed();
    settle();
    assert_eq!(st.get_total(), CAPACITY as i32);
    let created = shown_lines(&a.ui).len();
    assert!(
        created < 60,
        "la lista solo crea las filas visibles ({created})"
    );
    let last = format!("línea {} ", CAPACITY - 1);
    assert!(
        shown_lines(&a.ui).iter().any(|l| l.contains(&last)),
        "sigue al final"
    );

    let still = frame_ms(&a.ui, |_| {
        a.ui.window().request_redraw();
    });
    let scrolling = frame_ms(&a.ui, |i| {
        scroll(&a.ui, if i % 2 == 0 { 120.0 } else { -60.0 })
    });
    assert!(!st.get_follow(), "al subir deja de seguir");
    let mut n = CAPACITY;
    let incoming = frame_ms(&a.ui, |_| {
        a.console.lines(3, (n..n + 200).map(line).collect());
        n += 200;
        settle();
    });
    assert_eq!(st.get_total(), CAPACITY as i32, "acotada a {CAPACITY}");
    let release = !cfg!(debug_assertions);
    println!(
        "consola {CAPACITY} líneas ({}): cargar {:.1} ms; fotograma con la consola vacía {empty:.2} ms, quieta {still:.2} ms, desplazando {scrolling:.2} ms, llegando 200 líneas {incoming:.2} ms",
        if release { "release" } else { "debug" },
        load.as_secs_f64() * 1000.0
    );
    // In debug, virtualization, following and the buffer limit are checked. Absolute times
    // depend on the runner and on the unoptimized renderer, even for an empty console.
    if release {
        let budget = 1000.0 / 60.0;
        for (what, ms) in [
            ("quieta", still),
            ("desplazando", scrolling),
            ("llegando líneas", incoming),
        ] {
            assert!(
                ms < budget,
                "{what}: {ms:.2} ms por fotograma (umbral {budget:.1} ms)"
            );
        }
        assert!(load < Duration::from_secs(2));
    }
}
