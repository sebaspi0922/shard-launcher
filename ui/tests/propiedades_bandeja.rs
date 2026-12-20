//! Window properties: closing to the tray with and without a tray in the system, and
//! animated backgrounds still when the window is hidden or unfocused.
//!
//! What it is done with and what is left out:
//!
//! - Startup with `--background` (hiding the window only with a tray and without the
//!   first-launch wizard) is decided inline in `main` and cannot be called from here; its
//!   decision (`start_hidden`) is covered by `propiedades_arranque.rs`. What is tested here
//!   is the `Shell::to_background` it uses.
//! - The real tray detection (D-Bus's `StatusNotifierWatcher` on Linux) is not tested: the
//!   tests force `SHARD_TRAY=0|1`. Assuming there is always a tray would break nothing here.
//! - The background is hidden with `Shell::to_background` and the `shown` notice reaches
//!   the background through the real wiring of `Shell::pause_background`, as in `main`. The
//!   return (click on the tray icon, which shows the window and notifies `shown(true)`)
//!   cannot be clicked from a test: the window is shown and notified by hand.
//! - The winit events `Focused` and `Occluded` reach the background through
//!   `window::apply_window_event`, the function `pause_background` calls from the winit
//!   hook. winit events cannot be sent to a test window: that function is called with winit
//!   `WindowEvent`s and compared with direct `set_focused` and `set_occluded`. That the
//!   `pause_background` hook calls it (and passes it the real window's `has_focus`) is not
//!   visible from here: it is one line.
//! - Time passes in fine 2 ms steps and is compared with the still scene at the elapsed
//!   instant: a timer that fires more often (or adds more than it should per tick) runs
//!   faster and shows. Each `Avanzar` lasts a multiple of the background's period (100 ms
//!   in Grafito, `shell.slint`; `1000 / SPHERE_FPS` in Sebaspi, `paso_de`), because the
//!   background only moves in jumps of one period: changing the period to one that does not
//!   divide those 100 ms or those `1000 / SPHERE_FPS` ms requires changing `paso_de` too;
//!   one that divides them and keeps the pace passes.
//!
//! A single `#[test]` because Slint's test backend starts once per process; each case uses
//! a new window (except `winit_igual_que_directo`, which reuses one). The proptest cases
//! run on this same thread (without `proptest!`) so as not to need a thread per case.

mod comun;
use comun::{NoActions, settle};

use lcore::settings::CloseBehavior;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use shard_ui::controller::Controller;
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::Style;
use shard_ui::window::{Shell, apply_window_event};
use shard_ui::{Backdrop, MainWindow, Route, backdrop, fixtures};
use slint::ComponentHandle;
use slint::platform::WindowEvent;
use slint::winit_030::winit::event::WindowEvent as EventoWinit;

/// Fixed seed and no persistence: CI is deterministic.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 300,
        ..Config::default()
    }
}

/// Runs the property and, if it fails, panics with the minimal case.
fn comprobar<S: Strategy>(
    cases: u32,
    strategy: S,
    test: impl Fn(S::Value) -> Result<(), TestCaseError>,
) where
    S::Value: std::fmt::Debug,
{
    if let Err(e) = TestRunner::new(config(cases)).run(&strategy, test) {
        panic!("{e}");
    }
}

fn click(ui: &MainWindow, label: &str) {
    let e = i_slint_backend_testing::ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay elemento «{label}»"));
    e.mock_single_click(slint::platform::PointerEventButton::Left);
    settle();
}

// ---- Cerrar a la bandeja -------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Op {
    /// Alt+F4 or the window manager's button.
    CierreDelSistema,
    /// The «✕» of the title bar.
    BotonCerrar,
    /// In the dialog: «Dejar en segundo plano», with or without «Recordar».
    DejarEnSegundoPlano {
        recordar: bool,
    },
    CancelarDialogo,
    /// From the tray (or the launcher): the window comes back.
    Reabrir,
    Minimizar,
}

