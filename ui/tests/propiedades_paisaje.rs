//! Property of the landscape of Inicio's hero and of the detail header: whatever burst of
//! sizes arrives without yielding to the event loop (window startup, dragging the edge),
//! the landscape is painted only once, at the last size, and that is the one seen.
//!
//! A single `#[test]` (Slint's test backend starts once per process) that runs the proptest
//! model by hand.

mod comun;
use comun::{NoActions, settle};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::controller::Controller;
use shard_ui::fixtures;
use shard_ui::instance::InstanceDetail;
use shard_ui::{HomeState, InstanceState, MainWindow, Route};
use slint::ComponentHandle;

type Tamano = (f32, f32);

/// A burst: from one to twenty sizes, with repeats.
fn rafaga(w: std::ops::Range<f32>, h: std::ops::Range<f32>) -> impl Strategy<Value = Vec<Tamano>> {
    let un = (w, h);
    prop::collection::vec(
        prop_oneof![8 => un.clone(), 1 => Just((700.0, 300.0))],
        1..20,
    )
}

/// Two bursts separated by a settling of the event loop.
fn rafagas(
    w: std::ops::Range<f32>,
    h: std::ops::Range<f32>,
) -> impl Strategy<Value = (Vec<Tamano>, Vec<Tamano>)> {
    // Half of the time the second burst ends at the last size of the first (already painted:
    // nothing must be painted).
    (rafaga(w.clone(), h.clone()), rafaga(w, h), any::<bool>()).prop_map(|(a, mut b, repite)| {
        if repite {
            *b.last_mut().unwrap() = *a.last().unwrap();
        }
        (a, b)
    })
}

/// The size a landscape is stored under (whole pixels at scale 1).
fn clave((w, h): Tamano) -> (i64, i64) {
    (w.round() as i64, h.round() as i64)
}

/// Paints each burst with `enviar`, yields to the loop and checks how many new landscapes
/// there were: one if the last size was not already painted, none if it was.
fn comprueba(
    (a, b): &(Vec<Tamano>, Vec<Tamano>),
    pintados: impl Fn() -> usize,
    enviar: impl Fn(Tamano),
    mostrado_es: impl Fn(Tamano) -> bool,
) -> Result<(), TestCaseError> {
    // The sizes already in the cache (the window's startup burst is not known: those of the
    // test bursts do not repeat with it).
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
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ctl.set_account(Some(fixtures::ACTIVE_ACCOUNT));
    ui.set_route(Route::Home);
    ui.show().unwrap();
    settle();
    let hs = ui.global::<HomeState>();
    // The size the window already started with is also painted.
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
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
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
    // Hero and detail header sizes (width 100 to 1600).
    TestRunner::new(config.clone())
        .run(&rafagas(100.0..1600.0, 100.0..800.0), |r| hero(&r))
        .unwrap();
    TestRunner::new(config)
        .run(&rafagas(100.0..1600.0, 100.0..400.0), |r| detalle(&r))
        .unwrap();
}
