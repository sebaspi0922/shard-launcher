//! Pruebas de interacción de la fase 5 (Ajustes, Doctor, primer arranque):
//! clics y teclado de verdad sobre la UI; lo que se pide fuera de la UI se
//! apunta (`fixtures::Recorder`) y el test entrega los resultados al
//! controlador, como haría el backend. Las aserciones son sobre lo pedido y
//! sobre el estado de la UI, no sobre píxeles.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
use comun::{by_id, by_label, pick_language, teclado};

use std::rc::Rc;

use i_slint_backend_testing::{ElementHandle, ElementRoot};
use shard_ui::accounts::Accounts;
use shard_ui::controller::{Actions, Controller};
use shard_ui::curseforge::KeyActions;
use shard_ui::doctor::Doctor;
use shard_ui::errors::Failure;
use shard_ui::first_run::{ART_SEED, FirstRun, Planned, RoxyPlan, Sources};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::other_launchers::{Launcher, OtherSource};
use shard_ui::prefs::{AccentMode, UiPrefs};
use shard_ui::settings::Settings;
use shard_ui::theme::Style;
use shard_ui::{
    AccountsState, DoctorState, FirstRunState, LoadState, MainWindow, Notices, Route, SettingsState,
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, Model};

/// Notes `diagnose`, to check that Doctor opens from Inicio, and `new_instance`.
struct Act(Recorder);

impl Actions for Act {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {
        self.0.push("new-instance".into());
    }
    fn show_trash(&self) {}
    fn diagnose(&self, id: &str) {
        self.0.0.borrow_mut().push(format!("diagnose-from-ui {id}"));
        shard_ui::doctor::with(|d| d.open(id));
    }
}

/// Clave de CurseForge (hasta que `Recorder` implemente `KeyActions`).
struct Keys(Recorder);

impl KeyActions for Keys {
    fn check(&self) {
        self.0.0.borrow_mut().push("cf-check".into());
    }
    fn set(&self, _: &str) {
        self.0.0.borrow_mut().push("cf-set".into());
    }
    fn clear(&self) {
        self.0.0.borrow_mut().push("cf-clear".into());
    }
}

struct App {
    keys: Rc<shard_ui::curseforge::Keys>,
    ui: MainWindow,
    ctl: Rc<Controller>,
    acc: Rc<Accounts>,
    settings: Rc<Settings>,
    doctor: Rc<Doctor>,
    first_run: Rc<FirstRun>,
    rec: Recorder,
}

fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let rec = Recorder::default();
    let ctl = Controller::new(
        &ui,
        lang,
        Box::new(|| fixtures::NOW),
        Box::new(Act(rec.clone())),
    );
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    let doctor = Doctor::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let first_run = FirstRun::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Some(lang.to_owned()),
    );
    let keys = shard_ui::curseforge::Keys::new(&ui, ctl.clone(), Box::new(Keys(rec.clone())));
    ui.show().unwrap();
    settle();
    rec.take();
    App {
        keys,
        ui,
        ctl,
        acc,
        settings,
        doctor,
        first_run,
        rec,
    }
}

fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(600);
}

fn shown(ui: &MainWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .is_some()
}

fn failure(kind: &str) -> Failure {
    Failure {
        kind: kind.into(),
        cause: None,
        message: "No se pudo".into(),
        detail: "d".into(),
    }
}

/// Right and bottom edges of an element, in logical pixels.
fn corner(e: &ElementHandle) -> (f32, f32) {
    let (p, s) = (e.absolute_position(), e.size());
    (p.x + s.width, p.y + s.height)
}

/// Main button of the step of the wizard.
fn primary(ui: &MainWindow) -> ElementHandle {
    by_id(ui, "filled")
        .into_iter()
        .next()
        .expect("botón principal")
}

fn click(e: &ElementHandle) {
    e.mock_single_click(PointerEventButton::Left);
    settle();
}

fn type_text(ui: &MainWindow, text: &str) {
    for ch in text.chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

/// Entra en Ajustes como lo haría el raíl y entrega los datos de ejemplo.
fn open_settings(a: &App) {
    a.ui.set_route(Route::Settings);
    a.ui.invoke_route_changed(Route::Settings);
    settle();
    let asked = a.rec.take();
    for want in ["settings", "autostart?", "java", "cf-check"] {
        assert!(
            asked.iter().any(|x| x == want),
            "al entrar se pide {want}: {asked:?}"
        );
    }
    a.settings.loaded(
        a.settings.last_load(),
        Ok(fixtures::sample_values(Some("es"))),
    );
    a.settings.java_listed(Ok(fixtures::sample_javas()));
    a.settings.autostart_loaded(false);
    settle();
}

fn scroll(a: &App, y: f32) {
    a.settings.scroll_to(y);
    settle();
}

/// A section in the index of Ajustes.
fn indice(a: &App, section: &str) -> ElementHandle {
    by_id(&a.ui, "index-item")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some(section))
        .unwrap_or_else(|| panic!("{section} is not in the index"))
}

/// Resize as winit sends it: physical size converted with the window's current scale (the
/// test backend would use scale 1).
fn resize_physical(ui: &MainWindow, w: f32, h: f32) {
    let sf = ui.window().scale_factor();
    ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(w / sf, h / sf),
    });
    settle();
}

/// The index of Ajustes: a name per group, and a click takes the page to it. The wheel over it
/// scrolls the page. The narrowest window has no room for it.
fn indice_de_ajustes(a: &App) {
    open_settings(a);
    let ui = &a.ui;
    let near = |a: f32, b: f32| (a - b).abs() < 0.5;
    let title = by_id(ui, "txt-title");
    assert_eq!(title.len(), 1);
    let p = title[0].absolute_position();
    assert!(near(p.x, 108.0) && near(p.y, 48.0), "title at {p:?}");

    let names: Vec<String> = by_id(ui, "index-item")
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect();
    assert_eq!(names.len(), 8);
    let marked = || -> Vec<String> {
        by_id(ui, "index-item")
            .iter()
            .filter(|e| e.accessible_item_selected() == Some(true))
            .map(|e| e.accessible_label().unwrap().to_string())
            .collect()
    };
    for name in &names {
        click(&indice(a, name));
        assert_eq!(marked(), [name.as_str()]);
        let group = by_id(ui, "group")
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some(name.as_str()))
            .unwrap_or_else(|| panic!("there is no group {name}"));
        let top = group.absolute_position().y;
        assert!((44.0..800.0).contains(&top), "{name} starts at {top}");
    }

    // The search finds a version: its strip takes room from the page and its row grows. The mark
    // stays on the picked section, which is still in view, and also when the strip goes.
    for name in &names[5..] {
        click(&indice(a, name));
        a.ctl.update_checking();
        a.ctl.update_checked(Some(fixtures::sample_update()), true);
        settle();
        assert!(by_id(ui, "update-banner")[0].size().height > 1.0);
        assert_eq!(marked(), [name.as_str()], "with the strip");
        ui.global::<Notices>().invoke_update_dismiss();
        settle();
        assert_eq!(marked(), [name.as_str()], "without the strip");
    }
    // Forty Javas push it out of view: the mark says what is in view.
    let javas = fixtures::sample_javas().into_iter().cycle().take(40);
    a.settings.java_listed(Ok(javas.collect()));
    settle();
    assert_eq!(marked(), ["Java"]);

    scroll(a, 0.0);
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(150.0, 300.0),
        delta_x: 0.0,
        delta_y: -200.0,
    });
    settle();
    let y = ui.global::<SettingsState>().get_scroll();
    assert!(near(y, -200.0), "the wheel over the index leaves it at {y}");

    scroll(a, 0.0);
    // 1200 × 750 logical: the index fits and the groups keep their width.
    resize_physical(ui, 960.0, 600.0);
    assert_eq!(by_id(ui, "index-item").len(), 8);
    let panel = &by_id(ui, "panel")[0];
    let (x, w) = (panel.absolute_position().x, panel.size().width);
    assert!(near(w, 720.0) && x + w < 1200.0, "panel at {x}, {w} wide");
    // 960 × 600 logical, the minimum.
    resize_physical(ui, 768.0, 480.0);
    assert!(by_id(ui, "index-item").is_empty());
    assert_eq!(by_id(ui, "txt-title").len(), 1);
    let panel = &by_id(ui, "panel")[0];
    let (x, w) = (panel.absolute_position().x, panel.size().width);
    assert!(near(w, 720.0) && near(x, 92.0), "panel at {x}, {w} wide");
}

/// An accent chosen when it was on offer is still the accent now that it is not: opening Ajustes
/// changes nothing, and its own swatch brings it back after trying another one.
fn acento_guardado(a: &App) {
    let saved = UiPrefs {
        style: Style::Graphite,
        accent: AccentMode::Preset,
        accent_preset: 0xFF9B7BFF,
        ..UiPrefs::default()
    };
    a.ctl.set_prefs(saved.clone());
    open_settings(a);
    scroll(a, 300.0);
    let swatches = || -> Vec<(String, bool)> {
        by_id(&a.ui, "swatch")
            .iter()
            .map(|e| {
                (
                    e.accessible_label().unwrap().to_string(),
                    e.accessible_checked() == Some(true),
                )
            })
            .collect()
    };
    let swatch = |name: &str, chosen| (name.to_owned(), chosen);
    assert_eq!(
        swatches(),
        [
            swatch("Acento ámbar", false),
            swatch("Acento verde", false),
            swatch("Acento guardado", true),
        ]
    );
    assert_eq!(a.ctl.appearance.prefs(), saved);

    click(&by_id(&a.ui, "swatch")[2]);
    assert_eq!(a.ctl.appearance.prefs(), saved, "it was already chosen");
    click(&by_id(&a.ui, "swatch")[1]);
    assert_eq!(a.ctl.appearance.prefs().accent_preset, 0xFF4CC38A);
    assert_eq!(
        swatches(),
        [
            swatch("Acento ámbar", false),
            swatch("Acento verde", true),
            swatch("Acento guardado", false),
        ]
    );
    click(&by_id(&a.ui, "swatch")[2]);
    assert_eq!(a.ctl.appearance.prefs(), saved, "back to the saved one");
}

/// The saved color is within reach also with the accent of the style, in ui.json from before.
fn acento_guardado_sin_usar(a: &App) {
    a.ctl.set_prefs(UiPrefs {
        style: Style::Graphite,
        accent_preset: 0xFF9B7BFF,
        ..UiPrefs::default()
    });
    open_settings(a);
    scroll(a, 300.0);
    assert_eq!(by_id(&a.ui, "swatch").len(), 3);
    assert_eq!(a.ctl.appearance.prefs().accent, AccentMode::Style);
    click(&by_label(&a.ui, "Acento guardado"));
    let p = a.ctl.appearance.prefs();
    assert_eq!(
        (p.accent, p.accent_preset),
        (AccentMode::Preset, 0xFF9B7BFF)
    );
}

/// El último guardado de ajustes apuntado.
/// The card of Graphite shows its own grey, whatever the style in use.
fn the_graphite_card_has_its_own_colour(a: &App) {
    open_settings(a);
    scroll(a, 300.0);
    let seen = ["Paisaje", "Grafito"].map(|style| {
        click(&by_label(&a.ui, style));
        let card = by_id(&a.ui, "option")
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some("Grafito"))
            .expect("the card of Graphite");
        let shot = a.ui.window().take_snapshot().unwrap();
        let (at, size) = (card.absolute_position(), card.size());
        let (x, y) = ((at.x + size.width * 0.7) as usize, (at.y + 25.0) as usize);
        shot.as_slice()[y * shot.width() as usize + x]
    });
    assert_eq!(seen[0], seen[1], "with Paisaje in use and with Grafito");
}

fn last_save(rec: &Recorder) -> String {
    rec.take()
        .into_iter()
        .rfind(|x| x.starts_with("save "))
        .unwrap_or_default()
}