fn ops() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(Op::CierreDelSistema),
        Just(Op::BotonCerrar),
        any::<bool>().prop_map(|recordar| Op::DejarEnSegundoPlano { recordar }),
        Just(Op::CancelarDialogo),
        Just(Op::Reabrir),
        Just(Op::Minimizar),
    ]
}

/// A sequence of operations on a new window, with or without a tray in the system and with
/// "ask" or "tray" as the close behavior: the window is never left hidden if nobody draws
/// the icon to bring it back (it is left minimized) and, with a tray, closing really hides
/// it; after «Recordar» it no longer asks.
fn cierre_a_la_bandeja(
    bandeja: bool,
    pregunta: bool,
    secuencia: &[Op],
) -> Result<(), TestCaseError> {
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("SHARD_TRAY", if bandeja { "1" } else { "0" }) };
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let _ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let inicial = if pregunta {
        CloseBehavior::Ask
    } else {
        CloseBehavior::Tray
    };
    let shell = Shell::new(&ui, inicial, None);
    ui.show().unwrap();
    settle();

    let mut pregunta = pregunta;
    for &op in secuencia {
        let oculta = !ui.window().is_visible();
        let dialogo = ui.get_close_dialog_open();
        let minimizada = ui.window().is_minimized();
        match op {
            // A hidden window receives nothing but the reopening.
            _ if oculta && !matches!(op, Op::Reabrir) => continue,
            Op::CierreDelSistema | Op::BotonCerrar => {
                if matches!(op, Op::CierreDelSistema) {
                    ui.window().dispatch_event(WindowEvent::CloseRequested);
                } else {
                    ui.invoke_close_requested();
                }
                settle();
                if pregunta {
                    prop_assert!(
                        ui.get_close_dialog_open(),
                        "con «preguntar» el cierre abre el diálogo"
                    );
                    prop_assert_eq!(ui.window().is_visible(), true);
                } else if bandeja {
                    prop_assert!(
                        !ui.window().is_visible(),
                        "con bandeja, cerrar oculta la ventana"
                    );
                } else {
                    prop_assert!(ui.window().is_minimized(), "sin bandeja, cerrar minimiza");
                }
            }
            Op::DejarEnSegundoPlano { recordar } if dialogo => {
                if recordar {
                    click(&ui, "Recordar mi elección");
                }
                click(&ui, "Dejar en segundo plano");
                prop_assert!(!ui.get_close_dialog_open());
                if recordar {
                    pregunta = false;
                }
                prop_assert_eq!(!ui.window().is_visible(), bandeja);
                // Without a tray, "leave in the background" minimizes, it does not hide.
                prop_assert!(
                    bandeja || ui.window().is_minimized(),
                    "sin bandeja, «dejar en segundo plano» no minimizó"
                );
            }
            Op::DejarEnSegundoPlano { .. } => {}
            Op::CancelarDialogo => {
                if dialogo {
                    click(&ui, "Cancelar");
                }
                prop_assert!(!ui.get_close_dialog_open());
                prop_assert!(ui.window().is_visible());
            }
            Op::Reabrir => {
                if oculta {
                    ui.show().unwrap();
                }
                ui.window().set_minimized(false);
                settle();
                prop_assert!(ui.window().is_visible() && !ui.window().is_minimized());
            }
            Op::Minimizar => {
                ui.invoke_minimize();
                prop_assert!(ui.window().is_minimized() || minimizada);
            }
        }
        // The invariant: without a tray in the system, the window is always in view (visible, even
        // if minimized).
        prop_assert!(
            bandeja || ui.window().is_visible(),
            "sin bandeja la ventana quedó oculta tras {op:?}"
        );
    }
    drop(shell);
    ui.hide().unwrap();
    Ok(())
}

