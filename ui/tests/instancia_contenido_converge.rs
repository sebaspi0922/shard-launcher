//! Invariant of the detail's Content tab: when nothing is left in flight, the list that is
//! seen is the one on disk (same files, same enabled state), whatever the order in which
//! the core executes and answers the requests.
//!
//! The test's "core" keeps the disk in a map and each request runs in steps (the read and
//! the write of a state change are separate, as in `manage.rs::set_enabled`), so two
//! requests can interleave. The property generates mixed user actions and core steps, also
//! failures when writing the index after renaming or deleting (the file already changed but
//! the request returns an error) and, in a Horizon instance, the shader exclusion (enabling
//! one turns the other off).
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::*;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures;
use shard_ui::inst_content::{ContentActions, InstContent, Item, Update};
use shard_ui::instance::InstanceDetail;
use shard_ui::{InstContentState, InstanceTab, MainWindow};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";
/// Keys of the files on disk: two mods and two shaders.
const ARCHIVOS: [&str; 4] = ["mod/a.jar", "mod/b.jar", "shader/s1.zip", "shader/s2.zip"];

/// Fixed seed and no persistence, so CI is deterministic.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

fn failure() -> Failure {
    Failure {
        kind: "io".into(),
        cause: None,
        message: "No se pudo leer o escribir un archivo.".into(),
        detail: "io: x".into(),
    }
}

fn item(key: &str, enabled: bool) -> Item {
    let (kind, file) = key.split_once('/').unwrap();
    Item {
        kind: kind.into(),
        file: file.into(),
        enabled,
        source: "modrinth".into(),
        project_name: None,
        version_number: None,
        size: 1,
        is_dir: false,
    }
}

/// What the core has already started doing with a request.
#[derive(Clone, Debug)]
enum Fase {
    Nueva,
    /// State change: it already read the state and decided whether to rename.
    Leida(bool),
    /// Already done; the UI has yet to receive the response.
    Hecha(Resultado),
}

#[derive(Clone, Debug)]
enum Resultado {
    Lista(Vec<Item>),
    Cambio(Result<(), ()>),
    Quitado(Result<(), ()>),
}

#[derive(Clone, Debug)]
enum Peticion {
    Lista(u64),
    Cambia { key: String, enabled: bool },
    Quita { key: String },
}

#[derive(Default)]
struct Nucleo {
    /// File (without `.disabled`) → enabled.
    disco: BTreeMap<String, bool>,
    /// Horizon instance: enabling a shader leaves the others off.
    horizon: bool,
    /// Writing `content.json` fails (full disk, permissions...): what was already renamed or
    /// deleted stays done.
    indice_roto: bool,
    tareas: Vec<(Peticion, Fase)>,
    /// Checks for updates requested; each test answers them by hand.
    comprobaciones: Vec<u64>,
}

#[derive(Clone, Default)]
struct Falso(Rc<RefCell<Nucleo>>);

impl ContentActions for Falso {
    fn list(&self, _id: &str, seq: u64) {
        self.0
            .borrow_mut()
            .tareas
            .push((Peticion::Lista(seq), Fase::Nueva));
    }
    fn icons(&self, _id: &str) {}
    fn icon_image(&self, _url: &str) {}
    fn check_updates(&self, _id: &str, seq: u64) {
        self.0.borrow_mut().comprobaciones.push(seq);
    }
    fn set_enabled(&self, _id: &str, key: &str, enabled: bool) {
        self.0.borrow_mut().tareas.push((
            Peticion::Cambia {
                key: key.into(),
                enabled,
            },
            Fase::Nueva,
        ));
    }
    fn remove(&self, _id: &str, key: &str, _name: &str) {
        self.0
            .borrow_mut()
            .tareas
            .push((Peticion::Quita { key: key.into() }, Fase::Nueva));
    }
    fn update(&self, _id: &str, _key: &str, _name: &str) {}
    fn update_all(&self, _id: &str, _keys: &[String]) {}
    fn identify(&self, _id: &str) {}
    fn browse(&self, _id: &str, _kind: &str) {}
}

struct App {
    ui: MainWindow,
    detail: Rc<InstanceDetail>,
    content: Rc<InstContent>,
    nucleo: Falso,
}

