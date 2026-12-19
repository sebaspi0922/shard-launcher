//! Contenido: versiones de la ficha de un proyecto con fichas que se abren y
//! se cierran, cambios de instancia y respuestas en cualquier orden.

use std::cell::RefCell;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use shard_ui::content::{Content, ContentActions, Filters, InstallRequest, Version, VersionsQuery};
use shard_ui::{ContentState, LoadState, Route};
use slint::{ComponentHandle, Model};

use crate::comun;

#[derive(Debug, Clone, PartialEq)]
struct Ask {
    query: VersionsQuery,
    seq: u64,
}

#[derive(Clone, Default)]
struct Rec {
    versions: Rc<RefCell<Vec<Ask>>>,
}

impl ContentActions for Rec {
    fn search(&self, _: &Filters, _: u32, _: u64) {}
    fn versions(&self, query: &VersionsQuery, seq: u64) {
        self.versions.borrow_mut().push(Ask {
            query: query.clone(),
            seq,
        });
    }
    fn install(&self, _: &InstallRequest) {}
    fn load_installed(&self, _: &str) {}
    fn load_worlds(&self, _: &str) {}
    fn load_releases(&self) {}
    fn load_icon(&self, _: &str, _: f32) {}
    fn pick_modpack(&self, _: &str) {}
    fn install_modpack(&self, _: &str, _: Option<&str>, _: Option<&str>, _: u64) {}
}

const PROJECTS: [&str; 3] = ["sodium", "lithium", "iris"];
/// (id, Minecraft, loader) de las instancias de ejemplo.
const INSTANCES: [(&str, &str, &str); 5] = [
    ("survival-amigos", "1.21.4", "fabric"),
    ("create-aeronautica", "1.20.1", "forge"),
    ("vanilla-puro", "1.21.4", "vanilla"),
    ("skyblock-tecnico", "1.21.1", "neoforge"),
    ("quilt-pruebas", "1.21.5", "quilt"),
];

#[derive(Debug, Clone)]
enum Op {
    /// Abre la ficha de un proyecto.
    Open(u8),
    Close,
    /// Elige otra instancia en la ficha.
    Pick(u8),
    /// Sin instancias (o de nuevo las de ejemplo).
    Instances(bool),
    /// Contesta una petición en vuelo (módulo las que hay); `true` = bien.
    Deliver(u8, bool),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let actions = prop_oneof![
        // Muchas aperturas seguidas (sin cerrar) y pocos cambios de instancias:
        // así la respuesta de una ficha llega cuando ya se abrió otra.
        10 => (0..3u8).prop_map(Op::Open),
        1 => Just(Op::Close),
        2 => (0..5u8).prop_map(Op::Pick),
        2 => any::<bool>().prop_map(Op::Instances),
    ];
    let answers = (any::<u8>(), prop_oneof![4 => Just(true), 1 => Just(false)])
        .prop_map(|(i, ok)| Op::Deliver(i, ok));
    comun::rounds(actions, answers)
}