/// Long random sequences.
fn cierre_a_la_bandeja_al_azar() {
    comprobar(
        48,
        (
            any::<bool>(),
            any::<bool>(),
            proptest::collection::vec(ops(), 1..10),
        ),
        |(bandeja, pregunta, secuencia)| cierre_a_la_bandeja(bandeja, pregunta, &secuencia),
    );
}

/// All sequences of up to `largo` operations from `alfabeto`.
fn secuencias(alfabeto: &[Op], largo: usize) -> Vec<Vec<Op>> {
    let mut todas: Vec<Vec<Op>> = vec![vec![]];
    let mut ultimas = todas.clone();
    for _ in 0..largo {
        ultimas = ultimas
            .iter()
            .flat_map(|s| {
                alfabeto.iter().map(move |&o| {
                    let mut n = s.clone();
                    n.push(o);
                    n
                })
            })
            .collect();
        todas.extend(ultimas.iter().cloned());
    }
    todas.remove(0);
    todas
}

/// And, without randomness, all sequences of up to 3 operations, with and without a tray in
/// the system: with "ask" (the only one where the dialog appears; without minimize, which
/// does not touch it and already appears in the others) and with "tray". Randomness did not
/// find "close and choose to leave in the background" when that path hid the window without
/// going through `to_background`.
fn cierre_a_la_bandeja_exhaustivo() {
    let con_dialogo = [
        Op::CierreDelSistema,
        Op::BotonCerrar,
        Op::DejarEnSegundoPlano { recordar: false },
        Op::DejarEnSegundoPlano { recordar: true },
        Op::CancelarDialogo,
        Op::Reabrir,
    ];
    // Without a dialog, choosing and cancelling do nothing: they are skipped.
    let sin_dialogo = [
        Op::CierreDelSistema,
        Op::BotonCerrar,
        Op::Reabrir,
        Op::Minimizar,
    ];
    for bandeja in [true, false] {
        for s in secuencias(&con_dialogo, 3) {
            if let Err(e) = cierre_a_la_bandeja(bandeja, true, &s) {
                panic!("bandeja={bandeja}, preguntar, {s:?}: {e}");
            }
        }
        for s in secuencias(&sin_dialogo, 3) {
            if let Err(e) = cierre_a_la_bandeja(bandeja, false, &s) {
                panic!("bandeja={bandeja}, bandeja al cerrar, {s:?}: {e}");
            }
        }
    }
}

// ---- Eventos de winit -> fondo ------------------------------------------

/// A winit event that reaches the window and what `has_focus` answers when asked (on macOS,
/// only with `Focused`).
#[derive(Clone, Copy, Debug)]
enum Winit {
    Focused(bool, Option<bool>),
    Occluded(bool),
    /// Any other event: it does not touch the background.
    Otro,
}

fn eventos_winit() -> impl Strategy<Value = Winit> {
    prop_oneof![
        // `has_focus` that lies, that is right or that does not answer.
        (any::<bool>(), proptest::option::of(any::<bool>()))
            .prop_map(|(f, hf)| Winit::Focused(f, hf)),
        any::<bool>().prop_map(Winit::Occluded),
        Just(Winit::Otro),
    ]
}