/// Detail open on Content, with the given disk and the first list requested. On Horizon
/// there can be only one enabled shader (the first one that is).
fn app(horizon: bool, disco: &[bool]) -> App {
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let mut instancias = fixtures::sample_instances();
    if horizon {
        instancias.iter_mut().find(|r| r.id == ID).unwrap().loader = "horizon".into();
    }
    ctl.set_instances(instancias);
    let nucleo = Falso::default();
    let mut shader_elegido = false;
    nucleo.0.borrow_mut().disco = ARCHIVOS
        .iter()
        .zip(disco)
        .map(|(f, e)| {
            let activo = *e
                && !(horizon
                    && f.starts_with("shader/")
                    && std::mem::replace(&mut shader_elegido, true));
            (f.to_string(), activo)
        })
        .collect();
    nucleo.0.borrow_mut().horizon = horizon;
    let rec = fixtures::Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec));
    let content = InstContent::new(&ui, &detail, Box::new(nucleo.clone()));
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Content));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    App {
        ui,
        detail,
        content,
        nucleo,
    }
}

impl App {
    fn estado(&self) -> InstContentState<'_> {
        self.ui.global::<InstContentState>()
    }

    /// What is seen, per file.
    fn visto(&self) -> BTreeMap<String, bool> {
        self.content
            .items()
            .iter()
            .map(|c| (c.key(), c.enabled))
            .collect()
    }

    fn disco(&self) -> BTreeMap<String, bool> {
        self.nucleo.0.borrow().disco.clone()
    }

    fn abre_otra_vez(&self) {
        self.detail.select_tab(InstanceTab::Worlds);
        self.detail.select_tab(InstanceTab::Content);
    }

    fn alterna(&self, i: usize, enabled: bool) {
        self.estado()
            .invoke_set_enabled(ARCHIVOS[i].into(), enabled);
    }

    fn quita(&self, i: usize) {
        self.estado().invoke_remove(ARCHIVOS[i].into());
    }

    /// How many things the core can do now (run a step or answer).
    fn pendientes(&self) -> usize {
        self.nucleo.0.borrow().tareas.len()
    }

    /// Takes a step with the `i`-th pending request (modulo how many there are).
    fn avanza(&self, i: usize) {
        let n = self.pendientes();
        if n == 0 {
            return;
        }
        let i = i % n;
        let (peticion, fase) = self.nucleo.0.borrow().tareas[i].clone();
        let nueva = match (&peticion, fase) {
            (Peticion::Lista(_), Fase::Nueva) => {
                let n = self.nucleo.0.borrow();
                Fase::Hecha(Resultado::Lista(
                    n.disco.iter().map(|(k, e)| item(k, *e)).collect(),
                ))
            }
            (Peticion::Cambia { key, enabled }, Fase::Nueva) => {
                // Reads the state; if it is already the requested one, it does nothing.
                match self.nucleo.0.borrow().disco.get(key) {
                    Some(actual) => Fase::Leida(actual != enabled),
                    None => Fase::Hecha(Resultado::Cambio(Err(()))),
                }
            }
            (Peticion::Cambia { key, enabled }, Fase::Leida(renombra)) => {
                let mut n = self.nucleo.0.borrow_mut();
                let shader_horizon = n.horizon && key.starts_with("shader/");
                let r = if !renombra {
                    Ok(())
                } else if shader_horizon {
                    // The shader (or none) is chosen: it does not touch the index.
                    if n.disco.contains_key(key) {
                        n.disco
                            .iter_mut()
                            .filter(|(k, _)| k.starts_with("shader/"))
                            .for_each(|(_, e)| *e = false);
                        n.disco.insert(key.clone(), *enabled);
                        Ok(())
                    } else {
                        Err(())
                    }
                } else if n.disco.get(key) == Some(&!enabled) {
                    // Renames and then writes the index.
                    n.disco.insert(key.clone(), *enabled);
                    if n.indice_roto { Err(()) } else { Ok(()) }
                } else {
                    // The file is no longer as it was read.
                    Err(())
                };
                Fase::Hecha(Resultado::Cambio(r))
            }
            (Peticion::Quita { key }, Fase::Nueva) => {
                let mut n = self.nucleo.0.borrow_mut();
                let hecho = n.disco.remove(key).is_some();
                Fase::Hecha(Resultado::Quitado(if hecho && !n.indice_roto {
                    Ok(())
                } else {
                    Err(())
                }))
            }
            (_, Fase::Hecha(r)) => {
                self.nucleo.0.borrow_mut().tareas.remove(i);
                self.entrega(&peticion, r);
                return;
            }
            (p, f) => unreachable!("{p:?} {f:?}"),
        };
        self.nucleo.0.borrow_mut().tareas[i].1 = nueva;
    }

    fn entrega(&self, peticion: &Peticion, r: Resultado) {
        match (peticion, r) {
            (Peticion::Lista(seq), Resultado::Lista(l)) => self.content.listed_seq(ID, *seq, Ok(l)),
            (Peticion::Cambia { key, enabled }, Resultado::Cambio(r)) => {
                self.content
                    .enabled_set(ID, key, *enabled, r.map_err(|()| failure()));
            }
            (Peticion::Quita { key }, Resultado::Quitado(r)) => {
                let nombre = key.split_once('/').unwrap().1;
                self.content.removed(ID, nombre, r.map_err(|()| failure()));
            }
            (p, r) => unreachable!("{p:?} {r:?}"),
        }
    }

    /// Lets the core finish everything, in the order marked by `ordenes` (afterwards, in arrival
    /// order).
    fn termina(&self, ordenes: &[usize]) -> Result<(), TestCaseError> {
        let mut ordenes = ordenes.iter().copied();
        for _ in 0..500 {
            if self.pendientes() == 0 {
                return Ok(());
            }
            self.avanza(ordenes.next().unwrap_or(0));
        }
        Err(TestCaseError::fail(
            "el núcleo no termina nunca: peticiones que se reabren sin fin",
        ))
    }
}