fn ajustes(a: &App) {
    // Reabrir antes de que llegue la primera lectura: su respuesta no vale.
    a.settings.open();
    let first = a.settings.last_load();
    a.settings.open();
    a.rec.take();
    a.settings
        .loaded(first, Ok(fixtures::sample_values(Some("es"))));
    assert_eq!(
        a.ui.global::<SettingsState>().get_state(),
        LoadState::Loading
    );
    open_settings(a);
    let st = a.ui.global::<SettingsState>();
    assert_eq!(st.get_state(), LoadState::Ready);
    assert_eq!(st.get_language(), "es");

    // Idioma: clic en «English» → se guarda y la UI cambia al momento.
    pick_language(&a.ui, "English");
    settle();
    assert!(last_save(&a.rec).contains("language: Some(\"en\")"));
    assert_eq!(a.ctl.lang(), "en");
    // Los nombres de los estilos siguen al idioma.
    assert_eq!(st.get_styles().row_data(3).unwrap().name, "Landscape");
    pick_language(&a.ui, "Español");
    settle();
    assert!(last_save(&a.rec).contains("language: Some(\"es\")"));
    assert_eq!(a.ctl.lang(), "es");

    // Al cerrar: «Segundo plano».
    click(&by_label(&a.ui, "Segundo plano"));
    assert!(last_save(&a.rec).contains("close: Tray"));
    assert_eq!(st.get_close_behavior(), 1);
    // Con el guardado sin confirmar, una lectura vieja no pisa lo editado.
    a.settings.loaded(
        a.settings.last_load(),
        Ok(fixtures::sample_values(Some("es"))),
    );
    assert_eq!(st.get_close_behavior(), 1, "lectura vieja ignorada");
    // Aunque el guardado ya se haya confirmado: la lectura se pidió antes.
    let mut guardado = fixtures::sample_values(Some("es"));
    guardado.close = lcore::settings::CloseBehavior::Tray;
    a.settings.saved(u64::MAX, Ok(guardado));
    a.settings.loaded(
        a.settings.last_load(),
        Ok(fixtures::sample_values(Some("es"))),
    );
    assert_eq!(
        st.get_close_behavior(),
        1,
        "lectura pedida antes del cambio"
    );
    // Reabrir pide otra: la respuesta a la anterior ya no vale.
    let old = a.settings.last_load();
    a.settings.open();
    a.rec.take();
    let mut stale = fixtures::sample_values(Some("es"));
    stale.close = lcore::settings::CloseBehavior::Ask;
    a.settings.loaded(old, Ok(stale.clone()));
    assert_eq!(
        st.get_close_behavior(),
        1,
        "respuesta a una lectura anterior"
    );
    stale.close = lcore::settings::CloseBehavior::Tray;
    a.settings.loaded(a.settings.last_load(), Ok(stale));
    assert_eq!(st.get_close_behavior(), 1);

    // Interruptores: varias partidas y autoarranque.
    let switches = by_id(&a.ui, "switch");
    click(&switches[0]);
    assert!(last_save(&a.rec).contains("multiple: true"));
    click(&switches[1]);
    assert_eq!(a.rec.take(), ["autostart true"]);
    assert!(st.get_autostart());

    // Apariencia: estilo «Paisaje» y acento preset (se guarda ui.json).
    scroll(a, 300.0);
    click(&by_label(&a.ui, "Paisaje"));
    let saved = a.rec.take();
    assert!(
        saved
            .iter()
            .any(|x| x.starts_with("prefs ") && x.contains("\"style\":\"landscape\"")),
        "{saved:?}"
    );
    assert_eq!(a.ctl.appearance.prefs().style, Style::Landscape);
    assert!(st.get_tunable(), "con paisaje se puede desenfocar");
    let swatches = by_id(&a.ui, "swatch");
    assert_eq!(swatches.len(), 2);
    click(&swatches[1]);
    let saved = a.rec.take();
    assert!(
        saved
            .iter()
            .any(|x| x.contains("\"accent\":\"preset\"")
                && x.contains(&format!("{}", 0xFF4CC38Au32))),
        "{saved:?}"
    );
    assert_eq!(st.get_preset(), 1);
    let slider = |label: &str| {
        by_id(&a.ui, "slider")
            .iter()
            .any(|e| e.accessible_label().as_deref() == Some(label))
    };
    assert!(slider("Desenfoque") && slider("Oscurecido"));
    // Back to the default style for the rest (its card: "Shard" also names the brand mark).
    click(&by_id(&a.ui, "option")[0]);
    assert_eq!(a.ctl.appearance.prefs().style, Style::Shard);
    assert!(
        by_id(&a.ui, "swatch").is_empty(),
        "Shard keeps its amber: no accent swatches"
    );
    a.rec.take();

    assert!(
        !slider("Desenfoque") && !slider("Oscurecido"),
        "Shard has no background to blur or darken"
    );
    // «Elegir imagen…» pide el selector.
    click(&by_label(&a.ui, "Elegir imagen…"));
    assert_eq!(a.rec.take(), ["pick-background"]);

    // Juego: memoria con el teclado y argumentos de JVM (con espera).
    scroll(a, 900.0);
    // El deslizador (no el título de la fila, que tiene el mismo nombre).
    let mem = ElementHandle::find_by_accessible_label(&a.ui, "Memoria por defecto")
        .find(|e| e.accessible_id().as_deref() == Some("slider"))
        .expect("deslizador de memoria");
    mem.invoke_accessible_increment_action();
    // Sin esperar no se guarda nada; a los 500 ms, una vez.
    assert!(a.rec.take().iter().all(|x| !x.starts_with("save ")));
    settle();
    let s = last_save(&a.rec);
    assert!(s.contains("memory_mb:"), "{s}");
    assert_ne!(st.get_memory_mb(), 4096, "el valor cambió");
    let field = &by_id(&a.ui, "field")[0];
    field.mock_single_click(PointerEventButton::Left);
    type_text(&a.ui, " -Xss2M");
    settle();
    let s = last_save(&a.rec);
    assert!(
        s.contains("jvm_args: [\"-XX:+UseG1GC\", \"-Xss2M\"]"),
        "{s}"
    );

    // Java: instalar 17 → progreso → instalada (aviso y nueva lista).
    click(&indice(a, "Java"));
    let installs = by_id(&a.ui, "install");
    assert_eq!(installs.len(), 4);
    click(&installs[1]);
    let pedido = a.rec.take();
    let (orden, task) = pedido[0]
        .split_once(" #")
        .expect("install-java lleva la tarea");
    assert_eq!((pedido.len(), orden), (1, "install-java 17"));
    let task: u64 = task.parse().unwrap();
    assert!(st.get_java_installing());
    let progreso = |task_id, done| lcore::events::Event::Progress {
        task_id,
        owner: None,
        stage: "java".into(),
        done,
        total: 40 * 1024 * 1024,
        unit: lcore::events::ProgressUnit::Bytes,
    };
    a.settings.on_event(&progreso(task, 10 * 1024 * 1024));
    assert_eq!(
        st.get_install_description(),
        "Instalando Java 17: 10 MB de 40 MB"
    );
    // La Java que descarga un lanzamiento no es la de esta instalación.
    a.settings.on_event(&progreso(task + 1, 30 * 1024 * 1024));
    assert_eq!(
        st.get_install_description(),
        "Instalando Java 17: 10 MB de 40 MB"
    );
    // Y al revés: una instancia preparándose no enseña la Java de Ajustes.
    let id = "survival-amigos";
    assert!(a.ctl.model.borrow_mut().launches.begin(id));
    a.ctl.on_event(&progreso(task, 10 * 1024 * 1024));
    assert_eq!(
        a.ctl.model.borrow().launches.phase(id),
        shard_ui::instances::Phase::Preparing
    );
    a.ctl.model.borrow_mut().launches.failed(
        id,
        shard_ui::launch::Failure::Launch {
            kind: "io".into(),
            cause: None,
            message: String::new(),
        },
    );
    a.ctl.model.borrow_mut().launches.dismiss(id);
    let mut javas = fixtures::sample_javas();
    javas[1].source = lcore::java::JavaSource::Managed;
    a.settings.java_installed(17, Ok(javas[1].clone()));
    assert!(!st.get_java_installing());
    assert_eq!(a.rec.take(), ["java"], "se vuelve a buscar");
    assert_eq!(a.ui.get_toast_message(), "Java 17 instalada (17.0.13)");
    // Un fallo deja un aviso de error.
    a.settings.java_installed(
        25,
        Err(Failure {
            kind: "network".into(),
            cause: None,
            message: "Sin conexión".into(),
            detail: "x".into(),
        }),
    );
    assert!(a.ui.get_toast_error());

    // Integraciones (diálogo de la clave de F4): quitar pide confirmación.
    a.keys.state(true);
    click(&indice(a, "Integraciones"));
    click(&by_label(&a.ui, "Quitar"));
    assert!(a.rec.take().is_empty(), "sin confirmar no se borra");
    let quitar: Vec<_> = ElementHandle::find_by_accessible_label(&a.ui, "Quitar").collect();
    click(quitar.last().unwrap());
    assert_eq!(a.rec.take(), ["cf-clear"]);
    click(&by_label(&a.ui, "Cambiar clave"));
    assert!(a.ui.global::<shard_ui::CurseforgeKey>().get_dialog_open());
    a.ui.global::<shard_ui::CurseforgeKey>()
        .set_dialog_open(false);
    settle();

    // Copies the data folder and looks for a new version.
    click(&by_label(&a.ui, "Copiar"));
    assert_eq!(a.rec.take(), [format!("copy {}", fixtures::DATA_DIR)]);
    assert_eq!(a.ui.get_toast_message(), "Copiado");
    click(&by_label(&a.ui, "Buscar"));
    assert_eq!(a.rec.take(), ["check-update"]);
    a.ctl.update_checking();
    assert!(st.get_update_checking());
    assert_eq!(st.get_update_description(), "Buscando…");
    a.ctl.update_checked(None, true);
    assert_eq!(st.get_update_description(), "Tienes la última versión");
    // Con la actualización instalada («Listo») «Buscar» no consulta ni cambia el estado.
    a.ctl.update_installed(Ok("/x/Shard.AppImage".into()));
    let listo = st.get_update_description();
    assert!(!a.ctl.update_checking());
    assert!(!st.get_update_checking());
    assert_eq!(st.get_update_description(), listo);
    a.ctl.update_checked(None, true);
    assert_eq!(st.get_update_description(), listo);

    // Canal de actualizaciones: Estable por defecto; Beta se guarda y se puede volver.
    assert_eq!(st.get_update_channel(), 0);
    click(&by_label(&a.ui, "Beta"));
    assert!(last_save(&a.rec).contains("update_channel: Beta"));
    assert_eq!(st.get_update_channel(), 1);
    click(&by_label(&a.ui, "Estable"));
    assert!(last_save(&a.rec).contains("update_channel: Stable"));
    assert_eq!(st.get_update_channel(), 0);

    // Un guardado fallido avisa.
    a.settings.saved(
        99,
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "x".into(),
            detail: "x".into(),
        }),
    );
    a.settings.flush();
    let seq_err = Failure {
        kind: "io".into(),
        cause: None,
        message: "x".into(),
        detail: "disco".into(),
    };
    a.rec.take();
    // El último `seq` es el del `flush`: su error sí avisa.
    a.settings.saved(u64::MAX, Err(seq_err.clone()));
    assert!(
        a.ui.get_toast_message() != "No se pudieron guardar los ajustes",
        "un resultado viejo no avisa"
    );

    // Al salir de Ajustes se guarda lo pendiente.
    a.ui.set_route(Route::Home);
    a.ui.invoke_route_changed(Route::Home);
    settle();
}

