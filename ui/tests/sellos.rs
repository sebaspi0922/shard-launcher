//! `loaded` stamps of `timing` (the ones the `tools/medir` script waits for): they come out
//! when the last thing requested has already arrived, also if it fails or there was nothing.
//!
//! A single `#[test]`: the variable is read once per process and Slint's test backend starts
//! once per process.

mod comun;
use comun::NoActions;

use std::rc::Rc;

use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder, inst_content as fx};
use shard_ui::inst_content::InstContent;
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::{Pixels, Screenshots, THUMB_WIDTH};
use shard_ui::timing::{mark, seen_since};
use shard_ui::{InstanceTab, MainWindow};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";

struct App {
    _ui: MainWindow,
    content: Rc<InstContent>,
    shots: Rc<Screenshots>,
}

fn app(tab: InstanceTab) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    let shots = Screenshots::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    ui.show().unwrap();
    detail.open(ID, Some(tab));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);
    App {
        _ui: ui,
        content,
        shots,
    }
}

fn icons() -> Vec<(String, String)> {
    fx::sample_icons(&fx::sample_content())
}

fn miniatura() -> Pixels {
    Pixels::new(4, 4)
}

fn contenido() {
    // With icons: `icons_list` when the list arrives; `loaded`, with the last image (one that
    // fails also counts).
    let a = app(InstanceTab::Content);
    let lista = icons();
    let m = mark();
    a.content.icons_loaded(ID, lista.clone());
    assert!(seen_since(m, "icons_list tab=contenido"));
    assert!(
        !seen_since(m, "loaded tab=contenido"),
        "no hay imágenes todavía"
    );
    for (i, (_, url)) in lista.iter().enumerate() {
        assert!(
            !seen_since(m, "loaded tab=contenido"),
            "faltan {} imágenes",
            lista.len() - i
        );
        a.content.icon_loaded(url, (i % 2 == 0).then(miniatura));
    }
    assert!(seen_since(m, "loaded tab=contenido"));

    // Without icons: immediately.
    let m = mark();
    a.content.icons_loaded(ID, Vec::new());
    assert!(seen_since(m, "loaded tab=contenido n=0"));

    // With all the images already in memory: also immediately. The ones that failed are asked
    // for again, so they have to arrive first.
    a.content.icons_loaded(ID, lista.clone());
    for (_, url) in &lista {
        a.content.icon_loaded(url, Some(miniatura()));
    }
    let m = mark();
    a.content.icons_loaded(ID, lista);
    assert!(seen_since(m, "loaded tab=contenido"));
}

fn capturas() {
    let a = app(InstanceTab::Screenshots);
    // 0 screenshots: no thumbnail will arrive, the stamp comes out when listing.
    let m = mark();
    a.shots.listed(ID, Ok(Vec::new()));
    assert!(seen_since(m, "loaded tab=capturas n=0"));

    // Several: it comes out with the last one, even if that one fails.
    let lista = fixtures::screenshots::sample_screenshots();
    let m = mark();
    a.shots.listed(ID, Ok(lista.clone()));
    assert!(seen_since(m, "listed tab=capturas n=9"));
    assert!(!seen_since(m, "loaded tab=capturas"));
    for (i, s) in lista.iter().enumerate() {
        assert!(
            !seen_since(m, "loaded tab=capturas"),
            "faltan {} miniaturas",
            lista.len() - i
        );
        let px = (i != lista.len() - 1).then(miniatura);
        a.shots.image_loaded(&s.path, THUMB_WIDTH, px);
    }
    assert!(seen_since(m, "loaded tab=capturas n=8"));

    // All fail: it comes out anyway (before, a TIMEOUT was waited for).
    let a = app(InstanceTab::Screenshots);
    let m = mark();
    a.shots.listed(ID, Ok(lista.clone()));
    for s in &lista {
        a.shots.image_loaded(&s.path, THUMB_WIDTH, None);
    }
    assert!(seen_since(m, "loaded tab=capturas n=0"));
}

#[test]
fn sellos_de_carga() {
    // Before anything reads `timing::enabled()`.
    unsafe { std::env::set_var("SHARD_TIMING", "1") };
    assert!(shard_ui::timing::enabled());
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();

    // With the variable, the arguments of `stamp!` are evaluated and the stamp is left.
    let m = mark();
    let mut evaluado = false;
    shard_ui::stamp!("prueba", "ok={}", {
        evaluado = true;
        1
    });
    assert!(evaluado);
    assert!(seen_since(m, "prueba ok=1"));

    contenido();
    capturas();
}
