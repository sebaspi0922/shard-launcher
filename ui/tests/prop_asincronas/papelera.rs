//! Papelera: la lista que se ve es la de la última lectura pedida, aunque las
//! respuestas de las anteriores lleguen después.

use std::cell::RefCell;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use shard_ui::TrashState;
use shard_ui::fixtures;
use shard_ui::trash::{Trash, TrashActions, Trashed};
use slint::{ComponentHandle, Model};

use crate::comun;

/// Lo que la papelera pidió al núcleo.
#[derive(Debug, Clone)]
enum Ask {
    List { seq: u64 },
    Purge { ids: Vec<String> },
    Restore { id: String },
}

#[derive(Clone, Default)]
struct Rec(Rc<RefCell<Vec<Ask>>>);

impl TrashActions for Rec {
    fn list(&self, seq: u64) {
        self.0.borrow_mut().push(Ask::List { seq });
    }
    fn restore(&self, trash_id: &str) {
        self.0.borrow_mut().push(Ask::Restore {
            id: trash_id.into(),
        });
    }
    fn purge(&self, trash_ids: &[String]) {
        self.0.borrow_mut().push(Ask::Purge {
            ids: trash_ids.to_vec(),
        });
    }
}

#[derive(Debug, Clone)]
enum Op {
    /// Abre el diálogo (lee la lista).
    Open,
    Close,
    /// «Borrar para siempre» de esa fila (módulo las visibles) y confirma.
    Purge(u8),
    /// «Vaciar papelera» y confirma.
    Empty,
    /// Recupera esa fila (módulo las visibles).
    Restore(u8),
    /// Contesta una lectura de la lista (módulo las abiertas); `true` = bien.
    Listed(u8, bool),
    /// Contesta un borrado o una recuperación (módulo los abiertos).
    Acked(u8, bool),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let actions = prop_oneof![
        2 => Just(Op::Open),
        1 => Just(Op::Close),
        6 => any::<u8>().prop_map(Op::Purge),
        1 => Just(Op::Empty),
        2 => any::<u8>().prop_map(Op::Restore),
    ];
    let answers = prop_oneof![
        6 => (any::<u8>(), prop_oneof![5 => Just(true), 1 => Just(false)])
            .prop_map(|(i, ok)| Op::Listed(i, ok)),
        4 => (any::<u8>(), prop_oneof![5 => Just(true), 1 => Just(false)])
            .prop_map(|(i, ok)| Op::Acked(i, ok)),
    ];
    comun::rounds(actions, answers)
}

fn entry(trash_id: &str) -> Trashed {
    Trashed {
        trash_id: trash_id.into(),
        ..fixtures::trash::sample_trash().remove(0)
    }
}

/// Lectura pedida: lo que había en el disco al pedirla.
struct Read {
    seq: u64,
    snapshot: Vec<String>,
}

/// Para toda mezcla de aperturas, cierres, borrados, vaciados y
/// recuperaciones (cada borrado vuelve a leer la lista al terminar) y
/// respuestas en cualquier orden:
/// - una respuesta que no es de la última lectura pedida no cambia lo que se
///   ve, llegue cuando llegue; la de la última lo deja igual a lo que leyó;
/// - sin nada en camino y con el diálogo abierto, lo que se ve es lo que hay
///   en el disco: una instancia ya borrada para siempre no reaparece.
pub fn lista_de_la_ultima_lectura() {
    comun::run(100, ops(), caso);
}

/// El caso de la queja: un borrado para siempre, otro después, y la respuesta
/// de la primera recarga llega la última; lo ya borrado no vuelve a verse.
pub fn dos_borrados_y_respuesta_vieja() {
    let ops = vec![
        Op::Purge(0),       // trash-0
        Op::Acked(0, true), // pide la lectura 2 (sin trash-0)
        Op::Purge(1),       // la lista aún es la de antes: fila 1 = trash-1
        Op::Acked(0, true), // pide la lectura 3 (sin trash-0 ni trash-1)
        Op::Listed(1, true),
        Op::Listed(0, true), // llega la 2, la vieja
    ];
    caso(ops).unwrap();
}

