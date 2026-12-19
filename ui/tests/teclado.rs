//! Teclado: por dónde pasa Tab en cada pantalla, leyendo el foco real
//! (`comun::teclado`). Reciben foco los campos de texto, los deslizadores y
//! los botones, casillas, interruptores, segmentados y desplegables (con su
//! anillo); se comprueba el orden y que Tab no se pierde en paradas
//! invisibles. Cada pantalla se recorre con sus datos cargados.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
#[path = "teclado/propiedades.rs"]
mod propiedades;

use std::rc::Rc;

use comun::teclado::{self, Foco, assert_orden_tab, assert_tab_sin_paradas_invisibles, settle};
use comun::{by_id, click_y_settle as click};
use i_slint_backend_testing::ElementHandle;
use i_slint_core::items::FocusScope;
use i_slint_core::window::WindowInner;
use shard_ui::accounts::Accounts;
use shard_ui::change_version::{ChangeVersion, Current};
use shard_ui::console::Console;
use shard_ui::content::Content;
use shard_ui::controller::Controller;
use shard_ui::create_instance::CreateInstance;
use shard_ui::curseforge::Keys;
use shard_ui::doctor::Doctor;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::trash::Trash;
use shard_ui::{
    AccountsState, ChangeVersionState, ContentState, CreateInstanceState, CurseforgeKey,
    DoctorState, InstanceState, InstanceTab, MainWindow, Notices, Route, SelectMenu, ServersState,
    SkinsState, TrashState,
};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    servers: Rc<Servers>,
    settings: Rc<Settings>,
    detail: Rc<InstanceDetail>,
    _console: Rc<Console>,
    create: Rc<CreateInstance>,
    trash: Rc<Trash>,
    change: Rc<ChangeVersion>,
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
    let servers = Servers::new(&ui, ctl.clone(), acc, Box::new(rec.clone()));
    let keys = Keys::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    // Como en main.rs: Servidores y Contenido siguen al controlador.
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
    let doctor = Doctor::new(&ui, ctl.clone(), Box::new(rec.clone()));
    ui.set_route(route);
    ui.invoke_route_changed(route);
    ui.show().unwrap();
    settle();
    rec.take();
    App {
        ui,
        ctl,
        servers,
        settings,
        detail,
        _console: console,
        create,
        trash,
        change,
        doctor,
        keys,
        content,
        rec,
    }
}

/// Una parada por grupo. Las flechas cambian la vista y llevan el anillo
/// al elemento que queda seleccionado.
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
    mover(Key::DownArrow, "Contenido");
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
    assert_eq!(ui.global::<shard_ui::InstContentState>().get_filter(), 3);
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
    mover(Key::LeftArrow, "Cada 12 h");
    assert_eq!(ui.global::<shard_ui::BackupsState>().get_interval(), 12);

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

/// Al arrancar nada tiene el foco; Tab no pasa por nada invisible ni mudo.
fn sin_paradas_invisibles() {
    let a = app(Route::Home);
    assert_eq!(teclado::focused(&a.ui), None, "Inicio: foco al arrancar");
    assert_tab_sin_paradas_invisibles(&a.ui, "Inicio");
}

/// Servidores con la lista y sus estados (botones «más» y menús incluidos).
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

/// Ajustes cargados (como en fase5): Tab pasa por los dos deslizadores y el
/// campo de argumentos JVM, en orden y todos con tamaño y etiqueta.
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
    assert_orden_tab(
        &a.ui,
        &[
            "Ajustes",
            "NadiaK",
            "Minimizar",
            "Maximizar",
            "Cerrar",
            "Idioma",
            "Al cerrar la ventana",
            "Permitir varias partidas",
            "Abrir al iniciar sesión",
            // Aspecto: una parada por grupo (estilo, fondo y acento) y el
            // botón de elegir imagen, que sin imagen no es una opción.
            "Grafito",
            "El del estilo",
            "Elegir imagen…",
            "Del estilo",
            "Modo rendimiento",
            "Memoria por defecto",
            "-XX:+UseG1GC",
            "Volver a buscar",
            "Java 8",
            "Java 17",
            "Java 21",
            "Java 25",
            "Descargas simultáneas",
            // `app()` arranca con clave de CurseForge guardada.
            "Quitar",
            "Cambiar clave",
            "Buscar",
            "Buscar actualizaciones automáticamente",
            "Copiar",
        ],
    );
}

