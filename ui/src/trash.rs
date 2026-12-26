//! Instance trash (trash_dialog.dart): recover or delete forever (with confirmation), empty
//! it and how many days each one has left. The core deletes only what is over 30 days old.
//!
//! [`Trash`] runs on the UI thread and copies the state to `TrashState`; the work with the
//! core is done by a [`TrashActions`] that delivers with [`post`].

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::accounts::fill;
use crate::backend::Backend;
use crate::controller::{Controller, sync};
use crate::errors::Failure;
use crate::instances::{Record, display_meta};
use crate::{MainWindow, TrashItem, TrashState, art, i18n};

/// Days an instance spends in the trash (`kTrashRetentionDays`).
pub const RETENTION_DAYS: i64 = 30;

/// An instance in the trash (`TrashedView`).
#[derive(Clone, Debug, PartialEq)]
pub struct Trashed {
    pub trash_id: String,
    pub instance: Record,
    /// Segundos Unix.
    pub deleted_at: i64,
}

impl From<lcore::instance::TrashedInstance> for Trashed {
    fn from(t: lcore::instance::TrashedInstance) -> Self {
        Self {
            trash_id: t.trash_id,
            instance: Record::from(t.instance),
            deleted_at: t.deleted_at,
        }
    }
}

/// Days it has left before deleting itself: 30 minus the whole days since it was deleted,
/// between 0 and 30.
pub fn days_left(deleted_at: i64, now: i64) -> i64 {
    (RETENTION_DAYS - (now - deleted_at) / 86_400).clamp(0, RETENTION_DAYS)
}

/// What is being done (Flutter's `_busy`: an id or `'*'`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Busy {
    One(String),
    All,
}

/// What the dialog requests outside the UI.
pub trait TrashActions {
    /// → [`Trash::listed_seq`] with the same `seq`.
    fn list(&self, seq: u64);
    /// Recupera, recarga la lista de instancias y → [`Trash::restored`].
    fn restore(&self, trash_id: &str);
    /// Deletes one by one (stops at the first error) → [`Trash::purged`].
    fn purge(&self, trash_ids: &[String]);
}

