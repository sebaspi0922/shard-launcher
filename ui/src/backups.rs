//! F3 backups
//! Backups tab of the instance detail (backups_tab.dart and the
//! `BackupsController`/`BackupSettingsController` of instance_data.dart): list of
//! backups with create, pin, label, delete and restore (everything or only the worlds,
//! with an optional prior backup), and the settings for automatic backups, which live
//! in `Instance.backups`.
//!
//! `Backups` runs on the UI thread and copies the state to `BackupsState`. The work with
//! the core is done by a [`BackupActions`] ([`CoreBackups`] in the app,
//! `fixtures::Recorder` in the tests), which delivers the results with [`post`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use lcore::backup::{
    BackupEntry, BackupRequest, DEFAULT_INTERVAL_HOURS, DEFAULT_MAX_AUTOMATIC, RestoreMode,
};
use lcore::instance::BackupSettings;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::backend::{Backend, Saving};
use crate::errors::Failure;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::instances::Phase;
use crate::{BackupItem, BackupsState, InstanceTab, MainWindow, i18n};

/// Frequencies offered (hours): every 6 h, 12 h, daily, every 3 days and weekly.
pub const INTERVALS: [u32; 5] = [6, 12, 24, 72, 168];

/// Wait before saving when the "how many to keep" slider is moved.
pub const KEEP_DEBOUNCE: Duration = Duration::from_millis(450);

/// Automatic backup settings with the core's default values already applied
/// (`BackupSettingsView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Auto {
    pub on: bool,
    pub interval_hours: u32,
    pub max_count: u32,
}

impl Auto {
    pub fn from_core(s: &BackupSettings) -> Self {
        Self {
            on: s.auto,
            interval_hours: s.interval_hours.unwrap_or(DEFAULT_INTERVAL_HOURS),
            max_count: s.max_count.unwrap_or(DEFAULT_MAX_AUTOMATIC),
        }
    }

    /// What is saved (at least 1 hour and 1 backup, like the bridge).
    pub fn to_core(self) -> BackupSettings {
        BackupSettings {
            auto: self.on,
            interval_hours: Some(self.interval_hours.max(1)),
            max_count: Some(self.max_count.max(1)),
            extra: Default::default(),
        }
    }
}

/// Settings that were edited here: only those are saved. The CLI, the MCP or another window may
/// have changed the rest since the tab read them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edited {
    pub on: bool,
    pub interval_hours: bool,
    pub max_count: bool,
}

impl Edited {
    /// These and the ones that differ between `a` and `b`.
    fn with_diff(self, a: Auto, b: Auto) -> Self {
        Self {
            on: self.on || a.on != b.on,
            interval_hours: self.interval_hours || a.interval_hours != b.interval_hours,
            max_count: self.max_count || a.max_count != b.max_count,
        }
    }

    /// Copies them from `from` to `to`.
    fn apply(self, from: &BackupSettings, to: &mut BackupSettings) {
        if self.on {
            to.auto = from.auto;
        }
        if self.interval_hours {
            to.interval_hours = from.interval_hours;
        }
        if self.max_count {
            to.max_count = from.max_count;
        }
    }
}

/// Selector frequencies: the stock ones and, at the end, the instance's if it is
/// different (`{...intervals, s.intervalHours}`).
pub fn interval_options(current: u32) -> Vec<u32> {
    let mut v = INTERVALS.to_vec();
    if !v.contains(&current) {
        v.push(current);
    }
    v
}

/// Title of a backup: its label or «Copia automática» ("Automatic backup") / «Copia manual»
/// ("Manual backup") (`backupTitle`).
pub fn title(lang: &str, b: &BackupEntry) -> String {
    match &b.label {
        Some(l) => l.clone(),
        None => i18n::text(
            lang,
            if b.automatic {
                "backupAutomatic"
            } else {
                "backupManual"
            },
        ),
    }
}

/// Label written by the user: no spaces at the sides; empty = no label.
pub fn clean_label(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// `formatDateTime` (`DateFormat.yMMMd().add_Hm()`): «11 oct 2026 18:30» or
/// «Oct 11, 2026 18:30», in the local time given by `utc_offset` (seconds).
pub fn format_date_time(lang: &str, unix: i64, utc_offset: i32) -> String {
    let local = unix + i64::from(utc_offset);
    let (y, m, d) = i18n::civil_from_days(local.div_euclid(86_400));
    let secs = local.rem_euclid(86_400);
    let (hh, mm) = (secs / 3600, secs % 3600 / 60);
    let i = (m - 1) as usize;
    match lang {
        "en" => format!("{} {d}, {y} {hh:02}:{mm:02}", i18n::MONTHS_EN[i]),
        _ => format!("{d} {} {y} {hh:02}:{mm:02}", i18n::MONTHS_ES[i]),
    }
}

/// Offset of local time from UTC at the instant `unix` (seconds).
pub fn local_offset(unix: i64) -> i32 {
    use chrono::{Local, Offset, TimeZone};
    Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|d| d.offset().fix().local_minus_utc())
        .unwrap_or(0)
}

