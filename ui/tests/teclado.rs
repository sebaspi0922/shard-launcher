//! Teclado: por dónde pasa Tab en cada pantalla, leyendo el foco real
//! (`comun::teclado`). Hoy solo los campos de texto reciben foco; lo que se
//! comprueba aquí es que Tab no se pierde en paradas invisibles.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;

use std::rc::Rc;

use comun::teclado::{self, assert_orden_tab, assert_tab_sin_paradas_invisibles, settle};
use shard_ui::accounts::Accounts;
use shard_ui::console::Console;
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::{InstanceTab, MainWindow, Route};
use i_slint_backend_testing::{ElementHandle, ElementRoot};
use slint::ComponentHandle;

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    _servers: Rc<Servers>,
    _settings: Rc<Settings>,
    detail: Rc<InstanceDetail>,
    _console: Rc<Console>,
}

fn app(route: Route) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    let servers = Servers::new(&ui, ctl.clone(), acc, Box::new(rec.clone()));
    // Como en main.rs: la lista de Servidores sigue al controlador.
    let s = Rc::downgrade(&servers);
    ctl.on_refresh(move |_| {
        if let Some(s) = s.upgrade() {
            s.refresh();
        }
    });
    let settings = Settings::new(&ui, ctl.clone(), Box::new(rec.clone()), fixtures::TOTAL_MB, fixtures::DATA_DIR, fixtures::CORE_VERSION);
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let console = Console::new(&ui, &detail);
    ui.set_route(route);
    ui.invoke_route_changed(route);
    ui.show().unwrap();
    settle();
    App { ui, ctl, _servers: servers, _settings: settings, detail, _console: console }
}

/// Al arrancar nada tiene el foco; Tab no pasa por nada invisible ni mudo.
fn sin_paradas_invisibles() {
    for (donde, route) in [("Inicio", Route::Home), ("Ajustes", Route::Settings)] {
        let a = app(route);
        assert_eq!(teclado::focused(&a.ui), None, "{donde}: foco al arrancar");
        assert_tab_sin_paradas_invisibles(&a.ui, donde);
    }
}

/// Servidores con la lista y sus estados (botones «más» y menús incluidos).
fn servidores_con_lista() {
    let a = app(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    a.ctl.set_statuses(fixtures::sample_statuses_all());
    settle();
    assert_eq!(by_id(&a.ui, "server").len(), 4, "Servidores: la lista está pintada");
    assert_eq!(teclado::focused(&a.ui), None, "Servidores: foco al arrancar");
    assert_tab_sin_paradas_invisibles(&a.ui, "Servidores");
}

fn by_id(ui: &MainWindow, id: &str) -> Vec<ElementHandle> {
    let id = id.to_owned();
    ui.root_element()
        .query_descendants()
        .match_predicate(move |e| e.accessible_id().as_deref() == Some(id.as_str()))
        .find_all()
}

/// En Instancias, Tab solo pasa por el buscador (ida y vuelta).
fn instancias_solo_el_buscador() {
    let a = app(Route::Instances);
    assert_orden_tab(&a.ui, &["Buscar por nombre, versión o loader"]);
    teclado::shift_tab(&a.ui);
    assert_eq!(teclado::focused(&a.ui).map(|f| f.nombre()).as_deref(), Some("Buscar por nombre, versión o loader"));
}

/// Registros del detalle: el filtro y nada invisible.
fn registros_sin_paradas_invisibles() {
    let a = app(Route::Instances);
    a.detail.open("survival-amigos", Some(InstanceTab::Logs));
    settle();
    assert_tab_sin_paradas_invisibles(&a.ui, "Registros");
}

#[test]
fn recorridos_con_tab() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    sin_paradas_invisibles();
    servidores_con_lista();
    instancias_solo_el_buscador();
    registros_sin_paradas_invisibles();
}
