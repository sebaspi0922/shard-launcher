//! Invariante de la pestaña Contenido del detalle: cuando no queda nada en
//! vuelo, la lista que se ve es la del disco (mismos archivos, mismo estado
//! activado), sea cual sea el orden en que el núcleo ejecuta y contesta las
//! peticiones.
//!
//! El «núcleo» de la prueba guarda el disco en un mapa y cada petición se
//! ejecuta por pasos (la lectura y la escritura de un cambio de estado van
//! separadas, como en `manage.rs::set_enabled`), de modo que dos peticiones
//! pueden intercalarse. La propiedad genera acciones del usuario y pasos del
//! núcleo mezclados.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use shard_ui::controller::{Actions, Controller};
use shard_ui::errors::Failure;
use shard_ui::fixtures;
use shard_ui::inst_content::{ContentActions, InstContent, Item, key};
use shard_ui::instance::InstanceDetail;
use shard_ui::{InstContentState, InstanceTab, MainWindow};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";
const ARCHIVOS: [&str; 3] = ["a.jar", "b.jar", "c.jar"];

struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

/// Semilla fija y sin persistencia, para que CI sea determinista.
fn config(cases: u32) -> Config {
    Config { cases, rng_seed: RngSeed::Fixed(0x53_4841_5244), failure_persistence: None, ..Config::default() }
}

fn failure() -> Failure {
    Failure { kind: "io".into(), cause: None, message: "No se pudo leer o escribir un archivo.".into(), detail: "io: x".into() }
}

fn item(file: &str, enabled: bool) -> Item {
    Item {
        kind: "mod".into(),
        file: file.into(),
        enabled,
        source: "modrinth".into(),
        project_name: None,
        version_number: None,
        size: 1,
        is_dir: false,
    }
}

/// Lo que el núcleo ya empezó a hacer con una petición.
#[derive(Clone, Debug)]
enum Fase {
    Nueva,
    /// Cambio de estado: ya leyó el estado y decidió si renombra.
    Leida(bool),
    /// Ya hecho; falta que la UI reciba la respuesta.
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
    /// Archivo (sin `.disabled`) → activado.
    disco: BTreeMap<String, bool>,
    tareas: Vec<(Peticion, Fase)>,
}

#[derive(Clone, Default)]
struct Falso(Rc<RefCell<Nucleo>>);

impl ContentActions for Falso {
    fn list(&self, _id: &str, seq: u64) {
        self.0.borrow_mut().tareas.push((Peticion::Lista(seq), Fase::Nueva));
    }
    fn icons(&self, _id: &str) {}
    fn icon_image(&self, _url: &str) {}
    fn check_updates(&self, _id: &str) {}
    fn set_enabled(&self, _id: &str, key: &str, enabled: bool) {
        self.0.borrow_mut().tareas.push((Peticion::Cambia { key: key.into(), enabled }, Fase::Nueva));
    }
    fn remove(&self, _id: &str, key: &str, _name: &str) {
        self.0.borrow_mut().tareas.push((Peticion::Quita { key: key.into() }, Fase::Nueva));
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

/// Detalle abierto en Contenido, con el disco dado y la primera lista pedida.
fn app(disco: &[bool]) -> App {
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let nucleo = Falso::default();
    nucleo.0.borrow_mut().disco = ARCHIVOS.iter().zip(disco).map(|(f, e)| (key("mod", f), *e)).collect();
    let rec = fixtures::Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec));
    let content = InstContent::new(&ui, &detail, Box::new(nucleo.clone()));
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Content));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    App { ui, detail, content, nucleo }
}