/// Step of a restore in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Backup of the current state before restoring.
    Safety,
    Restore,
}

/// What the tab requests outside the UI. Each result comes back with the instance id.
pub trait BackupActions {
    /// → [`Backups::listed_seq`] with the same `seq`, and the settings as they are on disk.
    fn list(&self, instance: &str, seq: u64);
    /// Manual backup → [`Backups::created`]; progress with [`Backups::progress`].
    fn create(&self, instance: &str, label: Option<String>, pinned: bool);
    /// → [`Backups::updated`].
    fn set_pinned(&self, instance: &str, id: &str, pinned: bool);
    /// `None` quita la etiqueta → [`Backups::updated`].
    fn set_label(&self, instance: &str, id: &str, label: Option<String>);
    /// → [`Backups::deleted`].
    fn delete(&self, instance: &str, id: &str);
    /// With `safety` (label), first a backup of the current state →
    /// [`Backups::restore_step`] and [`Backups::restored`].
    fn restore(&self, instance: &str, id: &str, worlds_only: bool, safety: Option<String>);
    /// Saves only what was `edited` → [`Backups::settings_saved`].
    fn save_settings(&self, instance: &str, settings: BackupSettings, edited: Edited);
}

thread_local! {
    static BACKUPS: RefCell<Option<Rc<Backups>>> = const { RefCell::new(None) };
}

/// `f` with the tab's controller, already on the UI thread.
pub fn with(f: impl FnOnce(&Backups)) {
    crate::slot::with_slot(&BACKUPS, |x| f(x));
}

/// Runs `f` on the UI thread with the tab's controller.
pub fn post(f: impl FnOnce(&Backups) + Send + 'static) {
    crate::slot::post_to(&BACKUPS, move |x| f(x));
}

type Offset = Box<dyn Fn(i64) -> i32>;

pub struct Backups {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn BackupActions>,
    /// Instance of the list being shown.
    instance: RefCell<Option<String>>,
    list: RefCell<Vec<BackupEntry>>,
    /// Number of the last list read requested: only its response is painted; earlier ones
    /// (which may have read before a deletion) are discarded, whenever they arrive.
    list_seq: Cell<u64>,
    loading: Cell<bool>,
    error: RefCell<Option<Failure>>,
    /// Settings on screen (with the unsaved change, if any) and the last saved ones.
    shown: Cell<Option<Auto>>,
    saved: Cell<Option<Auto>>,
    /// Change waiting to be saved (instance, settings and which ones were edited).
    pending: RefCell<Option<(String, Auto, Edited)>>,
    /// Settings saves requested and without a response: only the last response is painted,
    /// so an old one does not undo what was just chosen.
    saving_settings: Cell<u32>,
    save_timer: slint::Timer,
    create_busy: Cell<bool>,
    /// Backup being restored and step.
    restoring: RefCell<Option<BackupEntry>>,
    step: Cell<Option<Step>>,
    utc_offset: RefCell<Offset>,
    items: Rc<VecModel<BackupItem>>,
}

