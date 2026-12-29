//! Keyboard: where Tab goes on each screen, reading the real focus (`comun::teclado`).
//! Text fields, sliders and buttons, checkboxes, switches, segmented controls and dropdowns
//! receive focus (with their ring); the order is checked, and that Tab does not get lost in
//! invisible stops. Each screen is traversed with its data loaded.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
#[path = "teclado/propiedades.rs"]
mod propiedades;

use std::rc::Rc;

use comun::teclado::{
    self, assert_orden_tab, assert_tab_sin_paradas_invisibles, settle, tab_hasta,
};
use comun::{by_id, click_y_settle as click};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use i_slint_core::item_tree::ItemRc;
use i_slint_core::items::FocusScope;
use i_slint_core::window::WindowInner;
use shard_ui::accounts::{Account, Accounts};
use shard_ui::change_version::{ChangeVersion, Current};
use shard_ui::console::Console;
use shard_ui::content::Content;
use shard_ui::controller::Controller;
use shard_ui::create_instance::CreateInstance;
use shard_ui::curseforge::Keys;
use shard_ui::doctor::Doctor;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::join::JoinFriend;
use shard_ui::notices::CrashNotice;
use shard_ui::prefs::{AccentMode, UiPrefs};
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::theme::Style;
use shard_ui::trash::Trash;
use shard_ui::upgrade::Upgrade;
use shard_ui::{
    AccountsState, CapeItem, ChangeVersionState, ContentState, CreateInstanceState, CurseforgeKey,
    DoctorState, FirstRunState, InstanceState, InstanceTab, JoinState, MainWindow, ModpackNotice,
    Notices, Route, SelectMenu, ServersState, SettingsState, SkinsState, StopState, TrashState,
};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    acc: Rc<Accounts>,
    servers: Rc<Servers>,
    _join: Rc<JoinFriend>,
    settings: Rc<Settings>,
    detail: Rc<InstanceDetail>,
    _console: Rc<Console>,
    create: Rc<CreateInstance>,
    trash: Rc<Trash>,
    change: Rc<ChangeVersion>,
    upgrade: Rc<Upgrade>,
    doctor: Rc<Doctor>,
    keys: Rc<Keys>,
    content: Rc<Content>,
    rec: Recorder,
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
    let servers = Servers::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    let join = JoinFriend::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let keys = Keys::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    // As in main.rs: Servidores and Contenido follow the controller.
    let (s, c) = (Rc::downgrade(&servers), Rc::downgrade(&content));
    ctl.on_refresh(move |_| {
        if let Some(s) = s.upgrade() {
            s.refresh();
        }
        if let Some(c) = c.upgrade() {
            c.refresh();
        }
    });
    let c = Rc::downgrade(&content);
    keys.on_change(move |has| {
        if let Some(c) = c.upgrade() {
            c.key_state(has);
        }
    });
    keys.state(true);
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let console = Console::new(&ui, &detail);
    let create = CreateInstance::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let trash = Trash::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    shard_ui::create_instance::dialog_hooks(&ctl, &create, &trash);
    let change = ChangeVersion::new(&ui, detail.clone(), Box::new(rec.clone()));
    let upgrade = Upgrade::new(&ui, detail.clone(), Box::new(rec.clone()));
    let doctor = Doctor::new(&ui, ctl.clone(), Box::new(rec.clone()));
    ui.set_route(route);
    ui.invoke_route_changed(route);
    ui.show().unwrap();
    settle();
    rec.take();
    App {
        ui,
        ctl,
        acc,
        servers,
        _join: join,
        settings,
        detail,
        _console: console,
        create,
        trash,
        change,
        upgrade,
        doctor,
        keys,
        content,
        rec,
    }
}

/// One stop per group. The arrows change the view and take the ring to the element that
/// ends up selected.
fn rail_y_pestanas() {
    use slint::platform::Key;

    let a = app(Route::Instances);
    let ui = &a.ui;
    let mover = |key, label: &str| {
        teclado::pulsar(ui, &[], key);
        assert_eq!(nombre_foco(ui), label);
        assert_eq!(anillos(ui), 1, "anillo en {label}");
    };
    mover(Key::Tab, "Instancias");
    mover(Key::DownArrow, "Explorar");
    assert_eq!(ui.get_route(), Route::Content);
    mover(Key::DownArrow, "Servidores");
    mover(Key::End, "Ajustes");
    assert_eq!(ui.get_route(), Route::Settings);
    mover(Key::UpArrow, "Skins");
    mover(Key::Home, "Inicio");
    assert_eq!(ui.get_route(), Route::Home);
    mover(Key::DownArrow, "Instancias");
    assert_eq!(ui.get_route(), Route::Instances);
    teclado::tab(ui);
    assert_ne!(teclado::focused(ui).unwrap().rol, "Tab");
    teclado::shift_tab(ui);
    assert_eq!(nombre_foco(ui), "Instancias");

    let content = shard_ui::inst_content::InstContent::new(ui, &a.detail, Box::new(a.rec.clone()));
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Worlds));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    settle();
    tab_hasta(ui, 40, |f| f.id == "tab").expect("pestaña del detalle");
    assert_eq!(nombre_foco(ui), "Mundos");
    mover(Key::RightArrow, "Amigos");
    assert_eq!(ui.global::<InstanceState>().get_tab(), InstanceTab::Friends);
    mover(Key::RightArrow, "Capturas");
    assert_eq!(
        ui.global::<InstanceState>().get_tab(),
        InstanceTab::Screenshots
    );
    mover(Key::RightArrow, "Copias");
    mover(Key::End, "Ajustes");
    mover(Key::LeftArrow, "Registros");
    mover(Key::Home, "Contenido");
    assert_eq!(ui.global::<InstanceState>().get_tab(), InstanceTab::Content);
    fixtures::inst_content::deliver(&content, id);
    settle();
    mover(Key::Tab, "Todo");
    mover(Key::RightArrow, "Mods");
    mover(Key::RightArrow, "Paquetes de recursos");
    mover(Key::End, "Shaders");
    assert_eq!(
        ui.global::<shard_ui::InstContentState>().get_filter(),
        "shader"
    );
    mover(Key::Home, "Todo");
    click(&by_id(ui, "tab")[1]);
    assert_eq!(ui.global::<InstanceState>().get_tab(), InstanceTab::Worlds);
    assert_eq!(anillos(ui), 0);

    let backups = shard_ui::backups::Backups::new(ui, a.detail.clone(), Box::new(a.rec.clone()));
    a.detail.select_tab(InstanceTab::Backups);
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    backups.listed(id, Ok(fixtures::backups::sample_backups()));
    settle();
    tab_hasta(ui, 60, |f| f.id == "interval").expect("frecuencia de las copias");
    teclado::enter(ui);
    teclado::arriba(ui, &[]);
    teclado::enter(ui);
    assert_eq!(ui.global::<shard_ui::BackupsState>().get_interval(), 12);
    assert_eq!(teclado::focused(ui).unwrap().id, "interval");
    assert_eq!(anillos(ui), 1, "anillo en la frecuencia");

    let b = app(Route::Content);
    b.content.shown();
    settle();
    tab_hasta(&b.ui, 40, |f| f.id == "kind-pill").expect("tipo de contenido");
    for kind in ["resourcepack", "shader", "datapack"] {
        teclado::derecha(&b.ui, &[]);
        assert_eq!(b.ui.global::<ContentState>().get_kind(), kind);
        assert_eq!(teclado::focused(&b.ui).unwrap().id, "kind-pill");
    }
    teclado::pulsar(&b.ui, &[], Key::End);
    assert_eq!(nombre_foco(&b.ui), "Modpacks");
    assert_eq!(b.ui.global::<ContentState>().get_kind(), "modpack");
    teclado::pulsar(&b.ui, &[], Key::Home);
    assert_eq!(nombre_foco(&b.ui), "Mods");
    assert_eq!(anillos(&b.ui), 1);
}

/// On startup nothing has focus; Tab does not go through anything invisible or unnamed.
fn sin_paradas_invisibles() {
    let a = app(Route::Home);
    assert_eq!(teclado::focused(&a.ui), None, "Inicio: foco al arrancar");
    assert_tab_sin_paradas_invisibles(&a.ui, "Inicio");
}

/// Servidores with the list and its statuses (including the "more" buttons and menus).
fn servidores_con_lista() {
    let a = app(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    a.ctl.set_statuses(fixtures::sample_statuses_all());
    settle();
    assert_eq!(
        by_id(&a.ui, "server").len(),
        4,
        "Servidores: la lista está pintada"
    );
    assert_eq!(
        teclado::focused(&a.ui),
        None,
        "Servidores: foco al arrancar"
    );
    assert_tab_sin_paradas_invisibles(&a.ui, "Servidores");
}

/// Ajustes loaded (as in fase5): Tab goes through the two sliders and the JVM arguments
/// field, in order and all with size and label.
fn ajustes_cargados() {
    let a = app(Route::Settings);
    a.settings.loaded(
        a.settings.last_load(),
        Ok(fixtures::sample_values(Some("es"))),
    );
    a.settings.java_listed(Ok(fixtures::sample_javas()));
    a.settings.autostart_loaded(false);
    settle();
    assert_eq!(teclado::focused(&a.ui), None, "Ajustes: foco al arrancar");
    assert_tab_sin_paradas_invisibles(&a.ui, "Ajustes");
    teclado::quitar_foco(&a.ui);
    // The round left the page further down, and the stop of the index is the section in view.
    a.settings.scroll_to(0.0);
    settle();
    assert_orden_tab(
        &a.ui,
        &[
            "Ajustes",
            "NadiaK",
            "Minimizar",
            "Maximizar",
            "Cerrar",
            // The index: one stop, the current section.
            "General",
            "Idioma",
            "Al cerrar la ventana",
            "Permitir varias partidas",
            "Abrir al iniciar sesión",
            // Appearance: one stop per group (style and background; Shard, the default, has no
            // accent row) and the choose-image button, which without an image is not an option.
            "Shard",
            "El del estilo",
            "Elegir imagen…",
            "Modo rendimiento",
            "Memoria por defecto",
            "Argumentos de JVM por defecto",
            "Volver a buscar",
            "Java 8",
            "Java 17",
            "Java 21",
            "Java 25",
            "Descargas simultáneas",
            // `app()` starts with a saved CurseForge key.
            "Quitar",
            "Cambiar clave",
            "Buscar",
            "Buscar actualizaciones automáticamente",
            "Canal de actualizaciones",
            "Copiar",
        ],
    );
}

/// The thumb of a slider wears the ring only when the focus came with Tab.
fn deslizador_con_anillo() {
    let a = app(Route::Settings);
    cargar_ajustes(&a);
    let label = "Memoria por defecto";
    let f = tab_hasta(&a.ui, 60, |f| f.etiqueta == label).expect("Tab llega al deslizador");
    assert_eq!(f.rol, "Slider");
    assert_eq!(marcas(&a.ui), 1, "tras Tab");
    teclado::derecha(&a.ui, &[]);
    assert_eq!(marcas(&a.ui), 1, "tras una flecha");
    let slider = ElementHandle::find_by_accessible_label(&a.ui, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::Slider))
        .expect("el deslizador");
    click(&slider);
    assert_eq!(nombre_foco(&a.ui), label);
    assert_eq!(marcas(&a.ui), 0, "tras un clic");
}

/// The index of Ajustes is one Tab stop, the current section. Arrows, Home and End choose, and
/// Tab then goes into the chosen section. Without choosing, Tab goes on to the first group.
fn indice_de_ajustes() {
    use slint::platform::Key;

    let nuevo = || {
        let a = app(Route::Settings);
        cargar_ajustes(&a);
        a
    };
    // The section where Tab enters the index.
    let entrar = |a: &App| {
        let f = tab_hasta(&a.ui, 20, |f| f.id == "index-item").expect("Tab reaches the index");
        assert_eq!(f.rol, "Tab");
        assert_eq!(anillos(&a.ui), 1, "ring on {}", f.etiqueta);
        f.etiqueta
    };
    // Scrolls to a group, as the wheel would: nothing is chosen in the index. A group has a
    // position only while it is in view.
    let bajar_a = |a: &App, name: &str| {
        let mut y = 0.0;
        let group = loop {
            let mut groups = by_id(&a.ui, "group").into_iter();
            if let Some(g) = groups.find(|e| e.accessible_label().as_deref() == Some(name)) {
                break g;
            }
            y += 300.0;
            assert!(y < 3000.0, "there is no group {name}");
            a.settings.scroll_to(y);
            settle();
        };
        // 20 px under the title bar (44 px).
        a.settings.scroll_to(y + group.absolute_position().y - 64.0);
        settle();
    };

    let a = nuevo();
    assert_eq!(entrar(&a), "General");
    teclado::pulsar(&a.ui, &[], Key::End);
    assert_eq!(nombre_foco(&a.ui), "Acerca de");
    assert_eq!(anillos(&a.ui), 1);
    teclado::tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), "Copiar");

    let b = nuevo();
    entrar(&b);
    for _ in 0..3 {
        teclado::abajo(&b.ui, &[]);
    }
    assert_eq!(nombre_foco(&b.ui), "Java");
    teclado::tab(&b.ui);
    assert_eq!(nombre_foco(&b.ui), "Volver a buscar");
    assert_eq!(anillos(&b.ui), 1);
    teclado::shift_tab(&b.ui);
    assert_eq!(nombre_foco(&b.ui), "Argumentos de JVM por defecto");

    let c = nuevo();
    bajar_a(&c, "Descargas");
    assert_eq!(entrar(&c), "Descargas");
    teclado::tab(&c.ui);
    assert_eq!(nombre_foco(&c.ui), "Idioma");

    // The wheel moves the mark with the focus still on «General»: the arrows go on from the mark.
    let d = nuevo();
    assert_eq!(entrar(&d), "General");
    bajar_a(&d, "Java");
    teclado::abajo(&d.ui, &[]);
    assert_eq!(nombre_foco(&d.ui), "Descargas");
    assert_eq!(anillos(&d.ui), 1);
}

/// The «Java N» buttons of Ajustes are Tab stops, with a ring, and Enter requests
/// installing that version.
fn instalar_java_con_teclado() {
    let a = app(Route::Settings);
    cargar_ajustes(&a);
    tab_hasta(&a.ui, 60, |f| f.etiqueta == "Java 17").expect("Tab llega a «Java 17»");
    assert_eq!(anillos(&a.ui), 1, "anillo en «Java 17»");
    teclado::enter(&a.ui);
    let pedido = a.rec.take();
    assert!(
        pedido.len() == 1 && pedido[0].starts_with("install-java 17 #"),
        "{pedido:?}"
    );
}

/// In Instancias, Tab goes left to right through the header and then through each card's
/// «Jugar». Shift+Tab goes back to the last one.
fn instancias_orden() {
    let a = app(Route::Instances);
    assert_orden_tab(
        &a.ui,
        &[
            "Instancias",
            "NadiaK",
            "Minimizar",
            "Maximizar",
            "Cerrar",
            "Buscar por nombre, versión o loader",
            "#view-toggle",
            "Importar de otro launcher",
            "Papelera",
            "Nueva instancia",
            "Survival con amigos",
            "Jugar",
            "Vanilla puro",
            "Jugar",
            "Create: Aeronáutica",
            "Jugar",
            "Skyblock técnico",
            "Jugar",
            "Pruebas de shaders",
            "Jugar",
        ],
    );
    teclado::shift_tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), "Jugar");

    // With a game: its three buttons in the title bar, and its card keeps its place.
    a.ctl
        .set_phase("create-aeronautica", shard_ui::instances::Phase::Running);
    teclado::quitar_foco(&a.ui);
    assert_orden_tab(
        &a.ui,
        &[
            "Instancias",
            "NadiaK",
            "Create: Aeronáutica En juego",
            "Parar",
            "Registros",
            "Minimizar",
            "Maximizar",
            "Cerrar",
            "Buscar por nombre, versión o loader",
            "#view-toggle",
            "Importar de otro launcher",
            "Papelera",
            "Nueva instancia",
            "Survival con amigos",
            "Jugar",
            "Vanilla puro",
            "Jugar",
            "Create: Aeronáutica",
            "Parar",
            "Skyblock técnico",
            "Jugar",
            "Pruebas de shaders",
            "Jugar",
        ],
    );
}

