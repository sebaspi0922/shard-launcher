//! «Añadir» de la pestaña Contenido de una instancia abre el buscador de
//! Contenido para esa instancia y el tipo que se veía (con el aviso de
//! destino); lo que se instala desde ahí va a esa instancia. El buscador
//! abierto desde el raíl sigue sin destino.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
use comun::{by_id, by_label, click, settle};

use std::rc::Rc;

use shard_ui::content::{Content, Target};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder, inst_content as fx};
use shard_ui::inst_content::InstContent;
use shard_ui::instance::InstanceDetail;
use shard_ui::{ContentState, InstanceState, InstanceTab, MainWindow, Route};
use slint::{ComponentHandle, Model};

const ID: &str = "survival-amigos";

struct App {
    ui: MainWindow,
    inst: Rc<InstContent>,
    content: Rc<Content>,
    rec: Recorder,
}

/// La pestaña Contenido de «Survival con amigos», con su lista cargada.
fn app() -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let inst = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Content));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    fx::deliver(&inst, ID);
    settle();
    rec.take();
    App {
        ui,
        inst,
        content,
        rec,
    }
}

/// Contesta la búsqueda en curso con los datos de ejemplo.
fn answer(a: &App) {
    let s = a.content.search_state();
    a.content.page(
        s.generation(),
        Ok(fixtures::search_page(
            &s.filters,
            0,
            shard_ui::content::PAGE,
        )),
    );
    settle();
}

/// Pulsa «Add» de la pestaña y entrega la orden como lo hace `CoreContent`.
fn anadir(a: &App) {
    click(&by_id(&a.ui, "content-add-play")[0]);
    let asked = a.rec.take();
    let [browse] = asked.as_slice() else {
        panic!("{asked:?}")
    };
    let kind = browse
        .strip_prefix(&format!("content-browse {ID} "))
        .unwrap_or_else(|| panic!("{browse}"));
    a.inst.go_browse(ID, kind);
    settle();
}

fn el_destino() -> Option<Target> {
    Some(Target {
        instance_id: ID.into(),
        world: None,
    })
}

fn anadir_abre_el_buscador_para_la_instancia() {
    // Con «Todo» se buscan mods.
    let a = app();
    anadir(&a);
    assert_eq!(a.ui.get_route(), Route::Content);
    assert_eq!(a.content.target(), el_destino());
    let f = a.content.filters();
    assert_eq!(
        (f.kind.as_str(), f.mc.as_deref(), f.loader.as_deref()),
        ("mod", Some("1.21.4"), Some("fabric"))
    );
    a.content.installed_loaded(ID, fixtures::sample_installed());
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);
    // Lo que se instala desde ahí va a esa instancia.
    a.rec.take();
    click(&by_id(&a.ui, "card-play")[3]);
    assert_eq!(
        a.rec.take(),
        ["install survival-amigos entityculling None None"]
    );
    assert!(a.ui.global::<ContentState>().get_items().row_count() > 0);

    // Con el filtro de resource packs, se buscan resource packs.
    let a = app();
    click(&by_id(&a.ui, "filter")[2]);
    anadir(&a);
    assert_eq!(a.content.target(), el_destino());
    assert_eq!(a.content.filters().kind, "resourcepack");
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);

    // Y con el de shaders, shaders.
    let a = app();
    click(&by_id(&a.ui, "filter")[3]);
    anadir(&a);
    assert_eq!(a.content.filters().kind, "shader");

    // «Volver a la instancia» vuelve al detalle de la instancia, en la
    // pestaña Contenido (con el `opener` real), y quita el destino.
    let a = app();
    anadir(&a);
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);
    click(&by_id(&a.ui, "back-to-instance")[0]);
    assert_eq!(a.ui.get_route(), Route::Instances);
    assert_eq!(a.ui.global::<InstanceState>().get_id(), ID);
    // Vuelve a la pestaña de la que salió, no a Ajustes.
    assert_eq!(
        a.ui.global::<InstanceState>().get_tab(),
        InstanceTab::Content
    );
    assert_eq!(a.content.target(), None);
}

fn el_rail_abre_el_buscador_sin_destino() {
    // Sin haber pasado por «Añadir».
    let a = app();
    click(&by_label(&a.ui, "Content"));
    assert_eq!(a.ui.get_route(), Route::Content);
    assert_eq!(a.content.target(), None);
    answer(&a);
    assert!(by_id(&a.ui, "target").is_empty());

    // Tras «Añadir», salir y volver por el raíl quita el destino.
    let a = app();
    anadir(&a);
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);
    click(&by_label(&a.ui, "Instances"));
    click(&by_label(&a.ui, "Content"));
    assert_eq!(a.ui.get_route(), Route::Content);
    assert_eq!(a.content.target(), None);
    answer(&a);
    assert!(by_id(&a.ui, "target").is_empty());

    // Pulsar Contenido en el raíl estando ya en el buscador con destino, también.
    let a = app();
    anadir(&a);
    answer(&a);
    click(&by_label(&a.ui, "Content"));
    assert_eq!(a.content.target(), None);
    assert!(by_id(&a.ui, "target").is_empty());
}

#[test]
fn anadir_con_destino() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    anadir_abre_el_buscador_para_la_instancia();
    el_rail_abre_el_buscador_sin_destino();
}
