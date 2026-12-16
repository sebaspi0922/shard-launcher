//! Invariante de la pestaña Contenido del detalle: cuando no queda nada en
//! vuelo, la lista que se ve es la del disco (mismos archivos, mismo estado
//! activado), sea cual sea el orden en que el núcleo ejecuta y contesta las
//! peticiones.
//!
//! El «núcleo» de la prueba guarda el disco en un mapa y cada petición se
//! ejecuta por pasos (la lectura y la escritura de un cambio de estado van
//! separadas, como en `manage.rs::set_enabled`), de modo que dos peticiones
//! pueden intercalarse. La propiedad genera acciones del usuario y pasos del
//! núcleo mezclados, también fallos al escribir el índice después de renombrar
//! o borrar (el archivo ya cambió pero la petición devuelve error) y, en una
//! instancia Horizon, la exclusión de shaders (activar uno apaga el otro).
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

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
use shard_ui::inst_content::{ContentActions, InstContent, Item};
use shard_ui::instance::InstanceDetail;
use shard_ui::{InstContentState, InstanceTab, MainWindow};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";
/// Claves de los archivos del disco: dos mods y dos shaders.
const ARCHIVOS: [&str; 4] = ["mod/a.jar", "mod/b.jar", "shader/s1.zip", "shader/s2.zip"];

/// Semilla fija y sin persistencia, para que CI sea determinista.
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
    /// Instancia Horizon: activar un shader deja los demás apagados.
    horizon: bool,
    /// Escribir `content.json` falla (disco lleno, permisos…): lo que ya se
    /// renombró o borró queda hecho.
    indice_roto: bool,
    tareas: Vec<(Peticion, Fase)>,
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
    fn check_updates(&self, _id: &str) {}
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

/// Detalle abierto en Contenido, con el disco dado y la primera lista pedida.
/// En Horizon solo puede haber un shader activado (el primero que lo esté).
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

    /// Lo que se ve, por archivo.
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
                Fase::Hecha(Resultado::Lista(
                    n.disco.iter().map(|(k, e)| item(k, *e)).collect(),
                ))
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
                let shader_horizon = n.horizon && key.starts_with("shader/");
                let r = if !renombra {
                    Ok(())
                } else if shader_horizon {
                    // Se elige el shader (o ninguno): no toca el índice.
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
                    // Renombra y después escribe el índice.
                    n.disco.insert(key.clone(), *enabled);
                    if n.indice_roto { Err(()) } else { Ok(()) }
                } else {
                    // El archivo ya no está como se leyó.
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
        Err(TestCaseError::fail(
            "el núcleo no termina nunca: peticiones que se reabren sin fin",
        ))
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
    /// Escribir el índice empieza o deja de fallar.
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

/// El caso de la ficha: se abre la pestaña y se desactiva un archivo antes de
/// que llegue la lista; el núcleo lee, renombra y la respuesta de la lista (leída
/// antes del renombrado) llega la última.
fn lista_vieja_tras_el_cambio() {
    let a = app(false, &[true; 4]);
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
    let a = app(false, &[true; 4]);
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

/// El núcleo renombra el archivo y después falla al escribir el índice: la
/// petición devuelve error con el archivo ya cambiado. La pestaña no puede
/// quedarse con lo contrario del disco.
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

/// Igual al quitar: el archivo se borra y el índice falla.
fn indice_roto_tras_quitar() {
    let a = app(false, &[true; 4]);
    a.termina(&[]).unwrap();
    a.nucleo.0.borrow_mut().indice_roto = true;
    a.quita(1);
    a.termina(&[]).unwrap();
    assert!(!a.disco().contains_key("mod/b.jar"));
    assert_eq!(a.visto(), a.disco());
}

/// Horizon: activar un shader apaga el que estaba elegido. Dos activaciones
/// de shaders distintos en vuelo a la vez, en cualquier orden de ejecución y de
/// respuesta, dejan en la pestaña el mismo y único shader que en el disco.
fn shaders_horizon_concurrentes() {
    // Las 6 formas de intercalar las dos peticiones (cada una: leer,
    // aplicar y contestar) y las dos listas del principio y del final.
    let ordenes: [&[usize]; 6] = [
        &[0, 0, 0, 0, 0, 0],
        &[1, 1, 1, 0, 0, 0],
        &[0, 1, 0, 1, 0, 1],
        &[1, 0, 0, 1, 1, 0],
        &[0, 0, 1, 1, 0, 1],
        &[1, 1, 0, 0, 1, 0],
    ];
    for orden in ordenes {
        // El shader 1 está elegido; el usuario elige el 2 y luego el 1 otra vez
        // y otra vez el 2, sin esperar al núcleo.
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
    // Dos shaders distintos pedidos a la vez (el 1 y el 2 en una instancia sin
    // ninguno elegido) y la lista del final llega la última.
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