fn doctor(a: &App) {
    // Desde «Diagnosticar» (Actions::diagnose) se abre con el nombre.
    a.ui.global::<shard_ui::HomeState>()
        .invoke_diagnose("survival-amigos".into());
    settle();
    let st = a.ui.global::<DoctorState>();
    assert!(st.get_open());
    assert_eq!(st.get_instance_name(), "Survival con amigos");
    assert_eq!(st.get_state(), LoadState::Loading);
    let asked = a.rec.take();
    assert_eq!(
        asked,
        [
            "diagnose-from-ui survival-amigos",
            "diagnose survival-amigos 1"
        ]
    );
    // Un informe viejo no pisa al actual.
    a.doctor.report(0, Ok(Default::default()));
    assert_eq!(st.get_state(), LoadState::Loading);
    a.doctor.report(1, Ok(fixtures::sample_report()));
    settle();
    assert_eq!(st.get_state(), LoadState::Ready);
    assert_eq!(
        (st.get_critical(), st.get_warnings(), st.get_notes()),
        (1, 1, 1)
    );
    assert_eq!(st.get_diagnoses().row_count(), 3);
    assert_eq!(by_id(&a.ui, "diag").len(), 3);
    assert_eq!(status(a), "2 problemas y 1 nota");
    assert_eq!(
        by_id(&a.ui, "possible-cause").len(),
        1,
        "the 64 % warning, not the 40 % note"
    );
    let details = by_id(&a.ui, "diag-detail");
    assert_eq!(details.len(), 1, "nothing already on screen is repeated");
    assert_eq!(
        details[0].accessible_label().as_deref(),
        Some("saves/Mundo de verano/session.lock")
    );
    assert_eq!(by_id(&a.ui, "auto-fix").len(), 1, "one primary");

    // Abrir el crash report.
    click(&by_label(&a.ui, "Ver informe completo"));
    let asked = a.rec.take();
    assert!(
        asked[0].starts_with("open-path /home/user/.local/share/shard/instances/survival-amigos"),
        "{asked:?}"
    );

    // Aplicar el primer arreglo: los demás esperan, luego aviso y nuevo análisis.
    let apply = by_id(&a.ui, "apply-fix");
    assert_eq!(apply.len(), 2, "el tercero no tiene arreglo");
    click(&apply[0]);
    assert_eq!(a.rec.take(), ["fix survival-amigos mod_dependency"]);
    assert!(st.get_applying());
    assert!(st.get_diagnoses().row_data(0).unwrap().applying);
    click(&apply[1]);
    assert!(a.rec.take().is_empty(), "un arreglo a la vez");
    a.doctor.fixed("survival-amigos", Ok(String::new()));
    assert_eq!(a.ui.get_toast_message(), "Arreglo aplicado");
    assert_eq!(a.rec.take(), ["diagnose survival-amigos 2"]);
    // Sin problemas: el estado de sano.
    a.doctor.report(2, Ok(Default::default()));
    settle();
    assert_eq!(st.get_diagnoses().row_count(), 0);
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, "No vemos ningún problema")
            .next()
            .is_some()
    );

    // Volver a analizar y error.
    click(&by_label(&a.ui, "Volver a analizar"));
    assert_eq!(a.rec.take(), ["diagnose survival-amigos 3"]);
    a.doctor.report(
        3,
        Err(Failure {
            kind: "instance_not_found".into(),
            cause: None,
            message: "No existe".into(),
            detail: "d".into(),
        }),
    );
    assert_eq!(st.get_state(), LoadState::Failed);
    assert_eq!(st.get_error_message(), "No existe");

    // Un arreglo de A termina con B abierta: B queda libre y no se vuelve
    // a analizar nada.
    a.doctor.report(3, Ok(fixtures::sample_report()));
    settle();
    click(&by_id(&a.ui, "apply-fix")[0]);
    assert_eq!(a.rec.take(), ["fix survival-amigos mod_dependency"]);
    a.doctor.open("create-aeronautica");
    assert_eq!(a.rec.take(), ["diagnose create-aeronautica 4"]);
    a.doctor.report(
        4,
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "Falló".into(),
            detail: "d".into(),
        }),
    );
    assert!(st.get_applying(), "el de A sigue en marcha");
    a.doctor.fixed("survival-amigos", Ok(String::new()));
    assert!(!st.get_applying());
    assert_eq!(st.get_state(), LoadState::Failed, "el error de B se queda");
    // Igual si el arreglo de A falla.
    click(&by_label(&a.ui, "Volver a analizar"));
    a.rec.take();
    a.doctor.report(5, Ok(fixtures::sample_report()));
    settle();
    a.doctor.open("survival-amigos");
    a.doctor.report(6, Ok(fixtures::sample_report()));
    settle();
    click(&by_id(&a.ui, "apply-fix")[0]);
    a.doctor.open("create-aeronautica");
    a.doctor.report(
        7,
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "Falló".into(),
            detail: "d".into(),
        }),
    );
    a.rec.take();
    a.doctor.fixed(
        "survival-amigos",
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "No".into(),
            detail: "d".into(),
        }),
    );
    assert!(!st.get_applying());
    assert_eq!(st.get_state(), LoadState::Failed, "el error de B se queda");
    assert!(
        a.rec.take().is_empty(),
        "no se analiza B por el arreglo de A"
    );

    // Cerrar.
    click(
        &by_id(&a.ui, "close")
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some("Cerrar"))
            .unwrap(),
    );
    assert!(!st.get_open());
}

/// El `seq` de la última petición grabada (`… <seq>` o `… <seq> plan|apply`).
fn last_seq(asked: &[String]) -> u64 {
    let last = asked.last().expect("una petición");
    last.split_whitespace()
        .filter_map(|w| w.parse().ok())
        .next_back()
        .unwrap_or_else(|| panic!("sin seq: {last}"))
}

/// The fixed line over the list of the Doctor.
fn status(a: &App) -> String {
    by_id(&a.ui, "txt-doctor-status")[0]
        .accessible_label()
        .unwrap_or_default()
        .into()
}

fn identificar_y_arreglar(a: &App) {
    let st = a.ui.global::<DoctorState>();
    a.doctor.open("survival-amigos");
    let seq = last_seq(&a.rec.take());
    a.doctor.report(seq, Ok(fixtures::sample_report()));
    settle();
    assert_eq!(st.get_auto_stage(), 0);
    assert!(by_id(&a.ui, "undo").is_empty(), "nada que deshacer");

    // Buscar arreglos: plan sin aplicar nada.
    click(&by_id(&a.ui, "auto-fix")[0]);
    let asked = a.rec.take();
    assert!(
        asked[0].starts_with("auto-fix survival-amigos ") && asked[0].ends_with(" plan"),
        "{asked:?}"
    );
    assert_eq!(st.get_auto_stage(), 1);
    assert!(st.get_applying(), "los arreglos sueltos esperan");
    // Un resultado viejo no pisa.
    a.doctor.planned(0, Ok(fixtures::sample_plan(false)));
    assert_eq!(st.get_auto_stage(), 1);
    a.doctor
        .planned(last_seq(&asked), Ok(fixtures::sample_plan(false)));
    settle();
    assert_eq!(st.get_auto_stage(), 2);
    assert_eq!(st.get_plan().row_count(), 3);
    assert_eq!(st.get_plan_runnable(), 2);
    assert!(
        st.get_plan()
            .row_data(2)
            .unwrap()
            .error
            .contains("Modrinth")
    );
    assert!(
        by_id(&a.ui, "auto-fix").is_empty(),
        "el botón se oculta mientras hay plan"
    );
    // The plan takes the place of the findings, with its own two buttons.
    assert_eq!(by_id(&a.ui, "plan-item").len(), 3);
    for id in ["diag", "cancel", "close"] {
        assert!(by_id(&a.ui, id).is_empty(), "{id} with the plan open");
    }

    // Cancelar vuelve atrás sin pedir nada.
    click(&by_id(&a.ui, "auto-cancel")[0]);
    assert_eq!(st.get_auto_stage(), 0);
    assert!(a.rec.take().is_empty());

    // Aplicar: backup y arreglos en el núcleo; resumen y nuevo análisis.
    click(&by_id(&a.ui, "auto-fix")[0]);
    let asked = a.rec.take();
    a.doctor
        .planned(last_seq(&asked), Ok(fixtures::sample_plan(false)));
    settle();
    click(&by_label(&a.ui, "Aplicar 2 arreglos"));
    let asked = a.rec.take();
    assert!(asked[0].ends_with(" apply"), "{asked:?}");
    assert_eq!(st.get_auto_stage(), 3);
    a.doctor
        .planned(last_seq(&asked), Ok(fixtures::sample_plan(true)));
    settle();
    assert_eq!(st.get_auto_stage(), 4);
    assert_eq!(
        a.ui.get_toast_message(),
        "Arreglos aplicados; hay una copia por si quieres deshacerlos"
    );
    let asked = a.rec.take();
    assert!(
        asked[0].starts_with("diagnose survival-amigos "),
        "{asked:?}"
    );
    assert!(st.get_plan().row_data(0).unwrap().ok);
    // Until the new analysis arrives the findings are the old ones: starting from them would
    // throw that analysis away.
    assert!(st.get_applying());
    assert_eq!(
        status(a),
        "Revisando el último cierre, los registros y los mods…"
    );
    st.invoke_auto_fix();
    assert!(a.rec.take().is_empty());
    let mut r = fixtures::sample_report();
    r.can_undo = true;
    a.doctor.report(last_seq(&asked), Ok(r.clone()));
    settle();
    assert!(!st.get_applying());
    assert!(!by_id(&a.ui, "diag").is_empty(), "the findings are back");
    assert_eq!(status(a), "2 problemas y 1 nota");
    // The log is still the one of the crash: fixing again what it says is not the next step.
    assert!(by_id(&a.ui, "auto-fix").is_empty(), "no primary");
    by_label(
        &a.ui,
        "Juega de nuevo para comprobar los arreglos. Lo de abajo puede ser de la última partida.",
    );

    // With nothing left to fix, the results and «Deshacer» are still there.
    click(&by_label(&a.ui, "Volver a analizar"));
    let asked = a.rec.take();
    let empty = shard_ui::doctor::Report {
        can_undo: true,
        ..Default::default()
    };
    a.doctor.report(last_seq(&asked), Ok(empty));
    settle();
    assert_eq!(status(a), "No vemos ningún problema");
    assert_eq!(by_id(&a.ui, "plan-item").len(), 3);
    assert_eq!(by_id(&a.ui, "auto-undo").len(), 1);
    assert!(by_id(&a.ui, "auto-fix").is_empty(), "nothing to propose");
    click(&by_label(&a.ui, "Volver a analizar"));
    let asked = a.rec.take();
    a.doctor.report(last_seq(&asked), Ok(r));
    settle();
    assert_eq!(
        st.get_auto_stage(),
        4,
        "el resumen sigue tras el nuevo análisis"
    );

    // Deshacer.
    click(&by_id(&a.ui, "auto-undo")[0]);
    assert_eq!(a.rec.take(), ["undo survival-amigos"]);
    assert_eq!(status(a), "Deshaciendo…");
    // «Volver a analizar» con el deshacer en vuelo no lo suelta: cuando llega
    // el informe no reaparecen «Deshacer» ni «Identificar y arreglar».
    click(&by_label(&a.ui, "Volver a analizar"));
    let asked = a.rec.take();
    assert!(
        asked[0].starts_with("diagnose survival-amigos "),
        "{asked:?}"
    );
    let mut r = fixtures::sample_report();
    r.can_undo = true;
    a.doctor.report(last_seq(&asked), Ok(r));
    settle();
    assert_eq!(st.get_auto_stage(), 3, "el deshacer sigue en curso");
    assert!(st.get_applying());
    assert!(by_id(&a.ui, "undo").is_empty());
    assert!(by_id(&a.ui, "auto-fix").is_empty());
    a.doctor.undone("survival-amigos", Ok(()));
    assert_eq!(
        a.ui.get_toast_message(),
        "Los mods y los ajustes quedaron como estaban antes del arreglo"
    );
    assert_eq!(st.get_auto_stage(), 0);
    let asked = a.rec.take();
    assert!(
        asked[0].starts_with("diagnose survival-amigos "),
        "{asked:?}"
    );
    click(
        &by_id(&a.ui, "close")
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some("Cerrar"))
            .unwrap(),
    );
}

/// A plan with nothing that can be applied: the single fixes are still there, and after one of
/// them the dialog is as when it opens. If every action failed, it can be tried again.
fn planes_que_no_arreglan(a: &App) {
    let st = a.ui.global::<DoctorState>();
    let shown = |id: &str| by_id(&a.ui, id).len();
    a.doctor.open("survival-amigos");
    let seq = last_seq(&a.rec.take());
    a.doctor.report(seq, Ok(fixtures::sample_report()));
    settle();
    click(&by_id(&a.ui, "auto-fix")[0]);
    let seq = last_seq(&a.rec.take());
    a.doctor.planned(seq, Ok(Default::default()));
    settle();
    assert_eq!(
        status(a),
        "No hay nada que se pueda arreglar automáticamente."
    );
    click(&by_id(&a.ui, "apply-fix")[0]);
    assert_eq!(a.rec.take(), ["fix survival-amigos mod_dependency"]);
    a.doctor.fixed("survival-amigos", Ok(String::new()));
    settle();
    assert_eq!((shown("cancel"), shown("close")), (1, 1), "while analyzing");
    let seq = last_seq(&a.rec.take());
    a.doctor.report(seq, Ok(fixtures::sample_report()));
    settle();
    assert_eq!(st.get_auto_stage(), 0);
    assert_eq!(status(a), "2 problemas y 1 nota");

    click(&by_id(&a.ui, "auto-fix")[0]);
    let seq = last_seq(&a.rec.take());
    a.doctor.planned(seq, Ok(fixtures::sample_plan(false)));
    settle();
    click(&by_id(&a.ui, "auto-apply")[0]);
    let seq = last_seq(&a.rec.take());
    let mut failed = fixtures::sample_plan(true);
    for action in &mut failed.actions {
        action.result = action.result.take().map(|(_, m)| (false, m));
    }
    a.doctor.planned(seq, Ok(failed));
    let seq = last_seq(&a.rec.take());
    a.doctor.report(seq, Ok(fixtures::sample_report()));
    settle();
    assert_eq!(st.get_auto_stage(), 4);
    assert_eq!(shown("auto-fix"), 1, "nothing was fixed: try again");
    assert_eq!(shown("play-again"), 0);
    click(&by_id(&a.ui, "close")[0]);
}

