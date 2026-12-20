//! Papelera: the list shown is that of the last read requested, even if the responses of the
//! earlier ones arrive later.

use std::cell::RefCell;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use shard_ui::TrashState;
use shard_ui::fixtures;
use shard_ui::trash::{Trash, TrashActions, Trashed};
use slint::{ComponentHandle, Model};

use crate::comun;

/// What the trash requested from the core.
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
    /// Opens the dialog (reads the list).
    Open,
    Close,
    /// «Borrar para siempre» on that row (modulo the visible ones) and confirms.
    Purge(u8),
    /// «Vaciar papelera» y confirma.
    Empty,
    /// Recovers that row (modulo the visible ones).
    Restore(u8),
    /// Answers a read of the list (modulo the open ones); `true` = ok.
    Listed(u8, bool),
    /// Answers a deletion or a recovery (modulo the open ones).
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

/// Read requested: what was on disk when it was requested.
struct Read {
    seq: u64,
    snapshot: Vec<String>,
}

/// For any mix of openings, closings, deletions, emptyings and recoveries (each deletion
/// reads the list again when it finishes) and responses in any order:
/// - a response that is not from the last read requested does not change what is seen,
///   whenever it arrives; the last one's leaves it equal to what it read;
/// - with nothing on its way and the dialog open, what is seen is what is on disk: an
///   instance already deleted for good does not reappear.
pub fn lista_de_la_ultima_lectura() {
    comun::run(100, ops(), caso);
}

/// The case from the complaint: one delete for good, another after it, and the response of
/// the first reload arrives last; what was already deleted is not seen again.
pub fn dos_borrados_y_respuesta_vieja() {
    let ops = vec![
        Op::Purge(0),       // trash-0
        Op::Acked(0, true), // requests read 2 (without trash-0)
        Op::Purge(1),       // the list is still the earlier one: row 1 = trash-1
        Op::Acked(0, true), // requests read 3 (without trash-0 or trash-1)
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

    // What is on disk, from newest to oldest.
    let mut disk: Vec<String> = (0..4).map(|n| format!("trash-{n}")).collect();
    // Reads and deletions or recoveries not yet answered, and number of the last read
    // requested.
    let mut reads: Vec<Read> = Vec::new();
    let mut acks: Vec<Ask> = Vec::new();
    let mut latest = 0u64;
    // What is expected to be seen and whether the last read answered was ok.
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
                    // The core deletes when it receives the request, before answering.
                    Ask::Purge { ref ids } => {
                        disk.retain(|x| !ids.contains(x));
                        acks.push(a);
                    }
                    // A recovery that fails does not touch the disk: it is only applied when
                    // answered ok.
                    Ask::Restore { .. } => acks.push(a),
                }
            }
        };

    // Dialog open with its first read answered.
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

/// Delivers the response of a read: the list it read or an error.
fn listed(t: &Trash, r: &Read, ok: bool) {
    let result = if ok {
        Ok(r.snapshot.iter().map(|id| entry(id)).collect())
    } else {
        Err(comun::failure("io"))
    };
    t.listed_seq(r.seq, result);
}
