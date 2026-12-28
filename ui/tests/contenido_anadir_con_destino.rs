//! «Añadir» of an instance's Content tab opens the Content browser for that instance and
//! the type that was being viewed (with it in «Instalar en»); what is installed from there
//! goes to that instance. The browser opened from the rail still has no destination.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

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

/// The Content tab of «Survival con amigos», with its list loaded.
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

/// Answers the search in progress with the sample data.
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

/// Presses «Add» of the tab and delivers the order as `CoreContent` does.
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
    // With «Todo», mods are searched.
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
    // What is installed from there goes to that instance.
    a.rec.take();
    click(&by_id(&a.ui, "card-play")[3]);
    assert_eq!(
        a.rec.take(),
        ["install survival-amigos entityculling None None"]
    );
    assert!(a.ui.global::<ContentState>().get_items().row_count() > 0);

    // With the resource packs filter, resource packs are searched.
    let a = app();
    click(&by_id(&a.ui, "filter")[2]);
    anadir(&a);
    assert_eq!(a.content.target(), el_destino());
    assert_eq!(a.content.filters().kind, "resourcepack");
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);

    // And with the shaders one, shaders.
    let a = app();
    click(&by_id(&a.ui, "filter")[3]);
    anadir(&a);
    assert_eq!(a.content.filters().kind, "shader");

    // The arrow goes back to the instance detail, on the Content tab (with the real `opener`),
    // and removes the destination.
    let a = app();
    anadir(&a);
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);
    click(&by_id(&a.ui, "back-to-instance")[0]);
    assert_eq!(a.ui.get_route(), Route::Instances);
    assert_eq!(a.ui.global::<InstanceState>().get_id(), ID);
    // It goes back to the tab it came from, not to Settings.
    assert_eq!(
        a.ui.global::<InstanceState>().get_tab(),
        InstanceTab::Content
    );
    assert_eq!(a.content.target(), None);
}

fn el_rail_abre_el_buscador_sin_destino() {
    // Without having gone through «Añadir».
    let a = app();
    click(&by_label(&a.ui, "Explore"));
    assert_eq!(a.ui.get_route(), Route::Content);
    assert_eq!(a.content.target(), None);
    answer(&a);
    assert!(by_id(&a.ui, "target").is_empty());

    // After «Añadir», leaving and returning through the rail removes the destination, with its
    // version and loader. Nothing is searched while the page is out of view.
    let a = app();
    anadir(&a);
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);
    let searches = |a: &App| -> Vec<String> {
        a.rec
            .take()
            .into_iter()
            .filter(|x| x.starts_with("search "))
            .collect()
    };
    a.rec.take();
    click(&by_label(&a.ui, "Instances"));
    assert!(searches(&a).is_empty());
    click(&by_label(&a.ui, "Explore"));
    assert_eq!(a.ui.get_route(), Route::Content);
    assert_eq!(a.content.target(), None);
    let f = a.content.filters();
    assert_eq!((f.mc, f.loader), (None, None));
    assert_eq!(searches(&a).len(), 1);
    answer(&a);
    assert!(by_id(&a.ui, "target").is_empty());

    // Pressing Explore in the rail while already in the browser with a destination, too.
    let a = app();
    anadir(&a);
    answer(&a);
    click(&by_label(&a.ui, "Explore"));
    assert_eq!(a.content.target(), None);
    assert!(by_id(&a.ui, "target").is_empty());
}

/// «Install» in Explore and back to the instance while it downloads: when the install ends,
/// the tab that is in front reads its list again, as after adding a file.
fn lo_instalado_al_volver_sale_en_la_lista() {
    let lists = |a: &App| -> Vec<String> {
        let asked = a.rec.take().into_iter();
        asked.filter(|x| x.starts_with("content-list ")).collect()
    };
    let a = app();
    anadir(&a);
    a.content.installed_loaded(ID, fixtures::sample_installed());
    answer(&a);
    a.rec.take();
    click(&by_id(&a.ui, "card-play")[3]);
    assert_eq!(
        a.rec.take(),
        ["install survival-amigos entityculling None None"]
    );
    // Back with the download running: the tab reads the disk, still without the mod.
    click(&by_id(&a.ui, "back-to-instance")[0]);
    assert_eq!(a.inst.id().as_deref(), Some(ID));
    assert_eq!(lists(&a), [format!("content-list {ID}")]);
    fx::deliver(&a.inst, ID);
    settle();
    a.rec.take();
    // The answer of the core to that install.
    let req = shard_ui::content::InstallRequest {
        edition: a.content.filters().edition,
        instance_id: ID.into(),
        source: "modrinth".into(),
        project: "entityculling".into(),
        project_title: "Entity Culling".into(),
        version: None,
        replaces: None,
        world: None,
    };
    a.content.install_done(&req, Ok(Default::default()));
    settle();
    assert!(a.ui.get_toast_message().contains("Entity Culling"));
    assert_eq!(
        lists(&a),
        [format!("content-list {ID}")],
        "the install ended with its Content tab in view: the list is read again"
    );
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
    lo_instalado_al_volver_sale_en_la_lista();
}