fn caso(ops: Vec<Op>) -> Result<(), TestCaseError> {
    let (ui, ctl) = comun::shell();
    let rec = Rec::default();
    let trash = Trash::new(&ui, ctl, Box::new(rec.clone()), Box::new(|| fixtures::NOW));
    ui.show().unwrap();
    let st = ui.global::<TrashState>();

    // Lo que hay en el disco, de la más nueva a la más vieja.
    let mut disk: Vec<String> = (0..4).map(|n| format!("trash-{n}")).collect();
    // Lecturas y borrados o recuperaciones sin contestar, y número de la
    // última lectura pedida.
    let mut reads: Vec<Read> = Vec::new();
    let mut acks: Vec<Ask> = Vec::new();
    let mut latest = 0u64;
    // Lo que se espera ver y si la última lectura contestada fue bien.
    let mut shown: Vec<String>;
    let mut last_ok = true;

    let drain =
        |disk: &mut Vec<String>, reads: &mut Vec<Read>, acks: &mut Vec<Ask>, latest: &mut u64| {
            for a in rec.0.borrow_mut().drain(..) {
                match a {
                    Ask::List { seq } => {
                        *latest = seq;
                        reads.push(Read {
                            seq,
                            snapshot: disk.clone(),
                        });
                    }
                    // El núcleo borra al recibir el encargo, antes de contestar.
                    Ask::Purge { ref ids } => {
                        disk.retain(|x| !ids.contains(x));
                        acks.push(a);
                    }
                    // Una recuperación que falla no toca el disco: solo se
                    // aplica al contestar bien.
                    Ask::Restore { .. } => acks.push(a),
                }
            }
        };

    // Diálogo abierto con su primera lectura contestada.
    trash.open();
    drain(&mut disk, &mut reads, &mut acks, &mut latest);
    let first = reads.remove(0);
    listed(&trash, &first, true);
    shown = first.snapshot;

    let visible = || -> Vec<String> {
        let mut v: Vec<String> = st
            .get_items()
            .iter()
            .map(|i| i.trash_id.to_string())
            .collect();
        v.sort();
        v
    };
    let sorted = |v: &[String]| -> Vec<String> {
        let mut v = v.to_vec();
        v.sort();
        v
    };
    let row = |k: u8| {
        let items = st.get_items();
        (items.row_count() > 0).then(|| {
            items
                .row_data(k as usize % items.row_count())
                .unwrap()
                .trash_id
        })
    };

    for op in ops {
        match op {
            Op::Open => {
                trash.open();
                shown.clear(); // vuelve a «cargando»
                last_ok = true;
            }
            Op::Close => st.invoke_close(),
            Op::Purge(k) => {
                if let Some(id) = row(k) {
                    st.invoke_ask_purge(id);
                    st.invoke_confirm();
                }
            }
            Op::Empty => {
                st.invoke_ask_empty();
                st.invoke_confirm();
            }
            Op::Restore(k) => {
                if let Some(id) = row(k) {
                    st.invoke_restore(id);
                }
            }
            Op::Listed(i, ok) => {
                if reads.is_empty() {
                    continue;
                }
                let r = reads.remove(i as usize % reads.len());
                listed(&trash, &r, ok);
                if r.seq == latest {
                    shown = if ok { r.snapshot.clone() } else { vec![] };
                    last_ok = ok;
                }
            }
            Op::Acked(i, ok) => {
                if acks.is_empty() {
                    continue;
                }
                match acks.remove(i as usize % acks.len()) {
                    Ask::Purge { .. } => trash.purged(if ok {
                        Ok(())
                    } else {
                        Err(comun::failure("io"))
                    }),
                    Ask::Restore { id } => {
                        if ok {
                            disk.retain(|x| *x != id);
                        }
                        trash.restored(if ok {
                            Ok(("pruebas-viejas".into(), id))
                        } else {
                            Err(comun::failure("io"))
                        })
                    }
                    Ask::List { .. } => unreachable!(),
                }
            }
        }
        drain(&mut disk, &mut reads, &mut acks, &mut latest);
        prop_assert_eq!(visible(), sorted(&shown), "lista visible tras {:?}", op);
        if trash.is_open() && reads.is_empty() && acks.is_empty() && last_ok {
            prop_assert_eq!(
                visible(),
                sorted(&disk),
                "sin nada en camino, la lista es la del disco tras {:?}",
                op
            );
        }
    }
    Ok(())
}

/// Entrega la respuesta de una lectura: la lista que leyó o un error.
fn listed(t: &Trash, r: &Read, ok: bool) {
    let result = if ok {
        Ok(r.snapshot.iter().map(|id| entry(id)).collect())
    } else {
        Err(comun::failure("io"))
    };
    t.listed_seq(r.seq, result);
}