/// In Inicio, Tab goes through the hero, the recent ones and the servers, each row before its
/// button.
fn inicio_orden() {
    let a = app(Route::Home);
    a.ctl.set_servers(fixtures::sample_servers());
    settle();
    assert_orden_tab(
        &a.ui,
        &[
            "Inicio",
            "NadiaK",
            "Minimizar",
            "Maximizar",
            "Cerrar",
            "Jugar",
            "Cambiar instancia",
            "Ver todas",
            "Vanilla puro",
            "Jugar",
            "Create: Aeronáutica",
            "Jugar",
            "Skyblock técnico",
            "Jugar",
            "Ver todos",
            "Servidor de los amigos",
            "Entrar con Survival con amigos",
            "Hypixel",
            "Entrar con Vanilla puro",
            "Create SMP",
            "Entrar con Create: Aeronáutica",
        ],
    );
}

/// The note of a failed launch goes after what was already there. Enter on «Detalles» opens it and
/// the focus stays on the button.
fn fallo_en_el_inicio() {
    let a = app(Route::Home);
    a.ctl.set_failure(
        "survival-amigos",
        shard_ui::launch::Failure::Launch {
            kind: "java_required".into(),
            cause: None,
            message: "hace falta Java 21".into(),
        },
    );
    settle();
    let round = teclado::recorrer_con_tab(&a.ui, 60);
    let want = [
        "Reintentar",
        "Cambiar instancia",
        "Detalles",
        "Cerrar",
        "Ver todas",
    ];
    assert!(round.windows(want.len()).any(|w| w == want), "{round:?}");
    teclado::quitar_foco(&a.ui);
    tab_hasta(&a.ui, 60, |f| f.id == "failure-details").expect("Tab llega a «Detalles»");
    teclado::enter(&a.ui);
    assert_eq!(by_id(&a.ui, "failure-tech").len(), 1);
    assert_eq!(nombre_foco(&a.ui), "Ocultar detalles");
    assert_eq!(anillos(&a.ui), 1);
}

/// Detail Registros: the filter and nothing invisible.
fn registros_sin_paradas_invisibles() {
    let a = app(Route::Instances);
    a.detail.open("survival-amigos", Some(InstanceTab::Logs));
    settle();
    assert_tab_sin_paradas_invisibles(&a.ui, "Registros");
}

/// The minimal cases of #171, #174, #176 and #177: with a notice in view, in Skins with an
/// account, in Registros and in Ajustes, Tab reaches everything actionable (the notice's
/// close, «Elegir un PNG…», the account, the filters and tools of the logs, and the
/// appearance).
fn acciones_de_avisos_skins_registros_y_aspecto() {
    // Each scene says what Tab does not reach; they all fail together.
    let mut fallos: Vec<String> = Vec::new();
    let mut revisar = |escena: &str, ui: &MainWindow| {
        let faltan = teclado::faltan_acciones(ui, false);
        if !faltan.is_empty() {
            fallos.push(format!("{escena}: Tab no llegó a {faltan:?}"));
        }
    };

    let a = app(Route::Home);
    a.ui.global::<Notices>().set_update_shown(true);
    a.ui.global::<Notices>().set_crash_shown(true);
    settle();
    revisar("Inicio con avisos", &a.ui);
    a.ui.global::<Notices>().set_crash_shown(false);
    a.ui.global::<Notices>().set_stopped_shown(true);
    settle();
    revisar("Inicio tras Parar", &a.ui);

    let b = app(Route::Skins);
    let st = b.ui.global::<SkinsState>();
    st.set_has_account(true);
    st.set_microsoft(true);
    st.set_state(shard_ui::LoadState::Ready);
    let elegido = Rc::new(std::cell::Cell::new(false));
    let marca = elegido.clone();
    st.on_pick_file(move || marca.set(true));
    settle();
    revisar("Skins con cuenta", &b.ui);

    let c = app(Route::Instances);
    c.detail.open("survival-amigos", Some(InstanceTab::Logs));
    settle();
    revisar("Registros", &c.ui);

    let d = app(Route::Settings);
    cargar_ajustes(&d);
    d.ui.global::<Notices>().set_update_shown(true);
    settle();
    revisar("Ajustes con aviso", &d.ui);
    assert!(fallos.is_empty(), "{}", fallos.join("\n"));

    tab_hasta(&b.ui, 60, |f| f.id == "pick").expect("Tab llega a «Elegir un PNG…»");
    teclado::enter(&b.ui);
    assert!(elegido.get(), "Intro en «Elegir un PNG…» abre el selector");

    // With a file chosen, its ✕ is the next stop; it goes away and leaves the focus on the box.
    let ui = b.ui.as_weak();
    st.on_clear_file(move || {
        let ui = ui.unwrap();
        ui.global::<SkinsState>().set_file_name("".into());
    });
    st.set_file_name("x.png".into());
    settle();
    tab_hasta(&b.ui, 60, |f| f.id == "clear-file").expect("Tab llega a quitar el archivo");
    assert_eq!(anillos(&b.ui), 1);
    teclado::enter(&b.ui);
    assert_eq!(st.get_file_name(), "", "Intro quita el archivo");
    assert_eq!(teclado::focused(&b.ui).unwrap().id, "pick");

    // While the skin is being applied the box cannot take the focus: a click on it or on its ✕
    // leaves the focus where it was.
    st.set_file_name("x.png".into());
    st.set_can_apply(true);
    settle();
    tab_hasta(&b.ui, 60, |f| f.id == "apply").expect("Tab llega a «Aplicar skin»");
    st.set_busy(true);
    settle();
    for id in ["pick", "clear-file"] {
        click(&by_id(&b.ui, id)[0]);
        settle();
        let now = teclado::focused(&b.ui);
        assert!(
            now.as_ref().is_some_and(|f| f.id == "apply"),
            "{id}: {now:?}"
        );
    }
    assert_eq!(st.get_file_name(), "");
    st.set_busy(false);
    st.set_can_apply(false);
    settle();

    // Every cape is a stop, and Enter puts it on.
    let cape = |id: &str, label: &str, selected| CapeItem {
        id: id.into(),
        label: label.into(),
        selected,
        ..Default::default()
    };
    let capes = vec![cape("", "Sin capa", true), cape("c1", "Pionera", false)];
    st.set_capes(slint::ModelRc::new(slint::VecModel::from(capes)));
    st.set_capes_count(1);
    let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = asked.clone();
    st.on_cape(move |id| log.borrow_mut().push(id.to_string()));
    settle();
    for name in ["Sin capa", "Pionera"] {
        tab_hasta(&b.ui, 60, |f| f.id == "cape" && f.etiqueta == name)
            .unwrap_or_else(|| panic!("Tab no llega a «{name}»"));
        assert_eq!(anillos(&b.ui), 1, "anillo en «{name}»");
        teclado::enter(&b.ui);
    }
    assert_eq!(*asked.borrow(), ["c1"], "la puesta no se vuelve a pedir");

    tab_hasta(&b.ui, 60, |f| f.id == "chip").expect("Tab llega a la cuenta");
    teclado::enter(&b.ui);
    assert!(b.ui.global::<AccountsState>().get_panel_open());
}

/// The strips of the notices come after the page. A closed one is gone, and Tab goes on from a
/// valid stop; in the first run, with the page hidden, they are not stops.
fn avisos_con_teclado() {
    let a = app(Route::Home);
    let ui = &a.ui;
    a.ctl.show_crash(CrashNotice {
        game_id: 2,
        instance_id: "create-aeronautica".into(),
        code: Some(1),
        crash_report: None,
        signal: None,
    });
    a.ctl.update_checked(Some(fixtures::sample_update()), false);
    settle();
    let round = teclado::recorrer_con_tab(ui, 80);
    assert!(round.len() < 80, "Tab does not come back: {round:?}");
    assert!(
        round.ends_with(
            &[
                "Diagnosticar",
                "Ver registros",
                "Cerrar",
                "Actualizar",
                "Novedades",
                "Cerrar"
            ]
            .map(String::from)
        ),
        "{round:?}"
    );

    // The modpack goes where the new version was, after the crash.
    teclado::quitar_foco(ui);
    let notices = ui.global::<Notices>();
    notices.set_modpack(ModpackNotice::Failed);
    settle();
    let round = teclado::recorrer_con_tab(ui, 80);
    assert!(
        round.ends_with(
            &[
                "Diagnosticar",
                "Ver registros",
                "Cerrar",
                "Reintentar",
                "Detalles",
                "Cerrar"
            ]
            .map(String::from)
        ),
        "{round:?}"
    );
    notices.set_modpack(ModpackNotice::None);

    teclado::quitar_foco(ui);
    ui.set_first_run(true);
    settle();
    let wizard = teclado::recorrer_con_tab(ui, 80);
    assert!(!wizard.contains(&"Actualizar".into()), "{wizard:?}");
    teclado::quitar_foco(ui);
    ui.set_first_run(false);
    settle();
    let back = teclado::recorrer_con_tab(ui, 80);
    assert!(back.contains(&"Actualizar".into()), "{back:?}");

    tab_hasta(ui, 80, |f| f.id == "crash-logs").expect("Tab llega a «Ver registros»");
    teclado::tab(ui);
    assert_eq!(nombre_foco(ui), "Cerrar");
    teclado::enter(ui);
    assert!(by_id(ui, "crash-banner").is_empty());
    assert_eq!(by_id(ui, "update-banner").len(), 1);
    teclado::tab(ui);
    let stop = teclado::focused(ui).expect("Tab goes on after closing a notice");
    assert!(stop.es_valido(), "{stop}");
}

/// «Copiar» of the `.deb` notice is a stop between its other two, and Enter and Space press it.
fn copiar_el_comando_con_teclado() {
    let a = app(Route::Home);
    let ui = &a.ui;
    a.ctl.update_checked(Some(fixtures::deb_update()), false);
    settle();
    let round = teclado::recorrer_con_tab(ui, 80);
    assert!(
        round.ends_with(&["Descargar", "Copiar comando", "Novedades", "Cerrar"].map(String::from)),
        "{round:?}"
    );
    tab_hasta(ui, 80, |f| f.id == "update-copy").expect("Tab llega a «Copiar»");
    assert_eq!(anillos(ui), 1);
    for press in [teclado::enter, teclado::espacio] {
        a.rec.take();
        press(ui);
        settle();
        assert_eq!(
            a.rec.take(),
            ["copy sudo apt install ./Shard-0.2.2-linux-x86_64.deb"]
        );
        assert_eq!(ui.get_toast_message(), "Copiado");
        assert_eq!(nombre_foco(ui), "Copiar comando", "the focus stays");
    }
}

/// Ajustes appearance without a background image: the "from the style" background is its
/// only option (the arrows do nothing) and «Elegir imagen…» is another Tab stop that opens
/// the picker; the color swatches are chosen with arrows and Enter, with a single stop next
/// to the modes.
fn aspecto_con_teclado() {
    let a = app(Route::Settings);
    cargar_ajustes(&a);
    // A style with an accent row (Shard keeps its amber): Grafito, chosen in Settings.
    let grafito = Style::ALL
        .iter()
        .position(|s| *s == Style::Graphite)
        .unwrap();
    a.ui.global::<SettingsState>()
        .invoke_style_changed(grafito as i32);
    settle();
    a.rec.take();
    tab_hasta(&a.ui, 60, |f| f.etiqueta == "El del estilo").expect("Tab llega al fondo");
    teclado::derecha(&a.ui, &[]);
    assert_eq!(nombre_foco(&a.ui), "El del estilo");
    assert!(a.rec.take().is_empty(), "las flechas no eligen nada");
    teclado::tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), "Elegir imagen…");
    assert_eq!(anillos(&a.ui), 1);
    teclado::enter(&a.ui);
    assert_eq!(a.rec.take(), ["pick-background"]);
    teclado::tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), "Del estilo");
    teclado::derecha(&a.ui, &[]);
    assert_eq!(
        nombre_foco(&a.ui),
        "Acento ámbar",
        "la flecha pasa del modo a la primera muestra"
    );
    teclado::enter(&a.ui);
    assert!(
        a.rec
            .take()
            .iter()
            .any(|x| x.contains("\"accent\":\"preset\"")),
        "Intro elige la muestra"
    );
    assert_eq!(anillos(&a.ui), 1);

    // An accent that is no longer on offer is the stop of its group. The arrows choose at once,
    // and coming back with them finds it where it was.
    let b = app(Route::Settings);
    b.ctl.set_prefs(UiPrefs {
        style: Style::Graphite,
        accent: AccentMode::Preset,
        accent_preset: 0xFF9B7BFF,
        ..UiPrefs::default()
    });
    b.settings.open();
    cargar_ajustes(&b);
    tab_hasta(&b.ui, 60, |f| f.etiqueta == "Acento guardado").expect("Tab reaches the accent");
    assert_eq!(anillos(&b.ui), 1);
    teclado::derecha(&b.ui, &[]);
    assert_eq!(nombre_foco(&b.ui), "Del estilo");
    assert_eq!(anillos(&b.ui), 1);
    teclado::izquierda(&b.ui, &[]);
    assert_eq!(nombre_foco(&b.ui), "Acento guardado");
    assert_eq!(anillos(&b.ui), 1);
    let p = b.ctl.appearance.prefs();
    assert_eq!(
        (p.accent, p.accent_preset),
        (AccentMode::Preset, 0xFF9B7BFF)
    );
}

/// With an image saved, its pencil («Cambiar imagen») is a Tab stop after the card and
/// Enter opens the picker, as the click does.
fn lapiz_de_la_imagen_con_teclado() {
    let a = app(Route::Settings);
    cargar_ajustes(&a);
    a.ui.global::<SettingsState>().set_has_image(true);
    settle();
    tab_hasta(&a.ui, 60, |f| f.etiqueta == "Cambiar imagen").expect("Tab llega al lápiz");
    assert_eq!(anillos(&a.ui), 1);
    teclado::enter(&a.ui);
    assert_eq!(a.rec.take(), ["pick-background"]);
}

/// Amigos tab with the keyboard only: Tab reaches «Preparar para amigos» and «Más opciones
/// de e4mc», Enter opens the notice and accepts it, Space opens the menu, ↓ goes through its
/// entries and Esc closes it; with the link, Enter copies.
fn amigos_con_teclado() {
    use shard_ui::friends::{Check, Friends};
    use shard_ui::{FriendsState, FriendsView};

    let a = app(Route::Instances);
    let ui = &a.ui;
    let id = "survival-amigos";
    let friends = Friends::new(ui, &a.detail, Box::new(a.rec.clone()));
    a.detail.open(id, Some(InstanceTab::Friends));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    friends.checked(id, Ok(Check::Missing));
    settle();
    let st = ui.global::<FriendsState>();
    assert_eq!(st.get_view(), FriendsView::Setup);
    assert_tab_sin_paradas_invisibles(ui, "Amigos");
    tab_hasta(ui, 40, |f| f.etiqueta == "Preparar para amigos").expect("Preparar para amigos");
    assert_eq!(anillos(ui), 1);
    teclado::tab(ui);
    assert_eq!(nombre_foco(ui), "Más opciones de e4mc");
    teclado::shift_tab(ui);
    assert_eq!(nombre_foco(ui), "Preparar para amigos");
    a.rec.take();
    teclado::enter(ui);
    settle();
    assert!(st.get_confirm_open(), "Intro abre el aviso");
    teclado::enter(ui);
    settle();
    assert!(!st.get_confirm_open(), "Intro lo acepta");
    assert!(
        a.rec
            .take()
            .iter()
            .any(|p| p.starts_with(&format!("lan-setup {id} "))),
        "instala"
    );
    friends.set_up(id, Ok(Check::Enabled));
    settle();
    tab_hasta(ui, 40, |f| f.etiqueta == "Más opciones de e4mc").expect("Más");
    teclado::espacio(ui);
    settle();
    assert!(st.get_menu_open(), "Espacio abre el menú");
    teclado::tab(ui);
    assert_eq!(nombre_foco(ui), "Desactivar e4mc");
    teclado::abajo(ui, &[]);
    assert_eq!(nombre_foco(ui), "Qué es e4mc");
    teclado::esc(ui);
    settle();
    assert!(!st.get_menu_open(), "Esc cierra el menú");
    a.ctl.set_phase(id, shard_ui::instances::Phase::Running);
    a.ctl.on_event(&lcore::events::Event::LanLink {
        game_id: 1,
        instance_id: id.into(),
        domain: "tierra-roja.sa.e4mc.link".into(),
    });
    settle();
    tab_hasta(ui, 40, |f| f.etiqueta == "Copiar invitación").expect("Copiar invitación");
    a.rec.take();
    teclado::enter(ui);
    settle();
    assert_eq!(
        a.rec.take(),
        [format!("lan-invite {id} tierra-roja.sa.e4mc.link")]
    );
}

