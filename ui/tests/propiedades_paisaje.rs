//! Propiedad del paisaje del hero de Inicio y de la cabecera del detalle:
//! sea cual sea la ráfaga de tamaños que llegue sin ceder al bucle de
//! eventos (el arranque de la ventana, un arrastre del borde), el paisaje se
//! pinta una sola vez, al último tamaño, y es el que se ve.
//!
//! Un solo `#[test]` (el backend de pruebas de Slint se inicia una vez por
//! proceso) que corre el modelo de proptest a mano.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures;
use shard_ui::instance::InstanceDetail;
use shard_ui::{HomeState, InstanceState, MainWindow, Route};
use slint::ComponentHandle;

/// Acciones que no hacen nada: aquí solo importan los paisajes.
struct Nada;

impl Actions for Nada {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
    fn join_server(&self, _: &str, _: &str, _: Option<&str>) {}
    fn accounts(&self) {}
    fn diagnose(&self, _: &str) {}
    fn show_logs(&self, _: &str) {}
    fn install_update(&self) {}
    fn restart_update(&self, _: &std::path::Path) {}
    fn open_url(&self, _: &str) {}
}

fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);
}

type Tamano = (f32, f32);

/// Una ráfaga: de uno a veinte tamaños, con repetidos.
fn rafaga(w: std::ops::Range<f32>, h: std::ops::Range<f32>) -> impl Strategy<Value = Vec<Tamano>> {
    let un = (w, h);
    prop::collection::vec(
        prop_oneof![8 => un.clone(), 1 => Just((700.0, 300.0))],
        1..20,
    )
}

/// Dos ráfagas separadas por un asentamiento del bucle de eventos.
fn rafagas(
    w: std::ops::Range<f32>,
    h: std::ops::Range<f32>,
) -> impl Strategy<Value = (Vec<Tamano>, Vec<Tamano>)> {
    (rafaga(w.clone(), h.clone()), rafaga(w, h))
}

/// El tamaño por el que se guarda un paisaje (píxeles enteros a escala 1).
fn clave((w, h): Tamano) -> (i64, i64) {
    (w.round() as i64, h.round() as i64)
}

/// Pinta cada ráfaga con `enviar`, cede al bucle y comprueba cuántos paisajes
/// nuevos hubo: uno si el último tamaño no estaba ya pintado, ninguno si sí.
fn comprueba(
    (a, b): &(Vec<Tamano>, Vec<Tamano>),
    pintados: impl Fn() -> usize,
    enviar: impl Fn(Tamano),
    mostrado_es: impl Fn(Tamano) -> bool,
) -> Result<(), TestCaseError> {
    // Los tamaños que ya están en la caché (la ráfaga de arranque de la ventana
    // no se conoce: los de las ráfagas de prueba no se repiten con ella).
    let mut vistos: Vec<(i64, i64)> = Vec::new();
    for rafaga in [a, b] {
        let antes = pintados();
        for t in rafaga {
            enviar(*t);
        }
        settle();
        let ultimo = *rafaga.last().unwrap();
        let nuevo = !vistos.contains(&clave(ultimo));
        prop_assert_eq!(
            pintados() - antes,
            usize::from(nuevo),
            "ráfaga de {} tamaños {:?}: se pintaron {} paisajes",
            rafaga.len(),
            rafaga,
            pintados() - antes
        );
        let antes = pintados();
        prop_assert!(
            mostrado_es(ultimo),
            "no se ve el paisaje del último tamaño {:?}",
            ultimo
        );
        prop_assert_eq!(pintados(), antes, "ver el paisaje no lo repinta");
        vistos.push(clave(ultimo));
    }
    Ok(())
}

fn hero(rafagas: &(Vec<Tamano>, Vec<Tamano>)) -> Result<(), TestCaseError> {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(Nada));
    ctl.set_instances(fixtures::sample_instances());
    ctl.set_account(Some(fixtures::ACTIVE_ACCOUNT));
    ui.set_route(Route::Home);
    ui.show().unwrap();
    settle();
    let hs = ui.global::<HomeState>();
    // El tamaño con el que ya arrancó la ventana también está pintado.
    let id = hs.get_hero().id.to_string();
    prop_assert!(!id.is_empty());
    comprueba(
        rafagas,
        || ctl.landscapes_painted(),
        |(w, h)| hs.invoke_hero_size(w, h),
        |(w, h)| hs.get_hero_art() == ctl.landscape(&id, 18.0, w, h),
    )
}

fn detalle(rafagas: &(Vec<Tamano>, Vec<Tamano>)) -> Result<(), TestCaseError> {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(Nada));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    let _detalle = InstanceDetail::new(&ui, ctl.clone(), Box::new(fixtures::Recorder::default()));
    ctl.open_instance("survival-amigos", None);
    settle();
    let st = ui.global::<InstanceState>();
    comprueba(
        rafagas,
        || ctl.landscapes_painted(),
        |(w, h)| st.invoke_art_size(w, h),
        |(w, h)| st.get_art() == ctl.landscape("survival-amigos", 16.0, w, h),
    )
}

#[test]
fn el_paisaje_se_pinta_una_vez_por_rafaga_de_tamanos() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let config = Config {
        cases: 8,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    };
    // Tamaños de hero y de cabecera de detalle (ancho 100 a 1600).
    TestRunner::new(config.clone())
        .run(&rafagas(100.0..1600.0, 100.0..800.0), |r| hero(&r))
        .unwrap();
    TestRunner::new(config)
        .run(&rafagas(100.0..1600.0, 100.0..400.0), |r| detalle(&r))
        .unwrap();
}