/// Los botones «Java N» de Ajustes son parada de Tab, con anillo, y Intro pide
/// instalar esa versión.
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

/// En Instancias, Tab va de izquierda a derecha por la cabecera y luego por
/// el «Jugar» de cada tarjeta. Shift+Tab vuelve al último.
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
}

/// Registros del detalle: el filtro y nada invisible.
fn registros_sin_paradas_invisibles() {
    let a = app(Route::Instances);
    a.detail.open("survival-amigos", Some(InstanceTab::Logs));
    settle();
    assert_tab_sin_paradas_invisibles(&a.ui, "Registros");
}

/// Los casos mínimos de #171, #174, #176 y #177: con un aviso a la vista, en
/// Skins con cuenta, en Registros y en Ajustes, Tab alcanza todo lo accionable
/// (el cierre del aviso, «Elegir un PNG…», la cuenta, los filtros y las
/// herramientas de los registros y el aspecto).
fn acciones_de_avisos_skins_registros_y_aspecto() {
    // Cada escena dice lo que Tab no alcanza; fallan todas juntas.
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
    tab_hasta(&b.ui, 60, |f| f.id == "chip").expect("Tab llega a la cuenta");
    teclado::enter(&b.ui);
    assert!(b.ui.global::<AccountsState>().get_panel_open());
}

/// Aspecto de Ajustes sin imagen de fondo: el fondo «del estilo» es su única
/// opción (las flechas no hacen nada) y «Elegir imagen…» es otra parada de
/// Tab que abre el selector; las muestras de color se eligen con flechas e
/// Intro, con una sola parada junto a los modos.
fn aspecto_con_teclado() {
    let a = app(Route::Settings);
    cargar_ajustes(&a);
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
        "Color de acento",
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
}

/// Pestaña Amigos solo con teclado: Tab llega a «Preparar para amigos» y a
/// «Más opciones de e4mc», Intro abre el aviso y lo acepta, Espacio abre el
/// menú, ↓ recorre sus entradas y Esc lo cierra; con el link, Intro copia.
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
    assert_eq!(a.rec.take(), ["copy tierra-roja.sa.e4mc.link"]);
}

/// Pulsa Tab hasta que el foco cumpla `pred` (o `max` veces).
fn tab_hasta(ui: &MainWindow, max: usize, pred: impl Fn(&Foco) -> bool) -> Option<Foco> {
    for _ in 0..max {
        teclado::tab(ui);
        if let Some(f) = teclado::focused(ui).filter(|f| pred(f)) {
            return Some(f);
        }
    }
    None
}

fn nombre_foco(ui: &MainWindow) -> String {
    teclado::focused(ui).map(|f| f.nombre()).unwrap_or_default()
}

/// Anillos de foco pintados ahora mismo: 1 si el control enfocado lo
/// muestra (el `FocusRing` solo tiene un hijo, el anillo, mientras se ve).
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

/// «¿Cerrar Shard?»: Tab recorre casilla y botones en orden (Shift+Tab al
/// revés), Espacio marca la casilla e Intro en «Cancelar» cierra.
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

/// Ajustes: Tab llega al interruptor «Permitir varias partidas» y Espacio
/// lo cambia y lo guarda. El anillo sale con Tab, no con un clic.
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

    // Un clic en otro interruptor se lleva el foco, sin anillo: Espacio
    // cambia el pulsado, no el que tenía el foco antes. Tab sigue desde ahí.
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
        "Grafito",
        "El del estilo",
        "Elegir imagen…",
        "Del estilo",
        "Modo rendimiento",
    ] {
        teclado::tab(&a.ui);
        assert_eq!(nombre_foco(&a.ui), esperado);
        assert_eq!(anillos(&a.ui), 1, "anillo tras Tab en {esperado}");
    }
    // A un campo de texto el clic no le quita el foco.
    tab_hasta(&a.ui, 10, |f| f.nombre() == "-XX:+UseG1GC").expect("Tab llega al campo");
    switches[1].mock_single_click(PointerEventButton::Left);
    settle();
    assert_eq!(
        nombre_foco(&a.ui),
        "-XX:+UseG1GC",
        "el campo conserva el foco"
    );
}

/// Un botón deshabilitado que conserva el foco no responde a Intro ni a
/// Espacio (Slint entrega las teclas a un FocusScope deshabilitado).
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