fn nombre_foco(ui: &MainWindow) -> String {
    teclado::focused(ui).map(|f| f.nombre()).unwrap_or_default()
}

/// Focus rings painted right now: 1 if the focused control shows it (the `FocusRing` only
/// has one child, the ring, while it is visible).
fn anillos(ui: &MainWindow) -> usize {
    let item = WindowInner::from_pub(ui.window())
        .focus_item
        .borrow()
        .upgrade();
    let Some(item) = item else { return 0 };
    let con_foco = item
        .downcast::<FocusScope>()
        .is_some_and(|f| f.as_pin_ref().has_focus());
    usize::from(
        con_foco
            && item
                .element_type_names_and_ids(0)
                .is_some_and(|t| t.iter().any(|(t, _)| t == "FocusRing"))
            && item.first_child().is_some(),
    )
}

/// Focus marks painted in the whole window, also the one of a slider, which has no `FocusRing`.
fn marcas(ui: &MainWindow) -> usize {
    fn cuenta(item: ItemRc) -> usize {
        let suya = item
            .element_type_names_and_ids(0)
            .is_some_and(|t| t.iter().any(|(t, _)| t == "FocusMark"));
        let mut total = usize::from(suya);
        let mut hijo = item.first_child();
        while let Some(h) = hijo {
            hijo = h.next_sibling();
            total += cuenta(h);
        }
        total
    }
    cuenta(ItemRc::new_root(
        WindowInner::from_pub(ui.window()).component(),
    ))
}

fn cargar_ajustes(a: &App) {
    a.settings.loaded(
        a.settings.last_load(),
        Ok(fixtures::sample_values(Some("es"))),
    );
    a.settings.java_listed(Ok(fixtures::sample_javas()));
    a.settings.autostart_loaded(false);
    settle();
    a.rec.take();
}

/// «¿Cerrar Shard?»: Tab goes through the checkbox and buttons in order (Shift+Tab
/// backwards), Space checks the checkbox and Enter on «Cancelar» closes.
fn cerrar_shard() {
    let a = app(Route::Home);
    a.ui.set_close_dialog_open(true);
    settle();
    let recordar = "Recordar mi elección";
    assert!(
        tab_hasta(&a.ui, 120, |f| f.nombre() == recordar).is_some(),
        "Tab llega a la casilla del diálogo"
    );
    let mut visto = Vec::new();
    for _ in 0..3 {
        teclado::tab(&a.ui);
        visto.push(nombre_foco(&a.ui));
    }
    assert_eq!(
        visto,
        ["Cancelar", "Dejar en segundo plano", "Salir"],
        "Tab en el diálogo"
    );
    let mut visto = Vec::new();
    for _ in 0..3 {
        teclado::shift_tab(&a.ui);
        visto.push(nombre_foco(&a.ui));
    }
    assert_eq!(
        visto,
        ["Dejar en segundo plano", "Cancelar", recordar],
        "Shift+Tab en el diálogo"
    );
    assert_eq!(anillos(&a.ui), 1, "anillo en la casilla tras Tab");
    let casilla = ElementHandle::find_by_accessible_label(&a.ui, recordar)
        .next()
        .unwrap();
    assert_eq!(casilla.accessible_checked(), Some(false));
    teclado::espacio(&a.ui);
    assert_eq!(
        casilla.accessible_checked(),
        Some(true),
        "Espacio marca la casilla"
    );
    teclado::tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), "Cancelar");
    teclado::enter(&a.ui);
    assert!(!a.ui.get_close_dialog_open(), "Intro en «Cancelar» cierra");
}

/// Ajustes: Tab reaches the «Permitir varias partidas» switch and Space changes it and
/// saves it. The ring appears with Tab, not with a click.
fn ajustes_interruptor() {
    let a = app(Route::Settings);
    cargar_ajustes(&a);
    let varias = "Permitir varias partidas";
    let f = tab_hasta(&a.ui, 60, |f| f.etiqueta == varias).expect("Tab llega al interruptor");
    assert_eq!(f.rol, "Switch");
    assert_eq!(anillos(&a.ui), 1, "anillo tras Tab");
    teclado::espacio(&a.ui);
    let guardado = a
        .rec
        .take()
        .into_iter()
        .rfind(|x| x.starts_with("save "))
        .unwrap_or_default();
    assert!(
        guardado.contains("multiple: true"),
        "Espacio cambia y guarda: {guardado:?}"
    );
    teclado::enter(&a.ui);
    let guardado = a
        .rec
        .take()
        .into_iter()
        .rfind(|x| x.starts_with("save "))
        .unwrap_or_default();
    assert!(
        guardado.contains("multiple: false"),
        "Intro también: {guardado:?}"
    );

    // A click on another switch takes the focus, without a ring: Space changes the clicked one,
    // not the one that had focus before. Tab continues from there.
    let switches = by_id(&a.ui, "switch");
    switches[1].mock_single_click(PointerEventButton::Left);
    settle();
    a.rec.take();
    assert_eq!(
        nombre_foco(&a.ui),
        "Abrir al iniciar sesión",
        "el clic se lleva el foco"
    );
    assert_eq!(anillos(&a.ui), 0, "sin anillo tras un clic");
    teclado::espacio(&a.ui);
    let hecho = a.rec.take();
    assert!(
        hecho.iter().any(|x| x.starts_with("autostart "))
            && !hecho.iter().any(|x| x.starts_with("save ")),
        "Espacio cambia el interruptor pulsado: {hecho:?}"
    );
    for esperado in [
        "Shard",
        "El del estilo",
        "Elegir imagen…",
        "Modo rendimiento",
    ] {
        teclado::tab(&a.ui);
        assert_eq!(nombre_foco(&a.ui), esperado);
        assert_eq!(anillos(&a.ui), 1, "anillo tras Tab en {esperado}");
    }
    // A click does not take the focus away from a text field.
    tab_hasta(&a.ui, 10, |f| f.nombre() == "Argumentos de JVM por defecto")
        .expect("Tab llega al campo");
    switches[1].mock_single_click(PointerEventButton::Left);
    settle();
    assert_eq!(
        nombre_foco(&a.ui),
        "Argumentos de JVM por defecto",
        "el campo conserva el foco"
    );
}

/// A disabled button that keeps the focus does not respond to Enter or Space (Slint
/// delivers keys to a disabled FocusScope).
fn deshabilitado_con_foco() {
    let a = app(Route::Servers);
    let st = a.ui.global::<ServersState>();
    tab_hasta(&a.ui, 20, |f| f.etiqueta == "Importar").expect("Tab llega a «Importar»");
    st.set_has_instances(false);
    settle();
    assert_eq!(by_id(&a.ui, "import")[0].accessible_enabled(), Some(false));
    teclado::enter(&a.ui);
    assert_eq!(st.get_menu(), "", "Intro en un botón deshabilitado");
    teclado::espacio(&a.ui);
    assert_eq!(st.get_menu(), "", "Espacio en un botón deshabilitado");
}

/// Contenido: the «Loader» dropdown opens with Enter; ↓ and Enter pick the next option and
/// the focus goes back to the button.
fn desplegable_con_teclado() {
    let a = app(Route::Content);
    a.ctl.refresh();
    settle();
    let f = tab_hasta(&a.ui, 40, |f| f.rol == "Combobox" && f.etiqueta == "Loader")
        .expect("Tab llega al desplegable");
    assert_eq!(f.id, "filter");
    let menu = a.ui.global::<SelectMenu>();
    assert!(!menu.get_open());
    teclado::enter(&a.ui);
    assert!(menu.get_open(), "Intro abre el menú");
    let opciones: Vec<String> = menu
        .get_options()
        .iter()
        .map(|o| o.value.to_string())
        .collect();
    let valor = menu.get_value();
    let i = opciones
        .iter()
        .position(|v| v.as_str() == valor.as_str())
        .unwrap_or(0);
    assert!(opciones.len() > i + 1, "{opciones:?}");
    teclado::abajo(&a.ui, &[]);
    teclado::enter(&a.ui);
    assert!(!menu.get_open(), "Intro elige y cierra");
    assert_eq!(
        a.ui.global::<ContentState>().get_loader().to_string(),
        opciones[i + 1]
    );
    assert_eq!(nombre_foco(&a.ui), "Loader", "el foco vuelve al botón");
    // Space and Alt+↓ also open it; Esc closes without choosing.
    teclado::espacio(&a.ui);
    assert!(menu.get_open(), "Espacio abre");
    teclado::esc(&a.ui);
    assert!(!menu.get_open(), "Esc cierra");
    teclado::abajo(&a.ui, &[teclado::Mod::Alt]);
    assert!(menu.get_open(), "Alt+↓ abre");
    teclado::pulsar(&a.ui, &[], slint::platform::Key::Home);
    teclado::enter(&a.ui);
    assert_eq!(
        a.ui.global::<ContentState>().get_loader().to_string(),
        opciones[0],
        "Inicio va a la primera"
    );
}

/// What a screen reader says has the focus, as `focus_node` of Slint's AccessKit adapter finds it.
fn said(ui: &MainWindow) -> String {
    use i_slint_core::accessibility::{
        AccessibleStringProperty, accessible_descendents, accessible_focus_delegate_position,
        nearest_accessible_item,
    };
    let item = WindowInner::from_pub(ui.window()).focus_item.borrow();
    let parent = nearest_accessible_item(item.upgrade().expect("something has the focus"));
    let item = accessible_focus_delegate_position(&parent)
        .and_then(|i| accessible_descendents(&parent).nth(i))
        .unwrap_or(parent);
    item.accessible_string_property(AccessibleStringProperty::Label)
        .unwrap_or_default()
        .to_string()
}

/// A screen reader says each option of a dropdown list while the arrows go through them.
fn the_highlighted_option_is_said() {
    let a = app(Route::Servers);
    a.servers.open_dialog(None);
    settle();
    let button = tab_hasta(&a.ui, 20, |f| f.id == "select").expect("Tab reaches the instance");
    assert_eq!(button.etiqueta, "Instancia con la que entrar");
    let instance = || by_id(&a.ui, "select")[0].accessible_value().unwrap();
    teclado::enter(&a.ui);
    let options: Vec<String> = by_id(&a.ui, "select-option")
        .iter()
        .map(|o| o.accessible_label().unwrap().to_string())
        .collect();
    let first = said(&a.ui);
    assert_eq!(first, instance().as_str(), "it starts at the chosen one");
    let at = options.iter().position(|o| *o == first).unwrap();
    teclado::abajo(&a.ui, &[]);
    assert_eq!(said(&a.ui), options[at + 1]);
    teclado::pulsar(&a.ui, &[], slint::platform::Key::End);
    assert_eq!(said(&a.ui), *options.last().unwrap());
    teclado::enter(&a.ui);
    assert_eq!(
        instance().as_str(),
        options.last().unwrap(),
        "Enter picks it"
    );
}

/// Slint only gives the state of an element to a screen reader if the element also says that it
/// can have it.
fn the_state_of_each_control_is_said() {
    let check = |a: &App, place: &str, id: &str| {
        settle();
        let states: Vec<_> = by_id(&a.ui, id)
            .iter()
            .map(|e| {
                let selected = e
                    .accessible_item_selected()
                    .filter(|_| e.accessible_item_selectable() == Some(true));
                let checked = e
                    .accessible_checked()
                    .filter(|_| e.accessible_checkable() == Some(true));
                selected.or(checked)
            })
            .collect();
        let on = states.iter().filter(|s| **s == Some(true)).count();
        assert_eq!(on, 1, "{place}: {states:?}");
        states
    };
    let a = app(Route::Instances);
    let id = "survival-amigos";
    let worlds = shard_ui::worlds::Worlds::new(
        &a.ui,
        &a.detail,
        Box::new(a.rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    a.detail.open(id, Some(InstanceTab::Worlds));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    worlds.listed(id, Ok(fixtures::worlds::sample_worlds()));
    assert!(!check(&a, "tabs", "tab").contains(&None));
    let states = check(&a, "worlds", "world");
    assert!(states.len() > 1 && !states.contains(&None), "{states:?}");
    // «Seguir al final» goes on and off; copying and clearing do not.
    a.detail.select_tab(InstanceTab::Logs);
    assert_eq!(check(&a, "logs", "tool"), [Some(true), None, None]);
    a.ui.global::<AccountsState>().set_panel_open(true);
    let states = check(&a, "accounts", "account");
    assert!(states.len() > 1 && !states.contains(&None), "{states:?}");
}

/// Detail ⋮ menu: Tab enters the first entry, ↓/↑ go through the entries with a ring (not
/// leaving at the top) and Enter activates the focused one.
fn menu_con_flechas() {
    let a = app(Route::Instances);
    a.detail.open("survival-amigos", Some(InstanceTab::Content));
    settle();
    let st = a.ui.global::<InstanceState>();
    st.set_menu_open(true);
    settle();
    teclado::tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), "Cambiar versión");
    teclado::abajo(&a.ui, &[]);
    assert_eq!(nombre_foco(&a.ui), "Diagnosticar");
    assert_eq!(anillos(&a.ui), 1, "anillo con las flechas");
    teclado::abajo(&a.ui, &[]);
    teclado::arriba(&a.ui, &[]);
    assert_eq!(nombre_foco(&a.ui), "Diagnosticar");
    teclado::arriba(&a.ui, &[]);
    assert_eq!(nombre_foco(&a.ui), "Cambiar versión");
    teclado::arriba(&a.ui, &[]);
    assert_eq!(
        nombre_foco(&a.ui),
        "Cambiar versión",
        "↑ en la primera no sale del menú"
    );
    teclado::abajo(&a.ui, &[]);
    teclado::abajo(&a.ui, &[]);
    assert_eq!(nombre_foco(&a.ui), "Abrir carpeta");
    // (Each entry closes the menu when activated.)
    teclado::enter(&a.ui);
    assert!(!st.get_menu_open(), "Intro activa la entrada");

    // Horizon with a newer build: its entry is the first one, also for the arrows.
    let mut list = fixtures::sample_instances();
    let r = list.iter_mut().find(|r| r.id == "survival-amigos").unwrap();
    r.loader = "horizon".into();
    a.ctl.set_instances(list);
    let update = "Actualizar loader a nightly 2026-12-25";
    a.detail
        .loader_checked("survival-amigos", "nightly 2026-12-25");
    st.set_menu_open(true);
    settle();
    teclado::tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), update);
    for entry in ["Diagnosticar", "Abrir carpeta", "Eliminar instancia"] {
        teclado::abajo(&a.ui, &[]);
        assert_eq!(nombre_foco(&a.ui), entry);
    }
}

/// If the focused control disappears (Enter on «Cancelar» closes the dialog), a field that
/// takes focus afterwards keeps it when a button is clicked: what is typed still reaches
/// the field.
fn foco_tras_cerrar_dialogo() {
    let a = app(Route::Home);
    a.ui.set_close_dialog_open(true);
    settle();
    tab_hasta(&a.ui, 120, |f| f.nombre() == "Cancelar").expect("Tab llega a «Cancelar»");
    teclado::enter(&a.ui);
    assert!(!a.ui.get_close_dialog_open());
    a.ui.global::<AccountsState>().invoke_add_offline();
    settle();
    for c in ["a", "b"] {
        teclado::pulsar_texto(&a.ui, &[], c);
    }
    ElementHandle::find_by_accessible_label(&a.ui, "Añadir")
        .next()
        .unwrap()
        .mock_single_click(PointerEventButton::Left);
    settle();
    assert!(a.rec.take().is_empty(), "nombre corto: no se pide nada");
    let f = teclado::focused(&a.ui);
    assert!(
        f.as_ref()
            .is_some_and(|f| f.elemento.starts_with("TextInput")),
        "el campo conserva el foco: {f:?}"
    );
    for c in ["c", "_", "9"] {
        teclado::pulsar_texto(&a.ui, &[], c);
    }
    teclado::enter(&a.ui);
    assert_eq!(a.rec.take(), ["offline abc_9"]);
}

