//! Propiedades de la ventana: cerrar a la bandeja con y sin bandeja en el
//! sistema, y fondos animados quietos con la ventana oculta o sin foco.
//!
//! Con qué se hace y qué queda fuera:
//!
//! - El arranque con `--background` (ocultar la ventana solo con bandeja y
//!   sin asistente de primer arranque) se decide en línea en `main` y no se
//!   puede llamar desde aquí; su decisión (`start_hidden`) la cubre
//!   `propiedades_arranque.rs`. Lo que sí se prueba aquí es el
//!   `Shell::to_background` que usa.
//! - La detección real de la bandeja (el `StatusNotifierWatcher` de D-Bus en
//!   Linux) no se prueba: los tests fuerzan `SHARD_TRAY=0|1`. Asumir que
//!   siempre hay bandeja no rompería nada aquí.
//! - El fondo se oculta con `Shell::to_background` y el aviso `shown` llega
//!   al fondo por el cableado real de `Shell::pause_background`, como en
//!   `main`. La vuelta (clic en el icono de la bandeja, que muestra la
//!   ventana y avisa `shown(true)`) no se puede pulsar desde un test: se
//!   muestra la ventana y se avisa a mano.
//! - Los eventos de winit `Focused` y `Occluded` llegan al fondo por
//!   `window::apply_window_event`, la función que llama `pause_background`
//!   desde el gancho de winit. No se pueden mandar eventos de winit a una
//!   ventana de pruebas: se llama a esa función con `WindowEvent`s de winit
//!   y se compara con `set_focused` y `set_occluded` directos. Que el
//!   gancho de `pause_background` la llame (y le pase `has_focus` de la
//!   ventana real) no se ve desde aquí: es una línea.
//! - El tiempo pasa en pasos finos de 2 ms y se compara con la escena quieta
//!   en el instante transcurrido: un temporizador que dispare más a menudo
//!   (o que sume más de la cuenta por tic) va más deprisa y se nota. Cada
//!   `Avanzar` dura un múltiplo del periodo del fondo (100 ms en Grafito,
//!   `shell.slint`; `1000 / SPHERE_FPS` en Sebaspi, `paso_de`), porque el
//!   fondo solo se mueve a saltos de un periodo: cambiar el periodo a otro
//!   que no divida esos 100 ms o esos `1000 / SPHERE_FPS` ms pide cambiar
//!   también `paso_de`; uno que los divida y mantenga el ritmo pasa.
//!
//! Un solo `#[test]` porque el backend de pruebas de Slint se inicia una vez
//! por proceso; cada caso usa una ventana nueva (salvo `winit_igual_que_directo`,
//! que reutiliza una). Los casos de proptest corren
//! en este mismo hilo (sin `proptest!`) para no necesitar un hilo por caso.

use lcore::settings::CloseBehavior;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use shard_ui::controller::{Actions, Controller};
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::Style;
use shard_ui::window::{Shell, apply_window_event};
use shard_ui::{Backdrop, MainWindow, Route, backdrop, fixtures};
use slint::ComponentHandle;
use slint::platform::WindowEvent;
use slint::winit_030::winit::event::WindowEvent as EventoWinit;

/// Semilla fija y sin persistencia: CI es determinista.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 300,
        ..Config::default()
    }
}

/// Corre la propiedad y, si falla, entra en pánico con el caso mínimo.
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

struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
    fn join_server(&self, _: &str, _: &str, _: Option<&str>) {}
    fn diagnose(&self, _: &str) {}
    fn show_logs(&self, _: &str) {}
    fn install_update(&self) {}
    fn restart_update(&self, _: &std::path::Path) {}
    fn open_url(&self, _: &str) {}
}

fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);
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
    /// Alt+F4 o el botón del gestor de ventanas.
    CierreDelSistema,
    /// La «✕» de la barra de título.
    BotonCerrar,
    /// En el diálogo: «Dejar en segundo plano», con o sin «Recordar».
    DejarEnSegundoPlano {
        recordar: bool,
    },
    CancelarDialogo,
    /// Desde la bandeja (o el lanzador): la ventana vuelve.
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

/// Una secuencia de operaciones sobre una ventana nueva, con o sin bandeja en
/// el sistema y con «preguntar» o «bandeja» como comportamiento al cerrar: la
/// ventana nunca queda oculta si no hay quien dibuje el icono para volver
/// (queda minimizada) y, con bandeja, cerrar la oculta de verdad; tras
/// «Recordar» ya no pregunta.
fn cierre_a_la_bandeja(
    bandeja: bool,
    pregunta: bool,
    secuencia: &[Op],
) -> Result<(), TestCaseError> {
    // SAFETY: un solo hilo de test.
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
            // Una ventana oculta no recibe más que la reapertura.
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
                // Sin bandeja, «dejar en segundo plano» minimiza, no oculta.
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
        // La invariante: sin bandeja en el sistema, la ventana siempre
        // está a la vista (visible, aunque sea minimizada).
        prop_assert!(
            bandeja || ui.window().is_visible(),
            "sin bandeja la ventana quedó oculta tras {op:?}"
        );
    }
    drop(shell);
    ui.hide().unwrap();
    Ok(())
}

/// Secuencias largas al azar.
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

/// Todas las secuencias de hasta `largo` operaciones de `alfabeto`.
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

