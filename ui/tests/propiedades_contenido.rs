//! Property of Contenido without a CurseForge key: whatever the sequence of events (choose
//! source, remove or save the key, change type or text, answer searches), CurseForge is only
//! selected and only searched with a saved key, and the source selector is only seen with a
//! key.
//!
//! The source, type and text events enter through Slint's callbacks (`ContentState`), as in
//! the real window.
//!
//! A single `#[test]` (Slint's test backend starts once per process) that runs the proptest
//! model by hand.

mod comun;
use comun::settle;

use i_slint_backend_testing::ElementRoot;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::content::Content;
use shard_ui::controller::Controller;
use shard_ui::curseforge::Keys;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::{ContentState, MainWindow, Route};
use slint::ComponentHandle;

/// What happens to Contenido.
#[derive(Clone, Debug)]
enum Evento {
    /// Choose the source (by code, like the selector).
    Fuente(&'static str),
    /// Changes the saved key (it is saved or removed).
    Clave(bool),
    Tipo(&'static str),
    Texto(String),
    /// The response of the search in progress arrives.
    Responder,
}

fn evento() -> impl Strategy<Value = Evento> {
    prop_oneof![
        3 => prop::sample::select(vec!["modrinth", "curseforge"]).prop_map(Evento::Fuente),
        3 => any::<bool>().prop_map(Evento::Clave),
        1 => prop::sample::select(vec!["mod", "shader", "resourcepack", "modpack"]).prop_map(Evento::Tipo),
        1 => "[a-z{}]{0,5}".prop_map(Evento::Texto),
        2 => Just(Evento::Responder),
    ]
}

fn selector(ui: &MainWindow) -> usize {
    ui.root_element()
        .query_descendants()
        .match_predicate(|e| e.accessible_id().as_deref() == Some("source"))
        .find_all()
        .len()
}

/// Applies the sequence and checks the invariant after each event.
fn corre(eventos: &[Evento]) -> Result<(), TestCaseError> {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let keys = Keys::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    {
        let c = content.clone();
        keys.on_change(move |has| c.key_state(has));
    }
    ui.show().unwrap();
    settle();
    ui.set_route(Route::Content);
    ui.invoke_route_changed(Route::Content);
    settle();
    rec.take();

    // What Contenido knows about the key: nothing until `state` arrives.
    let mut clave: Option<bool> = None;
    for (i, e) in eventos.iter().enumerate() {
        match e {
            // Through Slint's callbacks, like the selector and the search field.
            Evento::Fuente(s) => ui
                .global::<ContentState>()
                .invoke_source_changed((*s).into()),
            Evento::Clave(has) => {
                keys.state(*has);
                clave = Some(*has);
            }
            Evento::Tipo(k) => ui.global::<ContentState>().invoke_kind_changed((*k).into()),
            Evento::Texto(t) => ui
                .global::<ContentState>()
                .invoke_text_edited(t.as_str().into()),
            Evento::Responder => {
                let s = content.search_state();
                content.page(
                    s.generation(),
                    Ok(fixtures::search_page(
                        &s.filters,
                        0,
                        shard_ui::content::PAGE,
                    )),
                );
            }
        }
        settle();
        let f = content.filters();
        prop_assert!(
            f.source != "curseforge" || clave == Some(true),
            "tras {:?} (paso {}) la fuente es CurseForge con clave {:?}",
            e,
            i,
            clave
        );
        for pedido in rec.take().into_iter().filter(|x| x.starts_with("search ")) {
            prop_assert!(
                !pedido.starts_with("search curseforge") || clave == Some(true),
                "tras {:?} (paso {}) se busca sin clave: {}",
                e,
                i,
                pedido
            );
        }
        prop_assert_eq!(
            selector(&ui),
            usize::from(clave == Some(true)),
            "selector de fuentes tras {:?}",
            e
        );
    }
    Ok(())
}

#[test]
fn curseforge_solo_con_clave_sea_cual_sea_el_orden() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    // The cases that randomness does not always reach with few sequences: choose CurseForge
    // with a key and then remove it, and choose it without a key.
    corre(&[
        Evento::Clave(true),
        Evento::Fuente("curseforge"),
        Evento::Responder,
        Evento::Clave(false),
        Evento::Responder,
    ])
    .unwrap();
    corre(&[
        Evento::Fuente("curseforge"),
        Evento::Clave(true),
        Evento::Fuente("curseforge"),
        Evento::Clave(false),
    ])
    .unwrap();
    let config = Config {
        cases: 8,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    };
    TestRunner::new(config)
        .run(&prop::collection::vec(evento(), 1..12), |eventos| {
            corre(&eventos)
        })
        .unwrap();
}