const BUSCADOR: &str = "Buscar por nombre, versión o loader";

/// Opens the layer with `abrir`; Esc closes it. Before that, a Tab neither closes it nor
/// takes the focus out of it (with the focus outside, Esc would not arrive), and Tab does
/// not reach anything behind the veil. It returns the failure, if any, to see all of them
/// at once.
fn esc_cierra(
    a: &App,
    nombre: &str,
    abrir: impl Fn(&App),
    abierto: impl Fn(&App) -> bool,
) -> Option<String> {
    abrir(a);
    settle();
    let r = (|| {
        if !abierto(a) {
            return Some("no se abrió".to_owned());
        }
        if teclado::focused(&a.ui).is_none() {
            return Some("al abrir, nada tiene el foco".to_owned());
        }
        teclado::tab(&a.ui);
        if !abierto(a) {
            return Some("Tab lo cerró".to_owned());
        }
        let paradas = teclado::recorrer_con_tab(&a.ui, 30);
        if paradas.iter().any(|p| p == BUSCADOR) {
            return Some(format!("Tab sale del diálogo: {paradas:?}"));
        }
        teclado::esc(&a.ui);
        if abierto(a) {
            return Some("Esc no lo cierra".to_owned());
        }
        None
    })();
    if r.is_some() {
        // Close it by force to go on with the next one.
        cerrar_todo(a);
    }
    r.map(|e| format!("{nombre}: {e}"))
}

fn cerrar_todo(a: &App) {
    let ui = &a.ui;
    ui.set_close_dialog_open(false);
    a.create.close();
    a.ui.global::<TrashState>().invoke_close();
    ui.global::<CurseforgeKey>().set_dialog_open(false);
    let acc = ui.global::<AccountsState>();
    acc.set_panel_open(false);
    acc.set_offline_open(false);
    acc.set_remove_id("".into());
    ui.global::<DoctorState>().set_open(false);
    let inst = ui.global::<InstanceState>();
    inst.set_menu_open(false);
    inst.set_confirm_delete(false);
    ui.global::<ChangeVersionState>().invoke_cancel();
    if a.servers.dialog_open() {
        ui.global::<ServersState>().invoke_dialog_close();
    }
    ui.global::<JoinState>().invoke_close();
    ui.global::<ServersState>().set_menu("".into());
    ui.global::<ServersState>().set_confirm_id("".into());
    ui.global::<StopState>().set_id("".into());
    if a.content.sheet_open() {
        ui.global::<shard_ui::ContentState>().invoke_sheet_close();
    }
    settle();
    teclado::quitar_foco(ui);
}

/// Esc closes each dialog, panel and menu, and Tab does not escape from them.
fn esc_cierra_dialogos_y_menus() {
    let a = app(Route::Instances);
    let ui = &a.ui;
    let mut fallos: Vec<String> = Vec::new();
    let mut f = |r: Option<String>| fallos.extend(r);
    f(esc_cierra(
        &a,
        "cerrar Shard",
        |a| a.ui.set_close_dialog_open(true),
        |a| a.ui.get_close_dialog_open(),
    ));
    f(esc_cierra(
        &a,
        "parar la partida",
        |a| {
            a.ctl
                .set_phase("survival-amigos", shard_ui::instances::Phase::Running);
            a.ctl.ask_stop("survival-amigos");
        },
        |a| a.ui.global::<StopState>().get_id() != "",
    ));
    a.ctl
        .set_phase("survival-amigos", shard_ui::instances::Phase::Idle);
    f(esc_cierra(
        &a,
        "crear instancia",
        |a| a.create.open(),
        |a| a.ui.global::<CreateInstanceState>().get_open(),
    ));
    f(esc_cierra(
        &a,
        "papelera",
        |a| a.trash.open(),
        |a| a.ui.global::<TrashState>().get_open(),
    ));
    f(esc_cierra(
        &a,
        "CurseForge",
        |a| a.keys.open_dialog(),
        |a| a.ui.global::<CurseforgeKey>().get_dialog_open(),
    ));
    f(esc_cierra(
        &a,
        "panel de cuentas",
        |a| a.ui.global::<AccountsState>().set_panel_open(true),
        |a| a.ui.global::<AccountsState>().get_panel_open(),
    ));
    f(esc_cierra(
        &a,
        "cuenta sin conexión",
        |a| a.ui.global::<AccountsState>().invoke_add_offline(),
        |a| a.ui.global::<AccountsState>().get_offline_open(),
    ));
    f(esc_cierra(
        &a,
        "borrar cuenta",
        |a| a.ui.global::<AccountsState>().set_remove_id("nadia".into()),
        |a| a.ui.global::<AccountsState>().get_remove_id() != "",
    ));
    f(esc_cierra(
        &a,
        "Doctor",
        |a| a.doctor.open("survival-amigos"),
        |a| a.ui.global::<DoctorState>().get_open(),
    ));

    a.detail
        .open("survival-amigos", Some(InstanceTab::Settings));
    a.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settle();
    f(esc_cierra(
        &a,
        "menú ⋮ de instancia",
        |a| a.ui.global::<InstanceState>().set_menu_open(true),
        |a| a.ui.global::<InstanceState>().get_menu_open(),
    ));
    f(esc_cierra(
        &a,
        "cambiar versión",
        |a| {
            a.change
                .open(Current::from_detail(&a.detail.detail().unwrap()))
        },
        |a| a.ui.global::<ChangeVersionState>().get_open(),
    ));
    f(esc_cierra(
        &a,
        "upgrade",
        |a| {
            a.detail.upgrade(None);
            a.upgrade.planned(Ok(fixtures::upgrade::missing()));
        },
        |a| a.ui.global::<shard_ui::UpgradeState>().get_open(),
    ));
    f(esc_cierra(
        &a,
        "borrar instancia",
        |a| a.ui.global::<InstanceState>().set_confirm_delete(true),
        |a| a.ui.global::<InstanceState>().get_confirm_delete(),
    ));

    ui.set_route(Route::Servers);
    ui.invoke_route_changed(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    settle();
    let id = fixtures::sample_servers()[0].id.clone();
    f(esc_cierra(
        &a,
        "añadir servidor",
        |a| a.servers.open_dialog(None),
        |a| a.servers.dialog_open(),
    ));
    f(esc_cierra(
        &a,
        "unirme a un amigo",
        |a| a.ui.global::<JoinState>().invoke_show(),
        |a| a.ui.global::<JoinState>().get_open(),
    ));
    f(esc_cierra(
        &a,
        "menú ⋮ de servidor",
        |a| a.ui.global::<ServersState>().set_menu(id.as_str().into()),
        |a| a.ui.global::<ServersState>().get_menu() != "",
    ));
    f(esc_cierra(
        &a,
        "borrar servidor",
        |a| {
            a.ui.global::<ServersState>()
                .set_confirm_id(id.as_str().into())
        },
        |a| a.ui.global::<ServersState>().get_confirm_id() != "",
    ));

    ui.set_route(Route::Content);
    ui.invoke_route_changed(Route::Content);
    settle();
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
    f(esc_cierra(
        &a,
        "ficha de proyecto",
        |a| click(&by_id(&a.ui, "card")[0]),
        |a| a.content.sheet_open(),
    ));

    // The Microsoft login cannot be dismissed: Esc does not close it.
    let acc = ui.global::<AccountsState>();
    acc.set_login_open(true);
    settle();
    teclado::esc(ui);
    if !acc.get_login_open() {
        f(Some("Microsoft: Esc no debe cerrarlo".into()));
    }
    acc.set_login_open(false);
    settle();
    assert!(
        fallos.is_empty(),
        "{} fallos:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

/// A confirmation on top of another layer (accounts panel, Papelera): when closing it with
/// `cerrar` (Esc or Enter), the focus goes back to the layer below; Tab stays inside it and
/// Esc closes it.
fn confirmacion_encima(
    a: &App,
    nombre: &str,
    abrir: impl Fn(&App),
    abierto: impl Fn(&App) -> bool,
    confirmar: impl Fn(&App),
    confirmando: impl Fn(&App) -> bool,
    cerrar: impl Fn(&App),
) -> Option<String> {
    abrir(a);
    settle();
    confirmar(a);
    settle();
    let r = (|| {
        if !abierto(a) || !confirmando(a) {
            return Some("no se abrió".to_owned());
        }
        cerrar(a);
        settle();
        if confirmando(a) || !abierto(a) {
            return Some(format!(
                "tras cerrar la confirmación: confirmando={} abierto={}",
                confirmando(a),
                abierto(a)
            ));
        }
        if teclado::focused(&a.ui).is_none() {
            return Some("tras cerrar la confirmación, nada tiene el foco".to_owned());
        }
        let paradas = teclado::recorrer_con_tab(&a.ui, 30);
        if paradas.iter().any(|p| p == BUSCADOR) {
            return Some(format!("Tab sale de la capa: {paradas:?}"));
        }
        teclado::esc(&a.ui);
        if abierto(a) {
            return Some("Esc ya no cierra la capa de abajo".to_owned());
        }
        None
    })();
    cerrar_todo(a);
    r.map(|e| format!("{nombre}: {e}"))
}

/// The focus does not end up in limbo when a nested confirmation is closed.
fn confirmaciones_encima_de_otra_capa() {
    let a = app(Route::Instances);
    let mut fallos: Vec<String> = Vec::new();
    let panel = |a: &App| a.ui.global::<AccountsState>().set_panel_open(true);
    let panel_abierto = |a: &App| a.ui.global::<AccountsState>().get_panel_open();
    let quitar = |a: &App| a.ui.global::<AccountsState>().set_remove_id("nadia".into());
    let quitando = |a: &App| a.ui.global::<AccountsState>().get_remove_id() != "";
    let papelera = |a: &App| {
        a.trash.open();
        a.trash.listed(Ok(fixtures::trash::sample_trash()));
    };
    let papelera_abierta = |a: &App| a.ui.global::<TrashState>().get_open();
    let vaciar = |a: &App| a.ui.global::<TrashState>().invoke_ask_empty();
    let vaciando = |a: &App| a.ui.global::<TrashState>().get_confirm_open();
    let esc = |a: &App| teclado::esc(&a.ui);
    let intro = |a: &App| teclado::enter(&a.ui);
    fallos.extend(confirmacion_encima(
        &a,
        "quitar cuenta (Esc)",
        panel,
        panel_abierto,
        quitar,
        quitando,
        esc,
    ));
    fallos.extend(confirmacion_encima(
        &a,
        "papelera (Esc)",
        papelera,
        papelera_abierta,
        vaciar,
        vaciando,
        esc,
    ));
    // The delete ones (`danger`) are not accepted with Enter: you have to reach the button
    // with Tab. Enter does not close them and Esc does.
    for (nombre, abrir, abierto, confirmar, confirmando) in [
        (
            "quitar cuenta",
            &panel as &dyn Fn(&App),
            &panel_abierto as &dyn Fn(&App) -> bool,
            &quitar as &dyn Fn(&App),
            &quitando as &dyn Fn(&App) -> bool,
        ),
        (
            "vaciar papelera",
            &papelera,
            &papelera_abierta,
            &vaciar,
            &vaciando,
        ),
    ] {
        abrir(&a);
        settle();
        confirmar(&a);
        settle();
        intro(&a);
        settle();
        if !confirmando(&a) {
            fallos.push(format!("{nombre}: Intro aceptó una confirmación de borrar"));
        }
        esc(&a);
        settle();
        if confirmando(&a) || !abierto(&a) {
            fallos.push(format!("{nombre}: Esc no cerró solo la confirmación"));
        }
        esc(&a);
        settle();
    }
    assert!(
        fallos.is_empty(),
        "{} fallos:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

/// In «Nueva instancia» the focus starts on Nombre and Tab does not go back to the search
/// box behind; when closing, the next Tab does reach it.
fn crear_instancia_foco_dentro() {
    let a = app(Route::Instances);
    a.create.open();
    settle();
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.nombre()).as_deref(),
        Some("Nombre"),
        "foco inicial en Nombre"
    );
    let paradas = teclado::recorrer_con_tab(&a.ui, 30);
    // The dialog itself is the start of the cycle: Tab goes back to it.
    assert!(
        paradas.contains(&"Nombre".to_owned()) && paradas.contains(&"Nueva instancia".to_owned()),
        "{paradas:?}"
    );
    assert!(
        !paradas.iter().any(|p| p == BUSCADOR),
        "Tab sale del diálogo: {paradas:?}"
    );
    // Shift+Tab goes through the same cycle backwards (also from the start to the last
    // field).
    let atras: Vec<String> = paradas
        .iter()
        .map(|_| {
            teclado::shift_tab(&a.ui);
            teclado::focused(&a.ui)
                .map(|f| f.nombre())
                .unwrap_or_default()
        })
        .collect();
    let esperado: Vec<String> = paradas.iter().rev().cloned().collect();
    assert_eq!(atras, esperado, "Shift+Tab");
    teclado::esc(&a.ui);
    assert!(!a.ui.global::<CreateInstanceState>().get_open());
    // After closing, Tab goes through the page again (it starts with the window buttons) and
    // reaches the search box.
    assert!(
        tab_hasta(&a.ui, 8, |f| f.nombre() == BUSCADOR).is_some(),
        "tras cerrar, Tab sigue funcionando"
    );

    // The ones that already focused their field when opening still do.
    let acc = a.ui.global::<AccountsState>();
    acc.invoke_add_offline();
    settle();
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.nombre()).as_deref(),
        Some("Nombre de jugador"),
        "cuenta sin conexión"
    );
    acc.set_offline_open(false);
    a.keys.open_dialog();
    settle();
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.nombre()).as_deref(),
        Some("Clave de API"),
        "CurseForge"
    );
}

/// «Nueva instancia» with the keyboard only: the loaders are one stop with arrows, Home and End,
/// and the next one is the version of the loader, a dropdown like the others.
fn crear_instancia_con_teclado() {
    use shard_ui::fixtures::versions::{sample_loader_versions, sample_versions};
    use slint::platform::Key;

    let a = app(Route::Instances);
    let ui = &a.ui;
    a.create.open();
    a.create.versions_loaded(false, Ok(sample_versions(false)));
    settle();
    a.rec.take();
    let st = ui.global::<CreateInstanceState>();
    let focus_id = || teclado::focused(ui).map(|f| f.id).unwrap_or_default();

    tab_hasta(ui, 10, |f| f.id == "loader").expect("Tab llega a los loaders");
    assert_eq!(nombre_foco(ui), "Vanilla");
    for (key, loader) in [
        (Key::DownArrow, "fabric"),
        (Key::End, "neoforge"),
        (Key::Home, "vanilla"),
        (Key::DownArrow, "fabric"),
    ] {
        teclado::pulsar(ui, &[], key);
        assert_eq!(st.get_picker().loader, loader);
        assert_eq!(focus_id(), "loader");
        assert_eq!(anillos(ui), 1, "anillo en {loader}");
    }
    assert_eq!(
        a.rec.take(),
        [
            "loader-versions fabric 1.21.5",
            "loader-versions neoforge 1.21.5"
        ],
        "the versions of each loader are asked for once"
    );

    a.create
        .loader_versions_loaded("fabric", "1.21.5", Ok(sample_loader_versions()));
    settle();
    teclado::tab(ui);
    assert_eq!(focus_id(), "loader-version");
    assert_eq!(nombre_foco(ui), "Versión del loader");
    teclado::enter(ui);
    assert!(ui.global::<SelectMenu>().get_open(), "Intro abre el menú");
    teclado::abajo(ui, &[]);
    teclado::enter(ui);
    assert!(!ui.global::<SelectMenu>().get_open());
    assert!(st.get_open(), "Intro elige y no crea");
    assert_eq!(
        st.get_picker().lv_value.as_str(),
        sample_loader_versions()[0]
    );
    assert_eq!(focus_id(), "loader-version", "el foco vuelve al botón");
    assert_eq!(anillos(ui), 1);
}