impl Backups {
    pub fn new(
        ui: &MainWindow,
        detail: Rc<InstanceDetail>,
        actions: Box<dyn BackupActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            detail: detail.clone(),
            actions,
            instance: RefCell::default(),
            list: RefCell::default(),
            list_seq: Cell::new(0),
            loading: Cell::new(false),
            error: RefCell::default(),
            shown: Cell::new(None),
            saved: Cell::new(None),
            pending: RefCell::default(),
            saving_settings: Cell::new(0),
            save_timer: slint::Timer::default(),
            create_busy: Cell::new(false),
            restoring: RefCell::default(),
            step: Cell::new(None),
            utc_offset: RefCell::new(Box::new(local_offset)),
            items: Rc::new(VecModel::default()),
        });
        BACKUPS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<BackupsState>();
        st.set_items(ModelRc::from(me.items.clone()));
        on!(me, st, on_open_create, |b| b.open_create());
        on!(me, st, on_close_create, |b| b.close_create());
        on!(me, st, on_create, |b, label, pinned| b
            .create(&label, pinned));
        on!(me, st, on_set_pinned, |b, id, pinned| b
            .set_pinned(&id, pinned));
        on!(me, st, on_open_restore, |b, item| b.open_restore(&item.id));
        on!(me, st, on_close_restore, |b| b.close_restore());
        on!(me, st, on_restore, |b, id, worlds, safety| b
            .restore(&id, worlds, safety));
        on!(me, st, on_rename, |b, id, label| b.rename(&id, &label));
        on!(me, st, on_delete, |b, id| b.delete(&id));
        on!(me, st, on_set_auto, |b, v| b.change(|a| a.on = v, false));
        on!(me, st, on_set_interval, |b, h| b
            .change(|a| a.interval_hours = h.max(1) as u32, false));
        on!(me, st, on_set_keep, |b, n| b
            .change(|a| a.max_count = n.clamp(1, 20) as u32, true));
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            if let Some(b) = weak.upgrade() {
                b.on_detail(e);
            }
        });
        let weak = Rc::downgrade(&me);
        detail.controller().on_refresh(move |_| {
            if let Some(b) = weak.upgrade() {
                b.refresh_lock();
            }
        });
        me
    }

    /// Local time of the dates (the tests and scenes fix it).
    pub fn set_utc_offset(&self, f: impl Fn(i64) -> i32 + 'static) {
        *self.utc_offset.borrow_mut() = Box::new(f);
        self.refresh();
    }

    /// Copias a la vista.
    pub fn list(&self) -> Vec<BackupEntry> {
        self.list.borrow().clone()
    }

    /// Ajustes a la vista.
    pub fn auto(&self) -> Option<Auto> {
        self.shown.get()
    }

    fn lang(&self) -> String {
        self.detail.lang()
    }

    fn current(&self) -> Option<String> {
        self.instance.borrow().clone()
    }

    fn is_current(&self, instance: &str) -> bool {
        self.instance.borrow().as_deref() == Some(instance)
    }

    fn on_detail(&self, e: &DetailEvent) {
        match *e {
            DetailEvent::Shown {
                id,
                tab: InstanceTab::Backups,
            } => self.show(id),
            DetailEvent::Loaded(d) if self.is_current(&d.instance.id) => {
                self.settings_loaded(&d.instance.backups)
            }
            DetailEvent::Closed => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.global::<BackupsState>().set_menu_open(false);
                }
            }
            _ => {}
        }
    }

    /// The tab is shown: the list is read again (like Flutter's `autoDispose` provider when
    /// returning to the tab).
    fn show(&self, id: &str) {
        if !self.is_current(id) {
            *self.instance.borrow_mut() = Some(id.to_owned());
            self.list.borrow_mut().clear();
            *self.error.borrow_mut() = None;
            self.shown.set(None);
            self.saved.set(None);
            if let Some(d) = self.detail.detail().filter(|d| d.instance.id == id) {
                self.settings_loaded(&d.instance.backups);
            }
        }
        self.loading.set(true);
        self.refresh();
        self.request_list(id);
    }

    /// Requests the list again. Only the last requested response counts.
    fn request_list(&self, id: &str) {
        let seq = self.list_seq.get() + 1;
        self.list_seq.set(seq);
        self.actions.list(id, seq);
    }

    /// Settings of the instance (when loading it or after saving them). A change pending
    /// save takes precedence over what was read.
    fn settings_loaded(&self, s: &BackupSettings) {
        let a = Auto::from_core(s);
        self.saved.set(Some(a));
        if self.pending.borrow().is_none() {
            self.shown.set(Some(a));
        }
        self.refresh();
    }

    /// Settings read with the list: the CLI or an agent may have changed them since the instance
    /// was opened. While a save is on its way, its answer is the one that counts.
    fn settings_read(&self, instance: &str, s: &BackupSettings) {
        if self.is_current(instance) && self.saving_settings.get() == 0 {
            self.settings_loaded(s);
        }
    }

    // --- Results from the core ---------------------------------------------

    /// [`Self::listed_seq`] with the last read requested.
    pub fn listed(&self, instance: &str, result: Result<Vec<BackupEntry>, Failure>) {
        self.listed_seq(instance, self.list_seq.get(), result);
    }

    /// Result of [`BackupActions::list`], with the `seq` of its request: if another read
    /// was already requested, this response does not count.
    pub fn listed_seq(&self, instance: &str, seq: u64, result: Result<Vec<BackupEntry>, Failure>) {
        if seq != self.list_seq.get() || !self.is_current(instance) {
            return;
        }
        self.loading.set(false);
        // The stamp goes last: the list is already applied to the model (it is not the painted
        // one).
        let n = result.as_ref().map_or(0, Vec::len);
        match result {
            Ok(list) => {
                *self.list.borrow_mut() = list;
                *self.error.borrow_mut() = None;
            }
            Err(f) => {
                // Like `AsyncValue.guard`: the error is shown if there is no list.
                tracing::warn!(instance, error = %f.detail, "no se pudieron leer las copias");
                self.list.borrow_mut().clear();
                *self.error.borrow_mut() = Some(f);
            }
        }
        self.refresh();
        crate::stamp!("listed", "tab=copias n={n}");
    }

    fn reload(&self) {
        if let Some(id) = self.current() {
            self.request_list(&id);
        }
    }

    /// Doctor made a backup of `id` or restored one.
    pub(crate) fn changed_outside(&self, id: &str) {
        if self.is_current(id) {
            self.request_list(id);
        }
    }

    /// Resultado de [`BackupActions::create`].
    pub fn created(&self, instance: &str, result: Result<BackupEntry, Failure>) {
        self.create_busy.set(false);
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BackupsState>();
        st.set_create_busy(false);
        match result {
            Ok(_) => {
                st.set_create_open(false);
                self.detail
                    .controller()
                    .toast(&i18n::text(&self.lang(), "backupCreated"), false);
                if self.is_current(instance) {
                    self.reload();
                }
            }
            Err(f) => {
                st.set_create_error(f.message.into());
                st.set_create_error_detail(f.detail.into());
            }
        }
    }

    /// Result of pinning or labelling: the backup changed. It is shown at once and the list is
    /// read again: two edits of the same backup can answer in another order than the core
    /// wrote them, and only a read requested after the last answer sees what stayed on disk.
    pub fn updated(&self, instance: &str, result: Result<BackupEntry, Failure>) {
        match result {
            Ok(b) => {
                if self.is_current(instance) {
                    if let Some(x) = self.list.borrow_mut().iter_mut().find(|x| x.id == b.id) {
                        *x = b;
                    }
                    self.refresh();
                    self.reload();
                }
            }
            Err(f) => {
                self.detail.controller().toast(&f.message, true);
                // The backup is no longer there: pruned or deleted from outside.
                if f.kind == "invalid_input" && self.is_current(instance) {
                    self.reload();
                }
            }
        }
    }

    /// A task of the core finished: it may be an automatic backup, or the one made before
    /// changing the version or the loader.
    pub fn task_finished(&self) {
        if self.detail.tab() == InstanceTab::Backups && self.detail.id() == self.current() {
            self.reload();
        }
    }

    /// Resultado de [`BackupActions::delete`].
    pub fn deleted(&self, instance: &str, result: Result<(), Failure>) {
        if let Err(f) = result {
            self.detail.controller().toast(&f.message, true);
        }
        // Also if it failed: the backup may no longer be there.
        if self.is_current(instance) {
            self.reload();
        }
    }

    /// The prior backup finished: the restore starts.
    pub fn restore_step(&self, instance: &str, step: Step) {
        if !self.is_current(instance) || self.step.get().is_none() {
            return;
        }
        self.step.set(Some(step));
        self.refresh_dialogs();
    }

    /// Resultado de [`BackupActions::restore`].
    pub fn restored(&self, instance: &str, result: Result<(), Failure>) {
        self.step.set(None);
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BackupsState>();
        match result {
            Ok(()) => {
                st.set_restore_open(false);
                let name = self
                    .restoring
                    .borrow_mut()
                    .take()
                    .map(|b| title(&self.lang(), &b))
                    .unwrap_or_default();
                let msg = i18n::text(&self.lang(), "backupRestored").replace("{name}", &name);
                self.detail.controller().toast(&msg, false);
                // What is restored changes worlds, content and perhaps the instance.
                if self.is_current(instance) {
                    self.detail.reload();
                }
            }
            Err(f) => {
                st.set_restore_error(f.message.into());
                st.set_restore_error_detail(f.detail.into());
            }
        }
        self.refresh_dialogs();
        // The prior backup is already in the list even if the restore failed.
        if self.is_current(instance) {
            self.reload();
        }
    }

    /// Resultado de [`BackupActions::save_settings`].
    pub fn settings_saved(&self, instance: &str, result: Result<BackupSettings, Failure>) {
        let left = self.saving_settings.get().saturating_sub(1);
        self.saving_settings.set(left);
        // They arrive in the requested order (`CoreBackups` writes them one after another):
        // while another is on its way, this one is no longer the latest.
        if !self.is_current(instance) || (left > 0 && result.is_ok()) {
            return;
        }
        match result {
            Ok(s) => {
                self.settings_loaded(&s);
                // `Instance.backups` changed: the detail should know.
                self.detail.reload();
            }
            Err(f) => {
                if self.pending.borrow().is_none() {
                    self.shown.set(self.saved.get());
                }
                self.refresh();
                self.detail.controller().toast(&f.message, true);
            }
        }
    }

    /// Progress of the task in progress (core stage `backup` or `restore`).
    pub fn progress(&self, stage: &str, done: u64, total: u64, bytes: bool) {
        let expected = match self.step.get() {
            Some(Step::Restore) => "restore",
            Some(Step::Safety) => "backup",
            None if self.create_busy.get() => "backup",
            None => return,
        };
        if stage != expected {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BackupsState>();
        if total == 0 {
            st.set_progress(-1.0);
            st.set_progress_text("".into());
            return;
        }
        st.set_progress((done as f32 / total as f32).clamp(0.0, 1.0));
        let lang = self.lang();
        let text = if bytes {
            format!(
                "{} / {}",
                i18n::format_bytes(&lang, done),
                i18n::format_bytes(&lang, total)
            )
        } else {
            format!("{done} / {total}")
        };
        st.set_progress_text(text.into());
    }

    // --- Acciones de la UI ---------------------------------------------------

    fn reset_progress(st: &BackupsState) {
        st.set_progress(-1.0);
        st.set_progress_text("".into());
    }

    fn open_create(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BackupsState>();
        st.set_create_error("".into());
        st.set_create_error_detail("".into());
        st.set_create_busy(false);
        st.set_create_open(true);
    }

    fn close_create(&self) {
        if self.create_busy.get() {
            return;
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<BackupsState>().set_create_open(false);
        }
    }

    fn create(&self, label: &str, pinned: bool) {
        let (Some(id), Some(ui)) = (self.current(), self.ui.upgrade()) else {
            return;
        };
        if self.create_busy.get() {
            return;
        }
        self.create_busy.set(true);
        let st = ui.global::<BackupsState>();
        st.set_create_busy(true);
        st.set_create_error("".into());
        st.set_create_error_detail("".into());
        Self::reset_progress(&st);
        self.actions.create(&id, clean_label(label), pinned);
    }

    fn set_pinned(&self, backup: &str, pinned: bool) {
        if let Some(id) = self.current() {
            self.actions.set_pinned(&id, backup, pinned);
        }
    }

    fn rename(&self, backup: &str, label: &str) {
        if let Some(id) = self.current() {
            self.actions.set_label(&id, backup, clean_label(label));
        }
    }

    fn delete(&self, backup: &str) {
        if let Some(id) = self.current() {
            self.actions.delete(&id, backup);
        }
    }

    fn open_restore(&self, backup: &str) {
        let Some(b) = self.list.borrow().iter().find(|b| b.id == backup).cloned() else {
            return;
        };
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BackupsState>();
        st.set_restore_item(self.item(&b));
        st.set_restore_worlds(false);
        st.set_restore_safety(true);
        st.set_restore_error("".into());
        st.set_restore_error_detail("".into());
        *self.restoring.borrow_mut() = Some(b);
        self.step.set(None);
        self.refresh_dialogs();
        st.set_restore_open(true);
    }

    fn close_restore(&self) {
        if self.step.get().is_some() {
            return;
        }
        *self.restoring.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<BackupsState>().set_restore_open(false);
        }
    }

    fn restore(&self, backup: &str, worlds_only: bool, safety: bool) {
        let (Some(id), Some(ui)) = (self.current(), self.ui.upgrade()) else {
            return;
        };
        if self.step.get().is_some() {
            return;
        }
        self.step
            .set(Some(if safety { Step::Safety } else { Step::Restore }));
        let st = ui.global::<BackupsState>();
        st.set_restore_error("".into());
        st.set_restore_error_detail("".into());
        self.refresh_dialogs();
        let label = safety.then(|| i18n::text(&self.lang(), "backupSafetyLabel"));
        self.actions.restore(&id, backup, worlds_only, label);
    }

    /// Change in the settings: it shows right away and is saved now or, with `debounce`,
    /// after [`KEEP_DEBOUNCE`] with no further changes.
    fn change(self: &Rc<Self>, f: impl FnOnce(&mut Auto), debounce: bool) {
        let (Some(id), Some(before)) = (self.current(), self.shown.get()) else {
            return;
        };
        let mut a = before;
        f(&mut a);
        self.shown.set(Some(a));
        let edited = match self.pending.take() {
            Some((other, _, edited)) if other == id => edited,
            _ => Edited::default(),
        };
        let edited = edited.with_diff(before, a);
        *self.pending.borrow_mut() = Some((id, a, edited));
        self.refresh();
        if debounce {
            let weak = Rc::downgrade(self);
            self.save_timer
                .start(slint::TimerMode::SingleShot, KEEP_DEBOUNCE, move || {
                    if let Some(b) = weak.upgrade() {
                        b.flush();
                    }
                });
        } else {
            self.save_timer.stop();
            self.flush();
        }
    }

    /// Saves the pending change, if there is one (also when the app closes).
    pub fn flush(&self) {
        let Some((id, a, edited)) = self.pending.borrow_mut().take() else {
            return;
        };
        self.saving_settings.set(self.saving_settings.get() + 1);
        self.actions.save_settings(&id, a.to_core(), edited);
    }

    // --- Copia a la UI -------------------------------------------------------

    fn item(&self, b: &BackupEntry) -> BackupItem {
        let lang = self.lang();
        let now = self.detail.controller().now();
        let offset = (self.utc_offset.borrow())(b.created_at);
        BackupItem {
            id: b.id.clone().into(),
            title: title(&lang, b).into(),
            label: b.label.clone().unwrap_or_default().into(),
            automatic: b.automatic,
            pinned: b.pinned,
            date: format_date_time(&lang, b.created_at, offset).into(),
            ago: (now - b.created_at).clamp(0, i32::MAX as i64) as i32,
            size: i18n::format_bytes(&lang, b.size_bytes).into(),
        }
    }

    fn refresh_lock(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let running = self
            .current()
            .is_some_and(|id| self.detail.controller().model.borrow().phase(&id) == Phase::Running);
        ui.global::<BackupsState>().set_locked(running);
    }

    fn refresh_dialogs(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BackupsState>();
        st.set_restore_step(match self.step.get() {
            None => 0,
            Some(Step::Safety) => 1,
            Some(Step::Restore) => 2,
        });
        Self::reset_progress(&st);
    }

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BackupsState>();
        let list = self.list.borrow();
        let items: Vec<BackupItem> = list.iter().map(|b| self.item(b)).collect();
        // Row by row: without recreating those that do not change (hover, menus).
        for (i, it) in items.iter().enumerate() {
            if i < self.items.row_count() {
                if self.items.row_data(i).as_ref() != Some(it) {
                    self.items.set_row_data(i, it.clone());
                }
            } else {
                self.items.push(it.clone());
            }
        }
        while self.items.row_count() > items.len() {
            self.items.remove(self.items.row_count() - 1);
        }
        let total: u64 = list.iter().map(|b| b.size_bytes).sum();
        st.set_total(i18n::format_bytes(&self.lang(), total).into());
        st.set_loading(self.loading.get() && list.is_empty());
        let (message, detail) = self
            .error
            .borrow()
            .as_ref()
            .map(|f| (f.message.clone(), f.detail.clone()))
            .unwrap_or_default();
        st.set_error(message.into());
        st.set_error_detail(detail.into());
        match self.shown.get() {
            Some(a) => {
                st.set_settings_ready(true);
                st.set_auto(a.on);
                let opts: Vec<i32> = interval_options(a.interval_hours)
                    .into_iter()
                    .map(|h| h as i32)
                    .collect();
                st.set_intervals(ModelRc::from(Rc::new(VecModel::from(opts))));
                st.set_interval(a.interval_hours as i32);
                st.set_keep(a.max_count as i32);
            }
            None => st.set_settings_ready(false),
        }
        drop(list);
        self.refresh_lock();
    }
}