/// Contenido: el desplegable «Loader» se abre con Intro; ↓ e Intro eligen
/// la opción siguiente y el foco vuelve al botón.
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
    // Espacio y Alt+↓ también abren; Esc cierra sin elegir.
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

/// Menú ⋮ del detalle: Tab entra en la primera entrada, ↓/↑ recorren las
/// entradas con anillo (sin salir por arriba) e Intro activa la enfocada.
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
    // (Cada entrada cierra el menú al activarse.)
    teclado::enter(&a.ui);
    assert!(!st.get_menu_open(), "Intro activa la entrada");
}

/// Si el control enfocado desaparece (Intro en «Cancelar» cierra el
/// diálogo), un campo que toma el foco después lo conserva al pulsar un
/// botón: lo que se escribe sigue llegando al campo.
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

/// Abre la capa con `abrir`; Esc la cierra. Antes, un Tab no la cierra ni
/// saca el foco de ella (con el foco fuera, Esc no llegaría), y Tab no
/// alcanza nada de lo que hay detrás del velo. Devuelve el fallo, si lo hay,
/// para ver todos de una vez.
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
        // Cerrar por las malas para seguir con el siguiente.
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
    ui.global::<ServersState>().set_menu("".into());
    ui.global::<ServersState>().set_confirm_id("".into());
    if a.content.sheet_open() {
        ui.global::<shard_ui::ContentState>().invoke_sheet_close();
    }
    settle();
    teclado::quitar_foco(ui);
}

/// Esc cierra cada diálogo, panel y menú, y Tab no se escapa de ellos.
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

    // El inicio de sesión de Microsoft no es descartable: Esc no lo cierra.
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

/// Una confirmación encima de otra capa (panel de cuentas, Papelera): al
/// cerrarla con `cerrar` (Esc o Intro), el foco vuelve a la capa de abajo;
/// Tab sigue dentro de ella y Esc la cierra.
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

/// El foco no se queda en el limbo al cerrar una confirmación anidada.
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
    // Las de borrar (`danger`) no se aceptan con Intro: hay que llegar al
    // botón con Tab. Intro no las cierra y Esc sí.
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

/// En «Nueva instancia» el foco empieza en Nombre y Tab no vuelve al
/// buscador de detrás; al cerrar, el siguiente Tab sí llega a él.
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
    // El diálogo mismo es el principio del ciclo: Tab vuelve a él.
    assert!(
        paradas.contains(&"Nombre".to_owned()) && paradas.contains(&"Nueva instancia".to_owned()),
        "{paradas:?}"
    );
    assert!(
        !paradas.iter().any(|p| p == BUSCADOR),
        "Tab sale del diálogo: {paradas:?}"
    );
    // Shift+Tab recorre el mismo ciclo al revés (también desde el principio
    // al último campo).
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
    // Tras cerrar, Tab recorre la página otra vez (empieza por los botones
    // de la ventana) y llega al buscador.
    assert!(
        tab_hasta(&a.ui, 8, |f| f.nombre() == BUSCADOR).is_some(),
        "tras cerrar, Tab sigue funcionando"
    );

    // Los que ya enfocaban su campo al abrir lo siguen haciendo.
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

/// Intro acepta una confirmación que no es de borrar (Restablecer skin);
/// una tecla repetida (Intro que se quedó pulsado al abrirla) no. En las de
/// borrar (`danger`, p. ej. quitar servidor) Intro no hace nada.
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

/// La pestaña Contenido de una instancia Bedrock con el teclado: Tab llega a todo con su
/// anillo, Espacio importa, Intro abre el menú de mundos (↓ e Intro activan el pack en un
/// mundo) y la confirmación de «Quitar»; Esc cierra los dos.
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

    // Intro en la fila de un pack abre su menú.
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
    entrar(&b.ui, "recent", Key::RightArrow);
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
    instalar_java_con_teclado();
    instancias_orden();
    registros_sin_paradas_invisibles();
    acciones_de_avisos_skins_registros_y_aspecto();
    aspecto_con_teclado();
    amigos_con_teclado();
    cerrar_shard();
    ajustes_interruptor();
    deshabilitado_con_foco();
    desplegable_con_teclado();
    menu_con_flechas();
    foco_tras_cerrar_dialogo();
    esc_cierra_dialogos_y_menus();
    confirmaciones_encima_de_otra_capa();
    crear_instancia_foco_dentro();
    intro_confirma();
    tarjetas_y_filas();
    contenido_bedrock_con_teclado();
    propiedades::todas();
}