/// Whether the background is stopped after each step of `secuencia`, sending each event
/// through `apply_window_event` (`por_winit`) or calling `set_focused` and `set_occluded`
/// by hand with what should reach them. It starts from a window with focus and in view.
fn pausas(
    ui: &MainWindow,
    ctl: &Controller,
    secuencia: &[Winit],
    por_winit: bool,
) -> Result<Vec<bool>, TestCaseError> {
    let macos = cfg!(target_os = "macos");
    ctl.appearance.set_focused(true);
    ctl.appearance.set_occluded(false);
    let mut pausas = vec![];
    for &ev in secuencia {
        let consultas = std::cell::Cell::new(0);
        match (ev, por_winit) {
            (Winit::Focused(f, hf), true) => {
                apply_window_event(&ctl.appearance, &EventoWinit::Focused(f), || {
                    consultas.set(consultas.get() + 1);
                    hf
                });
                // `has_focus` is only asked on macOS.
                prop_assert_eq!(consultas.get(), macos as i32, "{:?}", ev);
            }
            (Winit::Focused(f, hf), false) => {
                // On macOS the window decides; if it does not answer, the event.
                ctl.appearance
                    .set_focused(if macos { hf.unwrap_or(f) } else { f });
            }
            (Winit::Occluded(o), true) => {
                apply_window_event(&ctl.appearance, &EventoWinit::Occluded(o), || {
                    consultas.set(consultas.get() + 1);
                    None
                });
                prop_assert_eq!(consultas.get(), 0, "Occluded no pregunta por el foco");
            }
            (Winit::Occluded(o), false) => ctl.appearance.set_occluded(o),
            (Winit::Otro, true) => {
                apply_window_event(&ctl.appearance, &EventoWinit::CloseRequested, || {
                    consultas.set(consultas.get() + 1);
                    None
                });
                prop_assert_eq!(consultas.get(), 0, "otro evento no pregunta por el foco");
            }
            (Winit::Otro, false) => {}
        }
        pausas.push(ui.global::<Backdrop>().get_paused());
    }
    Ok(pausas)
}

/// For any sequence of `Focused` and `Occluded` (and other events), the background ends up
/// as with direct calls; with a `has_focus` that contradicts the event, `has_focus` decides
/// only on macOS.
fn winit_igual_que_directo(
    ui: &MainWindow,
    ctl: &Controller,
    secuencia: &[Winit],
) -> Result<(), TestCaseError> {
    let por_winit = pausas(ui, ctl, secuencia, true)?;
    let directo = pausas(ui, ctl, secuencia, false)?;
    prop_assert_eq!(por_winit, directo, "{:?}", secuencia);
    Ok(())
}

/// Randomly and, without randomness, all sequences of up to 3 events with `has_focus` not
/// contradicting or not answering, plus the cases where `has_focus` contradicts the event
/// (randomness isolates them badly, and removing one of the two branches passed with few
/// cases).
fn eventos_de_winit_paran_el_fondo() {
    let (ui, ctl) = ventana_con_fondo(Style::Graphite, true);
    comprobar(
        64,
        proptest::collection::vec(eventos_winit(), 1..9),
        |secuencia| winit_igual_que_directo(&ui, &ctl, &secuencia),
    );
    let mut alfabeto = vec![Winit::Otro];
    for b in [false, true] {
        alfabeto.push(Winit::Occluded(b));
        for hf in [None, Some(false), Some(true)] {
            alfabeto.push(Winit::Focused(b, hf));
        }
    }
    let mut todas: Vec<Vec<Winit>> = vec![vec![]];
    let mut ultimas = todas.clone();
    for _ in 0..3 {
        ultimas = ultimas
            .iter()
            .flat_map(|s| {
                alfabeto.iter().map(move |&e| {
                    let mut n = s.clone();
                    n.push(e);
                    n
                })
            })
            .collect();
        todas.extend(ultimas.iter().cloned());
    }
    for s in todas.iter().skip(1) {
        if let Err(e) = winit_igual_que_directo(&ui, &ctl, s) {
            panic!("{s:?}: {e}");
        }
    }
    // What is seen: on macOS `has_focus` decides; on the rest, the event.
    let mentira = [Winit::Focused(false, Some(true))];
    let p = pausas(&ui, &ctl, &mentira, true).unwrap();
    assert_eq!(
        p,
        [!cfg!(target_os = "macos")],
        "Focused(false) con has_focus(true)"
    );
    let mentira = [Winit::Focused(true, Some(false))];
    let p = pausas(&ui, &ctl, &mentira, true).unwrap();
    assert_eq!(
        p,
        [cfg!(target_os = "macos")],
        "Focused(true) con has_focus(false)"
    );
    // And the causes are seen separately in the background's state.
    let p = pausas(&ui, &ctl, &[Winit::Occluded(true)], true).unwrap();
    assert_eq!(p, [true], "Occluded(true) no paró el fondo");
    ui.hide().unwrap();
}

