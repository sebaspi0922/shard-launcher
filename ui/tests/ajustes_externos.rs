//! Saving from Settings does not overwrite what someone else changed in `settings.json` (the
//! CLI, the MCP, the close dialog, another window): only the fields that were edited on the
//! screen are written, and what is seen ends up being what is on disk.
//!
//! The "core" is an in-memory `settings.json`: `save` applies it as `CoreSettings` would and
//! the results are delivered afterwards, in order, as the backend delivers them. A single
//! `#[test]`: the Slint test backend starts once per process.

mod comun;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::settings::{CloseBehavior, Settings as Disco};
use lcore::update::UpdateChannel;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures;
use shard_ui::prefs::UiPrefs;
use shard_ui::settings::{Fields, Settings, SettingsActions, Values};
use shard_ui::settings_backend::CoreSettings;
use shard_ui::theme::Style;
use shard_ui::window::Shell;
use shard_ui::{MainWindow, Route, SettingsState};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize};

use comun::{NoActions, by_id, by_label, click, config, drag, edges, settle};

/// What the backend would deliver to the UI.
enum Entrega {
    Cargado(u64, Values),
    Guardado(u64, Values),
    /// The save could not be written (the file did not change).
    Fallo(u64),
}

/// `settings.json` en memoria y la cola de resultados pendientes.
#[derive(Clone, Default)]
struct Nucleo {
    disco: Rc<RefCell<Disco>>,
    cola: Rc<RefCell<VecDeque<Entrega>>>,
    /// External changes made so far and those the last save already had when it was applied.
    externos: Rc<RefCell<(u32, Option<u32>)>>,
    /// The next save fails.
    fallar: Rc<Cell<bool>>,
    /// Saves requested since the last time it was emptied: `true` if they were written.
    guardados: Rc<RefCell<Vec<bool>>>,
}

impl SettingsActions for Nucleo {
    fn load(&self, req: u64) {
        let v = Values::from_core(&self.disco.borrow());
        self.cola.borrow_mut().push_back(Entrega::Cargado(req, v));
    }
    fn save(&self, values: &Values, fields: Fields, seq: u64) {
        if self.fallar.take() {
            self.guardados.borrow_mut().push(false);
            self.cola.borrow_mut().push_back(Entrega::Fallo(seq));
            return;
        }
        self.guardados.borrow_mut().push(true);
        values.apply(&mut self.disco.borrow_mut(), fields);
        let mut e = self.externos.borrow_mut();
        e.1 = Some(e.0);
        let v = Values::from_core(&self.disco.borrow());
        self.cola.borrow_mut().push_back(Entrega::Guardado(seq, v));
    }
    fn list_java(&self) {}
    fn install_java(&self, _: u32, _: u64) {}
    fn load_autostart(&self) {}
    fn set_autostart(&self, _: bool) {}
    fn save_prefs(&self, _: &shard_ui::prefs::UiPrefs) {}
    fn pick_background(&self) {}
    fn image_accent(&self, _: &std::path::Path) {}
    fn copy_text(&self, _: &str) -> bool {
        true
    }
    fn check_update(&self) {}
}

struct App {
    ui: MainWindow,
    settings: Rc<Settings>,
    nucleo: Nucleo,
    // Keeps the controller alive.
    _ctl: Rc<Controller>,
}