#[derive(Clone, Debug)]
enum Paso {
    /// Leaves the tab and comes back (requests the list again).
    Abrir,
    Alterna(usize, bool),
    Quita(usize),
    /// The core takes a step with a request.
    Avanza(usize),
    /// Writing the index starts or stops failing.
    IndiceRoto(bool),
}

fn pasos() -> impl Strategy<Value = Vec<Paso>> {
    let n = ARCHIVOS.len();
    prop::collection::vec(
        prop_oneof![
            1 => Just(Paso::Abrir),
            4 => (0..n, any::<bool>()).prop_map(|(i, e)| Paso::Alterna(i, e)),
            1 => (0..n).prop_map(Paso::Quita),
            8 => any::<usize>().prop_map(Paso::Avanza),
            1 => any::<bool>().prop_map(Paso::IndiceRoto),
        ],
        1..40,
    )
}

fn comprueba(
    horizon: bool,
    disco: &[bool],
    pasos: &[Paso],
    ordenes: &[usize],
) -> Result<(), TestCaseError> {
    let a = app(horizon, disco);
    for p in pasos {
        match p {
            Paso::Abrir => a.abre_otra_vez(),
            Paso::Alterna(i, e) => a.alterna(*i, *e),
            Paso::Quita(i) => a.quita(*i),
            Paso::Avanza(i) => a.avanza(*i),
            Paso::IndiceRoto(r) => a.nucleo.0.borrow_mut().indice_roto = *r,
        }
    }
    a.termina(ordenes)?;
    prop_assert_eq!(
        a.visto(),
        a.disco(),
        "la lista no es la del disco tras {:?}",
        pasos
    );
    Ok(())
}

/// The case from the detail: the tab is opened and a file is disabled before the list
/// arrives; the core reads, renames and the list response (read before the rename) arrives
/// last.
fn lista_vieja_tras_el_cambio() {
    let a = app(false, &[true; 4]);
    a.alterna(0, false);
    // tareas: [lista, cambia]
    a.avanza(0); // list read (a.jar enabled)
    a.avanza(1); // cambia lee
    a.avanza(1); // cambia renombra
    a.avanza(1); // delivers the change
    a.avanza(0); // entrega la lista vieja
    a.termina(&[]).unwrap();
    assert_eq!(a.visto(), a.disco());
    assert_eq!(a.visto().get("mod/a.jar"), Some(&false));
}

/// Fast double click: turn off and back on the same file.
fn doble_clic_en_el_mismo_archivo() {
    let a = app(false, &[true; 4]);
    a.avanza(0);
    a.avanza(0); // lista entregada
    a.alterna(0, false);
    a.alterna(0, true);
    // Both changes read before either one renames.
    for _ in 0..4 {
        a.avanza(0);
        a.avanza(1);
    }
    a.termina(&[]).unwrap();
    assert_eq!(a.visto(), a.disco());
    assert_eq!(a.visto().get("mod/a.jar"), Some(&true));
}

/// The core renames the file and then fails to write the index: the request returns an
/// error with the file already changed. The tab cannot end up with the opposite of the disk.
fn indice_roto_tras_renombrar() {
    let a = app(false, &[true; 4]);
    a.termina(&[]).unwrap(); // lista inicial
    a.nucleo.0.borrow_mut().indice_roto = true;
    a.alterna(0, false);
    a.termina(&[]).unwrap();
    assert_eq!(
        a.disco().get("mod/a.jar"),
        Some(&false),
        "el falso renombra antes de fallar"
    );
    assert_eq!(a.visto(), a.disco());
}