/// [`BackupActions`] against the core.
pub struct CoreBackups {
    backend: Backend,
    /// Backup settings to save: a single worker writes them in the requested order (in
    /// separate tasks, an old one could write last).
    settings: tokio::sync::mpsc::UnboundedSender<SettingsSave>,
}

type SettingsSave = (String, BackupSettings, Edited, Saving);

impl CoreBackups {
    pub fn new(backend: Backend) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SettingsSave>();
        let core = backend.core.clone();
        backend.rt.spawn(async move {
            while let Some((id, settings, edited, _saving)) = rx.recv().await {
                let r = core
                    .update_instance(&id, |i| edited.apply(&settings, &mut i.backups))
                    .await
                    .map(|i| i.backups);
                post(move |b| b.settings_saved(&id, r.map_err(|e| fail(b, &e))));
            }
        });
        Self {
            backend,
            settings: tx,
        }
    }

    /// Forwards to the tab the progress of the `backup` and `restore` stages of `instance` until
    /// the returned task is aborted. Those of other instances can go on at the same time.
    fn watch_progress(&self, instance: &str) -> tokio::task::AbortHandle {
        use lcore::events::{Event, ProgressUnit};
        use tokio::sync::broadcast::error::RecvError;
        let mut rx = self.backend.core.subscribe();
        let instance = instance.to_owned();
        self.backend
            .rt
            .spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(Event::Progress {
                            owner,
                            stage,
                            done,
                            total,
                            unit,
                            ..
                        }) if (stage == "backup" || stage == "restore")
                            && owner.as_deref() == Some(instance.as_str()) =>
                        {
                            post(move |b| {
                                b.progress(&stage, done, total, unit == ProgressUnit::Bytes)
                            });
                        }
                        Ok(_) | Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            })
            .abort_handle()
    }
}