// ---- Fondo animado -------------------------------------------------------

/// What happens to the window: time and system notices.
#[derive(Clone, Copy, Debug)]
enum Ev {
    /// Time running: that many periods of the background timer.
    Avanzar(u8),
    Foco(bool),
    /// Oculta en la bandeja o de vuelta.
    Oculta(bool),
    /// Tapada por completo o minimizada.
    Tapada(bool),
}

fn eventos() -> impl Strategy<Value = Ev> {
    prop_oneof![
        3 => (1u8..6).prop_map(Ev::Avanzar),
        1 => any::<bool>().prop_map(Ev::Foco),
        1 => any::<bool>().prop_map(Ev::Oculta),
        1 => any::<bool>().prop_map(Ev::Tapada),
    ]
}

/// 1280 × 800 window in Instancias with the given style. `animate` = background with a
/// clock (otherwise, still where it is told).
fn ventana_con_fondo(style: Style, animate: bool) -> (MainWindow, std::rc::Rc<Controller>) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ctl.appearance.set_prefs(UiPrefs {
        style,
        ..UiPrefs::default()
    });
    ctl.appearance.resized(1280.0, 800.0);
    ui.set_animate_background(animate);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    (ui, ctl)
}

/// Advances the simulated clock `pasos` times `step` ms (repeating timers jump at most once
/// per step).
fn avanzar(pasos: u64, step: u64) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    for _ in 0..pasos {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(step);
    }
}

/// How much the simulated clock advances at once inside `avanzar_fino`: little, so that a
/// timer that fires more often shows.
const PASO_FINO_MS: u64 = 2;

/// Advances the simulated clock `ms` in fine steps of `PASO_FINO_MS`. A repeating timer
/// jumps at most once per step: with coarse steps (the whole period) one faster than it
/// should be would pass as good. This way the real time that `ms` says passes, whatever
/// period the background has.
fn avanzar_fino(ms: u64) {
    for _ in 0..ms / PASO_FINO_MS {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(PASO_FINO_MS);
    }
}

fn captura(ui: &MainWindow) -> Vec<u8> {
    ui.window()
        .take_snapshot()
        .expect("captura")
        .as_bytes()
        .to_vec()
}

/// The background still at instant `ms` of its own clock.
fn fondo_quieto_en(style: Style, ms: u64) -> Vec<u8> {
    let (ui, ctl) = ventana_con_fondo(style, false);
    if style == Style::Sebaspi {
        ctl.appearance.set_sphere_time(Some(ms as f64 / 1000.0));
    } else {
        ui.set_background_still_at(ms as i64);
    }
    avanzar(10, 100);
    let s = captura(&ui);
    ui.hide().unwrap();
    s
}

/// Step of the background clock (one tick of its timer) according to the style.
fn paso_de(style: Style) -> u64 {
    if style == Style::Sebaspi {
        1000 / backdrop::SPHERE_FPS as u64
    } else {
        100
    }
}