/// Opens the Doctor and leaves «Aplicar 2 arreglos» running; it gives its `seq`.
fn apply_the_plan(a: &App) -> u64 {
    a.doctor.open("survival-amigos");
    let seq = last_seq(&a.rec.take());
    a.doctor.report(seq, Ok(fixtures::sample_report()));
    settle();
    click(&by_id(&a.ui, "auto-fix")[0]);
    let seq = last_seq(&a.rec.take());
    a.doctor.planned(seq, Ok(fixtures::sample_plan(false)));
    settle();
    click(&by_id(&a.ui, "auto-apply")[0]);
    let asked = a.rec.take();
    assert!(asked[0].ends_with(" apply"), "{asked:?}");
    last_seq(&asked)
}

/// Fixes being applied are still so after closing and opening the dialog: nothing else starts
/// meanwhile, and their result is told.
fn applying_survives_reopening(a: &App) {
    let st = a.ui.global::<DoctorState>();
    let applying = apply_the_plan(a);
    click(&by_id(&a.ui, "close")[0]);
    assert!(!st.get_open());
    a.doctor.open("survival-amigos");
    let seq = last_seq(&a.rec.take());
    a.doctor.report(seq, Ok(fixtures::sample_report()));
    settle();
    a.ui.set_toast_message("".into());
    assert!(st.get_applying(), "the first run has not ended");
    assert_eq!(status(a), "Aplicando…");
    st.invoke_auto_fix();
    st.invoke_apply("mod_dependency".into());
    assert!(a.rec.take().is_empty(), "one operation at a time");
    a.doctor.planned(applying, Ok(fixtures::sample_plan(true)));
    settle();
    assert_eq!(
        a.ui.get_toast_message(),
        "Arreglos aplicados; hay una copia por si quieres deshacerlos"
    );
    let asked = a.rec.take();
    assert_eq!(asked.len(), 1, "the findings are the old ones: {asked:?}");
    assert!(asked[0].starts_with("diagnose survival-amigos "));
    a.doctor
        .report(last_seq(&asked), Ok(fixtures::sample_report()));
    settle();
    assert!(!st.get_applying());
    assert_eq!(status(a), "2 problemas y 1 nota");
    click(&by_id(&a.ui, "close")[0]);
}

/// The notice does not say «applied» if every fix of the list below failed.
fn no_success_notice_if_every_fix_failed(a: &App) {
    let seq = apply_the_plan(a);
    let mut failed = fixtures::sample_plan(true);
    for action in &mut failed.actions {
        action.result = action.result.take().map(|(_, m)| (false, m));
    }
    a.ui.set_toast_message("".into());
    a.doctor.planned(seq, Ok(failed));
    let (message, error) = (a.ui.get_toast_message(), a.ui.get_toast_error());
    click(&by_id(&a.ui, "close")[0]);
    a.rec.take();
    assert!(message.is_empty() || error, "success notice: {message}");
}

/// With the dialog closed there is no list that says why: the notice does.
fn the_notice_says_why_every_fix_failed_with_the_dialog_closed(a: &App) {
    let seq = apply_the_plan(a);
    click(&by_id(&a.ui, "close")[0]);
    let mut failed = fixtures::sample_plan(true);
    for action in &mut failed.actions {
        action.result = action.result.take().map(|_| (false, "No".into()));
    }
    a.ui.set_toast_message("".into());
    a.doctor.planned(seq, Ok(failed));
    assert_eq!(
        (a.ui.get_toast_message().as_str(), a.ui.get_toast_error()),
        ("No", true)
    );
    a.rec.take();
}

/// Undo takes a while (it makes a copy first): closing the dialog does not hide that it failed.
fn undo_tells_its_result_with_the_dialog_closed(a: &App) {
    a.doctor.open("survival-amigos");
    let mut r = fixtures::sample_report();
    r.can_undo = true;
    a.doctor.report(last_seq(&a.rec.take()), Ok(r));
    settle();
    click(&by_id(&a.ui, "undo")[0]);
    assert_eq!(a.rec.take(), ["undo survival-amigos"]);
    click(&by_id(&a.ui, "close")[0]);
    a.ui.set_toast_message("".into());
    a.doctor.undone(
        "survival-amigos",
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "No".into(),
            detail: "d".into(),
        }),
    );
    assert_eq!(
        (a.ui.get_toast_message().as_str(), a.ui.get_toast_error()),
        ("No", true)
    );
    assert!(a.rec.take().is_empty(), "nothing to analyze: it is closed");
}

/// Undo goes on too after closing and opening the dialog.
fn undoing_survives_reopening(a: &App) {
    let st = a.ui.global::<DoctorState>();
    let mut r = fixtures::sample_report();
    r.can_undo = true;
    a.doctor.open("survival-amigos");
    a.doctor.report(last_seq(&a.rec.take()), Ok(r.clone()));
    settle();
    click(&by_id(&a.ui, "undo")[0]);
    click(&by_id(&a.ui, "close")[0]);
    a.rec.take();
    // Another instance waits, and its report stays when the undo ends.
    a.doctor.open("create-aeronautica");
    a.doctor.report(last_seq(&a.rec.take()), Ok(r.clone()));
    assert!(st.get_applying());
    // The same one says what is going on.
    a.doctor.open("survival-amigos");
    a.doctor.report(last_seq(&a.rec.take()), Ok(r.clone()));
    settle();
    assert_eq!(status(a), "Deshaciendo…");
    st.invoke_undo();
    st.invoke_auto_fix();
    assert!(a.rec.take().is_empty(), "one operation at a time");
    a.doctor.open("create-aeronautica");
    a.doctor.report(last_seq(&a.rec.take()), Ok(r));
    a.doctor.undone("survival-amigos", Ok(()));
    settle();
    assert!(!st.get_applying());
    assert_eq!(status(a), "2 problemas y 1 nota");
    assert!(a.rec.take().is_empty(), "the other one is not analyzed");
    click(&by_id(&a.ui, "close")[0]);
}

/// With the keyboard, the focus never stays on a button that is gone: Esc keeps closing.
fn doctor_con_teclado(a: &App) {
    let st = a.ui.global::<DoctorState>();
    let focus = || teclado::focused(&a.ui).map(|f| f.id).unwrap_or_default();
    let open_on = |id: &str| {
        a.doctor.open("survival-amigos");
        let seq = last_seq(&a.rec.take());
        a.doctor.report(seq, Ok(fixtures::sample_report()));
        settle();
        for _ in 0..12 {
            teclado::tab(&a.ui);
            if focus() == id {
                return;
            }
        }
        panic!("Tab does not reach {id}");
    };

    open_on("auto-fix");
    teclado::enter(&a.ui);
    let seq = last_seq(&a.rec.take());
    a.doctor.planned(seq, Ok(fixtures::sample_plan(false)));
    settle();
    assert_eq!(focus(), "auto-apply", "the same button, now with the plan");
    teclado::shift_tab(&a.ui);
    assert_eq!(focus(), "auto-cancel");
    teclado::enter(&a.ui);
    settle();
    assert_eq!(st.get_auto_stage(), 0);
    teclado::esc(&a.ui);
    assert!(!st.get_open(), "Esc after cancelling the plan");

    // The button that had the focus goes away with the plan: with nothing to apply, all of
    // them; with something, all but the primary.
    let nothing = shard_ui::doctor::Plan::default();
    for (id, plan) in [
        ("auto-fix", &nothing),
        ("close", &nothing),
        ("close", &fixtures::sample_plan(false)),
        ("cancel", &fixtures::sample_plan(false)),
        ("open-report", &fixtures::sample_plan(false)),
    ] {
        for back in [false, true] {
            open_on("auto-fix");
            let seq = {
                teclado::enter(&a.ui);
                last_seq(&a.rec.take())
            };
            for _ in 0..12 {
                if focus() == id {
                    break;
                }
                teclado::tab(&a.ui);
            }
            assert_eq!(focus(), id);
            a.doctor.planned(seq, Ok(plan.clone()));
            settle();
            assert_eq!(st.get_auto_stage(), 2);
            if back {
                for _ in 0..12 {
                    if focus() == "auto-cancel" {
                        break;
                    }
                    teclado::tab(&a.ui);
                }
                assert_eq!(focus(), "auto-cancel", "Tab stays in the dialog ({id})");
                teclado::enter(&a.ui);
                settle();
                assert_eq!(st.get_auto_stage(), 0);
            }
            teclado::esc(&a.ui);
            assert!(!st.get_open(), "Esc with the focus on {id}, back: {back}");
        }
    }

    // The row of the fix is gone as soon as the new analysis starts.
    open_on("apply-fix");
    teclado::enter(&a.ui);
    assert_eq!(a.rec.take(), ["fix survival-amigos mod_dependency"]);
    settle();
    a.doctor.fixed("survival-amigos", Ok(String::new()));
    settle();
    assert_eq!(st.get_state(), LoadState::Loading);
    teclado::esc(&a.ui);
    assert!(!st.get_open(), "Esc before the new report arrives");
    a.rec.take();
}

/// Doctor reads nothing of Bedrock: it says so instead of «No vemos ningún problema».
fn doctor_en_bedrock(a: &App) {
    a.ctl.set_instances(comun::mixta());
    let st = a.ui.global::<DoctorState>();
    a.doctor.open("create-aeronautica");
    let seq = last_seq(&a.rec.take());
    a.doctor.open("survival-amigos");
    assert!(a.rec.take().is_empty(), "nothing to analyze");
    a.doctor.report(seq, Ok(fixtures::sample_report()));
    settle();
    assert_eq!(st.get_diagnoses().row_count(), 0, "the report of the other");
    by_label(&a.ui, "Doctor no revisa Bedrock");
    let shown = |id: &str| by_id(&a.ui, id).len();
    assert_eq!(shown("close"), 1);
    for id in ["cancel", "undo", "auto-undo", "auto-cancel", "auto-fix"] {
        assert_eq!(shown(id), 0, "{id} in the footer");
    }
    click(&by_id(&a.ui, "close")[0]);

    // The next one, Java or Horizon, is analyzed as always.
    for id in ["create-aeronautica", "skyblock-tecnico"] {
        a.doctor.open(id);
        assert!(!st.get_unsupported(), "{id}");
        assert!(a.rec.take()[0].starts_with(&format!("diagnose {id} ")));
    }
    st.set_open(false);
    st.invoke_closed();
    a.ctl.set_instances(fixtures::sample_instances());
}

