//! Guardar desde Ajustes no pisa lo que otro cambió en `settings.json` (la
//! CLI, el MCP, el diálogo de cierre, otra ventana): solo se escriben los
//! campos que se editaron en la pantalla, y lo que se ve termina siendo lo
//! que hay en el disco.
//!
//! El «núcleo» es un `settings.json` en memoria: `save` lo aplica como lo
//! haría `CoreSettings` y los resultados se entregan después, en orden, como
//! los entrega el backend. Un solo `#[test]`: el backend de pruebas de Slint
//! se inicia una vez por proceso.

mod comun;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::settings::{CloseBehavior, Settings as Disco};
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures;
use shard_ui::settings::{Fields, Settings, SettingsActions, Values};
use shard_ui::settings_backend::CoreSettings;
use shard_ui::window::Shell;
use shard_ui::{MainWindow, SettingsState};
use slint::ComponentHandle;

use comun::{NoActions, by_label, click, settle};

/// Lo que el backend entregaría a la UI.
enum Entrega {
    Cargado(u64, Values),
    Guardado(u64, Values),
    /// El guardado no se pudo escribir (el archivo no cambió).
    Fallo(u64),
}

/// `settings.json` en memoria y la cola de resultados pendientes.
#[derive(Clone, Default)]
struct Nucleo {
    disco: Rc<RefCell<Disco>>,
    cola: Rc<RefCell<VecDeque<Entrega>>>,
    /// Cambios externos hechos hasta ahora y los que ya tenía el último
    /// guardado cuando se aplicó.
    externos: Rc<RefCell<(u32, Option<u32>)>>,
    /// El próximo guardado falla.
    fallar: Rc<Cell<bool>>,
    /// Guardados pedidos desde la última vez que se vació: `true` si se
    /// escribieron.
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
    // Mantiene vivo el controlador.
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

    /// Muestra la ventana: sin eso macOS no expone los botones accesibles.
    fn mostrar(&self) {
        self.ui.show().unwrap();
        settle();
    }

    /// Entrega todo lo pendiente, en orden.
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

    /// Pasa el tiempo: vence la espera de los deslizadores.
    fn esperar(&self) {
        i_slint_backend_testing::testing_backend::mock_elapsed_time(600);
    }

    /// Lo que se ve, como `Values` (sin Azure, que Ajustes no edita).
    fn visto(&self) -> Values {
        let st = self.st();
        Values {
            language: match st.get_language() {
                1 => Some("es".into()),
                2 => Some("en".into()),
                _ => None,
            },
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
            msa_set: false,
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
}

impl Campo {
    /// Los que se guardan tras una espera (deslizadores y texto).
    fn con_espera(self) -> bool {
        matches!(self, Campo::Memoria | Campo::Args | Campo::Concurrencia)
    }
}

/// Escribe en el disco el valor `n` del campo (lo que hace otro proceso, y lo
/// que tiene que quedar si lo edita la UI).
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
    }
}

impl App {
    /// Lo mismo, pero como lo edita la persona en la pantalla.
    fn edita(&self, campo: Campo, n: u8) {
        let mut destino = Disco::default();
        escribe(&mut destino, campo, n);
        let v = Values::from_core(&destino);
        let st = self.st();
        match campo {
            Campo::Idioma => st.invoke_language_changed(n as i32 % 3),
            Campo::Cierre => st.invoke_close_changed(n as i32 % 3),
            Campo::Varias => st.invoke_multiple_changed(v.multiple),
            Campo::Memoria => st.invoke_memory_changed(v.memory_mb as i32),
            Campo::Args => {
                // El texto lo escribe la persona; el callback lo avisa.
                let texto: slint::SharedString = v.jvm_args.join(" ").into();
                st.set_jvm_args(texto.clone());
                st.invoke_jvm_changed(texto);
            }
            Campo::Concurrencia => st.invoke_concurrency_changed(v.concurrency as i32),
            Campo::Actualizaciones => st.invoke_auto_updates_changed(v.check_updates),
        }
    }

    /// ¿Ya se ve el valor `n` del campo? (la persona no «cambia» a lo que ya ve).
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
    /// Otro proceso cambia un campo del archivo.
    Externo(Campo, u8),
    /// Pasa la espera de los deslizadores.
    Espera,
    /// Llegan los resultados pendientes.
    Entrega,
    /// Vuelve a entrar en Ajustes.
    Abre,
    /// El próximo guardado no se puede escribir.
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

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Lo que la persona editó y todavía no está en el disco.
#[derive(Default)]
struct Modelo {
    /// Lo que tiene que haber en el disco: cada cambio externo al momento y
    /// cada edición de la persona cuando se guarda de verdad.
    esperado: Disco,
    /// Editado y aún sin enviar.
    nuevo: Vec<(Campo, u8)>,
    /// Enviado en un guardado que falló, pero el fallo aún no llegó a la
    /// pantalla: todavía no se reenvía.
    fallo_en_camino: Vec<(Campo, u8)>,
    /// Fallo ya entregado: el próximo guardado que se escriba lo lleva.
    fallado: Vec<(Campo, u8)>,
}

impl Modelo {
    /// Un campo editado de nuevo sustituye a lo anterior que tuviera pendiente.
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

