//! Screenshots: deleting from the viewer deletes the screenshot that is seen, even if the
//! list is read again with the viewer open (when the game closes new screenshots arrive and
//! the indices shift), and the viewer stays on that screenshot.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::*;

use std::path::PathBuf;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use lcore::world::ScreenshotInfo;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::Screenshots;
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState};
use slint::{ComponentHandle, Model};

const ID: &str = "survival-amigos";

fn captura(nombre: &str) -> ScreenshotInfo {
    ScreenshotInfo {
        file: format!("{nombre}.png"),
        path: PathBuf::from("/tmp/shard-test/screenshots").join(format!("{nombre}.png")),
        size: 1000,
        modified: None,
    }
}

fn lista(nombres: &[&str]) -> Vec<ScreenshotInfo> {
    nombres.iter().map(|n| captura(n)).collect()
}

struct Escena {
    ui: MainWindow,
    rec: Recorder,
    shots: std::rc::Rc<Screenshots>,
    // So they are not released.
    _detail: std::rc::Rc<InstanceDetail>,
    _ctl: std::rc::Rc<Controller>,
}

fn escena() -> Escena {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let shots = Screenshots::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Screenshots));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    settle();
    Escena {
        ui,
        rec,
        shots,
        _detail: detail,
        _ctl: ctl,
    }
}

fn boton(ui: &MainWindow, etiqueta: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, etiqueta)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .last()
        .unwrap_or_else(|| panic!("no hay botón «{etiqueta}»"))
}

/// Name of the screenshot that the confirmation dialog names (its text comes from
/// `items[viewer-index]`).
fn nombrada(ui: &MainWindow) -> Option<String> {
    let st = ui.global::<ScreenshotsState>();
    let i = usize::try_from(st.get_viewer_index()).ok()?;
    st.get_items().row_data(i).map(|f| f.file.to_string())
}

/// What the Recorder records, without the image requests.
fn acciones(rec: &Recorder) -> Vec<String> {
    rec.take()
        .into_iter()
        .filter(|l| !l.starts_with("image "))
        .collect()
}

fn ejemplo() {
    let e = escena();
    let st = e.ui.global::<ScreenshotsState>();
    e.shots.listed(ID, Ok(lista(&["a", "b", "c"])));
    settle();
    e.shots.view(1);
    assert_eq!(nombrada(&e.ui).as_deref(), Some("b.png"));

    // A new screenshot arrives at the start with the viewer open.
    e.shots.listed(ID, Ok(lista(&["n", "a", "b", "c"])));
    settle();
    assert!(st.get_viewer_open());
    assert_eq!(
        nombrada(&e.ui).as_deref(),
        Some("b.png"),
        "el diálogo nombra la que se ve"
    );

    e.rec.take();
    click(&boton(&e.ui, "Eliminar"));
    settle();
    assert!(st.get_confirm_delete());
    click(&boton(&e.ui, "Eliminar"));
    settle();
    assert_eq!(acciones(&e.rec), [format!("delete-screenshot {ID} b.png")]);

    // If the one being seen is no longer there when listing again, the viewer closes and there
    // is nothing left to delete.
    e.shots.listed(ID, Ok(lista(&["n", "a", "c"])));
    settle();
    assert!(!st.get_viewer_open());
    assert!(!st.get_confirm_delete());
    st.invoke_delete();
    assert_eq!(acciones(&e.rec), Vec::<String>::new());
}

#[derive(Clone, Debug)]
enum Op {
    /// Reads the list again: these names (indices of the common base), in this order.
    Lista(Vec<usize>),
    Ver(usize),
    Borrar,
    /// The core confirms the oldest pending deletion.
    Confirma,
}

const FONDO: usize = 8;

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let lista = Just((0..FONDO).collect::<Vec<_>>())
        .prop_shuffle()
        .prop_flat_map(|todos| (Just(todos), 0..=FONDO))
        .prop_map(|(mut todos, n)| {
            todos.truncate(n);
            Op::Lista(todos)
        });
    let op = prop_oneof![
        3 => lista,
        3 => (0..FONDO + 1).prop_map(Op::Ver),
        2 => Just(Op::Borrar),
        1 => Just(Op::Confirma),
    ];
    prop::collection::vec(op, 1..25)
}

fn nombre(i: usize) -> String {
    format!("c{i}")
}

/// The screenshot being seen, read from outside: «Abrir con el visor del sistema» opens
/// `viewing`.
fn se_ve(e: &Escena) -> Option<String> {
    let st = e.ui.global::<ScreenshotsState>();
    e.rec.take();
    st.invoke_open_file();
    let linea = acciones(&e.rec).pop()?;
    let ruta = linea.strip_prefix("open ")?.to_owned();
    let ruta = PathBuf::from(ruta);
    Some(ruta.file_name().unwrap().to_str().unwrap().to_owned())
}

fn secuencia(ops: &[Op]) -> Result<(), TestCaseError> {
    let e = escena();
    let st = e.ui.global::<ScreenshotsState>();
    let mut actual: Vec<usize> = (0..FONDO).collect();
    let nombres =
        |l: &[usize]| -> Vec<ScreenshotInfo> { l.iter().map(|i| captura(&nombre(*i))).collect() };
    e.shots.listed(ID, Ok(nombres(&actual)));
    settle();
    let mut pendientes: Vec<String> = Vec::new();

    for op in ops {
        let antes = se_ve(&e);
        match op {
            Op::Lista(l) => {
                actual = l.clone();
                e.shots.listed(ID, Ok(nombres(&actual)));
            }
            Op::Ver(i) => e.shots.view(*i as i32),
            // The delete button only exists with the viewer open.
            Op::Borrar if st.get_viewer_open() => {
                e.rec.take();
                st.invoke_delete();
                let ve = antes.as_ref().expect("visor abierto sin captura");
                prop_assert_eq!(
                    acciones(&e.rec),
                    vec![format!("delete-screenshot {ID} {ve}")],
                    "se pide borrar la que se ve"
                );
                pendientes.push(ve.clone());
            }
            Op::Borrar => {}
            Op::Confirma => {
                if !pendientes.is_empty() {
                    let f = pendientes.remove(0);
                    actual.retain(|i| format!("{}.png", nombre(*i)) != f);
                    e.shots.deleted(ID, &f, Ok(()));
                }
            }
        }
        settle();
        // What the viewer shows is what is seen, and it is in the list.
        let ve = se_ve(&e);
        let filas: Vec<String> = st.get_items().iter().map(|f| f.file.to_string()).collect();
        let esperadas: Vec<String> = actual
            .iter()
            .map(|i| format!("{}.png", nombre(*i)))
            .collect();
        prop_assert_eq!(&filas, &esperadas, "tras {:?}", op);
        if let Some(ve) = &ve {
            let en_el_visor = nombrada(&e.ui);
            prop_assert_eq!(
                en_el_visor.as_ref(),
                Some(ve),
                "tras {:?}: el visor y el diálogo nombran la que se ve",
                op
            );
        }
        if st.get_viewer_open() {
            prop_assert!(ve.is_some(), "tras {:?}: visor abierto sin captura", op);
        }
    }
    Ok(())
}

#[test]
fn borrar_en_el_visor_borra_la_captura_que_se_ve() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    ejemplo();
    let config = Config {
        cases: 16,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    };
    TestRunner::new(config)
        .run(&ops(), |o| secuencia(&o))
        .unwrap();
}