fn primer_arranque(a: &App) {
    a.first_run.show(0);
    settle();
    assert!(a.ui.get_first_run());
    let asked = a.rec.take();
    assert!(
        asked[0].contains("\"first_run_done\":false"),
        "shown, it is pending until it is finished or skipped: {asked:?}"
    );
    assert_eq!(asked[1..], ["detect"]);
    let st = a.ui.global::<FirstRunState>();

    // Idioma: «English» se guarda y cambia la UI; «Del sistema» = None.
    pick_language(&a.ui, "English");
    settle();
    assert_eq!(a.rec.take(), ["language Some(\"en\")"]);
    assert_eq!(a.ctl.lang(), "en");
    assert_eq!(st.get_language(), "en");
    pick_language(&a.ui, "Español");
    settle();
    assert_eq!(a.rec.take(), ["language Some(\"es\")"]);

    // Empezar → importar.
    click(&primary(&a.ui));
    assert_eq!(st.get_step(), 1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    assert_eq!(
        a.rec.take(),
        ["plan-roxy"],
        "Roxy viene marcado: se calcula su plan"
    );
    a.first_run.roxy_plan(Ok(fixtures::sample_roxy_plan()));
    settle();
    assert_eq!(st.get_roxy_count(), 3, "la omitida no cuenta");
    // Marcar .minecraft calcula su plan.
    let mc = ElementHandle::find_by_accessible_label(&a.ui, "Launcher oficial (.minecraft)")
        .find(|e| e.accessible_checked().is_some())
        .expect("casilla de .minecraft");
    click(&mc);
    assert!(st.get_minecraft_selected());
    assert_eq!(a.rec.take(), ["plan-minecraft"]);
    a.first_run
        .minecraft_plan(Ok(fixtures::sample_minecraft_plan()));
    settle();
    assert_eq!(
        st.get_minecraft_tags().split("\u{a0}· ").count(),
        5,
        "solo las secciones presentes"
    );
    assert!(
        st.get_minecraft_tags()
            .starts_with("Mundos\u{a0}640\u{a0}MB"),
        "no line ends between a number and its unit"
    );

    // Importar: progreso por origen y resultado.
    click(&primary(&a.ui));
    let asked = a.rec.take();
    assert_eq!(asked[1..], ["import roxy=true minecraft=true"]);
    assert!(
        asked[0].starts_with("prefs ") && asked[0].contains("\"first_run_done\":false"),
        "closed before the end, the wizard comes back: {asked:?}"
    );
    assert_eq!(st.get_import_phase(), 1);
    a.first_run.importing("roxy");
    assert_eq!(st.get_roxy_status(), 1);
    a.first_run.on_event(&lcore::events::Event::Progress {
        task_id: 1,
        owner: None,
        stage: "import".into(),
        done: 120,
        total: 4000,
        unit: lcore::events::ProgressUnit::Files,
    });
    assert_eq!((st.get_import_done(), st.get_import_total()), (120, 4000));
    a.first_run.importing("minecraft");
    assert_eq!((st.get_roxy_status(), st.get_minecraft_status()), (2, 1));
    a.first_run.imported(3, None);
    settle();
    assert_eq!(st.get_import_phase(), 2);
    assert_eq!(st.get_import_count(), 3);
    assert_eq!(a.rec.take()[0], "reload");
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, "3 instancias importadas")
            .next()
            .is_some()
    );

    // Siguiente → cuenta: los botones abren los diálogos de cuentas.
    click(&primary(&a.ui));
    assert_eq!(st.get_step(), 2);
    assert_eq!(
        by_id(&a.ui, "choice").len(),
        2,
        "Microsoft y offline (sin cuenta Shard)"
    );
    click(&by_label(&a.ui, "Usar una cuenta offline"));
    assert!(a.ui.global::<AccountsState>().get_offline_open());
    a.ui.global::<AccountsState>().set_offline_open(false);
    settle();
    assert_eq!(by_id(&a.ui, "account").len(), 2, "las cuentas añadidas");

    // Siguiente → listo, con el resumen, y «Ir a Inicio».
    click(&primary(&a.ui));
    assert_eq!(st.get_step(), 3);
    assert_eq!(a.ui.global::<shard_ui::InstancesState>().get_total(), 5);
    assert_eq!(
        by_id(&a.ui, "txt-done-summary")[0]
            .accessible_label()
            .as_deref(),
        Some(format!("5 instancias · {}", a.ui.get_account().name).as_str())
    );
    click(&primary(&a.ui));
    assert!(!a.ui.get_first_run());
    assert_eq!(a.ui.get_route(), Route::Home);
    assert_eq!(a.ctl.appearance.prefs().first_run_done, Some(true));
    let saved = a.rec.take();
    assert!(
        saved
            .iter()
            .any(|x| x.starts_with("prefs ") && x.contains("\"first_run_done\":true")),
        "{saved:?}"
    );

    // Saltar desde cualquier paso hace lo mismo.
    a.first_run.show(1);
    settle();
    click(&by_label(&a.ui, "Saltar asistente"));
    assert!(!a.ui.get_first_run());
}

/// Los avisos de importar (Roxy y `.minecraft`) y el motivo de omitir una
/// instancia salen en el idioma de la interfaz; el núcleo los da en inglés
/// con un `kind`, y un `kind` que la UI no conoce se ve tal cual.
fn avisos_de_importar_en_el_idioma_de_la_interfaz() {
    use shard_ui::first_run::{Planned, RoxyPlan};
    let texts = |model: slint::ModelRc<slint::SharedString>| -> Vec<String> {
        model.iter().map(|s| s.to_string()).collect()
    };
    for (lang, roxy, mc, skipped) in [
        (
            "es",
            ["Enlace simbólico omitido: mods/a", "something new"],
            ["No existe shaderpacks; se omite"],
            "Ya importada como viejo",
        ),
        (
            "en",
            ["Symbolic link skipped: mods/a", "something new"],
            ["shaderpacks does not exist; skipped"],
            "Already imported as viejo",
        ),
    ] {
        let a = app(lang);
        a.first_run.show(0);
        settle();
        click(&primary(&a.ui));
        a.first_run.sources(Ok(fixtures::sample_sources()));
        a.rec.take();
        let nuevo = lcore::notice::Notice {
            kind: "de_una_version_futura",
            params: Default::default(),
            message: "something new".into(),
            error: None,
        };
        let mut plan = RoxyPlan {
            instances: vec![Planned {
                original_id: "viejo".into(),
                name: "Pruebas 2023".into(),
                mc: "1.19.2".into(),
                loader: "fabric".into(),
                bytes: 0,
                backups: 0,
                skipped: Some(lcore::notice::already_imported("viejo")),
            }],
            ..Default::default()
        };
        plan.warnings = vec![lcore::notice::symlink_skipped("mods/a"), nuevo];
        a.first_run.roxy_plan(Ok(plan));
        let mut mc_plan = fixtures::sample_minecraft_plan();
        mc_plan.warnings = vec![lcore::notice::section_missing("shaderpacks")];
        a.first_run.minecraft_plan(Ok(mc_plan));
        settle();
        let st = a.ui.global::<FirstRunState>();
        assert_eq!(texts(st.get_roxy_warnings()), roxy, "{lang}");
        assert_eq!(texts(st.get_minecraft_warnings()), mc, "{lang}");
        assert_eq!(
            st.get_roxy_rows().row_data(0).unwrap().skipped,
            skipped,
            "{lang}"
        );
    }
}

/// The `.minecraft` card names whose folder it is: TLauncher and SKlauncher use the same one.
fn origen_con_su_launcher() {
    use lcore::import::minecraft::DotMinecraftLauncher;
    for (launcher, titulo) in [
        (DotMinecraftLauncher::Tlauncher, "TLauncher (.minecraft)"),
        (DotMinecraftLauncher::Sklauncher, "SKlauncher (.minecraft)"),
    ] {
        let a = app("es");
        a.first_run.show(0);
        settle();
        click(&primary(&a.ui));
        a.first_run.sources(Ok(shard_ui::first_run::Sources {
            minecraft_launcher: launcher,
            ..fixtures::sample_sources()
        }));
        settle();
        assert!(
            ElementHandle::find_by_accessible_label(&a.ui, titulo)
                .next()
                .is_some(),
            "falta «{titulo}»"
        );
        assert!(
            ElementHandle::find_by_accessible_label(&a.ui, "Launcher oficial (.minecraft)")
                .next()
                .is_none()
        );
    }
}

/// A source that could not be imported does not say it was, and trying again asks only for that
/// one: a second import of `.minecraft` would be a second instance.
fn importar_que_falla() {
    let a = app("es");
    let st = a.ui.global::<FirstRunState>();
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    st.set_minecraft_selected(true);
    st.invoke_minecraft_toggled(true);
    settle();
    a.rec.take();
    let status = || (st.get_roxy_status(), st.get_minecraft_status());

    click(&primary(&a.ui));
    assert_eq!(a.rec.take()[1..], ["import roxy=true minecraft=true"]);
    a.first_run.importing("roxy");
    assert_eq!(status(), (1, 0), "one after the other");
    assert!(shown(
        &a.ui,
        "Shard copia lo que elegiste. Los originales no se tocan."
    ));
    a.first_run.importing("minecraft");
    a.first_run.source_failed();
    a.first_run.imported(2, Some(failure("io")));
    settle();
    assert_eq!(status(), (2, 3), "the one that failed says so");
    // What failed and what did come in, 16 above it and centred on its icon of 20.
    let note = by_label(&a.ui, "No se pudo").absolute_position().y;
    let line = by_label(&a.ui, "2 instancias importadas");
    let centre = line.absolute_position().y + line.size().height / 2.0;
    assert!((note - centre - 26.0).abs() <= 1.0, "{centre}, {note}");
    assert_eq!(a.rec.take(), ["reload"], "what did come in is listed");

    // Trying again is the main action, and going on without it is next to it.
    by_label(&a.ui, "Siguiente");
    assert_eq!(
        primary(&a.ui).accessible_label().as_deref(),
        Some("Reintentar")
    );
    click(&primary(&a.ui));
    assert_eq!(a.rec.take()[1..], ["import roxy=false minecraft=true"]);
    a.first_run.importing("minecraft");
    a.first_run.imported(1, None);
    settle();
    assert_eq!(status(), (2, 2));
    by_label(&a.ui, "3 instancias importadas");
    assert!(!shown(&a.ui, "Reintentar"));
}

/// The landscape is painted at the size of its column, with the steps in its sky. In a tall
/// window the actions stay near what they act on.
fn paisaje_del_asistente() {
    let a = app("es");
    let ui = &a.ui;
    a.first_run.show(0);
    // The column tells its size, and the landscape is painted on the next turn.
    settle();
    settle();
    let st = ui.global::<FirstRunState>();
    assert!(st.get_art() == a.ctl.landscape(ART_SEED, 18.0, 396.0, 800.0));
    let steps = by_id(ui, "step");
    assert_eq!(steps.len(), 4);
    assert!(corner(&steps[3]).1 <= 252.0);

    // 1707 × 960 logical: the UI scale stops at 1.5.
    resize_physical(ui, 2560.0, 1440.0);
    settle();
    assert_eq!(by_id(ui, "steps")[0].size().width, 558.0);
    assert!(corner(&primary(ui)).1 <= 792.5);
}

/// A double click on an action does not act on the next step, which has another one at the same
/// place: it would start to copy, or go past the account.
fn el_doble_clic_no_pasa_dos_pasos() {
    let a = app("es");
    let st = a.ui.global::<FirstRunState>();
    a.acc.set_accounts(Ok(vec![]));
    a.first_run.show(0);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    a.first_run.roxy_plan(Ok(fixtures::sample_roxy_plan()));
    settle();
    a.rec.take();
    primary(&a.ui).mock_single_click(PointerEventButton::Left);
    assert_eq!(st.get_step(), 1);
    click(&by_label(&a.ui, "Importar"));
    assert!(a.rec.take().is_empty(), "nothing is copied unseen");
    let skip = by_label(&a.ui, "Ahora no");
    skip.mock_single_click(PointerEventButton::Left);
    assert_eq!(st.get_step(), 2);
    click(&by_label(&a.ui, "Ahora no"));
    assert_eq!(st.get_step(), 2);
    // Once the step has been seen, they do.
    click(&by_label(&a.ui, "Ahora no"));
    assert_eq!(st.get_step(), 3);
}

/// With instances and no account, the last step says first what is missing to play.
fn terminar_sin_cuenta() {
    let a = app("es");
    a.acc.set_accounts(Ok(vec![]));
    a.ctl.set_account(None);
    a.first_run.show(3);
    settle();
    let needs = "Para jugar necesitas una cuenta: añádela desde el avatar, abajo a la izquierda. \
                 Luego elige una instancia y pulsa Jugar.";
    assert!(shown(&a.ui, needs));
    assert!(!shown(
        &a.ui,
        "Elige una instancia en Inicio y pulsa Jugar."
    ));
}

/// In a small window the list goes to the source being copied, and then to the one that failed.
fn la_lista_sigue_a_lo_que_se_copia() {
    let a = app("es");
    let ui = &a.ui;
    let st = ui.global::<FirstRunState>();
    resize_physical(ui, 768.0, 480.0);
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    a.first_run.roxy_plan(Ok(roxy_plan(40)));
    st.set_minecraft_selected(true);
    st.invoke_minecraft_toggled(true);
    a.first_run
        .minecraft_plan(Ok(fixtures::sample_minecraft_plan()));
    settle();
    // Whole in view: the paths are in the heads.
    let head = |path: &str| {
        let list = by_id(ui, "txt-title")[0].absolute_position().y + 60.0;
        let actions = primary(ui).absolute_position().y;
        ElementHandle::find_by_accessible_label(ui, path)
            .next()
            .is_some_and(|e| e.absolute_position().y > list && corner(&e).1 < actions)
    };
    let (roxy, minecraft) = ("~/.local/share/.roxy", "~/.minecraft");
    assert!(!head(roxy) && head(minecraft), "it went down to its plan");
    click(&primary(ui));
    a.first_run.importing("roxy");
    settle();
    assert!(head(roxy));
    // A plan that arrives late does not take it away.
    let mut plan = fixtures::sample_minecraft_plan();
    plan.warnings = vec![lcore::notice::section_missing("shaderpacks")];
    a.first_run.minecraft_plan(Ok(plan));
    settle();
    assert!(head(roxy));
    a.first_run.source_failed();
    a.first_run.importing("minecraft");
    settle();
    assert!(head(minecraft));
    a.first_run.imported(1, Some(failure("io")));
    settle();
    assert!(head(roxy), "the one that failed");
}