fn app() -> App {
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let nucleo = Nucleo::default();
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(nucleo.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    let a = App {
        ui,
        settings,
        nucleo,
        _ctl: ctl,
    };
    a.abrir();
    a.entregar();
    a
}

impl App {
    fn st(&self) -> SettingsState<'_> {
        self.ui.global::<SettingsState>()
    }

    fn abrir(&self) {
        self.settings.open();
    }

    /// Shows the window: without that macOS does not expose the accessible buttons.
    fn mostrar(&self) {
        self.ui.show().unwrap();
        settle();
    }

    /// Delivers everything pending, in order.
    fn entregar(&self) {
        loop {
            let Some(e) = self.nucleo.cola.borrow_mut().pop_front() else {
                break;
            };
            match e {
                Entrega::Cargado(req, v) => self.settings.loaded(req, Ok(v)),
                Entrega::Guardado(seq, v) => self.settings.saved(seq, Ok(v)),
                Entrega::Fallo(seq) => {
                    let falla = Failure {
                        kind: "io".into(),
                        cause: Some("permission_denied".into()),
                        message: "sin permiso".into(),
                        detail: "io/permission_denied".into(),
                    };
                    self.settings.saved(seq, Err(falla));
                }
            }
        }
    }

    /// Time passes: the wait of the sliders expires.
    fn esperar(&self) {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(600);
    }

    /// What is seen, as `Values` (without Azure, which Settings does not edit).
    fn visto(&self) -> Values {
        let st = self.st();
        Values {
            language: Some(st.get_language().to_string()).filter(|l| !l.is_empty()),
            close: match st.get_close_behavior() {
                1 => CloseBehavior::Tray,
                2 => CloseBehavior::Quit,
                _ => CloseBehavior::Ask,
            },
            multiple: st.get_multiple_games(),
            memory_mb: st.get_memory_mb() as u32,
            jvm_args: shard_ui::settings::split_args(&st.get_jvm_args()),
            concurrency: st.get_concurrency() as u32,
            check_updates: st.get_auto_updates(),
            update_channel: if st.get_update_channel() == 1 {
                UpdateChannel::Beta
            } else {
                UpdateChannel::Stable
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Campo {
    Idioma,
    Cierre,
    Varias,
    Memoria,
    Args,
    Concurrencia,
    Actualizaciones,
    Canal,
}

impl Campo {
    /// Those that are saved after a wait (sliders and text).
    fn con_espera(self) -> bool {
        matches!(self, Campo::Memoria | Campo::Args | Campo::Concurrencia)
    }
}

/// Writes value `n` of the field to disk (what another process does, and what must remain
/// if the UI edits it).
fn escribe(s: &mut Disco, campo: Campo, n: u8) {
    match campo {
        Campo::Idioma => {
            s.language =
                [None, Some("es".to_owned()), Some("en".to_owned())][n as usize % 3].clone()
        }
        Campo::Cierre => {
            s.close_behavior =
                [CloseBehavior::Ask, CloseBehavior::Tray, CloseBehavior::Quit][n as usize % 3]
        }
        Campo::Varias => s.allow_multiple_games = n % 2 == 1,
        Campo::Memoria => s.default_memory_mb = 1024 + 512 * (n as u32 % 40),
        Campo::Args => {
            s.default_jvm_args = [
                vec![],
                vec!["-Xss1M".to_owned()],
                vec!["-Xss1M".to_owned(), "-XX:+UseG1GC".to_owned()],
            ][n as usize % 3]
                .clone()
        }
        Campo::Concurrencia => s.max_concurrent_downloads = 1 + (n as usize % 32),
        Campo::Actualizaciones => s.check_updates = n % 2 == 1,
        Campo::Canal => {
            s.update_channel = [UpdateChannel::Stable, UpdateChannel::Beta][n as usize % 2]
        }
    }
}

impl App {
    /// The same, but as the person edits it on the screen.
    fn edita(&self, campo: Campo, n: u8) {
        let mut destino = Disco::default();
        escribe(&mut destino, campo, n);
        let v = Values::from_core(&destino);
        let st = self.st();
        match campo {
            Campo::Idioma => st.invoke_language_changed(["", "es", "en"][n as usize % 3].into()),
            Campo::Cierre => st.invoke_close_changed(n as i32 % 3),
            Campo::Varias => st.invoke_multiple_changed(v.multiple),
            Campo::Memoria => st.invoke_memory_changed(v.memory_mb as i32),
            Campo::Args => {
                // The person types the text; the callback notifies it.
                let texto: slint::SharedString = v.jvm_args.join(" ").into();
                st.set_jvm_args(texto.clone());
                st.invoke_jvm_changed(texto);
            }
            Campo::Concurrencia => st.invoke_concurrency_changed(v.concurrency as i32),
            Campo::Actualizaciones => st.invoke_auto_updates_changed(v.check_updates),
            Campo::Canal => st.invoke_update_channel_changed(n as i32 % 2),
        }
    }

    /// Is value `n` of the field already visible? (the person does not "change" to what they
    /// already see).
    fn ya_se_ve(&self, campo: Campo, n: u8) -> bool {
        let mut destino = Disco::default();
        escribe(&mut destino, campo, n);
        let (nuevo, visto) = (Values::from_core(&destino), self.visto());
        match campo {
            Campo::Idioma => nuevo.language == visto.language,
            Campo::Cierre => nuevo.close == visto.close,
            Campo::Varias => nuevo.multiple == visto.multiple,
            Campo::Memoria => nuevo.memory_mb == visto.memory_mb,
            Campo::Args => nuevo.jvm_args == visto.jvm_args,
            Campo::Concurrencia => nuevo.concurrency == visto.concurrency,
            Campo::Actualizaciones => nuevo.check_updates == visto.check_updates,
            Campo::Canal => nuevo.update_channel == visto.update_channel,
        }
    }

    fn externo(&self, campo: Campo, n: u8) {
        escribe(&mut self.nucleo.disco.borrow_mut(), campo, n);
        self.nucleo.externos.borrow_mut().0 += 1;
    }
}

#[derive(Clone, Debug)]
enum Paso {
    /// La persona cambia un campo en Ajustes.
    Edita(Campo, u8),
    /// Another process changes a field of the file.
    Externo(Campo, u8),
    /// The wait of the sliders passes.
    Espera,
    /// The pending results arrive.
    Entrega,
    /// Vuelve a entrar en Ajustes.
    Abre,
    /// The next save cannot be written.
    Falla,
}

fn campo() -> impl Strategy<Value = Campo> {
    prop::sample::select(vec![
        Campo::Idioma,
        Campo::Cierre,
        Campo::Varias,
        Campo::Memoria,
        Campo::Args,
        Campo::Concurrencia,
        Campo::Actualizaciones,
        Campo::Canal,
    ])
}

fn paso() -> impl Strategy<Value = Paso> {
    prop_oneof![
        4 => (campo(), any::<u8>()).prop_map(|(c, n)| Paso::Edita(c, n)),
        4 => (campo(), any::<u8>()).prop_map(|(c, n)| Paso::Externo(c, n)),
        1 => Just(Paso::Espera),
        2 => Just(Paso::Entrega),
        1 => Just(Paso::Abre),
        1 => Just(Paso::Falla),
    ]
}

/// What the person edited and is not yet on disk.
#[derive(Default)]
struct Modelo {
    /// What must be on disk: each external change right away and each edit by the person when it
    /// is really saved.
    esperado: Disco,
    /// Edited and not yet sent.
    nuevo: Vec<(Campo, u8)>,
    /// Sent in a save that failed, but the failure has not reached the screen yet: it is not
    /// resent yet.
    fallo_en_camino: Vec<(Campo, u8)>,
    /// Failure already delivered: the next save that gets written carries it.
    fallado: Vec<(Campo, u8)>,
}

impl Modelo {
    /// A field edited again replaces whatever earlier edit it had pending.
    fn edita(&mut self, c: Campo, n: u8) {
        for l in [
            &mut self.nuevo,
            &mut self.fallo_en_camino,
            &mut self.fallado,
        ] {
            l.retain(|(k, _)| *k != c);
        }
        self.nuevo.push((c, n));
    }

    /// The saves requested since the last time, in order.
    fn guardados(&mut self, a: &App) {
        for ok in a.nucleo.guardados.take() {
            let enviados: Vec<_> = self.fallado.drain(..).chain(self.nuevo.drain(..)).collect();
            if ok {
                for (c, n) in enviados {
                    escribe(&mut self.esperado, c, n);
                }
            } else {
                self.fallo_en_camino.extend(enviados);
            }
        }
    }

    /// The failures arrive: what was not written goes back to pending.
    fn entrega(&mut self) {
        self.fallado.append(&mut self.fallo_en_camino);
    }

    /// There is an edit lost to a failure. Reopening Settings then discards it (the screen
    /// shows the disk): it is tested separately.
    fn con_fallo(&self) -> bool {
        !self.fallado.is_empty() || !self.fallo_en_camino.is_empty()
    }
}

/// Replays the steps and checks what remains on disk and on screen.
fn comprobar(pasos: &[Paso]) -> Result<(), TestCaseError> {
    let a = app();
    let mut m = Modelo::default();
    for p in pasos {
        match *p {
            Paso::Edita(c, n) => {
                if a.ya_se_ve(c, n) {
                    continue;
                }
                a.edita(c, n);
                m.edita(c, n);
                // Without a wait, it tries to save right away.
                prop_assert!(
                    c.con_espera() || !a.nucleo.guardados.borrow().is_empty(),
                    "no se guardó {:?}",
                    p
                );
            }
            Paso::Externo(c, n) => {
                a.externo(c, n);
                escribe(&mut m.esperado, c, n);
            }
            Paso::Espera => a.esperar(),
            Paso::Entrega => {
                a.entregar();
                m.entrega();
            }
            Paso::Abre if m.con_fallo() => continue,
            Paso::Abre => a.abrir(),
            Paso::Falla => a.nucleo.fallar.set(true),
        }
        m.guardados(&a);
        prop_assert_eq!(&*a.nucleo.disco.borrow(), &m.esperado, "disco tras {:?}", p);
    }
    a.esperar();
    m.guardados(&a);
    // A save that does get written also carries what failed before.
    a.nucleo.fallar.set(false);
    a.entregar();
    m.entrega();
    let n = if a.visto().check_updates { 0 } else { 1 };
    a.edita(Campo::Actualizaciones, n);
    m.edita(Campo::Actualizaciones, n);
    prop_assert_eq!(&*a.nucleo.guardados.borrow(), &[true], "el último guardado");
    m.guardados(&a);
    a.entregar();
    prop_assert_eq!(&*a.nucleo.disco.borrow(), &m.esperado, "disco al final");
    // If the last save already carried the last thing that changed outside, the screen shows
    // what is on disk.
    let (externos, vistos) = *a.nucleo.externos.borrow();
    if vistos == Some(externos) || externos == 0 {
        let disco = Values::from_core(&a.nucleo.disco.borrow());
        prop_assert_eq!(a.visto(), disco, "pantalla al final");
    }
    Ok(())
}

/// Sequences that the fixed seed does not generate and that overwrote an external change: a
/// field already written but not yet confirmed was resent in the next save.
fn secuencias_fijas() {
    use Campo::*;
    use Paso::*;
    let casos: [&[Paso]; 4] = [
        &[
            Edita(Idioma, 1),
            Externo(Idioma, 2),
            Edita(Actualizaciones, 0),
        ],
        &[
            Edita(Memoria, 3),
            Espera,
            Externo(Memoria, 7),
            Edita(Actualizaciones, 0),
        ],
        &[
            Edita(Cierre, 1),
            Externo(Cierre, 2),
            Abre,
            Edita(Actualizaciones, 0),
        ],
        // An old failure does not resend what another save already wrote.
        &[
            Falla,
            Edita(Idioma, 1),
            Edita(Idioma, 2),
            Externo(Idioma, 0),
            Entrega,
            Edita(Actualizaciones, 0),
        ],
    ];
    let fallos: Vec<_> = casos
        .iter()
        .filter_map(|pasos| comprobar(pasos).err().map(|e| format!("{pasos:?}: {e}")))
        .collect();
    assert!(fallos.is_empty(), "{}", fallos.join("\n"));
}

/// Two consecutive saves that the core merges into one write the fields of both: the screen
/// does not resend the first.
fn guardados_juntados() {
    let dir = tempfile::tempdir().unwrap();
    // With a single thread the tasks do not run until the runtime is advanced.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().join("datos")),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let acciones = CoreSettings::new(Backend::new(core.clone(), rt.handle().clone()), "es");
    let mut v = Values::from_core(&rt.block_on(core.settings()));
    let actualiza = v.check_updates;
    v.memory_mb = 8192;
    acciones.save(&v, Fields::MEMORY, 1);
    v.check_updates = !actualiza;
    acciones.save(&v, Fields::CHECK_UPDATES, 2);
    let limite = Instant::now() + Duration::from_secs(20);
    loop {
        rt.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
        let s = rt.block_on(core.settings());
        if s.check_updates != actualiza {
            assert_eq!(
                s.default_memory_mb, 8192,
                "el guardado juntado pierde la memoria"
            );
            break;
        }
        assert!(Instant::now() < limite, "no se guardó");
    }
}

/// The close dialog with «Recordar» writes `close_behavior` without going through Settings;
/// then the memory slider is moved.
fn cierre_recordado_y_memoria() {
    let a = app();
    a.externo(Campo::Cierre, 1);
    a.st().invoke_memory_changed(8192);
    a.esperar();
    a.entregar();
    let disco = a.nucleo.disco.borrow().clone();
    assert_eq!(disco.default_memory_mb, 8192);
    assert_eq!(
        disco.close_behavior,
        CloseBehavior::Tray,
        "la elección recordada se pierde"
    );
    assert_eq!(
        a.st().get_close_behavior(),
        1,
        "el selector sigue en «Preguntar»"
    );
}

/// The same, but the window passes the choice through Settings: the selector changes right
/// away and the choice is written to disk.
fn cierre_recordado_se_ve() {
    let a = app();
    a.externo(Campo::Cierre, 2);
    assert!(a.settings.remember_close(CloseBehavior::Quit));
    assert_eq!(a.st().get_close_behavior(), 2);
    a.entregar();
    assert_eq!(a.nucleo.disco.borrow().close_behavior, CloseBehavior::Quit);
    // The last choice wins, also when the selector already said that but the disk did not.
    a.nucleo.disco.borrow_mut().close_behavior = CloseBehavior::Ask;
    assert!(a.settings.remember_close(CloseBehavior::Quit));
    a.entregar();
    assert_eq!(a.nucleo.disco.borrow().close_behavior, CloseBehavior::Quit);
}

/// The real close dialog (window buttons): when choosing with «Recordar» and with Settings
/// open, the selector switches to what was chosen.
fn cierre_recordado_desde_el_dialogo() {
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("SHARD_TRAY", "1") };
    let a = app();
    let shell = Shell::new(&a.ui, CloseBehavior::Ask, None);
    a.mostrar();
    assert_eq!(a.st().get_close_behavior(), 0);
    click(&by_label(&a.ui, "Cerrar"));
    assert!(a.ui.get_close_dialog_open());
    click(&by_label(&a.ui, "Recordar mi elección"));
    click(&by_label(&a.ui, "Dejar en segundo plano"));
    assert_eq!(
        a.st().get_close_behavior(),
        1,
        "Ajustes sigue enseñando «Preguntar»"
    );
    drop(shell);
}

/// Settings saves another field and, before that save reaches the screen, the close dialog
/// remembers «Dejar en segundo plano»: the old result (with «Preguntar») does not undo the
/// choice, neither in the selector, nor in the window, nor on disk.
fn cierre_recordado_con_guardado_en_vuelo() {
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("SHARD_TRAY", "1") };
    let a = app();
    let avisos = Rc::new(RefCell::new(Vec::new()));
    let visto = avisos.clone();
    a.settings
        .on_close_changed(move |c| visto.borrow_mut().push(c));
    let _shell = Shell::new(&a.ui, CloseBehavior::Ask, None);
    a.mostrar();
    a.edita(Campo::Actualizaciones, 0);
    assert!(
        !a.nucleo.disco.borrow().check_updates,
        "el primer guardado se escribió"
    );
    // Editing resolves the "automatic" language with the system one (on macOS, English): it is
    // set back to Spanish to find the buttons by their text.
    a._ctl.set_language("es");
    // With its result not yet delivered (with `close: Ask`), it is chosen and remembered.
    click(&by_label(&a.ui, "Cerrar"));
    click(&by_label(&a.ui, "Recordar mi elección"));
    click(&by_label(&a.ui, "Dejar en segundo plano"));
    a.entregar();
    assert_eq!(
        a.nucleo.disco.borrow().close_behavior,
        CloseBehavior::Tray,
        "el disco pierde la elección"
    );
    assert_eq!(
        a.st().get_close_behavior(),
        1,
        "el selector vuelve a «Preguntar»"
    );
    assert_eq!(
        avisos.borrow().last(),
        Some(&CloseBehavior::Tray),
        "la ventana vuelve a preguntar al cerrar"
    );
    assert!(!a.nucleo.disco.borrow().check_updates);
}

/// The CLI changed the close behavior and the language with Settings already loaded: when
/// opening them again, the selector and the window switch to the new value (not just the
/// selector).
fn abrir_aplica_lo_de_la_cli() {
    let a = app();
    let avisos = Rc::new(RefCell::new(Vec::new()));
    let visto = avisos.clone();
    a.settings
        .on_close_changed(move |c| visto.borrow_mut().push(c));
    a.externo(Campo::Cierre, 2);
    a.externo(Campo::Idioma, 2);
    a.abrir();
    a.entregar();
    assert_eq!(
        a.st().get_close_behavior(),
        2,
        "el selector no enseña lo de la CLI"
    );
    assert_eq!(
        avisos.borrow().last(),
        Some(&CloseBehavior::Quit),
        "la ventana sigue con el cierre viejo"
    );
    assert_eq!(a._ctl.lang(), "en", "la ventana sigue con el idioma viejo");
}

/// With a save of those fields in progress, the read on open (done before editing) does not
/// undo the edit, neither in the selector nor in the window.
fn abrir_con_guardado_en_curso_no_pisa() {
    let a = app();
    let avisos = Rc::new(RefCell::new(Vec::new()));
    let visto = avisos.clone();
    a.settings
        .on_close_changed(move |c| visto.borrow_mut().push(c));
    a.abrir();
    a.edita(Campo::Cierre, 1);
    a.edita(Campo::Idioma, 2);
    a.entregar();
    assert_eq!(a.st().get_close_behavior(), 1);
    assert_eq!(a.st().get_language(), "en");
    assert_eq!(
        avisos.borrow().last(),
        Some(&CloseBehavior::Tray),
        "la lectura vieja deshace el cierre"
    );
    assert_eq!(a._ctl.lang(), "en", "la lectura vieja deshace el idioma");
    let disco = a.nucleo.disco.borrow().clone();
    assert_eq!(
        (disco.close_behavior, disco.language.as_deref()),
        (CloseBehavior::Tray, Some("en"))
    );
}

/// If the save fails and Settings is reopened, the screen shows what is on disk and does not
/// resend the lost edit.
fn fallo_y_reabrir() {
    let a = app();
    a.nucleo.fallar.set(true);
    a.edita(Campo::Idioma, 1);
    a.entregar();
    assert_eq!(
        a.nucleo.disco.borrow().language,
        None,
        "el guardado fallido no escribe"
    );
    a.abrir();
    a.entregar();
    assert_eq!(
        a.visto().language,
        None,
        "la pantalla no enseña lo que no se guardó"
    );
    a.edita(Campo::Actualizaciones, 0);
    a.entregar();
    assert_eq!(
        a.nucleo.disco.borrow().language,
        None,
        "no se reenvía la edición descartada"
    );
    assert!(!a.nucleo.disco.borrow().check_updates);
}

/// A slider of Settings, once dragged, still goes where the number next to it goes: blur and
/// darkening to the saved preferences, the simultaneous downloads to the value of the CLI and
/// back to the disk after a save that failed. The first press, without the focus, already drags.
fn los_deslizadores_arrastrados_siguen_al_valor() {
    let a = app();
    // The sliders are found by their text: "automatic" would be English on macOS.
    a.externo(Campo::Idioma, 1);
    a.abrir();
    a.entregar();
    // The style with something to blur and darken.
    let prefs = UiPrefs {
        style: Style::Landscape,
        blur: 10.0,
        dim: 0.2,
        ..UiPrefs::default()
    };
    a._ctl.set_prefs(prefs.clone());
    a.abrir();
    a.ui.window().set_size(LogicalSize::new(1280.0, 800.0));
    a.ui.set_route(Route::Settings);
    a.mostrar();
    let slider = |label: &str| {
        by_id(&a.ui, "slider")
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("no slider {label}"))
    };
    let position = |label| {
        let shown = slider(label).accessible_value().unwrap();
        shown.replace(',', ".").parse::<f32>().unwrap()
    };
    let drag = |label, from: f32, to: f32| {
        let s = slider(label);
        let (p, size) = (s.absolute_position(), s.size());
        assert!(
            p.y > 0.0 && p.y + size.height < 800.0,
            "{label} out of view: {p:?}"
        );
        let at = |x: f32| LogicalPosition::new(p.x + size.width * x, p.y + size.height / 2.0);
        let button = PointerEventButton::Left;
        let send = |e| a.ui.window().dispatch_event(e);
        send(WindowEvent::PointerPressed {
            position: at(from),
            button,
        });
        // The page scrolls: it waits a moment before it passes the press on.
        i_slint_backend_testing::testing_backend::mock_elapsed_time(200);
        send(WindowEvent::PointerMoved { position: at(to) });
        send(WindowEvent::PointerReleased {
            position: at(to),
            button,
        });
        settle();
    };

    let scroll = |y| {
        a.settings.scroll_to(y);
        settle();
    };
    scroll(500.0);
    let percents = || {
        let st = a.st();
        [
            (position("Desenfoque"), st.get_blur()),
            (position("Oscurecido"), st.get_dim()),
        ]
    };
    let saved = percents();
    assert!(saved.iter().all(|(at, v)| at == v), "{saved:?}");
    drag("Desenfoque", 0.2, 0.95);
    drag("Oscurecido", 0.2, 0.95);
    assert_eq!(percents(), [(1.0, 1.0); 2], "they follow the pointer");
    a._ctl.set_prefs(prefs);
    a.abrir();
    scroll(500.0);
    assert_eq!(percents(), saved, "the saved preferences");

    scroll(1250.0);
    let downloads = || {
        (
            position("Descargas simultáneas") as i32,
            a.st().get_concurrency(),
        )
    };
    assert_eq!(downloads(), (12, 12));
    drag("Descargas simultáneas", 0.2, 0.95);
    assert_eq!(downloads(), (32, 32), "it follows the pointer");
    a.esperar();
    a.entregar();
    assert_eq!(a.nucleo.disco.borrow().max_concurrent_downloads, 32);
    a.externo(Campo::Concurrencia, 3);
    a.edita(Campo::Actualizaciones, 0);
    a.entregar();
    settle();
    assert_eq!(downloads(), (4, 4), "the value of the CLI");

    a.nucleo.fallar.set(true);
    drag("Descargas simultáneas", 0.2, 0.95);
    assert_eq!(downloads(), (32, 32), "it can still be dragged");
    a.esperar();
    a.entregar();
    a.abrir();
    a.entregar();
    // Opening Settings goes back to the top.
    scroll(1250.0);
    assert_eq!(downloads(), (4, 4), "what is on disk after a failed save");
}

/// The hand drifts a little up or down: the slider still follows it, and the page stays.
fn a_slider_follows_a_drag_that_drifts() {
    let a = app();
    a.ui.window().set_size(LogicalSize::new(1280.0, 720.0));
    a.ui.set_route(Route::Settings);
    a.mostrar();
    a.settings.scroll_to(500.0);
    settle();
    let label = shard_ui::i18n::text("es", "settingsMemory");
    let slider = || {
        by_id(&a.ui, "slider")
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some(label.as_str()))
            .expect("the memory slider")
    };
    let value = || slider().accessible_value().unwrap().parse::<f32>().unwrap();
    let [left, top, right, bottom] = edges(&slider());
    assert!(top > 0.0 && bottom < 700.0, "out of view: {top}");
    let y = (top + bottom) / 2.0;
    let from = (left + (right - left) * 0.9, y);
    drag(&a.ui, from, (left + 2.0, y + 14.0));
    assert_eq!(value(), 1024.0, "the pointer ended at the left edge");
    assert_eq!(edges(&slider())[1], top, "the page scrolled");
}