/// Settings of an instance: the button of a value flips it between the own and the global one
/// and keeps the focus, and what edits the own value is the next stop.
fn ajustes_de_instancia_con_teclado() {
    let a = app(Route::Instances);
    let ui = &a.ui;
    let settings =
        shard_ui::inst_settings::InstSettings::new(ui, &a.detail, Box::new(a.rec.clone()));
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    settings.globals_loaded(fixtures::logs::sample_globals());
    settle();
    let st = ui.global::<shard_ui::InstSettingsState>();
    let focus_id = || teclado::focused(ui).map(|f| f.id).unwrap_or_default();

    tab_hasta(ui, 40, |f| f.id == "own-memory").expect("Tab llega a la memoria");
    for own in [false, true] {
        teclado::enter(ui);
        assert_eq!(st.get_custom_memory(), own);
        assert_eq!(focus_id(), "own-memory", "el foco sigue en el botón");
        assert_eq!(anillos(ui), 1);
    }
    teclado::tab(ui);
    assert_eq!(focus_id(), "slider");
    teclado::tab(ui);
    assert_eq!(focus_id(), "own-jvm");
    teclado::tab(ui);
    assert_eq!(focus_id(), "jvm-field");
}

/// Enter accepts a confirmation that is not a delete one (Restablecer skin); a repeated key
/// (Enter that stayed pressed when it opened) does not. In the delete ones (`danger`, e.g.
/// remove server) Enter does nothing.
fn intro_confirma() {
    let a = app(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    settle();
    let skins = a.ui.global::<SkinsState>();
    skins.set_reset_confirm(true);
    settle();
    a.ui.window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressRepeated {
            text: slint::platform::Key::Return.into(),
        });
    settle();
    assert!(skins.get_reset_confirm(), "Intro repetido no confirma");
    teclado::enter(&a.ui);
    settle();
    assert!(!skins.get_reset_confirm(), "Intro confirma");

    let id = fixtures::sample_servers()[0].id.clone();
    let st = a.ui.global::<ServersState>();
    st.set_confirm_id(id.as_str().into());
    settle();
    a.rec.take();
    teclado::enter(&a.ui);
    settle();
    assert_ne!(st.get_confirm_id(), "", "Intro no borra un servidor");
    let pedido = a.rec.take();
    assert!(
        !pedido.iter().any(|p| p.starts_with("remove-server")),
        "{pedido:?}"
    );
    teclado::esc(&a.ui);
    settle();
    assert_eq!(st.get_confirm_id(), "", "Esc cierra la confirmación");
}

/// The Contenido tab of a Bedrock instance with the keyboard: Tab reaches everything with
/// its ring, the arrows change the filter, Space imports, Enter opens the worlds menu (↓ and
/// Enter activate the pack in a world) and the «Quitar» confirmation; Esc closes both.
fn contenido_bedrock_con_teclado() {
    use lcore::instance::{GameVersion, LoaderKind};
    use shard_ui::BedrockContentState;
    use shard_ui::bedrock_content::{BedrockContent, Listing};
    use shard_ui::instances::{Record, meta_line};

    const ID: &str = "isla-bedrock";
    let a = app(Route::Instances);
    let game = GameVersion {
        mc: "latest".into(),
        loader: LoaderKind::Bedrock,
        loader_version: Some("bedrock_on_linux".into()),
        extra: Default::default(),
    };
    let mut list = fixtures::sample_instances();
    list.push(Record {
        id: ID.into(),
        name: "Isla Bedrock".into(),
        mc: game.mc.clone(),
        loader: "bedrock".into(),
        edition: "bedrock".into(),
        meta: meta_line(&game),
        created_at: fixtures::NOW,
        last_played: None,
        playtime_seconds: 0,
    });
    a.ctl.set_instances(list);
    let bedrock = BedrockContent::new(&a.ui, &a.detail, Box::new(a.rec.clone()));
    a.detail.open(ID, Some(InstanceTab::Content));
    settle();
    bedrock.listed_now(ID, Ok(Listing::Items(fixtures::sample_bedrock_content())));
    settle();
    assert_tab_sin_paradas_invisibles(&a.ui, "Contenido de Bedrock");
    teclado::comprobar_acciones(&a.ui, "Contenido de Bedrock", false);
    let st = a.ui.global::<BedrockContentState>();
    a.rec.take();

    // The arrows change the filter and the pill they reach keeps the focus.
    teclado::quitar_foco(&a.ui);
    tab_hasta(&a.ui, 40, |f| f.id == "bedrock-filter").expect("Tab llega al filtro");
    for filtro in ["packs", "worlds"] {
        teclado::derecha(&a.ui, &[]);
        assert_eq!(st.get_filter(), filtro);
        assert_eq!(
            teclado::focused(&a.ui).map(|f| f.id).as_deref(),
            Some("bedrock-filter")
        );
        assert_eq!(anillos(&a.ui), 1, "anillo en {filtro}");
    }
    // Rust can change it too, and the pills follow.
    st.invoke_select_filter("all".into());
    settle();
    let elegidas: Vec<_> = by_id(&a.ui, "bedrock-filter")
        .iter()
        .map(|p| p.accessible_checked())
        .collect();
    assert_eq!(elegidas, [Some(true), Some(false), Some(false)]);

    teclado::quitar_foco(&a.ui);
    tab_hasta(&a.ui, 40, |f| f.nombre() == "Importar archivo").expect("Tab llega a Importar");
    assert_eq!(anillos(&a.ui), 1, "anillo en Importar archivo");
    teclado::espacio(&a.ui);
    assert_eq!(a.rec.take(), [format!("bedrock-import {ID}")]);
    bedrock.import_cancelled();

    teclado::quitar_foco(&a.ui);
    tab_hasta(&a.ui, 40, |f| f.nombre() == "Activar en mundos").expect("Tab llega al menú");
    assert_eq!(anillos(&a.ui), 1, "anillo en el botón del menú");
    teclado::enter(&a.ui);
    settle();
    assert_ne!(st.get_menu_file(), "", "Intro abre el menú de mundos");
    // Each world says whether the pack is active in it: pressing one changes that.
    let worlds = st.get_menu_worlds();
    assert!(worlds.iter().any(|w| w.active) && worlds.iter().any(|w| !w.active));
    for w in worlds.iter() {
        let entry = by_id(&a.ui, "bedrock-menu")[0]
            .query_descendants()
            .match_accessible_role(AccessibleRole::Button)
            .match_accessible_label(&w.name)
            .find_first()
            .expect("entry of the world");
        assert_eq!(entry.accessible_checkable(), Some(true), "{}", w.name);
        assert_eq!(entry.accessible_checked(), Some(w.active), "{}", w.name);
    }
    teclado::tab(&a.ui);
    assert_eq!(nombre_foco(&a.ui), "Isla con amigos");
    teclado::abajo(&a.ui, &[]);
    assert_eq!(nombre_foco(&a.ui), "Creativo");
    assert_eq!(anillos(&a.ui), 1, "anillo con las flechas");
    teclado::enter(&a.ui);
    settle();
    assert_eq!(st.get_menu_file(), "", "Intro activa la entrada y cierra");
    assert_eq!(
        a.rec.take(),
        [format!(
            "bedrock-active {ID} behavior_packs/Better Furniture_5f1c2d3e minecraftWorlds/Lm9TtR4wqYs= true"
        )]
    );

    // Enter on a pack's row opens its menu.
    teclado::quitar_foco(&a.ui);
    tab_hasta(&a.ui, 40, |f| f.nombre() == "Clarity 32x").expect("Tab llega a la fila");
    teclado::enter(&a.ui);
    settle();
    assert_eq!(st.get_menu_file(), "resource_packs/Clarity 32x_9a8b7c6d");
    teclado::esc(&a.ui);
    settle();
    assert_eq!(st.get_menu_file(), "", "Esc cierra el menú");

    teclado::quitar_foco(&a.ui);
    tab_hasta(&a.ui, 40, |f| f.nombre() == "Quitar").expect("Tab llega a Quitar");
    teclado::enter(&a.ui);
    settle();
    assert_ne!(st.get_remove_file(), "", "Intro pide confirmación");
    let r = esc_cierra(
        &a,
        "quitar de Bedrock",
        |_| {},
        |a| a.ui.global::<BedrockContentState>().get_remove_file() != "",
    );
    assert_eq!(r, None);
    assert!(a.rec.take().is_empty(), "nada se borra sin confirmar");
    let r = esc_cierra(
        &a,
        "menú de mundos",
        |a| {
            a.ui.global::<BedrockContentState>()
                .invoke_open_menu("behavior_packs/Better Furniture_5f1c2d3e".into())
        },
        |a| a.ui.global::<BedrockContentState>().get_menu_file() != "",
    );
    assert_eq!(r, None);
}