/// What came in and the error go under the list, which gets shorter: the source that failed is still
/// whole above them, also with the details open.
fn el_origen_que_fallo_queda_a_la_vista() {
    let long = "Shard no tiene permiso para leer o escribir un archivo o una carpeta. \
                Revisa sus permisos.";
    for (w, h, n) in [(768.0, 480.0, 4), (768.0, 480.0, 12), (960.0, 600.0, 12)] {
        for failed in ["~/.local/share/.roxy", "~/.minecraft"] {
            let a = app("es");
            let ui = &a.ui;
            let st = ui.global::<FirstRunState>();
            resize_physical(ui, w, h);
            a.first_run.show(1);
            a.first_run.sources(Ok(fixtures::sample_sources()));
            a.first_run.roxy_plan(Ok(roxy_plan(n)));
            st.set_minecraft_selected(true);
            st.invoke_minecraft_toggled(true);
            a.first_run
                .minecraft_plan(Ok(fixtures::sample_minecraft_plan()));
            settle();
            click(&primary(ui));
            a.first_run.importing("roxy");
            settle();
            if failed != "~/.minecraft" {
                a.first_run.source_failed();
            }
            a.first_run.importing("minecraft");
            settle();
            if failed == "~/.minecraft" {
                a.first_run.source_failed();
            }
            a.first_run.imported(
                2,
                Some(Failure {
                    message: long.into(),
                    ..failure("io")
                }),
            );
            settle();
            let in_view = |when: &str| {
                let top = by_id(ui, "txt-title")[0].absolute_position().y + 60.0;
                let line = by_label(ui, "2 instancias importadas")
                    .absolute_position()
                    .y;
                for text in [failed, "Falló"] {
                    let y = ElementHandle::find_by_accessible_label(ui, text)
                        .next()
                        .map(|e| (e.absolute_position().y, corner(&e).1));
                    assert!(
                        y.is_some_and(|(from, to)| from > top && to <= line - 16.0),
                        "{w}, {n}, {failed}, {when}: {text} is at {y:?}, and the list ends at {}",
                        line - 16.0
                    );
                }
            };
            in_view("closed");
            click(&by_label(ui, "Detalles"));
            in_view("details");
        }
    }
}

fn importar_sin_origenes() {
    let a = app("es");
    a.first_run.show(1);
    a.first_run.sources(Ok(Sources::default()));
    settle();
    assert_eq!(
        by_id(&a.ui, "txt-title")[0].accessible_label().as_deref(),
        Some("No encontramos otros launchers")
    );
    assert!(by_id(&a.ui, "source").is_empty());
    click(&primary(&a.ui));
    assert_eq!(a.ui.global::<FirstRunState>().get_step(), 2);
}

/// A Roxy plan with `n` instances: «Instancia 1», «Instancia 2»...
fn roxy_plan(n: usize) -> RoxyPlan {
    let one = |i| Planned {
        original_id: format!("i{i}"),
        name: format!("Instancia {i}"),
        mc: "1.21.4".into(),
        loader: "fabric".into(),
        bytes: 1 << 30,
        backups: 0,
        skipped: None,
    };
    RoxyPlan {
        instances: (1..=n).map(one).collect(),
        ..Default::default()
    }
}

/// With many instances only the first ones are listed: `.minecraft` stays in reach.
fn importar_muchas_instancias() {
    let a = app("es");
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    a.first_run.roxy_plan(Ok(roxy_plan(40)));
    settle();
    assert!(shown(&a.ui, "Instancia 6") && !shown(&a.ui, "Instancia 7"));
    // Fewer in a small window.
    resize_physical(&a.ui, 768.0, 480.0);
    settle();
    assert!(shown(&a.ui, "Instancia 2") && !shown(&a.ui, "Instancia 3"));
    let path = by_label(&a.ui, "~/.minecraft");
    assert!(corner(&path).1 <= primary(&a.ui).absolute_position().y - 20.0);
    click(&by_id(&a.ui, "show-all")[0]);
    // One of the first that were folded: the last ones are out of view.
    assert!(shown(&a.ui, "Instancia 3"));

    // Only with the keyboard: the rows take no focus, and these keys go through the list.
    assert!(!shown(&a.ui, "Instancia 20"));
    teclado::tab_hasta(&a.ui, 30, |f| f.etiqueta == "Roxy Launcher").expect("its checkbox");
    teclado::pulsar(&a.ui, &[], Key::PageDown);
    assert!(shown(&a.ui, "Instancia 12") && !shown(&a.ui, "Instancia 1"));
    teclado::pulsar(&a.ui, &[], Key::PageDown);
    assert!(shown(&a.ui, "Instancia 20"));
    teclado::pulsar(&a.ui, &[], Key::End);
    assert!(shown(&a.ui, "~/.minecraft") && !shown(&a.ui, "Instancia 20"));
    teclado::abajo(&a.ui, &[]);
    assert!(shown(&a.ui, "~/.minecraft"), "it stops at the end");
    teclado::pulsar(&a.ui, &[], Key::Home);
    assert!(shown(&a.ui, "Instancia 1") && !shown(&a.ui, "Instancia 12"));
}

/// The notices of a source are under its instances. Many of them are folded too, and `.minecraft`
/// stays in view; opened, the last line counts the ones that are not listed.
fn los_avisos_de_un_origen_se_pliegan() {
    let a = app("es");
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    let plan = |n: usize| RoxyPlan {
        warnings: (1..=n)
            .map(|i| lcore::notice::unreadable_skipped(format!("/r/{i}")))
            .collect(),
        unread: true,
        ..roxy_plan(40)
    };
    let notice = |i: usize| shown(&a.ui, &format!("· No se puede leer /r/{i}; no se importa"));
    a.first_run.roxy_plan(Ok(plan(3)));
    settle();
    assert!((1..=3).all(notice));
    assert!(by_id(&a.ui, "show-notices").is_empty());

    a.first_run.roxy_plan(Ok(plan(25)));
    settle();
    assert!(notice(2) && !notice(3));
    let path = by_label(&a.ui, "~/.minecraft");
    assert!(corner(&path).1 <= primary(&a.ui).absolute_position().y - 20.0);
    teclado::tab_hasta(&a.ui, 30, |f| f.etiqueta == "Y 23 avisos más").expect("its button");
    // Its focus ring goes 4 px out, and not over the last notice.
    let last = corner(&by_label(&a.ui, "· No se puede leer /r/2; no se importa")).1;
    let button = by_id(&a.ui, "show-notices")[0].absolute_position().y;
    assert!(last <= button - 4.0, "{last}, {button}");
    teclado::enter(&a.ui);
    assert!(notice(3));
    teclado::pulsar(&a.ui, &[], Key::End);
    assert!(notice(20) && !notice(21));
    assert!(shown(&a.ui, "· Y 5 avisos más"));
    click(&by_id(&a.ui, "show-notices")[0]);
    assert!(notice(2) && !notice(3));
}

/// The offline account stays where it was after a sign-in that failed, which recommends it, and when
/// an account arrives.
fn la_cuenta_offline_no_se_mueve() {
    for (lang, offline) in [
        ("es", "Usar una cuenta offline"),
        ("en", "Use an offline account"),
    ] {
        for (w, h) in [(1280.0, 800.0), (960.0, 600.0), (768.0, 480.0)] {
            let a = app(lang);
            let acc = a.ui.global::<AccountsState>();
            resize_physical(&a.ui, w, h);
            a.acc.set_accounts(Ok(vec![]));
            a.first_run.show(2);
            settle();
            let y = || by_label(&a.ui, offline).absolute_position().y;
            let before = y();
            acc.invoke_add_microsoft();
            a.acc.login_failed(1, failure("network"));
            acc.invoke_login_cancel();
            settle();
            assert_eq!(by_id(&a.ui, "sign-in-failed").len(), 1);
            assert_eq!(y(), before, "{lang}, {w}: failed");
            a.acc.set_accounts(Ok(fixtures::sample_accounts()));
            settle();
            assert_eq!(y(), before, "{lang}, {w}: with an account");
        }
    }
}

/// Without network, or with a code that expired, the wizard goes on: it says what can be done now
/// and nothing has to be pressed again.
fn cuenta_que_no_entra() {
    let a = app("es");
    let acc = a.ui.global::<AccountsState>();
    a.acc.set_accounts(Ok(vec![]));
    a.first_run.show(2);
    settle();
    // Starting and cancelling count one attempt each.
    for (attempt, kind) in [(1, "network"), (3, "auth_device_code_expired")] {
        acc.invoke_add_microsoft();
        settle();
        assert!(by_id(&a.ui, "sign-in-failed").is_empty(), "trying: {kind}");
        a.acc.login_failed(attempt, failure(kind));
        settle();
        assert!(acc.get_login_open(), "{kind}");
        acc.invoke_login_cancel();
        settle();
        assert!(!acc.get_login_open(), "{kind}");
        assert_eq!(by_id(&a.ui, "sign-in-failed").len(), 1, "{kind}");
    }
    // The main action is one of the two accounts.
    assert_eq!(by_id(&a.ui, "choice").len(), 2);
    assert!(by_id(&a.ui, "filled").is_empty());
    click(&by_label(&a.ui, "Ahora no"));
    assert_eq!(a.ui.global::<FirstRunState>().get_step(), 3);
}

fn terminar_sin_instancias() {
    let a = app("es");
    a.ctl.set_instances(vec![]);
    a.first_run.show(3);
    settle();
    a.rec.take();
    click(&by_label(&a.ui, "Crear una instancia"));
    assert!(!a.ui.get_first_run());
    let asked = a.rec.take();
    assert!(asked.iter().any(|x| x == "new-instance"), "{asked:?}");
    assert!(
        asked.iter().any(|x| x.contains("\"first_run_done\":true")),
        "{asked:?}"
    );
}

fn asistente_con_teclado() {
    let a = app("es");
    let ui = &a.ui;
    let st = ui.global::<FirstRunState>();
    let focus = || teclado::focused(ui).map(|f| (f.rol, f.etiqueta));
    let on = |rol: &str, label: &str| Some((rol.to_owned(), label.to_owned()));
    a.first_run.show(0);
    settle();
    a.rec.take();

    // The languages are one stop: Enter opens the list, the arrows and End go through it.
    teclado::tab_hasta(ui, 10, |f| f.id == "choice").expect("Tab reaches the languages");
    assert_eq!(focus(), on("Combobox", "Idioma"));
    teclado::enter(ui);
    teclado::pulsar(ui, &[], slint::platform::Key::End);
    teclado::enter(ui);
    assert_eq!(a.rec.take(), ["language Some(\"ru\")"]);
    assert_eq!(st.get_language(), "ru");
    assert_eq!(a.ctl.lang(), "ru");
    teclado::enter(ui);
    for _ in 0..5 {
        teclado::arriba(ui, &[]);
    }
    teclado::enter(ui);
    assert_eq!(a.rec.take(), ["language Some(\"es\")"]);
    assert_eq!(focus(), on("Combobox", "Idioma"));

    // Enter goes on, and the focus stays on the main button.
    teclado::tab(ui);
    assert_eq!(focus(), on("Button", "Empezar"));
    teclado::enter(ui);
    assert_eq!(st.get_step(), 1);
    assert_eq!(focus(), on("Button", "Siguiente"));

    // The list goes to the checkbox that takes the focus: under this plan it is out of view.
    a.first_run.sources(Ok(fixtures::sample_sources()));
    a.first_run.roxy_plan(Ok(roxy_plan(40)));
    resize_physical(ui, 768.0, 480.0);
    settle();
    click(&by_id(ui, "show-all")[0]);
    let label = "Launcher oficial (.minecraft)";
    let bottom = || {
        let mut all = ElementHandle::find_by_accessible_label(ui, label);
        let head = all.find(|e| e.accessible_checked().is_some());
        // `None`: whole out of view.
        head.map(|e| corner(&e).1)
    };
    let actions = primary(ui).absolute_position().y;
    assert!(
        bottom().is_none_or(|y| y > actions),
        "{:?} above {actions}",
        bottom()
    );
    teclado::tab_hasta(ui, 30, |f| f.rol == "Checkbox" && f.etiqueta == label)
        .expect("Tab reaches .minecraft");
    settle();
    let in_view = |y: Option<f32>| y.is_some_and(|y| y <= actions);
    assert!(in_view(bottom()), "{:?} below {actions}", bottom());

    // Ticked, its plan is whole in view: no key scrolls to it.
    teclado::espacio(ui);
    assert!(st.get_minecraft_selected());
    a.first_run
        .minecraft_plan(Ok(fixtures::sample_minecraft_plan()));
    settle();
    let includes = by_label(ui, &format!("Incluye: {}", st.get_minecraft_tags()));
    assert!(
        in_view(Some(corner(&includes).1)),
        "{:?}",
        corner(&includes)
    );
    assert!(in_view(bottom()), "its head stays in view");
}

