//! La UI en inglés de verdad: con idioma `en` y los datos de ejemplo, las
//! pantallas principales no enseñan ninguna clave del ARB (lo que se ve
//! cuando falta una traducción) ni textos de `app_es.arb`.
//!
//! Se leen los textos que llegan a la accesibilidad (etiquetas, que en los
//! `Text` son el propio texto, y placeholders). No se buscan tildes en
//! general: los datos de ejemplo traen nombres en español («Survival con
//! amigos»).

mod comun;
use comun::NoActions;

use std::collections::{BTreeSet, HashMap, HashSet};

use i_slint_backend_testing::ElementRoot;
use shard_ui::accounts::Accounts;
use shard_ui::content::Content;
use shard_ui::controller::Controller;
use shard_ui::doctor::Doctor;
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::{AccountsState, MainWindow, Route, fixtures};
use slint::ComponentHandle;

fn arb(src: &str) -> HashMap<String, String> {
    shard_ui::arb::parse_arb(src).unwrap().into_iter().collect()
}

/// Qué delata un texto sin traducir: una clave del ARB (lo que enseña
/// `@tr` si falta) o un texto de es que no es igual en en (los iguales, como
/// «Mods» o «Java», no cuentan).
struct Delatores {
    keys: HashSet<String>,
    /// (texto en es, clave, solo el comienzo). Si el mensaje lleva
    /// argumentos, cuenta lo de antes del primer `{`.
    es: Vec<(String, String, bool)>,
}

impl Delatores {
    fn new() -> Self {
        let es = arb(include_str!("../i18n/app_es.arb"));
        let en = arb(include_str!("../i18n/app_en.arb"));
        let mut textos = Vec::new();
        for (key, v) in &es {
            if en.get(key) == Some(v) {
                continue;
            }
            let lit = v.split('{').next().unwrap_or("").trim_end();
            // Un comienzo corto («Sin », «Ver ») daría falsos positivos.
            let prefix = lit.chars().count() >= 10;
            if lit == v || prefix {
                textos.push((lit.to_owned(), key.clone(), prefix));
            }
        }
        Delatores {
            keys: es.into_keys().collect(),
            es: textos,
        }
    }

    fn check(&self, text: &str) -> Option<String> {
        let t = text.trim();
        if self.keys.contains(t.trim_end_matches(".zero")) {
            return Some(format!("«{t}» es una clave: falta su traducción"));
        }
        self.es
            .iter()
            .find(|(lit, _, prefix)| t == lit || *prefix && t.starts_with(lit.as_str()))
            .map(|(_, k, _)| format!("«{t}» es el texto en español de {k}"))
    }
}

/// Textos que se ven en la ventana: etiquetas accesibles y placeholders.
fn textos(ui: &MainWindow) -> Vec<String> {
    let mut out = Vec::new();
    for e in ui.root_element().query_descendants().find_all() {
        out.extend(e.accessible_label().map(|s| s.to_string()));
        out.extend(e.accessible_placeholder_text().map(|s| s.to_string()));
        out.extend(e.accessible_description().map(|s| s.to_string()));
    }
    out.retain(|s| !s.trim().is_empty());
    out
}

fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
}

fn platform() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: None,
        },
    )))
    .expect("plataforma");
}

struct App {
    ui: MainWindow,
    _ctl: std::rc::Rc<Controller>,
    _acc: std::rc::Rc<Accounts>,
    content: std::rc::Rc<Content>,
    _servers: std::rc::Rc<Servers>,
    settings: std::rc::Rc<Settings>,
    doctor: std::rc::Rc<Doctor>,
}

fn app() -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let rec = fixtures::Recorder::default();
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let servers = Servers::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    let doctor = Doctor::new(&ui, ctl.clone(), Box::new(rec.clone()));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    ctl.set_account_kind(true);
    ctl.set_instances(fixtures::sample_instances());
    ctl.set_servers(fixtures::sample_servers());
    ctl.set_statuses(fixtures::sample_statuses_all());
    ui.show().unwrap();
    App {
        ui,
        _ctl: ctl,
        _acc: acc,
        content,
        _servers: servers,
        settings,
        doctor,
    }
}