fn versions(q: &VersionsQuery, n: u64) -> Vec<Version> {
    (0..2)
        .map(|i| Version {
            id: format!("{}|{:?}|{:?}|n{n}|{i}", q.project, q.mc, q.loader),
            version_number: format!("0.{i}"),
            mc_versions: vec![],
            loaders: vec![],
            release: "release".into(),
            date_published: "2026-01-01T00:00:00.000".into(),
            file_url: None,
            file_sha1: None,
            file_size: 0,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Loading,
    /// Respuesta número `n`.
    Ready(u64),
    Failed,
}

/// Para toda mezcla de aperturas y cierres de ficha, cambios de instancia y
/// respuestas de versiones en cualquier orden:
/// - las versiones mostradas son siempre las del proyecto y la instancia de la
///   ficha abierta, y de su última petición;
/// - tras cerrar, ninguna respuesta tardía reabre ni toca la ficha;
/// - una ficha en «cargando» siempre tiene su petición vigente en camino
///   (también con otra instancia con los mismos filtros: no se vuelve a pedir).
pub fn versiones_de_la_ficha() {
    comun::run(64, ops(), caso);
}

fn caso(ops: Vec<Op>) -> Result<(), TestCaseError> {
    let (ui, ctl) = comun::shell();
    let rec = Rec::default();
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    ui.show().unwrap();
    ui.set_route(Route::Content);
    ui.invoke_route_changed(Route::Content);
    let s = content.search_state();
    content.page(
        s.generation(),
        Ok(shard_ui::fixtures::search_page(
            &s.filters,
            0,
            shard_ui::content::PAGE,
        )),
    );
    let st = ui.global::<ContentState>();

    let mut asked: Vec<Ask> = Vec::new();
    // Ficha abierta, su proyecto y su consulta (`None` = sin instancia que consultar).
    let (mut open, mut project, mut query) = (false, "", None::<VersionsQuery>);
    // Petición cuya respuesta valdría ahora, y las aún sin contestar.
    let mut current: Option<usize> = None;
    let mut pending: Vec<usize> = Vec::new();
    let mut shown = Shown::Ready(0);
    let mut answers = 0u64;
    for op in ops {
        let before = if matches!(op, Op::Open(_)) {
            None
        } else {
            query.clone()
        };
        match op {
            Op::Open(p) => {
                content.open_sheet(PROJECTS[p as usize]);
                (open, project, current) = (true, PROJECTS[p as usize], None);
            }
            Op::Close if open => {
                st.invoke_sheet_close();
                (open, current) = (false, None);
            }
            Op::Pick(i) if open => st.invoke_sheet_pick_instance(INSTANCES[i as usize].0.into()),
            Op::Instances(on) => ctl.set_instances(if on {
                shard_ui::fixtures::sample_instances()
            } else {
                Vec::new()
            }),
            Op::Deliver(i, ok) => {
                if pending.is_empty() {
                    continue;
                }
                let n = pending.remove(i as usize % pending.len());
                answers += 1;
                let a = asked[n].clone();
                let result = if ok {
                    Ok(versions(&a.query, answers))
                } else {
                    Err(comun::failure("network"))
                };
                content.versions_loaded(a.seq, result);
                if open && current == Some(n) {
                    shown = if ok {
                        Shown::Ready(answers)
                    } else {
                        Shown::Failed
                    };
                }
            }
            Op::Close | Op::Pick(_) => {}
        }
        let changed_sheet = open && matches!(op, Op::Open(_) | Op::Pick(_));
        if changed_sheet {
            // La consulta que corresponde a la instancia que muestra la ficha.
            let instance = st.get_sheet_instance().to_string();
            query = INSTANCES
                .iter()
                .find(|(id, _, _)| *id == instance && ctl.model.borrow().by_id(id).is_some())
                .map(|(_, mc, loader)| VersionsQuery {
                    edition: lcore::instance::Edition::Java,
                    source: "modrinth".into(),
                    project: project.into(),
                    mc: Some((*mc).into()),
                    loader: Some((*loader).into()),
                    instance: None,
                });
        } else if !open {
            query = None;
        }
        let new: Vec<Ask> = rec.versions.borrow_mut().drain(..).collect();
        if !new.is_empty() {
            prop_assert_eq!(
                new.len(),
                1,
                "una sola petición por cambio, tras {:?}: {:?}",
                op,
                new
            );
            prop_assert_eq!(
                Some(&new[0].query),
                query.as_ref(),
                "la petición es de otra ficha o instancia tras {:?}",
                op
            );
            asked.push(new[0].clone());
            pending.push(asked.len() - 1);
            (current, shown) = (Some(asked.len() - 1), Shown::Loading);
        } else if changed_sheet {
            if query.is_none() {
                // Sin instancia que consultar: lista vacía y nada en camino que valga.
                (current, shown) = (None, Shown::Ready(0));
            } else {
                prop_assert_eq!(&query, &before, "otra consulta sin pedirla tras {:?}", op);
            }
        }

        prop_assert_eq!(st.get_sheet_open(), open, "ficha abierta tras {:?}", op);
        if !open {
            prop_assert_eq!(st.get_sheet_versions().row_count(), 0);
            continue;
        }
        let rows: Vec<String> = st
            .get_sheet_versions()
            .iter()
            .map(|v| v.id.to_string())
            .collect();
        let want_state = match shown {
            Shown::Loading => LoadState::Loading,
            Shown::Failed => LoadState::Failed,
            Shown::Ready(_) => LoadState::Ready,
        };
        prop_assert_eq!(
            st.get_sheet_state(),
            want_state,
            "estado de la ficha tras {:?}",
            op
        );
        match shown {
            Shown::Ready(0) | Shown::Loading | Shown::Failed => {
                prop_assert!(rows.is_empty(), "versiones {rows:?} tras {:?}", op)
            }
            Shown::Ready(n) => {
                let q = query.as_ref().expect("lista con consulta");
                prop_assert_eq!(
                    &rows,
                    &versions(q, n)
                        .iter()
                        .map(|v| v.id.clone())
                        .collect::<Vec<_>>(),
                    "versiones tras {:?}",
                    op
                );
            }
        }
        if shown == Shown::Loading {
            prop_assert!(
                current.is_some_and(|c| pending.contains(&c)),
                "cargando sin petición vigente tras {:?}",
                op
            );
        }
    }
    Ok(())
}
