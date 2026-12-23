//! Copias: the list shown is that of the last read requested, even if the responses of the
//! earlier ones arrive later.

use std::cell::RefCell;
use std::rc::Rc;

use lcore::backup::BackupEntry;
use lcore::instance::BackupSettings;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use shard_ui::backups::{BackupActions, Backups, Edited};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::{BackupsState, InstanceTab};
use slint::{ComponentHandle, Model};

use crate::comun;

const INSTANCES: [&str; 3] = ["survival-amigos", "create-aeronautica", "vanilla-puro"];

/// What the tab requested from the core.
#[derive(Debug, Clone)]
enum Ask {
    List { instance: String, seq: u64 },
    Delete { instance: String, id: String },
    Create { instance: String },
}

#[derive(Clone, Default)]
struct Rec(Rc<RefCell<Vec<Ask>>>);

impl BackupActions for Rec {
    fn list(&self, instance: &str, seq: u64) {
        self.0.borrow_mut().push(Ask::List {
            instance: instance.into(),
            seq,
        });
    }
    fn create(&self, instance: &str, _: Option<String>, _: bool) {
        self.0.borrow_mut().push(Ask::Create {
            instance: instance.into(),
        });
    }
    fn set_pinned(&self, _: &str, _: &str, _: bool) {}
    fn set_label(&self, _: &str, _: &str, _: Option<String>) {}
    fn delete(&self, instance: &str, id: &str) {
        self.0.borrow_mut().push(Ask::Delete {
            instance: instance.into(),
            id: id.into(),
        });
    }
    fn restore(&self, _: &str, _: &str, _: bool, _: Option<String>) {}
    fn save_settings(&self, _: &str, _: BackupSettings, _: Edited) {}
}

#[derive(Debug, Clone)]
enum Op {
    /// Opens the Copias tab of an instance (reads the list).
    Open(u8),
    /// Deletes the backup of that row (modulo the visible ones).
    Delete(u8),
    /// Creates a manual backup.
    Create,
    /// Answers a read of the list (modulo the open ones); `true` = ok.
    Listed(u8, bool),
    /// Answers a deletion or a creation (modulo the open ones).
    Acked(u8),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let actions = prop_oneof![
        1 => (0..3u8).prop_map(Op::Open),
        6 => any::<u8>().prop_map(Op::Delete),
        2 => Just(Op::Create),
    ];
    let answers = prop_oneof![
        6 => (any::<u8>(), prop_oneof![5 => Just(true), 1 => Just(false)])
            .prop_map(|(i, ok)| Op::Listed(i, ok)),
        4 => any::<u8>().prop_map(Op::Acked),
    ];
    comun::rounds(actions, answers)
}

fn entry(id: &str) -> BackupEntry {
    BackupEntry {
        id: id.into(),
        ..fixtures::backups::sample_backups().remove(0)
    }
}

/// Read requested: what was on disk when it was requested.
struct Read {
    instance: String,
    seq: u64,
    snapshot: Vec<String>,
}

/// For any mix of tab openings, deletions and creations (each one reads the list again when
/// it finishes) and responses in any order:
/// - a response that is not from the last read requested does not change what is seen,
///   whenever it arrives; the last one's leaves it equal to what it read;
/// - with nothing on its way, what is seen is what is on disk: an already deleted backup
///   does not reappear.
pub fn lista_de_la_ultima_lectura() {
    comun::run(100, ops(), caso);
}

/// The case from the complaint: two deletions in a row and the response of the first
/// reload arrives last; the already deleted backup is not seen again.
pub fn dos_borrados_y_respuesta_vieja() {
    let ops = vec![
        Op::Delete(0),
        Op::Acked(0), // requests read 1 (without copia-0)
        Op::Delete(1),
        Op::Acked(0), // requests read 2 (without copia-0 or copia-1)
        Op::Listed(1, true),
        Op::Listed(0, true), // llega la 1, la vieja
    ];
    caso(ops).unwrap();
}