/// Core error translated on the UI thread.
fn fail(b: &Backups, e: &lcore::Error) -> Failure {
    Failure::new(&b.lang(), e)
}

impl BackupActions for CoreBackups {
    fn list(&self, instance: &str, seq: u64) {
        let (core, id) = (self.backend.core.clone(), instance.to_owned());
        self.backend.rt.spawn(async move {
            let r = core.list_backups(&id).await;
            let instance = core.get_instance(&id).await;
            post(move |b| {
                if let Ok(i) = instance {
                    b.settings_read(&id, &i.backups);
                }
                b.listed_seq(&id, seq, r.map_err(|e| fail(b, &e)))
            });
        });
    }

    fn create(&self, instance: &str, label: Option<String>, pinned: bool) {
        let (core, id) = (self.backend.core.clone(), instance.to_owned());
        let watch = self.watch_progress(instance);
        self.backend.rt.spawn(async move {
            let r = core
                .create_backup(
                    &id,
                    BackupRequest {
                        label,
                        pinned,
                        automatic: false,
                    },
                )
                .await;
            watch.abort();
            post(move |b| b.created(&id, r.map_err(|e| fail(b, &e))));
        });
    }

    fn set_pinned(&self, instance: &str, backup: &str, pinned: bool) {
        let (core, id, backup) = (
            self.backend.core.clone(),
            instance.to_owned(),
            backup.to_owned(),
        );
        self.backend.rt.spawn(async move {
            let r = core.set_backup_pinned(&id, &backup, pinned).await;
            post(move |b| b.updated(&id, r.map_err(|e| fail(b, &e))));
        });
    }