thread_local! {
    static TRASH: RefCell<Option<Rc<Trash>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the trash controller.
pub fn post(f: impl FnOnce(&Trash) + Send + 'static) {
    crate::slot::post_to(&TRASH, move |x| f(x));
}

/// `f` with the trash controller, already on the UI thread.
pub fn with(f: impl FnOnce(&Trash)) {
    crate::slot::with_slot(&TRASH, |x| f(x));
}

/// Lista: cargando, lista o error.
#[derive(Clone, Debug, PartialEq)]
enum List {
    Loading,
    Ready(Vec<Trashed>),
    Failed(Failure),
}

struct State {
    open: bool,
    list: List,
    busy: Option<Busy>,
    /// Pending confirmation of «Borrar para siempre».
    confirm: Option<Vec<String>>,
    /// How many times the dialog was opened, and in which one the operation in progress
    /// started: a late result does not close or navigate from another opening.
    session: u64,
    busy_session: u64,
    /// Number of the last list read requested: only its answer is painted, the earlier ones
    /// (which may have read before a deletion) are discarded, whenever they arrive.
    list_seq: u64,
}

pub struct Trash {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn TrashActions>,
    now: Box<dyn Fn() -> i64>,
    state: RefCell<State>,
    /// Kept for the whole life of the dialog: a new model would recreate the rows and the button
    /// with the focus with them.
    rows: Rc<VecModel<TrashItem>>,
}

impl Trash {
    /// Creates the controller and registers it for [`post`]. `now`: Unix seconds.
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        actions: Box<dyn TrashActions>,
        now: Box<dyn Fn() -> i64>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            now,
            state: RefCell::new(State {
                open: false,
                list: List::Loading,
                busy: None,
                confirm: None,
                session: 0,
                busy_session: 0,
                list_seq: 0,
            }),
            rows: Rc::default(),
        });
        TRASH.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<TrashState>();
        st.set_items(ModelRc::from(me.rows.clone()));
        on!(me, st, on_close, |t| t.close());
        on!(me, st, on_restore, |t, id| t.restore(&id));
        on!(me, st, on_ask_purge, |t, id| t.ask_purge(Some(id.as_str())));
        on!(me, st, on_ask_empty, |t| t.ask_purge(None));
        on!(me, st, on_confirm, |t| t.confirm());
        on!(me, st, on_cancel_confirm, |t| {
            t.state.borrow_mut().confirm = None;
            t.refresh();
        });
        me
    }

    fn lang(&self) -> String {
        self.shell.lang()
    }

    pub fn is_open(&self) -> bool {
        self.state.borrow().open
    }

    /// Opens the trash and requests the list.
    /// The operation in progress (if there is one) continues: another cannot be started.
    pub fn open(&self) {
        {
            let mut s = self.state.borrow_mut();
            s.open = true;
            s.list = List::Loading;
            s.confirm = None;
            s.session += 1;
        }
        self.request_list();
        self.refresh();
    }

    /// Requests the list again. Only the last requested answer counts.
    fn request_list(&self) {
        let seq = {
            let mut s = self.state.borrow_mut();
            s.list_seq += 1;
            s.list_seq
        };
        self.actions.list(seq);
    }

    pub fn close(&self) {
        let mut s = self.state.borrow_mut();
        s.open = false;
        s.confirm = None;
        drop(s);
        self.refresh();
    }

    /// [`Self::listed_seq`] with the last read requested.
    pub fn listed(&self, r: Result<Vec<Trashed>, Failure>) {
        let seq = self.state.borrow().list_seq;
        self.listed_seq(seq, r);
    }

    /// Result of [`TrashActions::list`], with the `seq` of its request: if another read was
    /// already requested, this answer does not count.
    pub fn listed_seq(&self, seq: u64, r: Result<Vec<Trashed>, Failure>) {
        let mut s = self.state.borrow_mut();
        if seq != s.list_seq {
            return;
        }
        s.list = r.map_or_else(List::Failed, List::Ready);
        drop(s);
        self.refresh();
    }

    fn items(&self) -> Vec<Trashed> {
        match &self.state.borrow().list {
            List::Ready(l) => l.clone(),
            _ => Vec::new(),
        }
    }

    fn restore(&self, trash_id: &str) {
        if self.state.borrow().busy.is_some() {
            return;
        }
        {
            let mut s = self.state.borrow_mut();
            s.busy = Some(Busy::One(trash_id.to_owned()));
            s.busy_session = s.session;
        }
        self.actions.restore(trash_id);
        self.refresh();
    }

    /// Resultado de [`TrashActions::restore`]: `(id, nombre)` recuperada.
    pub fn restored(&self, r: Result<(String, String), Failure>) {
        let same_session = {
            let mut s = self.state.borrow_mut();
            s.busy = None;
            s.open && s.busy_session == s.session
        };
        match r {
            Ok((id, name)) => {
                self.shell.toast(
                    &fill(&i18n::text(&self.lang(), "trashRestored"), &name),
                    false,
                );
                if same_session {
                    self.close();
                    self.shell.open_instance(&id, None);
                } else if self.is_open() {
                    // Another opening: its read may have been before the recovery and still show
                    // the instance.
                    self.request_list();
                    self.refresh();
                }
            }
            Err(f) => {
                self.shell.toast(&f.message, true);
                // It may no longer be there: recovered or deleted from outside.
                if self.is_open() {
                    self.request_list();
                }
                self.refresh();
            }
        }
    }

    /// «Borrar para siempre» of a row (`Some`) or «Vaciar papelera»: asks for confirmation.
    fn ask_purge(&self, trash_id: Option<&str>) {
        let ids: Vec<String> = match trash_id {
            Some(id) => vec![id.to_owned()],
            None => self.items().into_iter().map(|t| t.trash_id).collect(),
        };
        if ids.is_empty() || self.state.borrow().busy.is_some() {
            return;
        }
        self.state.borrow_mut().confirm = Some(ids);
        self.refresh();
    }

    fn confirm(&self) {
        let Some(ids) = self.state.borrow_mut().confirm.take() else {
            return;
        };
        {
            let mut s = self.state.borrow_mut();
            s.busy = Some(if ids.len() == 1 {
                Busy::One(ids[0].clone())
            } else {
                Busy::All
            });
            s.busy_session = s.session;
        }
        self.actions.purge(&ids);
        self.refresh();
    }

    /// Resultado de [`TrashActions::purge`]: vuelve a leer la lista.
    pub fn purged(&self, r: Result<(), Failure>) {
        self.state.borrow_mut().busy = None;
        if let Err(f) = r {
            self.shell.toast(&f.message, true);
        }
        if self.is_open() {
            self.request_list();
        }
        self.refresh();
    }

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<TrashState>();
        let s = self.state.borrow();
        st.set_open(s.open);
        let (now, lang) = ((self.now)(), self.lang());
        let (state, rows) = match &s.list {
            List::Loading => (0, Vec::new()),
            List::Failed(f) => {
                st.set_error(f.message.as_str().into());
                st.set_error_detail(f.detail.as_str().into());
                (3, Vec::new())
            }
            List::Ready(l) if l.is_empty() => (1, Vec::new()),
            List::Ready(l) => (
                2,
                l.iter()
                    .map(|t| item(t, now, s.busy.as_ref(), &lang))
                    .collect(),
            ),
        };
        st.set_state(state);
        sync(&self.rows, rows);
        st.set_busy(s.busy.is_some());
        match &s.confirm {
            Some(ids) => {
                let going: Vec<Record> = self
                    .items()
                    .into_iter()
                    .filter(|t| ids.contains(&t.trash_id))
                    .map(|t| t.instance)
                    .collect();
                let single = match &going[..] {
                    [one] if ids.len() == 1 => Some(one.name.as_str()),
                    _ => None,
                };
                // The worlds and packs of Bedrock are in the game's folder, not in the trash.
                let bedrock = going.iter().filter(|i| i.edition == "bedrock").count();
                st.set_confirm_bedrock(match bedrock {
                    0 => 0,
                    n if n == ids.len() => 2,
                    _ => 1,
                });
                // A single row: "Delete «x» forever?" (in Spanish); empty: the plural.
                st.set_confirm_name(single.unwrap_or_default().into());
                st.set_confirm_count(ids.len() as i32);
                st.set_confirm_open(true);
            }
            None => st.set_confirm_open(false),
        }
    }
}