fn tarjetas_y_filas() {
    use shard_ui::{BackupsState, WorldsState};
    use slint::platform::Key;

    fn entrar(ui: &MainWindow, id: &str, key: Key) {
        tab_hasta(ui, 160, |f| f.id == id).unwrap_or_else(|| panic!("Tab no llegó a {id}"));
        teclado::pulsar(ui, &[], Key::Home);
        let first = teclado::focused(ui).unwrap();
        teclado::pulsar(ui, &[], key);
        let next = teclado::focused(ui).expect("la flecha conserva el foco");
        assert_eq!(next.id, id);
        assert_ne!(first.etiqueta, next.etiqueta, "la flecha no avanzó en {id}");
        assert_eq!(anillos(ui), 1, "{id}");
    }

    let a = app(Route::Instances);
    let ui = &a.ui;
    teclado::comprobar_acciones(ui, "Instancias", false);
    entrar(ui, "card", Key::RightArrow);
    teclado::izquierda(ui, &[]);
    teclado::tab(ui);
    assert_eq!(nombre_foco(ui), "Jugar");
    teclado::enter(ui);
    assert_eq!(a.rec.take(), ["play survival-amigos"]);
    teclado::shift_tab(ui);
    teclado::enter(ui);
    assert_eq!(a.detail.id().as_deref(), Some("survival-amigos"));
    a.detail.close();
    settle();
    tab_hasta(ui, 80, |f| f.id == "view-toggle").unwrap();
    teclado::derecha(ui, &[]);
    entrar(ui, "row", Key::DownArrow);
    teclado::enter(ui);
    assert!(a.detail.id().is_some());

    let b = app(Route::Home);
    b.ctl.set_servers(fixtures::sample_servers());
    b.ctl.set_statuses(fixtures::sample_statuses_all());
    settle();
    teclado::comprobar_acciones(&b.ui, "Inicio", false);
    tab_hasta(&b.ui, 80, |f| f.id == "hero-picker-btn").unwrap();
    teclado::enter(&b.ui);
    settle();
    assert_eq!(teclado::focused(&b.ui).unwrap().id, "picker-item");
    teclado::abajo(&b.ui, &[]);
    teclado::enter(&b.ui);
    settle();
    assert_eq!(
        b.ui.global::<shard_ui::HomeState>().get_hero().id,
        "vanilla-puro"
    );
    entrar(&b.ui, "recent", Key::DownArrow);
    teclado::enter(&b.ui);
    assert!(b.detail.id().is_some());

    let c = app(Route::Content);
    c.content.shown();
    let state = c.content.search_state();
    c.content.page(
        state.generation(),
        Ok(fixtures::search_page(
            &state.filters,
            0,
            shard_ui::content::PAGE,
        )),
    );
    settle();
    teclado::comprobar_acciones(&c.ui, "Contenido", false);
    entrar(&c.ui, "card", Key::RightArrow);
    teclado::enter(&c.ui);
    assert!(c.ui.global::<ContentState>().get_sheet_open());
    c.ui.global::<ContentState>().invoke_sheet_close();
    settle();
    // From the card, Tab goes to its «Instalar»: without a target it opens the sheet.
    entrar(&c.ui, "card", Key::RightArrow);
    teclado::tab(&c.ui);
    assert_eq!(teclado::focused(&c.ui).unwrap().id, "card-play");
    teclado::enter(&c.ui);
    assert!(c.ui.global::<ContentState>().get_sheet_open());

    let id = "survival-amigos";
    let d = app(Route::Instances);
    let mods = shard_ui::inst_content::InstContent::new(&d.ui, &d.detail, Box::new(d.rec.clone()));
    let worlds = shard_ui::worlds::Worlds::new(
        &d.ui,
        &d.detail,
        Box::new(d.rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    let backups = shard_ui::backups::Backups::new(&d.ui, d.detail.clone(), Box::new(d.rec.clone()));
    d.detail.open(id, Some(InstanceTab::Content));
    d.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    fixtures::inst_content::deliver(&mods, id);
    settle();
    teclado::comprobar_acciones(&d.ui, "Contenido instalado", false);
    entrar(&d.ui, "content-row", Key::DownArrow);
    teclado::enter(&d.ui);
    assert_eq!(teclado::focused(&d.ui).unwrap().id, "content-switch");
    d.detail.select_tab(InstanceTab::Worlds);
    worlds.listed(id, Ok(fixtures::worlds::sample_worlds()));
    settle();
    teclado::comprobar_acciones(&d.ui, "Mundos", false);
    entrar(&d.ui, "world", Key::DownArrow);
    teclado::enter(&d.ui);
    assert_eq!(d.ui.global::<WorldsState>().get_selected(), 1);
    d.detail.select_tab(InstanceTab::Backups);
    backups.listed(id, Ok(fixtures::backups::sample_backups()));
    settle();
    teclado::comprobar_acciones(&d.ui, "Copias", false);
    entrar(&d.ui, "backup", Key::DownArrow);
    teclado::enter(&d.ui);
    assert!(d.ui.global::<BackupsState>().get_restore_open());

    let t = app(Route::Instances);
    t.trash.open();
    t.trash.listed(Ok(fixtures::trash::sample_trash()));
    settle();
    teclado::comprobar_acciones(&t.ui, "Papelera", true);
    entrar(&t.ui, "trash-row", Key::DownArrow);
    teclado::enter(&t.ui);
    assert_eq!(nombre_foco(&t.ui), "Recuperar");

    let s = app(Route::Servers);
    s.ctl.set_servers(fixtures::sample_servers());
    s.ctl.set_statuses(fixtures::sample_statuses_all());
    settle();
    teclado::comprobar_acciones(&s.ui, "Servidores", false);
    entrar(&s.ui, "server", Key::DownArrow);
    teclado::enter(&s.ui);
    assert!(!s.ui.global::<ServersState>().get_menu().is_empty());
}

fn fallo() -> Failure {
    Failure {
        kind: "io".into(),
        cause: None,
        message: "Sin espacio".into(),
        detail: "io: x".into(),
    }
}

/// Recovering repaints the rows. The button that was pressed keeps the focus, so that Tab and
/// Esc still work if it fails.
fn papelera_conserva_el_foco() {
    let a = app(Route::Instances);
    a.trash.open();
    a.trash.listed(Ok(fixtures::trash::sample_trash()));
    settle();
    tab_hasta(&a.ui, 20, |f| f.id == "outlined").expect("Tab llega a «Recuperar»");
    teclado::enter(&a.ui);
    let asked = a.rec.take();
    assert!(asked.iter().any(|r| r.starts_with("restore ")), "{asked:?}");
    a.trash.restored(Err(fallo()));
    settle();
    let f = teclado::focused(&a.ui).expect("el foco sigue en la papelera");
    assert_eq!(f.id, "outlined");
    assert_eq!(anillos(&a.ui), 1);
    teclado::esc(&a.ui);
    assert!(!a.trash.is_open(), "Esc cierra la papelera");
}

/// The accounts panel and the Microsoft sign-in, without a mouse: every control is a stop, and
/// the focus survives a list that is read again and a dialog that changes its buttons.
fn cuentas_con_teclado() {
    let a = app(Route::Instances);
    let ui = &a.ui;
    let st = ui.global::<AccountsState>();
    st.set_panel_open(true);
    settle();
    teclado::comprobar_acciones(ui, "Cuentas", true);

    // Enter chooses an account and stays on it.
    tab_hasta(ui, 20, |f| f.etiqueta == "Pruebas_01").expect("Tab llega a «Pruebas_01»");
    assert_eq!(anillos(ui), 1);
    teclado::enter(ui);
    assert_eq!(a.rec.take(), ["activate a2"]);
    let mut list = fixtures::sample_accounts();
    list[0].active = false;
    list[1].active = true;
    a.acc.set_accounts(Ok(list.clone()));
    settle();
    assert_eq!(nombre_foco(ui), "Pruebas_01", "tras leer la lista otra vez");
    a.rec.take();

    // «Quitar» of the same row asks first, and Esc closes only the question.
    teclado::tab(ui);
    assert_eq!(nombre_foco(ui), "Quitar");
    teclado::enter(ui);
    assert_eq!(st.get_remove_id(), "a2");
    teclado::esc(ui);
    assert_eq!(st.get_remove_id(), "");
    assert!(st.get_panel_open());

    // A click on an account that cannot be chosen does not move the focus: the next Enter
    // would press something that nobody sees.
    list.push(Account {
        id: "antigua".into(),
        name: "Antigua".into(),
        microsoft: false,
        unavailable: true,
        skin_url: None,
        active: false,
    });
    a.acc.set_accounts(Ok(list));
    settle();
    tab_hasta(ui, 20, |f| f.id == "action").expect("Tab llega a las acciones");
    let before = teclado::focused(ui);
    click(&by_id(ui, "account")[2]);
    assert_eq!(teclado::focused(ui), before);

    // Twelve accounts in the smallest window: the list follows the focus.
    ui.window().set_size(slint::LogicalSize::new(960.0, 600.0));
    let many = (1..=12)
        .map(|i| Account {
            id: format!("c{i}"),
            name: format!("Cuenta_{i:02}"),
            microsoft: false,
            unavailable: false,
            skin_url: None,
            active: i == 1,
        })
        .collect();
    a.acc.set_accounts(Ok(many));
    st.set_panel_open(false);
    settle();
    st.set_panel_open(true);
    settle();
    tab_hasta(ui, 40, |f| f.etiqueta == "Cuenta_12").expect("Tab llega a la última cuenta");
    let span = |e: &ElementHandle| {
        let y = e.absolute_position().y;
        (y, y + e.size().height)
    };
    let panel = span(&by_id(ui, "panel")[0]);
    let last = span(by_id(ui, "account").last().unwrap());
    let action = span(&by_id(ui, "action")[0]);
    assert!(panel.0 >= 0.0, "el panel cabe en la ventana: {panel:?}");
    assert!(
        last.0 > panel.0 && last.1 <= action.0,
        "la última cuenta está a la vista: {last:?} en {panel:?}, acciones {action:?}"
    );
    st.set_panel_open(false);
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    settle();

    // The buttons of the code go away with it: the focus goes back to the dialog.
    st.invoke_add_microsoft();
    a.acc.login_code(1, fixtures::sample_device_code());
    settle();
    tab_hasta(ui, 20, |f| f.id == "filled").expect("Tab llega a «Copiar código y abrir»");
    a.acc.login_failed(1, fallo());
    settle();
    assert!(teclado::focused(ui).is_some(), "nada tiene el foco");
    let mut stops = teclado::recorrer_con_tab(ui, 10);
    stops.sort();
    assert_eq!(
        stops,
        [
            "Cancelar",
            "Detalles",
            "Iniciar sesión con Microsoft",
            "Reintentar"
        ]
    );
}

/// «Nueva instancia» with a menu of loader versions that was opened with the mouse and closed
/// with a click on an option, or outside it.
fn create_dialog_after_a_menu_with_the_mouse(pick: bool) -> App {
    use shard_ui::fixtures::versions::{sample_loader_versions, sample_versions};

    let a = app(Route::Instances);
    a.create.open();
    a.create.versions_loaded(false, Ok(sample_versions(false)));
    settle();
    a.ui.global::<CreateInstanceState>()
        .invoke_select_loader("fabric".into());
    a.create
        .loader_versions_loaded("fabric", "1.21.5", Ok(sample_loader_versions()));
    settle();
    click(&by_id(&a.ui, "loader-version")[0]);
    let menu = a.ui.global::<SelectMenu>();
    assert!(menu.get_open());
    if pick {
        click(&by_id(&a.ui, "select-option")[1]);
        assert_eq!(
            a.ui.global::<CreateInstanceState>().get_picker().lv_value,
            menu.get_options().row_data(1).unwrap().value
        );
    } else {
        let position = slint::LogicalPosition::new(4.0, 400.0);
        let button = PointerEventButton::Left;
        for event in [
            slint::platform::WindowEvent::PointerPressed { position, button },
            slint::platform::WindowEvent::PointerReleased { position, button },
        ] {
            a.ui.window().dispatch_event(event);
        }
        settle();
    }
    assert!(!menu.get_open());
    assert!(a.ui.global::<CreateInstanceState>().get_open());
    a
}

/// A menu used with the mouse gives the keyboard back to its dialog: Esc closes it.
fn esc_closes_the_dialog_after_a_menu_with_the_mouse() {
    for pick in [true, false] {
        let a = create_dialog_after_a_menu_with_the_mouse(pick);
        teclado::esc(&a.ui);
        assert!(
            !a.ui.global::<CreateInstanceState>().get_open(),
            "Esc does not close the dialog after a menu closed with the mouse (pick: {pick})"
        );
    }
}

/// And Tab stays in the dialog.
fn tab_stays_in_the_dialog_after_a_menu_with_the_mouse() {
    for pick in [true, false] {
        let a = create_dialog_after_a_menu_with_the_mouse(pick);
        let stops = teclado::recorrer_con_tab(&a.ui, 30);
        assert!(
            !stops.iter().any(|p| p == BUSCADOR || p == "Minimizar"),
            "Tab leaves the dialog after a menu closed with the mouse (pick: {pick}): {stops:?}"
        );
    }
}

/// The menu of the detail fits also with the long version of a loader.
fn the_menu_with_a_long_loader_version_is_inside_the_window() {
    let a = app(Route::Instances);
    a.ui.window()
        .set_size(slint::LogicalSize::new(960.0, 600.0));
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    a.detail.loader_checked(id, "26.1.0.0-alpha.15+snapshot-11");
    settle();
    click(&by_id(&a.ui, "more")[0]);
    let menu = by_id(&a.ui, "menu").remove(0);
    comun::assert_in_window(&a.ui, &menu, "the menu of the detail");
}

/// The arrows follow the order on screen also with «Actualizar loader» in the menu.
fn menu_arrows_with_a_newer_loader() {
    let a = app(Route::Instances);
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    a.detail.loader_checked(id, "0.17.0");
    settle();
    a.ui.global::<InstanceState>().set_menu_open(true);
    settle();
    let entries: Vec<(f32, String)> = by_id(&a.ui, "menu")[0]
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .iter()
        .map(|e| {
            (
                e.absolute_position().y,
                e.accessible_label().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(entries.len(), 5, "{entries:?}");
    assert!(entries.is_sorted_by(|a, b| a.0 < b.0), "{entries:?}");
    teclado::tab(&a.ui);
    let mut seen = vec![nombre_foco(&a.ui)];
    for _ in 1..entries.len() {
        teclado::abajo(&a.ui, &[]);
        seen.push(nombre_foco(&a.ui));
    }
    let on_screen: Vec<String> = entries.into_iter().map(|e| e.1).collect();
    assert_eq!(seen, on_screen, "the arrows against the order on screen");
}

/// «¿Cerrar Shard?» goes above the dialog of the CurseForge key too: its button takes the click,
/// and when it is cancelled the keyboard goes back to the key.
fn the_close_question_is_above_the_curseforge_key() {
    let a = app(Route::Settings);
    let chosen = Rc::new(std::cell::Cell::new(false));
    let c = chosen.clone();
    a.ui.on_close_chosen(move |quit, _| c.set(quit));
    let key_open = || a.ui.global::<CurseforgeKey>().get_dialog_open();
    a.keys.open_dialog();
    settle();
    a.ui.set_close_dialog_open(true);
    settle();
    let quit = comun::by_label(&a.ui, "Salir");
    click(&quit);
    assert!(chosen.get(), "the click on «Salir» does not reach it");
    assert!(key_open());

    a.ui.set_close_dialog_open(true);
    settle();
    teclado::esc(&a.ui);
    assert!(!a.ui.get_close_dialog_open() && key_open());
    teclado::esc(&a.ui);
    assert!(!key_open(), "the keyboard does not go back to the key");
}

/// «¿Quitar la clave de CurseForge?» covers the whole window, like the other questions: what is
/// outside the page does not answer, and nothing opens on top that takes the keyboard from it.
fn the_question_to_remove_the_curseforge_key_covers_the_window() {
    let title = shard_ui::i18n::text("es", "cfKeyRemoveTitle");
    let mut wrong = vec![];
    for account in [false, true] {
        let a = app(Route::Settings);
        cargar_ajustes(&a);
        let label = match account {
            true => a.ui.get_account().name.to_string(),
            false => "Instancias".to_owned(),
        };
        let b = comun::edges(&comun::by_label(&a.ui, &label));
        let point = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        let entry = ElementHandle::find_by_accessible_label(&a.ui, "Integraciones")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Tab));
        click(&entry.unwrap());
        click(&comun::by_label(&a.ui, "Quitar"));
        // Far from a double click.
        i_slint_backend_testing::testing_backend::mock_elapsed_time(600);
        assert!(!comun::all_by_label(&a.ui, &title).is_empty());
        comun::click_at(&a.ui, point);
        settle();
        if a.ui.get_route() != Route::Settings {
            wrong.push(format!("{label}: it goes to {:?}", a.ui.get_route()));
        }
        if a.ui.global::<AccountsState>().get_panel_open() {
            wrong.push(format!("{label}: the accounts open on top"));
            teclado::esc(&a.ui);
            settle();
        }
        teclado::esc(&a.ui);
        settle();
        if !comun::all_by_label(&a.ui, &title).is_empty() {
            wrong.push(format!("{label}: Esc no longer closes the question"));
        }
    }
    assert!(wrong.is_empty(), "behind the question: {wrong:#?}");
}

/// «Nueva instancia» with the versions loaded.
fn new_instance_form() -> App {
    let a = app(Route::Instances);
    a.create.open();
    a.create
        .versions_loaded(false, Ok(fixtures::versions::sample_versions(false)));
    settle();
    a
}

/// The Minecraft version is chosen with Tab, the arrows and Enter.
fn version_list_with_keyboard() {
    let a = new_instance_form();
    let picker = || a.ui.global::<CreateInstanceState>().get_picker();
    assert_eq!(picker().selected, "1.21.5");
    tab_hasta(&a.ui, 20, |f| f.id == "version").expect("Tab reaches the versions");
    assert_eq!(anillos(&a.ui), 1);
    // Each arrow chooses, like the loaders, and the row keeps the focus for the next one.
    for i in [1, 2] {
        teclado::abajo(&a.ui, &[]);
        assert_eq!(picker().selected, picker().rows.row_data(i).unwrap().id);
        let focus = teclado::focused(&a.ui).map(|f| f.etiqueta);
        assert_eq!(focus.as_deref(), Some(picker().selected.as_str()));
        assert_eq!(anillos(&a.ui), 1);
    }
}

/// The version found with the search can be chosen although the chosen one is not in the list.
fn searched_version_with_keyboard() {
    let a = new_instance_form();
    let st = a.ui.global::<CreateInstanceState>();
    tab_hasta(&a.ui, 10, |f| f.id == "field-2").expect("Tab reaches the search");
    for c in "1.20.1".chars() {
        teclado::pulsar_texto(&a.ui, &[], &c.to_string());
    }
    assert_eq!(st.get_picker().rows.row_count(), 1);
    tab_hasta(&a.ui, 20, |f| f.id == "version").expect("Tab reaches the version found");
    teclado::enter(&a.ui);
    assert_eq!(st.get_picker().selected, "1.20.1");
}

/// «Snapshots» is a Tab stop and Space changes it.
fn snapshots_switch_with_keyboard() {
    let a = new_instance_form();
    tab_hasta(&a.ui, 20, |f| f.etiqueta == "Snapshots").expect("Tab reaches «Snapshots»");
    teclado::espacio(&a.ui);
    let picker = a.ui.global::<CreateInstanceState>().get_picker();
    assert!(picker.snapshots, "Space turns it on");
}

/// «Cambiar versión»: Tab reaches «Hacer una copia antes» and Space clears it.
fn backup_before_change_with_keyboard() {
    let a = app(Route::Instances);
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    a.change
        .open(Current::from_detail(&a.detail.detail().unwrap()));
    settle();
    let st = a.ui.global::<ChangeVersionState>();
    assert!(st.get_backup());
    tab_hasta(&a.ui, 20, |f| f.etiqueta == "Hacer una copia antes")
        .expect("Tab reaches the backup checkbox");
    teclado::espacio(&a.ui);
    assert!(!st.get_backup());
}

/// The menu of a server opens with Enter, and its entries work like the ones of an instance.
fn server_menu_with_keyboard() {
    let a = app(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    settle();
    let st = a.ui.global::<ServersState>();
    tab_hasta(&a.ui, 40, |f| f.id == "server").expect("Tab reaches a server");
    teclado::enter(&a.ui);
    let server = st.get_menu();
    assert_ne!(server, "", "Enter opens the menu");
    tab_hasta(&a.ui, 6, |f| f.id == "menu-edit").expect("Tab reaches the first entry");
    for id in ["menu-copy", "menu-remove"] {
        teclado::abajo(&a.ui, &[]);
        assert_eq!(teclado::focused(&a.ui).unwrap().id, id);
        assert_eq!(anillos(&a.ui), 1);
    }
    teclado::enter(&a.ui);
    assert_eq!(st.get_menu(), "");
    assert_eq!(st.get_confirm_id(), server);
}

/// The menu of «Importar» in Servidores: the keyboard reaches its instances.
fn server_import_menu_with_keyboard() {
    let a = app(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    settle();
    let st = a.ui.global::<ServersState>();
    tab_hasta(&a.ui, 40, |f| f.id == "import").expect("Tab reaches «Importar»");
    teclado::enter(&a.ui);
    assert_eq!(st.get_menu(), "import");
    let name = st.get_import_items().row_data(0).unwrap().label;
    tab_hasta(&a.ui, 6, |f| f.etiqueta == name.as_str()).expect("Tab reaches the first instance");
    a.rec.take();
    teclado::enter(&a.ui);
    assert_eq!(st.get_menu(), "");
    assert_eq!(a.rec.take().len(), 1, "it asks for that import");
}

/// Capturas: Tab enters the grid and Enter opens the viewer.
fn screenshots_with_keyboard() {
    use shard_ui::ScreenshotsState;
    use shard_ui::screenshots::Screenshots;

    let a = app(Route::Instances);
    let id = "survival-amigos";
    let shots = Screenshots::new(
        &a.ui,
        &a.detail,
        Box::new(a.rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    a.detail.open(id, Some(InstanceTab::Screenshots));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    shots.listed(id, Ok(fixtures::screenshots::sample_screenshots()));
    settle();
    assert!(!by_id(&a.ui, "shot").is_empty());
    tab_hasta(&a.ui, 40, |f| f.id == "shot").expect("Tab reaches a screenshot");
    teclado::derecha(&a.ui, &[]);
    let second = a.ui.global::<ScreenshotsState>().get_items().row_data(1);
    assert_eq!(
        teclado::focused(&a.ui).unwrap().etiqueta,
        second.unwrap().file.as_str()
    );
    teclado::enter(&a.ui);
    let st = a.ui.global::<ScreenshotsState>();
    assert!(st.get_viewer_open());
    assert_eq!(st.get_viewer_index(), 1);
}

/// The name that «Nueva instancia» suggests is replaced by what is typed.
fn typed_name_replaces_the_suggested_one() {
    let a = new_instance_form();
    let st = a.ui.global::<CreateInstanceState>();
    assert_eq!(st.get_name(), "Minecraft 1.21.5");
    assert_eq!(nombre_foco(&a.ui), "Nombre");
    for c in "Bosque".chars() {
        teclado::pulsar_texto(&a.ui, &[], &c.to_string());
    }
    assert_eq!(st.get_name(), "Bosque");
}

/// A double click opens what a click opens: the second one, that lands on the veil, does not close
/// it.
fn a_double_click_does_not_close_what_it_opens() {
    type On<'a, T> = &'a dyn Fn(&App) -> T;
    let mut closed: Vec<&str> = Vec::new();
    // `core`: what `CoreActions` does with that click.
    let mut check = |what, route, button: On<ElementHandle>, core: On<()>, is_open: On<bool>| {
        let a = app(route);
        a.ui.window()
            .set_size(slint::LogicalSize::new(1280.0, 720.0));
        settle();
        let b = comun::edges(&button(&a));
        let point = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        comun::click_at(&a.ui, point);
        core(&a);
        i_slint_backend_testing::testing_backend::mock_elapsed_time(160);
        assert!(is_open(&a), "{what}: a click opens it");
        comun::click_at(&a.ui, point);
        settle();
        if !is_open(&a) {
            closed.push(what);
        }
    };
    let nothing = |_: &App| {};
    let page = |a: &App| {
        let id = "survival-amigos";
        a.detail.open(id, Some(InstanceTab::Settings));
        a.detail
            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
        settle();
        by_id(&a.ui, "more").remove(0)
    };
    let entry = |text: &'static str| {
        move |a: &App| {
            click(&page(a));
            // Not the second click of a double click on the button of the menu.
            settle();
            comun::by_label(&a.ui, text)
        }
    };

    let list = Route::Instances;
    let trash = |a: &App| by_id(&a.ui, "trash").remove(0);
    check("the trash", list, &trash, &nothing, &|a| {
        a.ui.global::<TrashState>().get_open()
    });
    check("the menu of an instance", list, &page, &nothing, &|a| {
        a.ui.global::<InstanceState>().get_menu_open()
    });
    let version = entry("Cambiar versión");
    check("Cambiar versión", list, &version, &nothing, &|a| {
        a.ui.global::<ChangeVersionState>().get_open()
    });
    let diagnose = entry("Diagnosticar");
    let doctor = |a: &App| a.doctor.open("survival-amigos");
    check("Diagnosticar", list, &diagnose, &doctor, &|a| {
        a.ui.global::<DoctorState>().get_open()
    });

    let avatar = |a: &App| comun::by_label(&a.ui, "NadiaK");
    check("the accounts", Route::Home, &avatar, &nothing, &|a| {
        a.ui.global::<AccountsState>().get_panel_open()
    });
    let offline = |a: &App| {
        click(&avatar(a));
        comun::by_label(&a.ui, "Añadir cuenta offline")
    };
    check(
        "an offline account",
        Route::Home,
        &offline,
        &nothing,
        &|a| a.ui.global::<AccountsState>().get_offline_open(),
    );

    let add = |a: &App| comun::by_label(&a.ui, "Añadir servidor");
    let dialog = |a: &App| a.servers.open_dialog(None);
    let is_open = |a: &App| a.servers.dialog_open();
    check("a server from Home", Route::Home, &add, &dialog, &is_open);
    let add = |a: &App| {
        a.ctl.set_servers(fixtures::sample_servers());
        settle();
        by_id(&a.ui, "add").remove(0)
    };
    let there = Route::Servers;
    check("a server from Servidores", there, &add, &nothing, &is_open);
    let join = |a: &App| by_id(&a.ui, "join-friend").remove(0);
    check("Unirme a un amigo", there, &join, &nothing, &|a| {
        a.ui.global::<JoinState>().get_open()
    });
    let close = |a: &App| comun::by_label(&a.ui, "Cerrar");
    let ask = |a: &App| a.ui.set_close_dialog_open(true);
    check("the question to close", there, &close, &ask, &|a| {
        a.ui.get_close_dialog_open()
    });
    assert!(closed.is_empty(), "the second click closes {closed:#?}");
}

/// Only the second click of a double click is ignored: a click outside closes the menu at once, and
/// then its button opens it again.
fn quick_clicks_open_close_and_open_a_menu() {
    let a = app(Route::Instances);
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    settle();
    let b = comun::edges(&by_id(&a.ui, "more")[0]);
    let button = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
    let is_open = || a.ui.global::<InstanceState>().get_menu_open();
    for (point, open) in [
        (button, true),
        ((button.0 - 30.0, button.1), false),
        (button, true),
    ] {
        comun::click_at(&a.ui, point);
        i_slint_backend_testing::testing_backend::mock_elapsed_time(120);
        assert_eq!(is_open(), open, "after the click at {point:?}");
    }
}

/// «Close Shard?» closes an open dropdown, which would be on top of it, and has the keyboard until it
/// is cancelled. Then the dialog under it has it, with what was typed.
fn the_close_question_closes_an_open_dropdown() {
    let a = app(Route::Servers);
    a.servers.open_dialog(None);
    settle();
    comun::type_text(&a.ui, "Casa");
    click(&by_id(&a.ui, "select")[0]);
    let menu = || a.ui.global::<SelectMenu>().get_open();
    assert!(menu());
    a.ui.set_close_dialog_open(true);
    settle();
    assert!(!menu(), "the dropdown is on top of the question");
    teclado::esc(&a.ui);
    assert!(!a.ui.get_close_dialog_open() && a.servers.dialog_open());
    assert_eq!(a.ui.global::<ServersState>().get_dialog_address(), "Casa");
    teclado::esc(&a.ui);
    assert!(!a.servers.dialog_open(), "Esc no longer closes the dialog");
}

/// Tab does not leave an open dropdown for what is behind it: the menu keeps the keyboard or closes.
fn tab_does_not_go_behind_an_open_dropdown() {
    let mut wrong = Vec::new();
    for (way, press) in [
        ("Tab", teclado::tab::<MainWindow> as fn(&MainWindow)),
        ("Shift+Tab", teclado::shift_tab::<MainWindow>),
    ] {
        for in_dialog in [true, false] {
            let a = app(if in_dialog {
                Route::Servers
            } else {
                Route::Content
            });
            if in_dialog {
                a.servers.open_dialog(None);
                settle();
                tab_hasta(&a.ui, 10, |f| f.id == "select").expect("the instance of the server");
            } else {
                a.ctl.refresh();
                settle();
                tab_hasta(&a.ui, 40, |f| f.etiqueta == "Loader").expect("a filter of Explore");
            }
            teclado::enter(&a.ui);
            let is_open = || a.ui.global::<SelectMenu>().get_open();
            assert!(is_open());
            assert_eq!(teclado::focused(&a.ui).unwrap().id, "select-menu");
            press(&a.ui);
            let focus = teclado::focused(&a.ui);
            if is_open() && focus.as_ref().is_none_or(|f| f.id != "select-menu") {
                let at = focus.map(|f| f.to_string());
                wrong.push(format!(
                    "{way} (dialog: {in_dialog}): the menu is open and the keyboard is at {at:?}"
                ));
            }
            teclado::esc(&a.ui);
            if is_open() {
                wrong.push(format!(
                    "{way} (dialog: {in_dialog}): Esc no longer closes the menu"
                ));
            } else if in_dialog && a.servers.dialog_open() {
                teclado::esc(&a.ui);
                assert!(!a.servers.dialog_open(), "{way}: Esc closes the dialog");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The list of «Cambiar instancia» does not stay on top of «Close Shard?», nor takes the first click
/// on its buttons.
fn the_close_question_closes_the_list_of_instances_of_home() {
    let a = app(Route::Home);
    click(&by_id(&a.ui, "hero-picker-btn")[0]);
    let listed = || by_id(&a.ui, "picker-item").len();
    assert_eq!(listed(), 5);
    a.ui.set_close_dialog_open(true);
    settle();
    let left = listed();
    let cancel = comun::edges(&comun::boton_del_dialogo(&a.ui, "Cancelar"));
    let point = ((cancel[0] + cancel[2]) / 2.0, (cancel[1] + cancel[3]) / 2.0);
    comun::click_at(&a.ui, point);
    settle();
    let open = a.ui.get_close_dialog_open();
    assert!(
        left == 0 && !open,
        "{left} instances listed on top of the question; still open after «Cancelar»: {open}"
    );
}

/// The second click of a double click does not press what a page or a dialog leaves under the
/// pointer when it changes or closes.
fn a_double_click_does_not_press_what_the_next_page_has_there() {
    use shard_ui::fixtures::inst_content;
    use shard_ui::inst_content::InstContent;

    const ID: &str = "survival-amigos";
    let small = |route| {
        let a = app(route);
        a.ui.window()
            .set_size(slint::LogicalSize::new(1280.0, 720.0));
        settle();
        a
    };
    let double = |a: &App, point: (f32, f32), core: &dyn Fn()| {
        comun::click_at(&a.ui, point);
        core();
        i_slint_backend_testing::testing_backend::mock_elapsed_time(160);
        comun::click_at(&a.ui, point);
        settle();
    };
    let mut wrong: Vec<String> = Vec::new();

    // «Añadir» of the contents of an instance, over «Instalar» of a result. The results come at
    // once: Explore has just shown them.
    let a = small(Route::Instances);
    let inst = InstContent::new(&a.ui, &a.detail, Box::new(a.rec.clone()));
    let explore = || {
        inst.go_browse(ID, "mod");
        let s = a.content.search_state();
        let page = fixtures::search_page(&s.filters, 0, shard_ui::content::PAGE);
        a.content.page(s.generation(), Ok(page));
    };
    let contents = || {
        a.detail.open(ID, Some(InstanceTab::Content));
        a.detail
            .loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
        inst_content::deliver(&inst, ID);
    };
    explore();
    settle();
    let results: Vec<_> = by_id(&a.ui, "card-play").iter().map(comun::edges).collect();
    let back = comun::edges(&by_id(&a.ui, "back-to-instance")[0]);
    contents();
    settle();
    let back = comun::shared_point(back, comun::edges(&by_id(&a.ui, "back")[0]))
        .expect("the arrow of Explore over the one of the instance");
    let add = comun::edges(&by_id(&a.ui, "content-add-play")[0]);
    let point = results
        .iter()
        .find_map(|r| comun::shared_point(add, *r))
        .expect("«Añadir» over «Instalar» of a result");
    a.rec.take();
    double(&a, point, &explore);
    assert_eq!(a.ui.get_route(), Route::Content);
    let asked = a.rec.take();
    if let Some(install) = asked.iter().find(|r| r.starts_with("install ")) {
        wrong.push(format!("«Añadir»: {install}"));
    }

    // The arrow of Explore, over the one of the instance.
    double(&a, back, &contents);
    if a.detail.id().as_deref() != Some(ID) {
        wrong.push("the arrow of Explore: goes back twice".into());
    }

    // «Cerrar» of the trash, over the card of an instance.
    let a = small(Route::Instances);
    let one = fixtures::sample_instances().remove(0);
    a.ctl.set_instances(
        (0..12)
            .map(|i| {
                let mut r = one.clone();
                r.id = format!("i{i}");
                r
            })
            .collect(),
    );
    settle();
    let cards: Vec<_> = by_id(&a.ui, "card").iter().map(comun::edges).collect();
    a.trash.open();
    a.trash
        .listed(Ok(fixtures::trash::sample_trash()[..1].to_vec()));
    settle();
    let close = comun::edges(&comun::boton_del_dialogo(&a.ui, "Cerrar"));
    let point = cards
        .iter()
        .find_map(|c| comun::shared_point(close, *c))
        .expect("«Cerrar» over a card");
    double(&a, point, &|| {});
    assert!(!a.trash.is_open());
    if let Some(id) = a.detail.id() {
        wrong.push(format!("«Cerrar» of the trash: opens {id}"));
    }

    // «Ver todos» of the servers of Inicio, over the «⋮» of a server.
    let five = |a: &App| {
        let one = fixtures::sample_servers().remove(0);
        let list = (0..5).map(|i| {
            let mut s = one.clone();
            s.id = format!("s{i}");
            s
        });
        a.ctl.set_servers(list.collect());
        settle();
    };
    let a = small(Route::Servers);
    five(&a);
    let dots: Vec<_> = by_id(&a.ui, "server-more")
        .iter()
        .map(comun::edges)
        .collect();
    let a = small(Route::Home);
    five(&a);
    let all = comun::all_by_label(&a.ui, "Ver todos")
        .iter()
        .map(comun::edges)
        .find_map(|b| dots.iter().find_map(|d| comun::shared_point(b, *d)))
        .expect("«Ver todos» over the «⋮» of a server");
    double(&a, all, &|| {});
    assert_eq!(a.ui.get_route(), Route::Servers);
    if !a.ui.global::<ServersState>().get_menu().is_empty() {
        wrong.push("«Ver todos» of the servers: opens the menu of one".into());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The plan of the Doctor gets the keyboard back from «Close Shard?», and does not take it when it
/// arrives under the question.
fn the_close_question_over_the_plan_of_the_doctor() {
    use shard_ui::doctor::{Plan, PlanAction};
    for arrives_under in [false, true] {
        let a = app(Route::Instances);
        a.doctor.open("survival-amigos");
        a.doctor.report(1, Ok(fixtures::sample_report()));
        settle();
        click(&by_id(&a.ui, "auto-fix")[0]);
        let ask = || {
            a.ui.set_close_dialog_open(true);
            settle();
        };
        if arrives_under {
            ask();
        }
        let action = PlanAction {
            title: "Falta fabric-api".into(),
            description: "Instalar".into(),
            error: None,
            result: None,
        };
        let plan = Plan {
            actions: vec![action],
            ..Default::default()
        };
        a.doctor.planned(2, Ok(plan));
        settle();
        let st = a.ui.global::<DoctorState>();
        assert_eq!(st.get_auto_stage(), 2);
        if !arrives_under {
            ask();
        }
        teclado::esc(&a.ui);
        assert!(
            !a.ui.get_close_dialog_open() && st.get_open(),
            "Esc is of the question (the plan arrives under it: {arrives_under})"
        );
        teclado::esc(&a.ui);
        assert!(
            !st.get_open(),
            "Esc no longer closes the plan (it arrives under the question: {arrives_under})"
        );
    }
}

/// The padding of the field of the JVM arguments takes the click, like in the other fields.
fn a_click_on_the_edge_of_the_jvm_arguments_puts_the_cursor_in_them() {
    let a = app(Route::Instances);
    let settings =
        shard_ui::inst_settings::InstSettings::new(&a.ui, &a.detail, Box::new(a.rec.clone()));
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    settings.globals_loaded(fixtures::logs::sample_globals());
    settle();
    tab_hasta(&a.ui, 40, |f| f.id == "jvm-field").expect("it is on screen");
    teclado::shift_tab(&a.ui);
    let field = by_id(&a.ui, "jvm-field").remove(0);
    let b = comun::edges(&field);
    let before = field.accessible_value().unwrap();
    comun::click_at(&a.ui, (b[0] + 6.0, (b[1] + b[3]) / 2.0));
    settle();
    comun::type_text(&a.ui, "z");
    assert_ne!(before, field.accessible_value().unwrap(), "typing is lost");
}

/// The instance that has just been played goes first in the list. The focus goes with it: another
/// Enter on Play opens the same game, not the one that is now in that place.
fn the_focus_follows_the_instance_that_was_played() {
    let mut wrong = vec![];
    // `away`: the window of the game has the keyboard meanwhile.
    for (route, cell, away) in [
        (Route::Instances, "card", false),
        (Route::Instances, "card", true),
        (Route::Instances, "row", true),
        (Route::Home, "recent", false),
        (Route::Home, "recent", true),
    ] {
        let a = app(route);
        let ui = &a.ui;
        if cell == "row" {
            tab_hasta(ui, 80, |f| f.id == "view-toggle").unwrap();
            teclado::derecha(ui, &[]);
        }
        tab_hasta(ui, 80, |f| f.id == cell).unwrap_or_else(|| panic!("Tab reaches {cell}"));
        teclado::pulsar(ui, &[], slint::platform::Key::End);
        teclado::pulsar(ui, &[], slint::platform::Key::Home);
        teclado::abajo(ui, &[]);
        if cell == "card" {
            teclado::arriba(ui, &[]);
            teclado::derecha(ui, &[]);
        }
        teclado::tab(ui);
        assert_eq!(nombre_foco(ui), "Jugar", "{cell}");
        a.rec.take();
        teclado::enter(ui);
        let played = a.rec.take();
        assert_eq!(played.len(), 1, "{cell}: {played:?}");
        let id = played[0].strip_prefix("play ").unwrap().to_owned();

        // The game opens and closes, and the list is read again.
        let active = |v| {
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(v));
            settle();
        };
        if away {
            active(false);
        }
        a.ctl.set_phase(&id, Phase::Running);
        settle();
        a.ctl.set_phase(&id, Phase::Idle);
        let mut list = fixtures::sample_instances();
        let game = list.iter_mut().find(|r| r.id == id).unwrap();
        game.last_played = Some(fixtures::NOW);
        a.ctl.set_instances(list.clone());
        settle();
        if away {
            active(true);
        }
        assert_eq!(anillos(ui), 1, "{cell}: the ring is seen");

        teclado::enter(ui);
        let again = a.rec.take();
        if again != played {
            wrong.push(format!("{cell}: {played:?}, and then {again:?}"));
        }

        // Without that instance, Enter does not act on the one that takes its place.
        list.retain(|r| r.id != id);
        a.ctl.set_instances(list);
        settle();
        teclado::enter(ui);
        let gone = a.rec.take();
        if !gone.is_empty() {
            wrong.push(format!("{cell}: {id} is gone, and Enter does {gone:?}"));
        }
    }
    assert!(wrong.is_empty(), "Enter opens another game: {wrong:#?}");
}

/// Closing a dialog gives the focus back to the button that opened it, like the dropdowns: the
/// next Tab goes on from there and not from the rail.
fn closing_a_dialog_of_a_row_gives_the_focus_back() {
    use shard_ui::{BackupsState, InstContentState, WorldsState};
    let id = "survival-amigos";
    let a = app(Route::Instances);
    a.ctl.set_servers(fixtures::sample_servers());
    a.ctl.set_statuses(fixtures::sample_statuses_all());
    let ui = &a.ui;
    let mods = shard_ui::inst_content::InstContent::new(ui, &a.detail, Box::new(a.rec.clone()));
    let worlds = shard_ui::worlds::Worlds::new(
        ui,
        &a.detail,
        Box::new(a.rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    let backups = shard_ui::backups::Backups::new(ui, a.detail.clone(), Box::new(a.rec.clone()));
    let focus = || {
        WindowInner::from_pub(ui.window())
            .focus_item
            .borrow()
            .upgrade()
            .filter(|_| teclado::focused(ui).is_some())
    };
    let mut lost = vec![];
    // The second button with that name, or the first if there is only one.
    let mut check = |button: &str, times: usize, open: &dyn Fn() -> bool| {
        teclado::quitar_foco(ui);
        for _ in 0..times {
            tab_hasta(ui, 160, |f| f.id == button)
                .unwrap_or_else(|| panic!("Tab reaches {button}"));
        }
        let before = focus();
        assert!(before.is_some());
        teclado::enter(ui);
        assert!(open(), "Enter opens the dialog of {button}");
        teclado::esc(ui);
        assert!(!open(), "Esc closes the dialog of {button}");
        if focus() != before {
            teclado::tab(ui);
            lost.push(format!(
                "{button}: the next Tab goes to «{}»",
                nombre_foco(ui)
            ));
        }
    };

    a.detail.open(id, Some(InstanceTab::Content));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    fixtures::inst_content::deliver(&mods, id);
    settle();
    check("content-remove", 2, &|| {
        !ui.global::<InstContentState>().get_remove_key().is_empty()
    });
    a.detail.select_tab(InstanceTab::Worlds);
    worlds.listed(id, Ok(fixtures::worlds::sample_worlds()));
    settle();
    check("delete-world", 1, &|| {
        ui.global::<WorldsState>().get_delete_open()
    });
    a.detail.select_tab(InstanceTab::Backups);
    backups.listed(id, Ok(fixtures::backups::sample_backups()));
    settle();
    check("dots", 2, &|| ui.global::<BackupsState>().get_menu_open());
    a.detail.close();
    ui.set_route(Route::Servers);
    ui.invoke_route_changed(Route::Servers);
    settle();
    check("server-more", 2, &|| {
        !ui.global::<ServersState>().get_menu().is_empty()
    });
    assert!(lost.is_empty(), "the place is lost: {lost:#?}");
}

/// The button that opened a layer does not take the keyboard while another one has it.
fn a_button_waits_for_the_last_layer_to_take_the_focus_back() {
    use shard_ui::{InstContentState, WorldsState};
    let id = "survival-amigos";
    let a = app(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    let ui = &a.ui;
    let here = || teclado::focused(ui).map(|f| f.id).unwrap_or_default();

    // Menu › Edit: the button waits for the dialog. The card opens the same menu.
    tab_hasta(ui, 60, |f| f.id == "server-more").unwrap();
    teclado::enter(ui);
    tab_hasta(ui, 5, |f| f.id == "menu-edit").unwrap();
    teclado::enter(ui);
    assert!(a.servers.dialog_open());
    assert_ne!(here(), "server-more", "behind the dialog");
    teclado::esc(ui);
    assert!(!a.servers.dialog_open());
    assert_eq!(here(), "server-more");
    tab_hasta(ui, 60, |f| f.id == "server").unwrap();
    teclado::enter(ui);
    teclado::esc(ui);
    assert_eq!(here(), "server");
    // With the mouse there was no focus to give back.
    teclado::quitar_foco(ui);
    click(&by_id(ui, "server-more")[0]);
    teclado::esc(ui);
    assert_eq!(anillos(ui), 0);

    // A file that arrives moves the rows behind the question.
    ui.set_route(Route::Instances);
    ui.invoke_route_changed(Route::Instances);
    let mods = shard_ui::inst_content::InstContent::new(ui, &a.detail, Box::new(a.rec.clone()));
    a.detail.open(id, Some(InstanceTab::Content));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    fixtures::inst_content::deliver(&mods, id);
    settle();
    let asked = || !ui.global::<InstContentState>().get_remove_key().is_empty();
    tab_hasta(ui, 160, |f| f.id == "content-remove").unwrap();
    teclado::enter(ui);
    assert!(asked());
    let mut list = fixtures::inst_content::sample_content();
    list.remove(0);
    mods.listed(id, Ok(list));
    settle();
    assert_ne!(here(), "content-remove", "behind the question");
    teclado::esc(ui);
    assert!(!asked());

    // The world goes away with «Close Shard?» on top: the keyboard is of that question.
    let worlds = shard_ui::worlds::Worlds::new(
        ui,
        &a.detail,
        Box::new(a.rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    a.detail.select_tab(InstanceTab::Worlds);
    let mut list = fixtures::worlds::sample_worlds();
    worlds.listed(id, Ok(list.clone()));
    settle();
    tab_hasta(ui, 160, |f| f.id == "delete-world").unwrap();
    teclado::enter(ui);
    let asked = || ui.global::<WorldsState>().get_delete_open();
    assert!(asked());
    ui.set_close_dialog_open(true);
    settle();
    list.remove(0);
    worlds.listed(id, Ok(list));
    settle();
    assert!(!asked() && ui.get_close_dialog_open());
    teclado::esc(ui);
    assert!(!ui.get_close_dialog_open(), "Esc no longer closes it");
}

/// Also when what is removed is the last of its list, or the only one: its button goes away.
fn removing_the_last_row_does_not_send_the_keyboard_to_the_rail() {
    use shard_ui::BackupsState;
    let id = "survival-amigos";
    let mut lost = vec![];
    // Tab reaches the last button with that name and `keys` removes its row.
    let remove = |a: &App, button: &str, times: usize, keys: &[&str]| {
        teclado::quitar_foco(&a.ui);
        for _ in 0..times {
            tab_hasta(&a.ui, 160, |f| f.id == button).unwrap();
        }
        teclado::enter(&a.ui);
        a.rec.take();
        for key in keys {
            tab_hasta(&a.ui, 5, |f| f.etiqueta == *key && f.id != button).unwrap();
            teclado::enter(&a.ui);
        }
        a.rec.take().join(" ")
    };
    let mut check = |a: &App, what: &str, left: usize| {
        settle();
        let here = teclado::focused(&a.ui).is_some();
        teclado::tab(&a.ui);
        let next = nombre_foco(&a.ui);
        if !here || ["Instancias", "Servidores"].contains(&next.as_str()) {
            lost.push(format!(
                "{what}, {left} left: the next Tab goes to «{next}»"
            ));
        }
    };

    let a = app(Route::Instances);
    let mods = shard_ui::inst_content::InstContent::new(&a.ui, &a.detail, Box::new(a.rec.clone()));
    let backups = shard_ui::backups::Backups::new(&a.ui, a.detail.clone(), Box::new(a.rec.clone()));
    a.detail.open(id, Some(InstanceTab::Content));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    let mut list = fixtures::inst_content::sample_content();
    list.truncate(2);
    for left in [1, 0] {
        mods.listed(id, Ok(list.clone()));
        settle();
        let asked = remove(&a, "content-remove", left + 1, &["Quitar"]);
        // The page sorts them by name.
        let gone = list.iter().position(|c| asked.contains(&c.file)).unwrap();
        let name = list.remove(gone).name().to_string();
        mods.removed(id, &name, Ok(()));
        mods.listed(id, Ok(list.clone()));
        check(&a, "mod", left);
    }

    a.detail.select_tab(InstanceTab::Backups);
    let mut list = fixtures::backups::sample_backups();
    list.truncate(2);
    for left in [1, 0] {
        backups.listed(id, Ok(list.clone()));
        settle();
        let asked = remove(&a, "dots", left + 1, &["Eliminar", "Eliminar"]);
        let gone = list.pop().unwrap();
        assert_eq!(asked, format!("backup-delete {id} {}", gone.id));
        assert!(!a.ui.global::<BackupsState>().get_delete_open());
        backups.deleted(id, Ok(()));
        backups.listed(id, Ok(list.clone()));
        check(&a, "backup", left);
    }

    let a = app(Route::Servers);
    let mut list = fixtures::sample_servers();
    list.truncate(2);
    for left in [1, 0] {
        a.ctl.set_servers(list.clone());
        settle();
        let asked = remove(&a, "server-more", left + 1, &["Quitar", "Quitar"]);
        let gone = list.pop().unwrap();
        assert!(asked.contains(&format!("remove-server {}", gone.id)));
        a.ctl.set_servers(list.clone());
        check(&a, "server", left);
    }
    assert!(lost.is_empty(), "the place is lost: {lost:#?}");
}

/// The second click of a double click on a button that closes a dialog does not press what was under
/// it: another instance opened, or a backup was pinned or not without knowing it.
fn a_double_click_on_a_dialog_does_not_press_what_is_under_it() {
    use shard_ui::BackupsState;
    let id = "survival-amigos";
    let mut wrong = vec![];
    let mut check = |a: &App, dialog: &str, across: f32| {
        let button = comun::boton_del_dialogo(&a.ui, "Cancelar");
        let b = comun::edges(&button);
        let point = (b[0] + (b[2] - b[0]) * across, (b[1] + b[3]) / 2.0);
        comun::click_at(&a.ui, point);
        i_slint_backend_testing::testing_backend::mock_elapsed_time(160);
        assert!(
            by_id(&a.ui, "dialog").is_empty(),
            "{dialog}: one click closes it"
        );
        a.rec.take();
        comun::click_at(&a.ui, point);
        settle();
        let second = a.rec.take();
        let menu = a.ui.global::<BackupsState>().get_menu_open();
        if !second.is_empty() || menu {
            wrong.push(format!("{dialog}: {second:?}, menu {menu}"));
        }
    };
    let small = || {
        let a = app(Route::Instances);
        a.ui.window()
            .set_size(slint::LogicalSize::new(960.0, 600.0));
        // Enough to fill the grid.
        let mut list = fixtures::sample_instances();
        for i in 0..9 {
            let mut more = list[0].clone();
            more.id = format!("more-{i}");
            list.push(more);
        }
        a.ctl.set_instances(list);
        settle();
        a
    };

    let a = small();
    click(&comun::by_label(&a.ui, "Nueva instancia"));
    check(&a, "New instance", 0.5);
    let a = small();
    a.ui.set_close_dialog_open(true);
    settle();
    check(&a, "Close Shard?", 0.5);

    for (dialog, across) in [
        ("create-play", 0.5),
        ("restore", 0.5),
        ("Eliminar", 0.5),
        ("Cambiar etiqueta", 0.12),
    ] {
        let a = small();
        let backups =
            shard_ui::backups::Backups::new(&a.ui, a.detail.clone(), Box::new(a.rec.clone()));
        a.detail.open(id, Some(InstanceTab::Backups));
        a.detail
            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
        backups.listed(id, Ok(fixtures::backups::sample_backups()));
        settle();
        match by_id(&a.ui, dialog).first() {
            Some(opens) => click(opens),
            None => {
                click(&by_id(&a.ui, "dots")[1]);
                click(&comun::all_by_label(&a.ui, dialog).pop().unwrap());
            }
        }
        check(&a, dialog, across);
    }
    assert!(wrong.is_empty(), "the second click: {wrong:#?}");
}

/// Two lists that fail for different reasons: neither error is kept quiet.
fn change_version_shows_two_different_errors() {
    let id = "survival-amigos";
    let a = app(Route::Instances);
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    a.change
        .open(Current::from_detail(&a.detail.detail().unwrap()));
    let failure = |key: &str| Failure {
        kind: "network".into(),
        cause: None,
        message: shard_ui::i18n::text("es", key),
        detail: key.into(),
    };
    let (versions, loader) = (failure("errNetConnect"), failure("errNetTlsCert"));
    a.change.versions_loaded(false, Err(versions.clone()));
    a.change
        .loader_versions_loaded("fabric", "1.21.4", Err(loader.clone()));
    settle();
    assert!(!comun::all_by_label(&a.ui, &versions.message).is_empty());
    assert!(
        !comun::all_by_label(&a.ui, &loader.message).is_empty(),
        "nothing says why there are no Fabric versions"
    );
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
    rail_y_pestanas();
    sin_paradas_invisibles();
    servidores_con_lista();
    ajustes_cargados();
    deslizador_con_anillo();
    indice_de_ajustes();
    instalar_java_con_teclado();
    instancias_orden();
    inicio_orden();
    fallo_en_el_inicio();
    registros_sin_paradas_invisibles();
    acciones_de_avisos_skins_registros_y_aspecto();
    avisos_con_teclado();
    copiar_el_comando_con_teclado();
    aspecto_con_teclado();
    lapiz_de_la_imagen_con_teclado();
    amigos_con_teclado();
    cerrar_shard();
    ajustes_interruptor();
    deshabilitado_con_foco();
    desplegable_con_teclado();
    the_highlighted_option_is_said();
    the_state_of_each_control_is_said();
    menu_con_flechas();
    foco_tras_cerrar_dialogo();
    esc_cierra_dialogos_y_menus();
    confirmaciones_encima_de_otra_capa();
    crear_instancia_foco_dentro();
    crear_instancia_con_teclado();
    version_list_with_keyboard();
    searched_version_with_keyboard();
    snapshots_switch_with_keyboard();
    backup_before_change_with_keyboard();
    server_menu_with_keyboard();
    server_import_menu_with_keyboard();
    screenshots_with_keyboard();
    typed_name_replaces_the_suggested_one();
    ajustes_de_instancia_con_teclado();
    intro_confirma();
    tarjetas_y_filas();
    papelera_conserva_el_foco();
    cuentas_con_teclado();
    contenido_bedrock_con_teclado();
    esc_closes_the_dialog_after_a_menu_with_the_mouse();
    tab_stays_in_the_dialog_after_a_menu_with_the_mouse();
    the_menu_with_a_long_loader_version_is_inside_the_window();
    menu_arrows_with_a_newer_loader();
    the_close_question_is_above_the_curseforge_key();
    the_question_to_remove_the_curseforge_key_covers_the_window();
    propiedades::todas();
    a_double_click_does_not_close_what_it_opens();
    quick_clicks_open_close_and_open_a_menu();
    the_close_question_closes_an_open_dropdown();
    tab_does_not_go_behind_an_open_dropdown();
    the_close_question_closes_the_list_of_instances_of_home();
    a_double_click_does_not_press_what_the_next_page_has_there();
    the_close_question_over_the_plan_of_the_doctor();
    a_click_on_the_edge_of_the_jvm_arguments_puts_the_cursor_in_them();
    the_focus_follows_the_instance_that_was_played();
    closing_a_dialog_of_a_row_gives_the_focus_back();
    a_button_waits_for_the_last_layer_to_take_the_focus_back();
    removing_the_last_row_does_not_send_the_keyboard_to_the_rail();
    a_double_click_on_a_dialog_does_not_press_what_is_under_it();
    change_version_shows_two_different_errors();
}