/// Every step is whole in the smallest windows: 960 × 600, and 960 × 566 on a small screen.
fn el_asistente_cabe_en_la_ventana_minima() {
    for lang in ["es", "en"] {
        let a = app(lang);
        let ui = &a.ui;
        a.acc.set_accounts(Ok(vec![]));
        a.ctl.set_instances(vec![]);
        a.first_run.sources(Ok(fixtures::sample_sources()));
        for h in [600.0, 566.0] {
            resize_physical(ui, 768.0, h * 0.8);
            for step in 0..=3 {
                a.first_run.show(step);
                settle();
                assert_eq!(by_id(ui, "steps")[0].size().width, 324.0);
                for (id, most) in [("txt-title", h), ("filled", h), ("choice", h - 80.0)] {
                    for e in by_id(ui, id) {
                        let (x, y) = corner(&e);
                        assert!(
                            x <= 960.5 && y <= most + 0.5,
                            "{lang}, {h}, step {step}: {id} ends at {x}, {y}"
                        );
                    }
                }
            }
        }
    }
}

/// The only instance still to come cannot be read: that is not «nothing new», and once the folder
/// is fixed it comes in without starting Shard again.
fn lo_que_no_se_puede_leer_se_puede_reintentar() {
    use shard_ui::first_run::RoxyPlan;
    let a = app("es");
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    let plan = |unread| {
        let mut plan = fixtures::sample_roxy_plan();
        plan.instances
            .retain(|i| i.skipped.is_some() || i.original_id == "vanilla-puro");
        if unread {
            plan.instances[0].skipped = Some(lcore::notice::unreadable_skipped("/r/saves"));
        }
        RoxyPlan { unread, ..plan }
    };
    a.first_run.roxy_plan(Ok(plan(true)));
    settle();
    let nothing_new = || {
        let text = "Nada nuevo que importar · reutiliza 1,2 GB de librerías y assets";
        ElementHandle::find_by_accessible_label(&a.ui, text).count() == 1
    };
    assert!(!nothing_new());
    let label = || primary(&a.ui).accessible_label().unwrap_or_default();
    assert_eq!(label(), "Importar");
    a.rec.take();
    click(&primary(&a.ui));
    assert_eq!(a.rec.take()[1..], ["import roxy=true minecraft=false"]);
    a.first_run.importing("roxy");
    a.first_run.roxy_plan(Ok(plan(true)));
    a.first_run.source_failed();
    a.first_run.imported(
        0,
        Some(Failure {
            kind: "io".into(),
            cause: None,
            message: "No hay permiso".into(),
            detail: "d".into(),
        }),
    );
    settle();
    assert_eq!(label(), "Reintentar");
    click(&primary(&a.ui));
    a.first_run.importing("roxy");
    a.first_run.roxy_plan(Ok(plan(false)));
    a.first_run.imported(1, None);
    settle();
    assert_eq!(label(), "Siguiente");
    let mut all_in = plan(false);
    all_in.instances.retain(|i| i.skipped.is_some());
    a.first_run.roxy_plan(Ok(all_in));
    settle();
    assert!(nothing_new());
    assert_eq!(a.ctl.appearance.prefs().first_run_done, Some(true));
}

/// Skipped while it copies, the wizard is only done once everything is in: if not, a notice says
/// so and it comes back on the next start.
fn saltar_mientras_importa() {
    for fails in [true, false] {
        let a = app("es");
        a.first_run.show(1);
        a.first_run.sources(Ok(fixtures::sample_sources()));
        settle();
        click(&primary(&a.ui));
        a.first_run.importing("roxy");
        click(&by_label(&a.ui, "Saltar asistente"));
        assert!(!a.ui.get_first_run());
        let done = || a.ctl.appearance.prefs().first_run_done;
        assert_eq!(done(), Some(false), "still copying");
        if fails {
            a.first_run.source_failed();
        }
        a.first_run.imported(
            1,
            fails.then(|| Failure {
                kind: "io".into(),
                cause: None,
                message: "No hay espacio.".into(),
                detail: "d".into(),
            }),
        );
        settle();
        assert_eq!(done(), Some(!fails));
        assert_eq!(a.ui.get_toast_shown(), fails);
        if fails {
            assert_eq!(
                a.ui.get_toast_message(),
                "No se importó todo. No hay espacio. Para reintentarlo, abre «Importar» en Instancias."
            );
        }
    }
}

/// What was left unticked can still come in after the first import, and `.minecraft` only once,
/// also if the wizard was closed and comes back.
fn importar_lo_que_quedo_sin_marcar() {
    let checkbox = |a: &App| {
        ElementHandle::find_by_accessible_label(&a.ui, "Launcher oficial (.minecraft)")
            .find(|e| e.accessible_checked().is_some())
            .expect("casilla de .minecraft")
    };
    let a = app("es");
    let st = a.ui.global::<FirstRunState>();
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    settle();
    click(&primary(&a.ui));
    a.first_run.importing("roxy");
    settle();
    click(&checkbox(&a));
    assert!(!st.get_minecraft_selected(), "not while it copies");
    a.first_run.imported(1, None);
    settle();
    let label = || primary(&a.ui).accessible_label().unwrap_or_default();
    assert_eq!(label(), "Siguiente");
    a.rec.take();
    click(&checkbox(&a));
    assert_eq!(a.rec.take(), ["plan-minecraft"]);
    assert_eq!(label(), "Importar");
    click(&primary(&a.ui));
    assert_eq!(a.rec.take()[1..], ["import roxy=false minecraft=true"]);
    a.first_run.importing("minecraft");
    a.first_run.imported(1, None);
    settle();
    assert_eq!((label().as_str(), st.get_import_count()), ("Siguiente", 2));

    let done = |a: &App| a.ctl.appearance.prefs().first_run_done;
    assert_eq!(
        done(&a),
        Some(true),
        "closed on the next steps, the wizard does not come back"
    );

    // One that failed can be left out, and it still says so.
    let a = app("es");
    let st = a.ui.global::<FirstRunState>();
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    settle();
    click(&primary(&a.ui));
    a.first_run.importing("roxy");
    a.first_run.source_failed();
    a.first_run.imported(
        0,
        Some(Failure {
            kind: "io".into(),
            cause: None,
            message: "No hay permiso".into(),
            detail: "d".into(),
        }),
    );
    settle();
    click(
        &ElementHandle::find_by_accessible_label(&a.ui, "Roxy Launcher")
            .find(|e| e.accessible_checked().is_some())
            .expect("casilla de Roxy"),
    );
    assert!(!st.get_roxy_selected());
    by_label(&a.ui, "No hay permiso");
    click(&checkbox(&a));
    a.rec.take();
    click(&primary(&a.ui));
    assert_eq!(a.rec.take()[1..], ["import roxy=false minecraft=true"]);
    a.first_run.importing("minecraft");
    a.first_run.imported(1, None);
    settle();
    assert_eq!((st.get_roxy_status(), st.get_minecraft_status()), (3, 2));
    assert_eq!(done(&a), Some(false), "Roxy is still to come");

    // It came back: that `.minecraft` is in, and Roxy has nothing new.
    let a = app("es");
    let st = a.ui.global::<FirstRunState>();
    a.first_run.show(1);
    a.first_run.sources(Ok(shard_ui::first_run::Sources {
        minecraft_in: true,
        ..fixtures::sample_sources()
    }));
    a.first_run.roxy_plan(Ok(Default::default()));
    settle();
    assert_eq!(st.get_minecraft_status(), 2);
    click(&checkbox(&a));
    assert!(!st.get_minecraft_selected());
    assert_eq!(
        primary(&a.ui).accessible_label().as_deref(),
        Some("Siguiente")
    );
}

/// The warning of too much memory is read whole: in the 320 px of its column it needs two lines.
fn memory_warning_is_read_whole() {
    for (lang, start) in [("es", "Supera el 75 %"), ("en", "Over 75%")] {
        let a = app(lang);
        a.ui.set_route(Route::Settings);
        a.ui.invoke_route_changed(Route::Settings);
        a.settings.loaded(
            a.settings.last_load(),
            Ok(fixtures::sample_values(Some(lang))),
        );
        a.ui.global::<SettingsState>()
            .invoke_memory_changed(fixtures::TOTAL_MB as i32);
        settle();
        scroll(&a, 900.0);
        let warning =
            a.ui.root_element()
                .query_descendants()
                .match_predicate(move |e| {
                    e.accessible_label()
                        .is_some_and(|label| label.starts_with(start))
                })
                .find_first()
                .expect("the warning");
        let (text, size) = (warning.accessible_label().unwrap(), warning.size());
        assert!(
            size.height > 30.0,
            "{lang}: «{text}» has one line of {} x {} px",
            size.width,
            size.height
        );
        a.ui.hide().unwrap();
    }
}

/// The description of "Install Java" is written in Rust: it changes with the language like the
/// rest of the page.
fn the_java_description_follows_the_language() {
    let a = app("es");
    open_settings(&a);
    let st = a.ui.global::<SettingsState>();
    let text = |lang| shard_ui::i18n::text(lang, "javaInstallDesc");
    assert_eq!(st.get_install_description(), text("es").as_str());
    st.invoke_language_changed("en".into());
    settle();
    assert_eq!(a.ctl.lang(), "en");
    assert_eq!(st.get_install_description(), text("en").as_str());
}

/// Import fails, Back, another language, forward again: the error is still on the page.
fn the_import_error_follows_the_language() {
    let a = app("es");
    let st = a.ui.global::<FirstRunState>();
    a.first_run.show(1);
    a.first_run.sources(Ok(fixtures::sample_sources()));
    let offline = lcore::Error::Offline { url: "x".into() };
    a.first_run
        .minecraft_plan(Err(Failure::new("es", &offline)));
    settle();
    click(&primary(&a.ui));
    a.first_run.importing("roxy");
    a.first_run.source_failed();
    a.first_run.imported(0, Some(Failure::new("es", &offline)));
    settle();
    click(&by_label(&a.ui, "Volver"));
    assert_eq!(st.get_step(), 0);
    pick_language(&a.ui, "English");
    settle();
    assert_eq!(a.ctl.lang(), "en");
    click(&primary(&a.ui));
    assert_eq!(st.get_step(), 1);
    assert_eq!(st.get_import_phase(), 2);
    let en = shard_ui::i18n::text("en", "errOffline");
    assert_eq!(st.get_minecraft_plan_error(), en.as_str(), "plan");
    assert_eq!(st.get_import_error(), en.as_str(), "import");
    // Trying again and skipping while it copies: the notice is in one language.
    click(&primary(&a.ui));
    assert_eq!(st.get_import_error(), "");
    a.first_run.importing("roxy");
    click(&by_label(&a.ui, "Skip setup"));
    a.first_run.source_failed();
    a.first_run.imported(0, Some(Failure::new("es", &offline)));
    let toast = shard_ui::i18n::text("en", "firstRunImportCut").replace("{reason}", &en);
    assert_eq!(a.ui.get_toast_message(), toast.as_str());
}

fn other(launcher: Launcher, path: &str) -> OtherSource {
    OtherSource {
        launcher,
        path: path.into(),
    }
}

/// The checkbox of a source.
fn source_box(a: &App, title: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(&a.ui, title)
        .find(|e| e.accessible_checked().is_some())
        .unwrap_or_else(|| panic!("no checkbox for {title}"))
}

fn no_room() -> Option<Failure> {
    Some(Failure {
        kind: "io".into(),
        cause: None,
        message: "No hay espacio.".into(),
        detail: "d".into(),
    })
}

/// Prism, MultiMC and ATLauncher in the wizard: chosen, copied and tried again like Roxy.
fn otros_launchers_en_el_asistente() {
    let a = app("es");
    let st = a.ui.global::<FirstRunState>();
    a.first_run.show(1);
    a.first_run.sources(Ok(shard_ui::first_run::Sources {
        others: vec![
            other(Launcher::Prism, "/p/PrismLauncher"),
            other(Launcher::Atlauncher, "/p/at"),
        ],
        ..Default::default()
    }));
    settle();
    let label = || primary(&a.ui).accessible_label().unwrap_or_default();
    assert_eq!(label(), "Siguiente", "found, but not ticked");
    a.rec.take();
    click(&source_box(&a, "Prism Launcher"));
    click(&source_box(&a, "ATLauncher"));
    assert_eq!(
        a.rec.take(),
        ["plan-other /p/PrismLauncher", "plan-other /p/at"]
    );
    a.first_run
        .other_plan("/p/PrismLauncher", Ok(fixtures::sample_roxy_plan()));
    settle();
    by_label(&a.ui, "Survival con amigos");
    assert_eq!(label(), "Importar");

    // One that is missing is chosen by hand, once.
    click(&by_label(&a.ui, "Elegir carpeta"));
    assert_eq!(a.rec.take(), ["pick-folder"]);
    for _ in 0..2 {
        a.first_run.picked(Ok(other(Launcher::MultiMc, "/p/mmc")));
    }
    settle();
    assert_eq!(a.rec.take()[0], "plan-other /p/mmc");
    assert_eq!(st.get_others().row_count(), 3);
    a.first_run.other_plan("/p/mmc", Ok(Default::default()));

    click(&primary(&a.ui));
    assert_eq!(
        a.rec.take()[1..],
        ["import roxy=false minecraft=false /p/mmc /p/PrismLauncher /p/at"]
    );
    let status = || -> Vec<i32> { st.get_others().iter().map(|o| o.status).collect() };
    a.first_run.importing("/p/mmc");
    assert_eq!(status(), [1, 0, 0]);
    a.first_run.importing("/p/PrismLauncher");
    a.first_run.importing("/p/at");
    a.first_run.source_failed();
    a.first_run.imported(2, no_room());
    settle();
    assert_eq!(status(), [2, 2, 3]);
    assert_eq!(label(), "Reintentar");
    a.rec.take();
    click(&primary(&a.ui));
    assert_eq!(
        a.rec.take()[1..],
        ["import roxy=false minecraft=false /p/at"],
        "only the one that failed"
    );
    a.first_run.importing("/p/at");
    a.first_run.imported(1, None);
    settle();
    assert_eq!(status(), [2, 2, 2]);
    by_label(&a.ui, "3 instancias importadas");
    assert_eq!(label(), "Siguiente");
}