/// The same when removing: the file is deleted and the index fails.
fn indice_roto_tras_quitar() {
    let a = app(false, &[true; 4]);
    a.termina(&[]).unwrap();
    a.nucleo.0.borrow_mut().indice_roto = true;
    a.quita(1);
    a.termina(&[]).unwrap();
    assert!(!a.disco().contains_key("mod/b.jar"));
    assert_eq!(a.visto(), a.disco());
}

/// Horizon: enabling a shader turns off the one that was chosen. Two activations of
/// different shaders in flight at once, in any order of execution and response, leave the
/// tab with the same single shader as on disk.
fn shaders_horizon_concurrentes() {
    // The 6 ways to interleave the two requests (each one: read, apply and answer) and the
    // two lists at the start and at the end.
    let ordenes: [&[usize]; 6] = [
        &[0, 0, 0, 0, 0, 0],
        &[1, 1, 1, 0, 0, 0],
        &[0, 1, 0, 1, 0, 1],
        &[1, 0, 0, 1, 1, 0],
        &[0, 0, 1, 1, 0, 1],
        &[1, 1, 0, 0, 1, 0],
    ];
    for orden in ordenes {
        // Shader 1 is chosen; the user chooses 2, then 1 again and 2 again, without waiting for
        // the core.
        let a = app(true, &[false, false, true, false]);
        a.alterna(3, true);
        a.alterna(2, true);
        a.alterna(3, true);
        a.termina(orden).unwrap();
        assert_eq!(a.visto(), a.disco(), "orden {orden:?}");
        let activos: Vec<_> = a
            .disco()
            .into_iter()
            .filter(|(k, e)| k.starts_with("shader/") && *e)
            .collect();
        assert_eq!(activos.len(), 1, "orden {orden:?}: {activos:?}");
    }
    // Two different shaders requested at once (1 and 2 in an instance with none chosen) and
    // the list at the end arrives last.
    for orden in [
        [0usize, 1, 0, 1, 0, 1],
        [1, 0, 1, 0, 1, 0],
        [0, 0, 1, 1, 1, 0],
    ] {
        let a = app(true, &[false; 4]);
        a.termina(&[]).unwrap();
        a.alterna(2, true);
        a.alterna(3, true);
        a.termina(&orden).unwrap();
        assert_eq!(a.visto(), a.disco(), "orden {orden:?}");
        assert_eq!(
            a.visto()
                .iter()
                .filter(|(k, e)| k.starts_with("shader/") && **e)
                .count(),
            1
        );
    }
}

/// «Identificar» finishes while the first check for updates is still on its way and starts
/// another one: only the last one counts, whatever the order in which they answer.
fn comprobacion_vieja_de_actualizaciones() {
    let a = app(false, &[true; 4]);
    a.termina(&[]).unwrap();
    a.content.identified(ID, Ok((1, 0)));
    a.termina(&[]).unwrap();
    let seqs = a.nucleo.0.borrow().comprobaciones.clone();
    assert_eq!(seqs.len(), 2, "{seqs:?}");
    let st = a.estado();

    a.content.updates_loaded_seq(ID, seqs[0], Ok(vec![]));
    assert!(st.get_updates_loading(), "the last one has not answered");
    assert_eq!(st.get_status(), "Buscando actualizaciones…");

    let update = Update {
        kind: "mod".into(),
        file: "a.jar".into(),
        project_name: None,
        latest: "2.0".into(),
    };
    a.content.updates_loaded_seq(ID, seqs[1], Ok(vec![update]));
    assert!(!st.get_updates_loading());
    assert_eq!(st.get_updates_count(), 1);

    a.content.updates_loaded_seq(ID, seqs[0], Err(failure()));
    assert_eq!(st.get_updates_count(), 1, "the old one wiped it");
}

#[test]
fn contenido_converge_al_disco() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    lista_vieja_tras_el_cambio();
    doble_clic_en_el_mismo_archivo();
    indice_roto_tras_renombrar();
    indice_roto_tras_quitar();
    shaders_horizon_concurrentes();
    comprobacion_vieja_de_actualizaciones();
    let mut runner = TestRunner::new(config(160));
    let casos = (
        any::<bool>(),
        prop::collection::vec(any::<bool>(), ARCHIVOS.len()),
        pasos(),
        prop::collection::vec(any::<usize>(), 0..40),
    );
    runner
        .run(&casos, |(horizon, disco, pasos, ordenes)| {
            comprueba(horizon, &disco, &pasos, &ordenes)
        })
        .unwrap();
}