/// Y, sin azar, todas las secuencias de hasta 3 operaciones, con y sin
/// bandeja en el sistema: con «preguntar» (la única donde sale el diálogo;
/// sin minimizar, que no lo toca y ya sale en las otras) y con «bandeja». El azar no daba con
/// «cierre y elegir dejar en segundo plano» cuando esa vía ocultaba sin pasar
/// por `to_background`.
fn cierre_a_la_bandeja_exhaustivo() {
    let con_dialogo = [
        Op::CierreDelSistema,
        Op::BotonCerrar,
        Op::DejarEnSegundoPlano { recordar: false },
        Op::DejarEnSegundoPlano { recordar: true },
        Op::CancelarDialogo,
        Op::Reabrir,
    ];
    // Sin diálogo, elegir y cancelar no hacen nada: se omiten.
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

/// Un evento de winit que llega a la ventana y lo que `has_focus` contesta
/// cuando se le pregunta (en macOS, solo con `Focused`).
#[derive(Clone, Copy, Debug)]
enum Winit {
    Focused(bool, Option<bool>),
    Occluded(bool),
    /// Otro evento cualquiera: no toca el fondo.
    Otro,
}

fn eventos_winit() -> impl Strategy<Value = Winit> {
    prop_oneof![
        // `has_focus` que miente, que acierta o que no contesta.
        (any::<bool>(), proptest::option::of(any::<bool>()))
            .prop_map(|(f, hf)| Winit::Focused(f, hf)),
        any::<bool>().prop_map(Winit::Occluded),
        Just(Winit::Otro),
    ]
}

/// Si el fondo está parado tras cada paso de `secuencia`, mandando cada
/// evento por `apply_window_event` (`por_winit`) o llamando a mano a
/// `set_focused` y `set_occluded` con lo que debe llegar a ellos. Parte de
/// una ventana con foco y a la vista.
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
                // `has_focus` solo se pregunta en macOS.
                prop_assert_eq!(consultas.get(), macos as i32, "{:?}", ev);
            }
            (Winit::Focused(f, hf), false) => {
                // En macOS manda la ventana; si no contesta, el evento.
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

/// Para cualquier secuencia de `Focused` y `Occluded` (y otros eventos), el
/// fondo queda como con las llamadas directas; con un `has_focus` que
/// contradice el evento manda `has_focus` solo en macOS.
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

/// Al azar y, sin azar, todas las secuencias de hasta 3 eventos con
/// `has_focus` sin contradecir o sin contestar, más los casos en que
/// `has_focus` contradice al evento (el azar los aísla mal, y quitar una de
/// las dos ramas pasaba con pocos casos).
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
    // Lo que se ve: en macOS manda `has_focus`; en el resto, el evento.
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
    // Y las causas se ven por separado en el estado del fondo.
    let p = pausas(&ui, &ctl, &[Winit::Occluded(true)], true).unwrap();
    assert_eq!(p, [true], "Occluded(true) no paró el fondo");
    ui.hide().unwrap();
}

// ---- Fondo animado -------------------------------------------------------

/// Lo que le pasa a la ventana: tiempo y avisos del sistema.
#[derive(Clone, Copy, Debug)]
enum Ev {
    /// Tiempo en marcha: tantos periodos del temporizador del fondo.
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

/// Ventana de 1280 × 800 en Instancias con el estilo dado. `animate` =
/// fondo con reloj (si no, quieto donde se le diga).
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

/// Avanza el reloj simulado `pasos` veces `step` ms (los temporizadores
/// repetidos saltan como mucho una vez por paso).
fn avanzar(pasos: u64, step: u64) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    for _ in 0..pasos {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(step);
    }
}

/// Lo que avanza el reloj simulado de una vez dentro de `avanzar_fino`: poco
/// para que un temporizador que dispare más a menudo se note.
const PASO_FINO_MS: u64 = 2;

/// Avanza el reloj simulado `ms` en pasos finos de `PASO_FINO_MS`. Un
/// temporizador repetido salta como mucho una vez por paso: con pasos gruesos
/// (el periodo entero) uno más rápido que el debido pasaría por bueno. Así
/// pasa el tiempo real que dice `ms`, tenga el fondo el periodo que tenga.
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

/// El fondo quieto en el instante `ms` de su propio reloj.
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

/// Paso del reloj del fondo (un tic de su temporizador) según el estilo.
fn paso_de(style: Style) -> u64 {
    if style == Style::Sebaspi {
        1000 / backdrop::SPHERE_FPS as u64
    } else {
        100
    }
}

/// Una secuencia de tiempo, foco, ocultar y tapar: el fondo no pide
/// fotogramas a cada vsync, se queda quieto mientras la ventana está oculta,
/// sin foco o tapada, y al final va justo por donde lo dejaría la escena
/// quieta tras el tiempo que estuvo en marcha. Reglas de pausa: sin foco solo
/// vale hasta que la ventana vuelve de la bandeja.
fn fondo_quieto(style: Style, secuencia: &[Ev]) -> Result<(), TestCaseError> {
    let paso = paso_de(style);
    avanzar(5, 250);
    // SAFETY: un solo hilo de test.
    unsafe { std::env::set_var("SHARD_TRAY", "1") };
    let (ui, ctl) = ventana_con_fondo(style, true);
    // El mismo cableado que `main`: ocultar en la bandeja avisa al fondo.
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
                    // La vuelta la hace el icono de la bandeja (`show` y el
                    // aviso `shown(true)`), que desde aquí no se puede pulsar.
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

/// Secuencias al azar (pocas: cada caso tarda cerca de un segundo en debug).
fn fondo_quieto_al_azar(style: Style, casos: u32) {
    comprobar(
        casos,
        proptest::collection::vec(eventos(), 1..7),
        |secuencia| fondo_quieto(style, &secuencia),
    );
}

/// Cada causa de pausa por separado y la vuelta de la bandeja, sin azar: el
/// azar casi nunca aísla una causa, y quitar una de las tres (o la limpieza
/// del foco al volver) pasaba con pocos casos. Tras cada pausa la ventana
/// vuelve y el fondo tiene que seguir moviéndose.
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