fn caso(ops: Vec<Op>) -> Result<(), TestCaseError> {
    let (ui, ctl) = comun::shell();
    let detail = InstanceDetail::new(&ui, ctl, Box::new(Recorder::default()));
    let rec = Rec::default();
    let backups = Backups::new(&ui, detail.clone(), Box::new(rec.clone()));
    ui.show().unwrap();
    let st = ui.global::<BackupsState>();

    // What is on disk per instance (from newest to oldest).
    let mut disk: Vec<Vec<String>> = (0..INSTANCES.len())
        .map(|_| (0..4).map(|n| format!("copia-{n}")).collect())
        .collect();
    let mut next = 4;
    let mut current = 0usize;
    // Reads and deletions or creations not yet answered (for these, the instance and the
    // backup created) and number of the last read requested.
    let mut reads: Vec<Read> = Vec::new();
    let mut acks: Vec<(String, Option<String>)> = Vec::new();
    let mut latest = 0u64;
    // What is expected to be seen and whether the last read answered was ok.
    let mut shown: Vec<String>;
    let mut last_ok = true;

    let drain = |disk: &mut Vec<Vec<String>>,
                 reads: &mut Vec<Read>,
                 acks: &mut Vec<(String, Option<String>)>,
                 latest: &mut u64,
                 next: &mut usize| {
        let index = |instance: &str| INSTANCES.iter().position(|x| *x == instance).unwrap();
        for a in rec.0.borrow_mut().drain(..) {
            match a {
                Ask::List { instance, seq } => {
                    *latest = seq;
                    let snapshot = disk[index(&instance)].clone();
                    reads.push(Read {
                        instance,
                        seq,
                        snapshot,
                    });
                }
                // The core deletes and creates when it receives the request, before answering.
                Ask::Delete { instance, id } => {
                    disk[index(&instance)].retain(|x| *x != id);
                    acks.push((instance, None));
                }
                Ask::Create { instance } => {
                    let id = format!("copia-{next}");
                    *next += 1;
                    disk[index(&instance)].insert(0, id.clone());
                    acks.push((instance, Some(id)));
                }
            }
        }
    };

    // Tab open with its first read answered.
    detail.open(INSTANCES[0], Some(InstanceTab::Backups));
    drain(&mut disk, &mut reads, &mut acks, &mut latest, &mut next);
    let first = reads.remove(0);
    listed(&backups, &first, true);
    shown = first.snapshot;

    let visible = || -> Vec<String> {
        let mut v: Vec<String> = st.get_items().iter().map(|i| i.id.to_string()).collect();
        v.sort();
        v
    };
    let sorted = |v: &[String]| -> Vec<String> {
        let mut v = v.to_vec();
        v.sort();
        v
    };

    for op in ops {
        match op {
            Op::Open(i) => {
                let i = i as usize % INSTANCES.len();
                if i != current {
                    current = i;
                    shown.clear();
                    last_ok = true;
                }
                detail.open(INSTANCES[i], Some(InstanceTab::Backups));
            }
            Op::Delete(k) => {
                let items = st.get_items();
                if items.row_count() > 0 {
                    let id = items.row_data(k as usize % items.row_count()).unwrap().id;
                    st.invoke_delete(id);
                }
            }
            Op::Create => st.invoke_create("".into(), false),
            Op::Listed(i, ok) => {
                if reads.is_empty() {
                    continue;
                }
                let r = reads.remove(i as usize % reads.len());
                listed(&backups, &r, ok);
                if r.seq == latest {
                    shown = if ok { r.snapshot.clone() } else { vec![] };
                    last_ok = ok;
                }
            }
            Op::Acked(i) => {
                if acks.is_empty() {
                    continue;
                }
                let (instance, created) = acks.remove(i as usize % acks.len());
                match created {
                    None => backups.deleted(&instance, Ok(())),
                    Some(id) => backups.created(&instance, Ok(entry(&id))),
                }
            }
        }
        drain(&mut disk, &mut reads, &mut acks, &mut latest, &mut next);
        prop_assert_eq!(
            visible(),
            sorted(&shown),
            "lista visible tras {:?} (instancia {})",
            op,
            INSTANCES[current]
        );
        if reads.is_empty() && acks.is_empty() && last_ok {
            prop_assert_eq!(
                visible(),
                sorted(&disk[current]),
                "sin nada en camino, la lista es la del disco tras {:?}",
                op
            );
        }
    }
    Ok(())
}

/// Delivers the response of a read: the list it read or an error.
fn listed(b: &Backups, r: &Read, ok: bool) {
    let result = if ok {
        Ok(r.snapshot.iter().map(|id| entry(id)).collect())
    } else {
        Err(comun::failure("io"))
    };
    b.listed_seq(&r.instance, r.seq, result);
}