/// The launcher chosen by hand comes in first: the list goes up to it, whatever was ticked below.
fn lo_elegido_a_mano_queda_a_la_vista() {
    let a = app("es");
    a.first_run.show(1);
    a.first_run.sources(Ok(shard_ui::first_run::Sources {
        others: vec![
            other(Launcher::Prism, "/p/PrismLauncher"),
            other(Launcher::Atlauncher, "/p/at"),
        ],
        ..Default::default()
    }));
    resize_physical(&a.ui, 768.0, 480.0);
    settle();
    let plan = |key: &str| {
        a.first_run
            .other_plan(key, Ok(fixtures::sample_roxy_plan()));
        settle();
    };
    for (name, key) in [
        ("Prism Launcher", "/p/PrismLauncher"),
        ("ATLauncher", "/p/at"),
    ] {
        click(&source_box(&a, name));
        plan(key);
    }
    // Its plan comes at once and is as tall as the one that was first: no row changes height.
    a.first_run.picked(Ok(other(Launcher::MultiMc, "/p/mmc")));
    plan("/p/mmc");
    let list = by_id(&a.ui, "txt-title")[0].absolute_position().y + 60.0;
    let head = ElementHandle::find_by_accessible_label(&a.ui, "MultiMC")
        .find(|e| e.accessible_checked().is_some())
        .map(|e| e.absolute_position().y);
    assert!(head.is_some_and(|y| y >= list), "{head:?} above {list}");
}

/// Quitting would cut the import that goes on behind its closed dialog: it asks first.
fn salir_mientras_importa() {
    let a = app("es");
    let _shell = shard_ui::window::Shell::new(&a.ui, lcore::settings::CloseBehavior::Quit, None);
    a.first_run.open_import();
    a.first_run
        .picked(Ok(other(Launcher::Prism, "/p/PrismLauncher")));
    a.first_run.sources(Ok(Default::default()));
    a.ui.global::<FirstRunState>().invoke_run_import();
    a.ui.global::<FirstRunState>().set_import_open(false);
    settle();
    a.ui.invoke_close_requested();
    settle();
    assert!(a.ui.get_close_dialog_open());
    let warning = "Si sales, la importación se corta. Las instancias que ya entraron se quedan.";
    by_label(&a.ui, warning);
    for _ in 0..4 {
        teclado::tab(&a.ui);
    }
    assert_eq!(teclado::focused(&a.ui).unwrap().nombre(), "Salir");
    a.first_run.imported(1, None);
    settle();
    let left = ElementHandle::find_by_accessible_label(&a.ui, warning).count();
    assert_eq!(left, 0);
    teclado::esc(&a.ui);
    assert!(!a.ui.get_close_dialog_open(), "its button changed");
}

/// Without a mouse: the sources are ticked with Enter, and the focus does not stay on a button
/// that is gone, where Esc would no longer close.
fn importar_con_teclado() {
    let a = app("es");
    a.ui.set_route(Route::Instances);
    let st = a.ui.global::<FirstRunState>();
    let tab_to = |name: &str| {
        for _ in 0..8 {
            teclado::tab(&a.ui);
            if teclado::focused(&a.ui).is_some_and(|f| f.nombre() == name) {
                return;
            }
        }
        panic!("Tab does not reach {name}");
    };
    a.first_run.open_import();
    a.first_run.sources(Ok(shard_ui::first_run::Sources {
        others: fixtures::sample_others(),
        ..Default::default()
    }));
    settle();
    a.rec.take();
    let ticked = || -> Vec<bool> { st.get_others().iter().map(|o| o.selected).collect() };
    tab_to("ATLauncher");
    let role = teclado::focused(&a.ui).unwrap().rol;
    assert_eq!(role.to_lowercase(), "checkbox", "it says if it is ticked");
    teclado::enter(&a.ui);
    settle();
    assert_eq!(ticked(), [false, true]);
    assert_eq!(a.rec.take(), ["plan-other /home/user/Juegos/ATLauncher"]);
    teclado::enter(&a.ui);
    settle();
    assert_eq!(ticked(), [false, false]);
    // The question of quitting comes over it, and gives the keyboard back.
    a.ui.set_close_dialog_open(true);
    settle();
    teclado::esc(&a.ui);
    settle();
    assert!(!a.ui.get_close_dialog_open() && st.get_import_open());
    teclado::esc(&a.ui);
    assert!(!st.get_import_open());

    a.first_run.open_import();
    a.first_run.sources(Ok(Default::default()));
    settle();
    a.rec.take();
    tab_to("Elegir carpeta");
    teclado::enter(&a.ui);
    assert_eq!(a.rec.take(), ["pick-folder"]);
    a.first_run.picked(Ok(other(Launcher::PolyMc, "/p/PolyMC")));
    settle();
    teclado::esc(&a.ui);
    assert!(!st.get_import_open(), "Esc after choosing a folder");
}

/// Why an instance is left out is read to its last letter, in the wizard and in the dialog, with
/// the smallest window and a name without spaces.
fn el_motivo_de_omitir_se_lee_entero() {
    let long = "paquete-de-supervivencia-con-amigos-del-verano-".repeat(3);
    let unbroken = "x".repeat(150);
    for lang in ["es", "en"] {
        for wizard in [true, false] {
            let a = app(lang);
            a.ui.window()
                .set_size(slint::LogicalSize::new(960.0, 600.0));
            if wizard {
                a.first_run.show(1);
            } else {
                a.ui.set_route(Route::Instances);
                a.first_run.open_import();
            }
            a.first_run.sources(Ok(shard_ui::first_run::Sources {
                others: vec![other(Launcher::Prism, "/p/PrismLauncher")],
                ..Default::default()
            }));
            a.ui.global::<FirstRunState>().invoke_other_toggled(0, true);
            // The same reason with two endings: painted alike, its end is cut.
            let paint = |why: lcore::notice::Notice| {
                let mut plan = fixtures::sample_prism_plan();
                plan.instances.drain(..3);
                plan.instances[0].mc = "1.21.4".into();
                plan.instances[0].skipped = Some(why);
                a.first_run.other_plan("/p/PrismLauncher", Ok(plan));
                settle();
                assert_eq!(by_id(&a.ui, "skipped").len(), 1);
                let shot = a.ui.window().take_snapshot().unwrap();
                shot.as_bytes().to_vec()
            };
            for id in ["survival-con-amigos-2", &long, &unbroken] {
                let imported = |end| paint(lcore::notice::already_imported(format!("{id}{end}")));
                assert!(
                    imported("a") != imported("w"),
                    "{lang}, wizard: {wizard}, the end of {id} is cut"
                );
            }
            let path = |end| {
                paint(lcore::notice::unreadable_skipped(format!(
                    "/r/{long}/{end}"
                )))
            };
            assert!(path("a") != path("w"), "{lang}, wizard: {wizard}, a path");
        }
    }
}

/// The same import from Instances. It looks again each time it opens, does not touch the mark of
/// the wizard, and closed while it copies it goes on and says how it went.
fn importar_desde_instancias() {
    for fails in [false, true] {
        let a = app("es");
        a.ui.set_route(Route::Instances);
        settle();
        let st = a.ui.global::<FirstRunState>();
        let open = || {
            click(&by_id(&a.ui, "import-others")[0]);
            settle();
            assert!(st.get_import_open());
        };
        let asks = || {
            let asked = a.rec.take();
            assert!(!asked.iter().any(|x| x.starts_with("prefs")), "{asked:?}");
            asked
        };
        open();
        assert_eq!(asks(), ["detect"]);
        a.first_run.sources(Ok(Default::default()));
        settle();
        by_label(&a.ui, "No encontramos otros launchers");
        click(&by_id(&a.ui, "empty-action")[0]);
        assert_eq!(asks(), ["pick-folder"]);
        a.first_run.picked(Err(no_room().unwrap()));
        settle();
        assert_eq!(a.ui.get_toast_message(), "No hay espacio.");
        a.first_run.picked(Ok(other(Launcher::PolyMc, "/p/PolyMC")));
        settle();
        assert_eq!(asks(), ["plan-other /p/PolyMC"], "chosen, it comes ticked");
        a.first_run
            .other_plan("/p/PolyMC", Ok(fixtures::sample_roxy_plan()));
        settle();
        click(&primary(&a.ui));
        assert_eq!(asks(), ["import roxy=false minecraft=false /p/PolyMC"]);
        a.first_run.importing("/p/PolyMC");
        settle();

        // Closed and opened again, it is the same import.
        click(&by_label(&a.ui, "Cerrar"));
        assert!(!st.get_import_open());
        open();
        assert_eq!(asks(), [""; 0]);
        assert_eq!(st.get_others().row_data(0).unwrap().status, 1);
        assert_eq!(primary(&a.ui).accessible_enabled(), Some(false));
        click(&by_label(&a.ui, "Cerrar"));
        if fails {
            a.first_run.source_failed();
        }
        a.first_run.imported(2, no_room().filter(|_| fails));
        settle();
        assert_eq!(asks(), ["reload"]);
        assert_eq!(a.ui.get_toast_error(), fails);
        assert_eq!(
            a.ui.get_toast_message(),
            if fails {
                "No se importó todo. No hay espacio. Para reintentarlo, abre «Importar» en Instancias."
            } else {
                "2 instancias importadas"
            }
        );
        open();
        assert_eq!(asks(), ["detect"]);
        assert_eq!((st.get_others().row_count(), st.get_import_phase()), (0, 0));
    }
}

#[test]
fn fase5() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    // Before `a`: the newest app is the one `doctor::with` and the like reach.
    indice_de_ajustes(&app("es"));
    acento_guardado(&app("es"));
    acento_guardado_sin_usar(&app("es"));
    the_java_description_follows_the_language();
    the_graphite_card_has_its_own_colour(&app("es"));
    let a = app("es");
    ajustes(&a);
    doctor(&a);
    identificar_y_arreglar(&a);
    planes_que_no_arreglan(&a);
    applying_survives_reopening(&a);
    no_success_notice_if_every_fix_failed(&a);
    the_notice_says_why_every_fix_failed_with_the_dialog_closed(&a);
    undo_tells_its_result_with_the_dialog_closed(&a);
    undoing_survives_reopening(&a);
    doctor_con_teclado(&a);
    doctor_en_bedrock(&a);
    primer_arranque(&a);
    avisos_de_importar_en_el_idioma_de_la_interfaz();
    origen_con_su_launcher();
    importar_que_falla();
    lo_que_no_se_puede_leer_se_puede_reintentar();
    saltar_mientras_importa();
    importar_lo_que_quedo_sin_marcar();
    paisaje_del_asistente();
    el_doble_clic_no_pasa_dos_pasos();
    la_lista_sigue_a_lo_que_se_copia();
    el_origen_que_fallo_queda_a_la_vista();
    terminar_sin_cuenta();
    importar_sin_origenes();
    importar_muchas_instancias();
    los_avisos_de_un_origen_se_pliegan();
    cuenta_que_no_entra();
    la_cuenta_offline_no_se_mueve();
    terminar_sin_instancias();
    asistente_con_teclado();
    el_asistente_cabe_en_la_ventana_minima();
    otros_launchers_en_el_asistente();
    lo_elegido_a_mano_queda_a_la_vista();
    el_motivo_de_omitir_se_lee_entero();
    salir_mientras_importa();
    importar_con_teclado();
    importar_desde_instancias();
    memory_warning_is_read_whole();
    the_import_error_follows_the_language();
}
