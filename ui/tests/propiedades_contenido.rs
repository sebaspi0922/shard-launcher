//! Propiedad de Contenido sin clave de CurseForge: sea cual sea la secuencia
//! de eventos (elegir fuente, quitar o guardar la clave, cambiar tipo o
//! texto, contestar búsquedas), CurseForge solo está elegido y solo se busca
//! con clave guardada, y el selector de fuentes solo se ve con clave.
//!
//! Los eventos de fuente, tipo y texto entran por los callbacks de Slint
//! (`ContentState`), como en la ventana real.
//!
//! Un solo `#[test]` (el backend de pruebas de Slint se inicia una vez por
//! proceso) que corre el modelo de proptest a mano.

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

/// Qué le pasa a Contenido.
#[derive(Clone, Debug)]
enum Evento {
    /// Elegir la fuente (por código, como el selector).
    Fuente(&'static str),
    /// Cambia la clave guardada (se guarda o se quita).
    Clave(bool),
    Tipo(&'static str),
    Texto(String),
    /// Llega la respuesta de la búsqueda en curso.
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

/// Aplica la secuencia y comprueba el invariante tras cada evento.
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

    // Lo que Contenido sabe de la clave: nada hasta que llega `state`.
    let mut clave: Option<bool> = None;
    for (i, e) in eventos.iter().enumerate() {
        match e {
            // Por los callbacks de Slint, como el selector y el campo de búsqueda.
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
    // Los casos que el azar no siempre alcanza con pocas secuencias: elegir
    // CurseForge con clave y luego quitarla, y elegirlo sin clave.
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