/// A sequence of time, focus, hide and cover: the background does not request frames at
/// every vsync, it stays still while the window is hidden, unfocused or covered, and at the
/// end it is exactly where the still scene would leave it after the time it was running.
/// Pause rules: without focus it only counts until the window comes back from the tray.
fn fondo_quieto(style: Style, secuencia: &[Ev]) -> Result<(), TestCaseError> {
    let paso = paso_de(style);
    avanzar(5, 250);
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("SHARD_TRAY", "1") };
    let (ui, ctl) = ventana_con_fondo(style, true);
    // The same wiring as `main`: hiding to the tray notifies the background.
    let shell = Shell::new(&ui, CloseBehavior::Ask, None);
    shell.pause_background(&ctl.appearance);
    let (mut oculta, mut sin_foco, mut tapada) = (false, false, false);
    let mut en_marcha = 0u64;
    for ev in secuencia {
        match *ev {
            Ev::Foco(f) => {
                ctl.appearance.set_focused(f);
                sin_foco = !f;
            }
            Ev::Oculta(o) => {
                if o {
                    shell.to_background();
                    prop_assert!(!ui.window().is_visible(), "no se ocultó en la bandeja");
                } else {
                    // The return is done by the tray icon (`show` and the notice `shown(true)`),
                    // which cannot be clicked from here.
                    ui.show().unwrap();
                    ctl.appearance.set_hidden(false);
                }
                oculta = o;
                if !o {
                    sin_foco = false;
                }
            }
            Ev::Tapada(t) => {
                ctl.appearance.set_occluded(t);
                tapada = t;
            }
            Ev::Avanzar(n) => {
                let quieta = oculta || sin_foco || tapada;
                let antes = captura(&ui);
                avanzar_fino(n as u64 * paso);
                prop_assert!(
                    !ui.window().has_active_animations(),
                    "el fondo no debe redibujar en cada vuelta"
                );
                if quieta {
                    prop_assert!(
                        captura(&ui) == antes,
                        "el fondo se movió con la ventana quieta ({ev:?})"
                    );
                } else {
                    en_marcha += n as u64 * paso;
                }
            }
        }
    }
    let vivo = captura(&ui);
    ui.hide().unwrap();
    drop(shell);
    drop(ctl);
    prop_assert!(
        vivo == fondo_quieto_en(style, en_marcha),
        "tras {en_marcha} ms en marcha el fondo no va por donde debe"
    );
    Ok(())
}

/// Random sequences (few: each case takes about a second in debug).
fn fondo_quieto_al_azar(style: Style, casos: u32) {
    comprobar(
        casos,
        proptest::collection::vec(eventos(), 1..7),
        |secuencia| fondo_quieto(style, &secuencia),
    );
}

/// Each pause cause separately and the return from the tray, without randomness: randomness
/// almost never isolates one cause, and removing one of the three (or the focus cleanup on
/// return) passed with few cases. After each pause the window comes back and the background
/// has to keep moving.
fn fondo_quieto_por_causas(style: Style) {
    use Ev::*;
    let casos: [(&str, &[Ev]); 5] = [
        (
            "oculta en la bandeja",
            &[
                Avanzar(3),
                Oculta(true),
                Avanzar(3),
                Oculta(false),
                Avanzar(3),
            ],
        ),
        (
            "sin foco",
            &[Avanzar(3), Foco(false), Avanzar(3), Foco(true), Avanzar(3)],
        ),
        (
            "tapada o minimizada",
            &[
                Avanzar(3),
                Tapada(true),
                Avanzar(3),
                Tapada(false),
                Avanzar(3),
            ],
        ),
        (
            "oculta sin foco, y de vuelta de la bandeja",
            &[
                Foco(false),
                Avanzar(3),
                Oculta(true),
                Avanzar(3),
                Oculta(false),
                Avanzar(3),
            ],
        ),
        (
            "oculta y tapada: basta con una para seguir quieta",
            &[
                Oculta(true),
                Tapada(true),
                Oculta(false),
                Avanzar(3),
                Tapada(false),
                Avanzar(3),
            ],
        ),
    ];
    for (que, secuencia) in casos {
        if let Err(e) = fondo_quieto(style, secuencia) {
            panic!("{style:?}, {que}: {e}");
        }
    }
}

#[test]
fn ventana() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    cierre_a_la_bandeja_al_azar();
    cierre_a_la_bandeja_exhaustivo();
    for style in [Style::Graphite, Style::Sebaspi] {
        fondo_quieto_por_causas(style);
    }
    fondo_quieto_al_azar(Style::Graphite, 8);
    fondo_quieto_al_azar(Style::Sebaspi, 5);
    eventos_de_winit_paran_el_fondo();
}