    fn set_label(&self, instance: &str, backup: &str, label: Option<String>) {
        let (core, id, backup) = (
            self.backend.core.clone(),
            instance.to_owned(),
            backup.to_owned(),
        );
        self.backend.rt.spawn(async move {
            let r = core.set_backup_label(&id, &backup, label).await;
            post(move |b| b.updated(&id, r.map_err(|e| fail(b, &e))));
        });
    }

    fn delete(&self, instance: &str, backup: &str) {
        let (core, id, backup) = (
            self.backend.core.clone(),
            instance.to_owned(),
            backup.to_owned(),
        );
        self.backend.rt.spawn(async move {
            let r = core.delete_backup(&id, &backup).await;
            post(move |b| b.deleted(&id, r.map_err(|e| fail(b, &e))));
        });
    }

    fn restore(&self, instance: &str, backup: &str, worlds_only: bool, safety: Option<String>) {
        let (core, id, backup) = (
            self.backend.core.clone(),
            instance.to_owned(),
            backup.to_owned(),
        );
        let watch = self.watch_progress(instance);
        let mode = if worlds_only {
            RestoreMode::WorldsOnly
        } else {
            RestoreMode::Full
        };
        self.backend.rt.spawn(async move {
            let r = async {
                if let Some(label) = safety {
                    core.create_backup_before_restore(&id, &backup, mode, label)
                        .await?;
                    let id = id.clone();
                    post(move |b| b.restore_step(&id, Step::Restore));
                }
                // The prior backup is the one above (or the user waived it).
                core.restore_backup_without_safety_copy(&id, &backup, mode)
                    .await
                    .map(|_| ())
            }
            .await;
            watch.abort();
            // The version and the loader may have come back with the files.
            crate::create_instance::reload_instances(&core).await;
            post(move |b| b.restored(&id, r.map_err(|e| fail(b, &e))));
        });
    }