/// Comprueba la pantalla actual y devuelve los problemas con su nombre.
fn revisar(a: &App, d: &Delatores, pantalla: &str, errs: &mut BTreeSet<String>) {
    settle();
    let ts = textos(&a.ui);
    assert!(
        ts.len() > 5,
        "{pantalla}: solo {} textos, ¿no se pintó?",
        ts.len()
    );
    for t in ts {
        if let Some(e) = d.check(&t) {
            errs.insert(format!("{pantalla}: {e}"));
        }
    }
}

fn sin_errores(errs: &BTreeSet<String>) {
    let lines: Vec<_> = errs.iter().map(String::as_str).collect();
    assert!(
        errs.is_empty(),
        "textos sin traducir en inglés ({}):\n{}",
        errs.len(),
        lines.join("\n")
    );
}

#[test]
fn pantallas_principales_en_ingles() {
    platform();
    let d = Delatores::new();
    let a = app();
    let mut errs = BTreeSet::new();

    a.ui.set_route(Route::Home);
    revisar(&a, &d, "Inicio", &mut errs);

    a.ui.set_route(Route::Instances);
    revisar(&a, &d, "Instancias", &mut errs);

    a.ui.set_route(Route::Settings);
    a.settings.loaded(
        a.settings.last_load(),
        Ok(fixtures::sample_values(Some("en"))),
    );
    a.settings.java_listed(Ok(fixtures::sample_javas()));
    a.settings.autostart_loaded(false);
    revisar(&a, &d, "Ajustes", &mut errs);

    a.ui.set_route(Route::Servers);
    revisar(&a, &d, "Servidores", &mut errs);

    a.ui.set_route(Route::Content);
    a.content.shown();
    let s = a.content.search_state();
    a.content.page(
        s.generation(),
        Ok(fixtures::search_page(
            &s.filters,
            0,
            shard_ui::content::PAGE,
        )),
    );
    revisar(&a, &d, "Contenido", &mut errs);

    a.ui.set_route(Route::Instances);
    a.ui.global::<AccountsState>().set_panel_open(true);
    revisar(&a, &d, "Cuentas", &mut errs);
    a.ui.global::<AccountsState>().set_panel_open(false);

    sin_errores(&errs);
}

/// El informe tiene que pasar por la misma conversión que en la aplicación.
/// El ejemplo de paridad ya trae todos los textos resueltos en español.
#[test]
fn doctor_en_ingles() {
    use lcore::doctor::{DoctorInput, DoctorReport, ModFile, analyze};
    use shard_ui::{DoctorState, doctor::Report};
    use slint::Model;

    platform();
    let a = app();
    let input = DoctorInput {
        log_tail: Some("Mod 'Mod Menu' (modmenu) 9.0.0 requires version 0.91.0 or later of fabric-api, which is missing!\nFailed to check session lock".into()),
        memory_mb: 1024,
        total_memory_mb: Some(16384),
        mods: (0..87).map(|i| ModFile { file_name: format!("mod{i}.jar"), enabled: true }).collect(),
        ..Default::default()
    };
    let report = DoctorReport {
        healthy: false,
        diagnoses: analyze(&input),
        crash_excerpt: None,
        crash_report_path: None,
    };
    a.doctor.open("survival-amigos");
    a.doctor.report(1, Ok(Report::localized(&report, "en")));
    let mut errs = BTreeSet::new();
    revisar(&a, &Delatores::new(), "Doctor", &mut errs);
    let items = a.ui.global::<DoctorState>().get_diagnoses();
    let item = |id: &str| {
        items
            .iter()
            .find(|d| d.id == id)
            .unwrap_or_else(|| panic!("falta {id}"))
    };
    let memory = item("low_memory_for_mods");
    assert_eq!(memory.title, "Low memory for this many mods");
    assert!(memory.explanation.contains("87 mods and 1024 MB"));
    assert!(memory.fix.contains("4096 MB"));
    assert_eq!(item("session_lock_corrupted").title, "Leftover world lock");
    assert!(
        item("missing_dependency")
            .explanation
            .contains("fabric-api")
    );
    for t in textos(&a.ui) {
        if [
            "Falta una dependencia",
            "Poca memoria",
            "Quedó un bloqueo",
            "Desactivar el mod",
            "Asignar 4096 MB",
        ]
        .iter()
        .any(|p| t.contains(p))
        {
            errs.insert(format!("Doctor: «{t}» viene del núcleo en español"));
        }
    }
    sin_errores(&errs);
}
