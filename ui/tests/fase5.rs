//! Pruebas de interacción de la fase 5 (Ajustes, Doctor, primer arranque):
//! clics y teclado de verdad sobre la UI; lo que se pide fuera de la UI se
//! apunta (`fixtures::Recorder`) y el test entrega los resultados al
//! controlador, como haría el backend. Las aserciones son sobre lo pedido y
//! sobre el estado de la UI, no sobre píxeles.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
use comun::{by_id, by_label, teclado};

use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use shard_ui::accounts::Accounts;
use shard_ui::controller::{Actions, Controller};
use shard_ui::curseforge::KeyActions;
use shard_ui::doctor::Doctor;
use shard_ui::errors::Failure;
use shard_ui::first_run::FirstRun;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::other_launchers::{Launcher, OtherSource};
use shard_ui::prefs::{AccentMode, UiPrefs};
use shard_ui::settings::Settings;
use shard_ui::theme::Style;
use shard_ui::{
    AccountsState, DoctorState, FirstRunState, LoadState, MainWindow, Notices, Route, SettingsState,
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, Model};

/// Apunta `diagnose` para comprobar que Doctor se abre desde Inicio.
struct Act(Recorder);

impl Actions for Act {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
    fn diagnose(&self, id: &str) {
        self.0.0.borrow_mut().push(format!("diagnose-from-ui {id}"));
        shard_ui::doctor::with(|d| d.open(id));
    }
}

/// Clave de CurseForge (hasta que `Recorder` implemente `KeyActions`).
struct Keys(Recorder);

impl KeyActions for Keys {
    fn check(&self) {}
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
        settings,
        doctor,
        first_run,
        rec,
    }
}

fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(600);
}

/// Botón principal del paso del asistente.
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
    for want in ["settings", "autostart?", "java"] {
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
    assert_eq!(st.get_language(), 1);

    // Idioma: clic en «English» → se guarda y la UI cambia al momento.
    click(&by_label(&a.ui, "English"));
    assert!(last_save(&a.rec).contains("language: Some(\"en\")"));
    assert_eq!(a.ctl.lang(), "en");
    // Los nombres de los estilos siguen al idioma.
    assert_eq!(st.get_styles().row_data(3).unwrap().name, "Landscape");
    click(&by_label(&a.ui, "Español"));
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
    click(&by_label(&a.ui, "English"));
    assert_eq!(a.rec.take(), ["language Some(\"en\")"]);
    assert_eq!(a.ctl.lang(), "en");
    assert_eq!(st.get_language(), 2);
    click(&by_label(&a.ui, "Español"));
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
        st.get_minecraft_tags().split(" · ").count(),
        5,
        "solo las secciones presentes"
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

    // Siguiente → cuenta: las tarjetas abren los diálogos de cuentas.
    click(&primary(&a.ui));
    assert_eq!(st.get_step(), 2);
    assert_eq!(
        by_id(&a.ui, "choice").len(),
        2,
        "Microsoft y offline (sin cuenta Shard)"
    );
    click(&by_label(&a.ui, "Añadir cuenta offline"));
    assert!(a.ui.global::<AccountsState>().get_offline_open());
    a.ui.global::<AccountsState>().set_offline_open(false);
    settle();
    assert_eq!(by_id(&a.ui, "account").len(), 2, "las cuentas añadidas");

    // Siguiente → listo, con el resumen, y «Ir a Shard».
    click(&primary(&a.ui));
    assert_eq!(st.get_step(), 3);
    assert_eq!(a.ui.global::<shard_ui::InstancesState>().get_total(), 5);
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
    a.first_run.importing("minecraft");
    a.first_run.source_failed();
    a.first_run.imported(
        2,
        Some(Failure {
            kind: "io".into(),
            cause: None,
            message: "No hay espacio".into(),
            detail: "d".into(),
        }),
    );
    settle();
    assert_eq!(status(), (2, 3), "the one that failed says so");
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
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, "Reintentar")
            .next()
            .is_none()
    );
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
    let a = app("es");
    ajustes(&a);
    doctor(&a);
    identificar_y_arreglar(&a);
    planes_que_no_arreglan(&a);
    doctor_con_teclado(&a);
    doctor_en_bedrock(&a);
    primer_arranque(&a);
    avisos_de_importar_en_el_idioma_de_la_interfaz();
    origen_con_su_launcher();
    importar_que_falla();
    lo_que_no_se_puede_leer_se_puede_reintentar();
    saltar_mientras_importa();
    importar_lo_que_quedo_sin_marcar();
    otros_launchers_en_el_asistente();
    el_motivo_de_omitir_se_lee_entero();
    salir_mientras_importa();
    importar_con_teclado();
    importar_desde_instancias();
}
