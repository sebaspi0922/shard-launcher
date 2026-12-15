//! Una ventana oculta en la bandeja siempre tiene bandeja a la que volver
//! (B006). Con `SHARD_TRAY` a 0 y a 1, desde cualquier comportamiento de
//! cierre y en cualquier orden de cerrar, Esc, «Dejar en segundo plano»,
//! «Recordar mi elección», reabrir y arrancar con `--background`:
//!
//! - sin bandeja la ventana nunca queda oculta (visible o minimizada);
//! - la propiedad no es vacía: el test exige que algún caso con bandeja llegue
//!   a ocultar la ventana y alguno sin bandeja a minimizarla.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso y cada caso usa una ventana nueva. Límite: es el estado de la
//! ventana de prueba, no el de un escritorio con bandeja de verdad.

mod comun;

use std::cell::Cell;
use std::rc::Rc;

use comun::{NoActions, by_label, click};
use lcore::settings::CloseBehavior;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::MainWindow;
use shard_ui::controller::Controller;
use shard_ui::fixtures;
use shard_ui::window::{Shell, start_hidden, tray_host_available};
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};

#[derive(Clone, Copy, Debug)]
enum Paso {
    /// El botón «Cerrar» de la ventana.
    Cerrar,
    Esc,
    DejarEnSegundoPlano,
    Recordar,
    /// Volver desde la bandeja o desde el escritorio.
    Reabrir,
    /// Arrancar con `--background` (primer arranque aparte).
    ArrancarOculta {
        primer_arranque: bool,
    },
}

fn paso() -> impl Strategy<Value = Paso> {
    prop_oneof![
        3 => Just(Paso::Cerrar),
        1 => Just(Paso::Esc),
        3 => Just(Paso::DejarEnSegundoPlano),
        2 => Just(Paso::Recordar),
        2 => Just(Paso::Reabrir),
        1 => any::<bool>().prop_map(|primer_arranque| Paso::ArrancarOculta { primer_arranque }),
    ]
}

fn comportamiento() -> impl Strategy<Value = CloseBehavior> {
    // `Quit` sale del bucle de eventos: no es lo que se prueba.
    prop_oneof![Just(CloseBehavior::Ask), Just(CloseBehavior::Tray)]
}

/// Aplica un paso como lo haría quien usa la ventana: lo que hay que pulsar
/// existe solo si la ventana se ve o el diálogo está abierto.
fn aplicar(ui: &MainWindow, shell: &Rc<Shell>, paso: Paso) {
    let visible = ui.window().is_visible();
    match paso {
        Paso::Cerrar if visible => click(&by_label(ui, "Cerrar")),
        Paso::Esc if visible => {
            ui.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Escape.into(),
            });
            ui.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Escape.into(),
            });
        }
        Paso::DejarEnSegundoPlano if visible && ui.get_close_dialog_open() => {
            click(&by_label(ui, "Dejar en segundo plano"))
        }
        Paso::Recordar if visible && ui.get_close_dialog_open() => {
            click(&by_label(ui, "Recordar mi elección"))
        }
        Paso::Reabrir => ui.show().unwrap(),
        Paso::ArrancarOculta { primer_arranque } => {
            // Como `main`: oculta o se muestra.
            if start_hidden(true, primer_arranque, tray_host_available) {
                shell.to_background();
            } else {
                ui.show().unwrap();
            }
        }
        _ => {}
    }
    i_slint_backend_testing::testing_backend::mock_elapsed_time(100);
}

#[test]
fn la_ventana_oculta_siempre_tiene_bandeja() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();

    let ocultas = Cell::new(0u32);
    let minimizadas = Cell::new(0u32);
    let config = Config {
        cases: 64,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    };
    let casos = (
        any::<bool>(),
        comportamiento(),
        prop::collection::vec(paso(), 1..14),
    );
    TestRunner::new(config)
        .run(&casos, |(con_bandeja, inicial, pasos)| {
            // SAFETY: un solo hilo de test.
            unsafe { std::env::set_var("SHARD_TRAY", if con_bandeja { "1" } else { "0" }) };
            let ui = MainWindow::new().unwrap();
            ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
            ui.set_animate_background(false);
            let _ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
            ui.show().unwrap();
            let shell = Shell::new(&ui, inicial, None);
            for p in &pasos {
                aplicar(&ui, &shell, *p);
                let oculta = !ui.window().is_visible();
                prop_assert!(
                    !oculta || tray_host_available(),
                    "oculta sin bandeja tras {:?} (pasos: {:?}, {:?})",
                    p,
                    pasos,
                    inicial
                );
                if oculta {
                    ocultas.set(ocultas.get() + 1);
                }
                if !con_bandeja && ui.window().is_minimized() {
                    minimizadas.set(minimizadas.get() + 1);
                }
            }
            drop(shell);
            Ok(())
        })
        .unwrap();

    // Que la propiedad no sea vacía: con bandeja se ocultó y sin ella se minimizó.
    assert!(ocultas.get() > 0, "ningún caso llegó a ocultar la ventana");
    assert!(
        minimizadas.get() > 0,
        "ningún caso llegó a minimizar sin bandeja"
    );
}