    fn save_settings(&self, instance: &str, settings: BackupSettings, edited: Edited) {
        let save = (instance.to_owned(), settings, edited, Saving::start());
        if self.settings.send(save).is_err() {
            tracing::warn!(instance, "el guardado de ajustes de copias ya no corre");
        }
    }
}

impl BackupActions for crate::fixtures::Recorder {
    fn list(&self, instance: &str, _: u64) {
        self.push(format!("backups {instance}"));
    }
    fn create(&self, instance: &str, label: Option<String>, pinned: bool) {
        self.push(format!(
            "backup-create {instance} {label:?} pinned={pinned}"
        ));
    }
    fn set_pinned(&self, instance: &str, id: &str, pinned: bool) {
        self.push(format!("backup-pin {instance} {id} {pinned}"));
    }
    fn set_label(&self, instance: &str, id: &str, label: Option<String>) {
        self.push(format!("backup-label {instance} {id} {label:?}"));
    }
    fn delete(&self, instance: &str, id: &str) {
        self.push(format!("backup-delete {instance} {id}"));
    }
    fn restore(&self, instance: &str, id: &str, worlds_only: bool, safety: Option<String>) {
        let mode = if worlds_only { "worlds" } else { "full" };
        self.push(format!(
            "backup-restore {instance} {id} {mode} safety={safety:?}"
        ));
    }
    fn save_settings(&self, instance: &str, s: BackupSettings, _: Edited) {
        self.push(format!(
            "backup-settings {instance} auto={} h={:?} max={:?}",
            s.auto, s.interval_hours, s.max_count
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: Option<&str>, automatic: bool) -> BackupEntry {
        BackupEntry {
            id: "b".into(),
            created_at: 0,
            size_bytes: 0,
            pinned: false,
            label: label.map(Into::into),
            automatic,
        }
    }

    #[test]
    fn titulo_etiqueta_o_tipo() {
        assert_eq!(title("es", &entry(Some("Base"), true)), "Base");
        assert_eq!(title("es", &entry(None, true)), "Copia automática");
        assert_eq!(title("es", &entry(None, false)), "Copia manual");
        assert_eq!(title("en", &entry(None, true)), "Automatic backup");
    }

    #[test]
    fn fechas_como_date_format() {
        // 2026-10-11 15:30 UTC.
        let t = 1_791_732_600;
        assert_eq!(format_date_time("es", t, 0), "11 oct 2026 15:30");
        assert_eq!(format_date_time("en", t, 0), "Oct 11, 2026 15:30");
        assert_eq!(format_date_time("es", t, -5 * 3600), "11 oct 2026 10:30");
        assert_eq!(
            format_date_time("es", t - 21 * 86_400, 0),
            "20 sept 2026 15:30"
        );
        assert_eq!(format_date_time("es", 0, 0), "1 ene 1970 00:00");
        assert_eq!(format_date_time("es", 951_782_400, 0), "29 feb 2000 00:00");
    }

    #[test]
    fn frecuencias_con_la_de_la_instancia_al_final() {
        assert_eq!(interval_options(24), vec![6, 12, 24, 72, 168]);
        assert_eq!(interval_options(48), vec![6, 12, 24, 72, 168, 48]);
    }

    #[test]
    fn ajustes_con_los_valores_por_defecto() {
        let a = Auto::from_core(&BackupSettings::default());
        assert_eq!(
            a,
            Auto {
                on: false,
                interval_hours: DEFAULT_INTERVAL_HOURS,
                max_count: DEFAULT_MAX_AUTOMATIC
            }
        );
        let s = Auto {
            on: true,
            interval_hours: 0,
            max_count: 0,
        }
        .to_core();
        assert_eq!((s.interval_hours, s.max_count), (Some(1), Some(1)));
    }

    #[test]
    fn etiqueta_vacia_es_ninguna() {
        assert_eq!(clean_label("  "), None);
        assert_eq!(
            clean_label(" Antes de Create "),
            Some("Antes de Create".into())
        );
    }
}