/// The CLI accepts less memory than the slider offers, and more than this computer has: the box
/// says what is saved.
fn the_memory_box_says_what_is_saved() {
    let a = app();
    a.ui.window().set_size(LogicalSize::new(1280.0, 800.0));
    a.ui.set_route(Route::Settings);
    a.mostrar();
    for (mb, text) in [(512, "0,5 GB"), (32768, "32 GB")] {
        a.nucleo.disco.borrow_mut().default_memory_mb = mb;
        a.abrir();
        a.entregar();
        a.settings.scroll_to(900.0);
        settle();
        assert_eq!(a.st().get_memory_mb(), mb as i32);
        assert!(
            !comun::all_by_label(&a.ui, text).is_empty(),
            "with {mb} MB saved, the box does not say {text}"
        );
    }
}

/// A selector that was used on the screen still follows its setting: what the close dialog
/// remembers, or what the CLI changes, moves it, and the option of before can be chosen again.
fn the_selectors_follow_their_setting_after_a_click() {
    let a = app();
    for (i, (field, before, own, other, own_label, other_label)) in [
        (Campo::Cierre, 1, 0, 1, "Preguntar", "Segundo plano"),
        (Campo::Canal, 0, 1, 0, "Beta", "Estable"),
        (Campo::Idioma, 0, 1, 2, "Español", "English"),
    ]
    .into_iter()
    .enumerate()
    {
        a.externo(field, before);
        a.abrir();
        a.entregar();
        a._ctl.set_language("es");
        a.ui.window().set_size(LogicalSize::new(1280.0, 2600.0));
        a.ui.set_route(Route::Settings);
        a.mostrar();
        let segment = |label: &str| {
            comun::all_by_label(&a.ui, label)
                .into_iter()
                .find(|e| e.accessible_checkable() == Some(true))
                .unwrap_or_else(|| panic!("no segment {label}"))
        };
        // The language is a dropdown.
        let choose = |label: &str| match field {
            Campo::Idioma => comun::pick_language(&a.ui, label),
            _ => click(&segment(label)),
        };
        let marks = |label: &str| match field {
            Campo::Idioma => {
                comun::by_id(&a.ui, "select")[0]
                    .accessible_value()
                    .as_deref()
                    == Some(label)
            }
            _ => segment(label).accessible_checked() == Some(true),
        };
        choose(own_label);
        a.entregar();
        assert!(a.ya_se_ve(field, own), "{field:?}: the click is not saved");
        assert!(marks(own_label));

        // Another place changes it with Settings open; the page reads it with its next save.
        a.externo(field, other);
        a.edita(Campo::Varias, 1 - i as u8 % 2);
        a.entregar();
        a._ctl.set_language("es");
        settle();
        assert!(a.ya_se_ve(field, other), "{field:?}: the state is old");
        assert!(
            marks(other_label),
            "{field:?}: the selector still marks «{own_label}»"
        );
        choose(own_label);
        a.entregar();
        assert!(a.ya_se_ve(field, own), "{field:?}: the click does nothing");
    }
}