    /// Los guardados pedidos desde la última vez, en orden.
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

    /// Llegan los fallos: lo que no se escribió vuelve a pendiente.
    fn entrega(&mut self) {
        self.fallado.append(&mut self.fallo_en_camino);
    }

    /// Hay una edición perdida por un fallo. Reabrir Ajustes entonces la
    /// descarta (la pantalla enseña el disco): se prueba aparte.
    fn con_fallo(&self) -> bool {
        !self.fallado.is_empty() || !self.fallo_en_camino.is_empty()
    }
}

/// Reproduce los pasos y comprueba lo que queda en el disco y en pantalla.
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
                // Sin espera se intenta guardar al momento.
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
    // Un guardado que sí se escribe lleva también lo que falló antes.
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
    // Si el último guardado ya traía lo último que cambió fuera, la pantalla
    // enseña lo que hay en el disco.
    let (externos, vistos) = *a.nucleo.externos.borrow();
    if vistos == Some(externos) || externos == 0 {
        let mut visto = a.visto();
        let mut disco = Values::from_core(&a.nucleo.disco.borrow());
        // Ajustes no edita ni enseña el cliente de Azure.
        visto.msa_set = false;
        disco.msa_set = false;
        prop_assert_eq!(visto, disco, "pantalla al final");
    }
    Ok(())
}

/// Secuencias que la semilla fija no genera y que pisaban un cambio externo:
/// un campo ya escrito pero aún sin confirmar se reenviaba en el guardado
/// siguiente.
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
        // Un fallo viejo no reenvía lo que otro guardado ya escribió.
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

/// Dos guardados seguidos que el núcleo junta en uno escriben los campos de
/// los dos: la pantalla no reenvía el primero.
fn guardados_juntados() {
    let dir = tempfile::tempdir().unwrap();
    // Con un solo hilo las tareas no corren hasta que se avanza el runtime.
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

/// El diálogo de cierre con «Recordar» escribe `close_behavior` sin pasar
/// por Ajustes; después se mueve el deslizador de memoria.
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

/// Lo mismo, pero la ventana pasa la elección por Ajustes: el selector cambia
/// al momento y la elección se escribe en el disco.
fn cierre_recordado_se_ve() {
    let a = app();
    a.externo(Campo::Cierre, 2);
    assert!(a.settings.remember_close(CloseBehavior::Quit));
    assert_eq!(a.st().get_close_behavior(), 2);
    a.entregar();
    assert_eq!(a.nucleo.disco.borrow().close_behavior, CloseBehavior::Quit);
    // La última elección manda, también cuando el selector ya decía eso pero
    // el disco no.
    a.nucleo.disco.borrow_mut().close_behavior = CloseBehavior::Ask;
    assert!(a.settings.remember_close(CloseBehavior::Quit));
    a.entregar();
    assert_eq!(a.nucleo.disco.borrow().close_behavior, CloseBehavior::Quit);
}

/// El diálogo de cierre de verdad (botones de la ventana): al elegir con
/// «Recordar» y con Ajustes abierto, el selector pasa a lo elegido.
fn cierre_recordado_desde_el_dialogo() {
    // SAFETY: un solo hilo de test.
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

/// Ajustes guarda otro campo y, antes de que ese guardado llegue a la
/// pantalla, el diálogo de cierre recuerda «Dejar en segundo plano»: el
/// resultado viejo (con «Preguntar») no deshace la elección, ni en el
/// selector, ni en la ventana, ni en el disco.
fn cierre_recordado_con_guardado_en_vuelo() {
    // SAFETY: un solo hilo de test.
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
    // Editar resuelve el idioma «automático» con el del sistema (en macOS,
    // inglés): se vuelve a español para buscar los botones por su texto.
    a._ctl.set_language("es");
    // Aún sin entregar su resultado (con `close: Ask`), se elige y se recuerda.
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

/// La CLI cambió el cierre y el idioma con Ajustes ya cargado: al abrirlos de
/// nuevo, el selector y la ventana pasan a lo nuevo (no solo el selector).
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

/// Con un guardado de esos campos en curso, la lectura de al abrir (hecha
/// antes de editar) no deshace la edición, ni en el selector ni en la ventana.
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
    assert_eq!(a.st().get_language(), 2);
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

/// Si el guardado falla y se reabre Ajustes, la pantalla enseña lo que hay en
/// el disco y no reenvía la edición perdida.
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
    // La ventana del fixture arranca en «es» y el disco dice «automático»;
    // abrir Ajustes aplica ese «automático», que sale del idioma del sistema
    // (LC_ALL, LC_MESSAGES, LANG). Se fija a español para que el test no
    // dependa de la máquina: el runner de macOS está en inglés.
    // SAFETY: un solo hilo de test.
    unsafe { std::env::set_var("LC_ALL", "es_ES.UTF-8") };
    // 96 casos bastan con esta semilla: atrapan reenviar lo no confirmado en
    // el guardado siguiente (mínimo: Edita(Idioma, 1), Edita(Actualizaciones, _)); los
    // caminos largos van como secuencias fijas. Con 256 pasaba de los 5 s.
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
    guardados_juntados();
}