fn item(t: &Trashed, now: i64, busy: Option<&Busy>, lang: &str) -> TrashItem {
    let i = &t.instance;
    let (from, to) = art::icon_colors(&i.id);
    TrashItem {
        trash_id: t.trash_id.as_str().into(),
        id: i.id.as_str().into(),
        name: i.name.as_str().into(),
        edition: i.edition.as_str().into(),
        meta: display_meta(lang, i).into(),
        days_left: days_left(t.deleted_at, now) as i32,
        initials: art::initials(&i.name).into(),
        icon_from: from.into(),
        icon_to: to.into(),
        busy: matches!(busy, Some(Busy::All)) || busy == Some(&Busy::One(t.trash_id.clone())),
    }
}

/// [`TrashActions`] against the core.
pub struct CoreTrash(pub Backend);

impl TrashActions for CoreTrash {
    fn list(&self, seq: u64) {
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let r = core
                .list_trash()
                .await
                .map(|l| l.into_iter().map(Trashed::from).collect());
            post(move |t| t.listed_seq(seq, r.map_err(|e| Failure::new(&t.lang(), &e))));
        });
    }

    fn restore(&self, trash_id: &str) {
        let core = self.0.core.clone();
        let trash_id = trash_id.to_owned();
        self.0.rt.spawn(async move {
            let r = core.restore_instance(&trash_id).await;
            if r.is_ok() {
                crate::create_instance::reload_instances(&core).await;
            }
            let r = r.map(|i| (i.id, i.name));
            post(move |t| t.restored(r.map_err(|e| Failure::new(&t.lang(), &e))));
        });
    }

    fn purge(&self, trash_ids: &[String]) {
        let core = self.0.core.clone();
        let ids = trash_ids.to_vec();
        self.0.rt.spawn(async move {
            let mut r = Ok(());
            for id in &ids {
                r = core.purge_instance(id).await;
                if r.is_err() {
                    break;
                }
            }
            post(move |t| t.purged(r.map_err(|e| Failure::new(&t.lang(), &e))));
        });
    }
}

impl TrashActions for crate::fixtures::Recorder {
    fn list(&self, _: u64) {
        self.push("trash".into());
    }
    fn restore(&self, trash_id: &str) {
        self.push(format!("restore {trash_id}"));
    }
    fn purge(&self, trash_ids: &[String]) {
        self.push(format!("purge {}", trash_ids.join(",")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::NOW;

    const D: i64 = 86_400;

    #[test]
    fn dias_que_quedan() {
        assert_eq!(days_left(NOW, NOW), 30);
        assert_eq!(days_left(NOW - 2 * D, NOW), 28);
        assert_eq!(days_left(NOW - 19 * D, NOW), 11);
        // Whole days: at 23 h the whole day still counts.
        assert_eq!(days_left(NOW - 2 * D - 23 * 3600, NOW), 28);
        assert_eq!(days_left(NOW - 30 * D, NOW), 0);
        assert_eq!(days_left(NOW - 45 * D, NOW), 0, "nunca negativo");
        assert_eq!(days_left(NOW + D, NOW), 30, "reloj atrasado: no más de 30");
    }

    #[test]
    fn fila_ocupada_segun_lo_que_se_hace() {
        let t = &crate::fixtures::trash::sample_trash()[0];
        assert!(!item(t, NOW, None, "es").busy);
        assert!(item(t, NOW, Some(&Busy::All), "es").busy);
        assert!(item(t, NOW, Some(&Busy::One(t.trash_id.clone())), "es").busy);
        assert!(!item(t, NOW, Some(&Busy::One("otra".into())), "es").busy);
        let i = item(t, NOW, None, "es");
        assert_eq!(
            (i.days_left, i.meta.as_str(), i.initials.as_str()),
            (28, "1.20.4 · Fabric", "PV")
        );
        // The name of a custom loader depends on the language.
        let mut custom = t.clone();
        custom.instance.loader = "custom".into();
        custom.instance.meta = "1.19.2".into();
        assert_eq!(
            item(&custom, NOW, None, "es").meta,
            "1.19.2 · Personalizado"
        );
        assert_eq!(item(&custom, NOW, None, "en").meta, "1.19.2 · Custom");
    }
}