#[test]
fn ajustes_externos() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    // The fixture window starts in "es" and the disk says "automatic"; opening Settings applies
    // that "automatic", which comes from the system language (LC_ALL, LC_MESSAGES, LANG). It is
    // fixed to Spanish so the test does not depend on the machine: the macOS runner is in
    // English.
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("LC_ALL", "es_ES.UTF-8") };
    // 96 cases are enough with this seed: they catch resending what is unconfirmed in the next
    // save (minimum: Edita(Idioma, 1), Edita(Actualizaciones, _)); the long paths go as fixed
    // sequences. With 256 it went over 5 s.
    let mut runner = TestRunner::new(config(96));
    runner
        .run(&prop::collection::vec(paso(), 1..16), |pasos| {
            comprobar(&pasos)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    secuencias_fijas();
    cierre_recordado_y_memoria();
    cierre_recordado_se_ve();
    cierre_recordado_desde_el_dialogo();
    cierre_recordado_con_guardado_en_vuelo();
    abrir_aplica_lo_de_la_cli();
    abrir_con_guardado_en_curso_no_pisa();
    fallo_y_reabrir();
    los_deslizadores_arrastrados_siguen_al_valor();
    a_slider_follows_a_drag_that_drifts();
    guardados_juntados();
    the_memory_box_says_what_is_saved();
    the_selectors_follow_their_setting_after_a_click();
}