impl App {
    fn estado(&self) -> InstContentState<'_> {
        self.ui.global::<InstContentState>()
    }

    /// Lo que se ve, por archivo.
    fn visto(&self) -> BTreeMap<String, bool> {
        self.content.items().iter().map(|c| (c.key(), c.enabled)).collect()
    }

    fn disco(&self) -> BTreeMap<String, bool> {
        self.nucleo.0.borrow().disco.clone()
    }

    fn abre_otra_vez(&self) {
        self.detail.select_tab(InstanceTab::Worlds);
        self.detail.select_tab(InstanceTab::Content);
    }

    fn alterna(&self, i: usize, enabled: bool) {
        self.estado().invoke_set_enabled(key("mod", ARCHIVOS[i]).into(), enabled);
    }

    fn quita(&self, i: usize) {
        self.estado().invoke_remove(key("mod", ARCHIVOS[i]).into());
    }

    /// Cuántas cosas puede hacer el núcleo ahora (ejecutar un paso o
    /// contestar).
    fn pendientes(&self) -> usize {
        self.nucleo.0.borrow().tareas.len()
    }

    /// Da un paso con la `i`-ésima petición pendiente (módulo las que hay).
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
                Fase::Hecha(Resultado::Lista(n.disco.iter().map(|(k, e)| item(k.strip_prefix("mod/").unwrap(), *e)).collect()))
            }
            (Peticion::Cambia { key, enabled }, Fase::Nueva) => {
                // Lee el estado; si ya es el pedido, no hace nada.
                match self.nucleo.0.borrow().disco.get(key) {
                    Some(actual) => Fase::Leida(actual != enabled),
                    None => Fase::Hecha(Resultado::Cambio(Err(()))),
                }
            }
            (Peticion::Cambia { key, enabled }, Fase::Leida(renombra)) => {
                let mut n = self.nucleo.0.borrow_mut();
                // El renombrado falla si el archivo ya no está como se leyó.
                let ok = !renombra || n.disco.get(key) == Some(&!enabled);
                if ok && renombra {
                    n.disco.insert(key.clone(), *enabled);
                }
                Fase::Hecha(Resultado::Cambio(if ok { Ok(()) } else { Err(()) }))
            }
            (Peticion::Quita { key }, Fase::Nueva) => {
                let hecho = self.nucleo.0.borrow_mut().disco.remove(key).is_some();
                Fase::Hecha(Resultado::Quitado(if hecho { Ok(()) } else { Err(()) }))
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
                self.content.enabled_set(ID, key, *enabled, r.map_err(|()| failure()));
            }
            (Peticion::Quita { key }, Resultado::Quitado(r)) => {
                let nombre = key.strip_prefix("mod/").unwrap();
                self.content.removed(ID, nombre, r.map_err(|()| failure()));
            }
            (p, r) => unreachable!("{p:?} {r:?}"),
        }
    }

    /// Deja que el núcleo termine todo, en el orden que marquen `ordenes`
    /// (después, en el de llegada).
    fn termina(&self, ordenes: &[usize]) -> Result<(), TestCaseError> {
        let mut ordenes = ordenes.iter().copied();
        for _ in 0..500 {
            if self.pendientes() == 0 {
                return Ok(());
            }
            self.avanza(ordenes.next().unwrap_or(0));
        }
        Err(TestCaseError::fail("el núcleo no termina nunca: peticiones que se reabren sin fin"))
    }
}

#[derive(Clone, Debug)]
enum Paso {
    /// Sale de la pestaña y vuelve (pide la lista otra vez).
    Abrir,
    Alterna(usize, bool),
    Quita(usize),
    /// El núcleo da un paso con una petición.
    Avanza(usize),
}

fn pasos() -> impl Strategy<Value = Vec<Paso>> {
    let n = ARCHIVOS.len();
    prop::collection::vec(
        prop_oneof![
            1 => Just(Paso::Abrir),
            4 => (0..n, any::<bool>()).prop_map(|(i, e)| Paso::Alterna(i, e)),
            1 => (0..n).prop_map(Paso::Quita),
            8 => any::<usize>().prop_map(Paso::Avanza),
        ],
        1..40,
    )
}

fn comprueba(disco: &[bool], pasos: &[Paso], ordenes: &[usize]) -> Result<(), TestCaseError> {
    let a = app(disco);
    for p in pasos {
        match p {
            Paso::Abrir => a.abre_otra_vez(),
            Paso::Alterna(i, e) => a.alterna(*i, *e),
            Paso::Quita(i) => a.quita(*i),
            Paso::Avanza(i) => a.avanza(*i),
        }
    }
    a.termina(ordenes)?;
    prop_assert_eq!(a.visto(), a.disco(), "la lista no es la del disco tras {:?}", pasos);
    Ok(())
}

/// El caso de la ficha: se abre la pestaña y se desactiva un archivo antes de
/// que llegue la lista; el núcleo lee, renombra y la respuesta de la lista (leída
/// antes del renombrado) llega la última.
fn lista_vieja_tras_el_cambio() {
    let a = app(&[true, true, true]);
    a.alterna(0, false);
    // tareas: [lista, cambia]
    a.avanza(0); // lista leída (a.jar activado)
    a.avanza(1); // cambia lee
    a.avanza(1); // cambia renombra
    a.avanza(1); // entrega el cambio
    a.avanza(0); // entrega la lista vieja
    a.termina(&[]).unwrap();
    assert_eq!(a.visto(), a.disco());
    assert_eq!(a.visto().get("mod/a.jar"), Some(&false));
}

/// Doble clic rápido: apagar y volver a encender el mismo archivo.
fn doble_clic_en_el_mismo_archivo() {
    let a = app(&[true, true, true]);
    a.avanza(0);
    a.avanza(0); // lista entregada
    a.alterna(0, false);
    a.alterna(0, true);
    // Los dos cambios leen antes de que cualquiera renombre.
    for _ in 0..4 {
        a.avanza(0);
        a.avanza(1);
    }
    a.termina(&[]).unwrap();
    assert_eq!(a.visto(), a.disco());
    assert_eq!(a.visto().get("mod/a.jar"), Some(&true));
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
    let mut runner = TestRunner::new(config(128));
    let casos = (prop::collection::vec(any::<bool>(), ARCHIVOS.len()), pasos(), prop::collection::vec(any::<usize>(), 0..40));
    runner.run(&casos, |(disco, pasos, ordenes)| comprueba(&disco, &pasos, &ordenes)).unwrap();
}
