//! Settings (settings/settings_page.dart, appearance_group.dart, java_group.dart): core
//! settings, appearance (`ui.json`), Java, autostart, CurseForge key and updates.
//!
//! `Settings` runs on the UI thread: it copies the state to `SettingsState` and handles its
//! callbacks. Work off the UI is done by a `SettingsActions`
//! (`settings_backend::CoreSettings` in the app, a recorder in the tests), which delivers
//! the results with [`post`].

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use lcore::events::Event;
use lcore::java::JavaSource;
use lcore::settings::CloseBehavior;
use lcore::update::UpdateChannel;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::appearance::color;
use crate::controller::Controller;
use crate::errors::Failure;
use crate::prefs::{AccentMode, UiPrefs};
use crate::theme::{Colors, Style};
use crate::{
    JavaInstallItem, JavaItem, LoadState, MainWindow, Route, SettingsState, StyleCard, backdrop,
    i18n,
};

/// What is edited in Settings from `settings.json` (`SettingsView`).
#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    /// `None` = the system language.
    pub language: Option<String>,
    pub close: CloseBehavior,
    pub multiple: bool,
    pub memory_mb: u32,
    pub jvm_args: Vec<String>,
    pub concurrency: u32,
    pub check_updates: bool,
    pub update_channel: UpdateChannel,
}

impl Values {
    pub fn from_core(s: &lcore::settings::Settings) -> Self {
        Self {
            language: s.language.clone(),
            close: s.close_behavior,
            multiple: s.allow_multiple_games,
            memory_mb: s.default_memory_mb,
            jvm_args: s.default_jvm_args.clone(),
            concurrency: s.max_concurrent_downloads.min(u32::MAX as usize) as u32,
            check_updates: s.check_updates,
            update_channel: s.update_channel,
        }
    }

    /// Fields that differ between `self` and `other`.
    pub fn diff(&self, other: &Self) -> Fields {
        let mut f = Fields::NONE;
        let mut set = |changed: bool, bit: Fields| {
            if changed {
                f = f.union(bit);
            }
        };
        set(self.language != other.language, Fields::LANGUAGE);
        set(self.close != other.close, Fields::CLOSE);
        set(self.multiple != other.multiple, Fields::MULTIPLE);
        set(self.memory_mb != other.memory_mb, Fields::MEMORY);
        set(self.jvm_args != other.jvm_args, Fields::JVM_ARGS);
        set(self.concurrency != other.concurrency, Fields::CONCURRENCY);
        set(
            self.check_updates != other.check_updates,
            Fields::CHECK_UPDATES,
        );
        set(
            self.update_channel != other.update_channel,
            Fields::UPDATE_CHANNEL,
        );
        f
    }

    /// Copies into `s` only the fields `fields`, with the same limits as the bridge's
    /// `save_settings`. The others stay as they are in `s` (whatever another process saved).
    pub fn apply(&self, s: &mut lcore::settings::Settings, fields: Fields) {
        if fields.has(Fields::LANGUAGE) {
            s.language = self.language.clone();
        }
        if fields.has(Fields::CLOSE) {
            s.close_behavior = self.close;
        }
        if fields.has(Fields::MULTIPLE) {
            s.allow_multiple_games = self.multiple;
        }
        if fields.has(Fields::MEMORY) {
            s.default_memory_mb = self.memory_mb.max(512);
        }
        if fields.has(Fields::JVM_ARGS) {
            s.default_jvm_args = self.jvm_args.clone();
        }
        if fields.has(Fields::CONCURRENCY) {
            s.max_concurrent_downloads = self.concurrency.clamp(1, 64) as usize;
        }
        if fields.has(Fields::CHECK_UPDATES) {
            s.check_updates = self.check_updates;
        }
        if fields.has(Fields::UPDATE_CHANNEL) {
            s.update_channel = self.update_channel;
        }
    }

    /// Takes from `disk` all fields except `keep` (those being edited here and not yet saved).
    fn adopt(&mut self, disk: &Self, keep: Fields) {
        if !keep.has(Fields::LANGUAGE) {
            self.language = disk.language.clone();
        }
        if !keep.has(Fields::CLOSE) {
            self.close = disk.close;
        }
        if !keep.has(Fields::MULTIPLE) {
            self.multiple = disk.multiple;
        }
        if !keep.has(Fields::MEMORY) {
            self.memory_mb = disk.memory_mb;
        }
        if !keep.has(Fields::JVM_ARGS) {
            self.jvm_args = disk.jvm_args.clone();
        }
        if !keep.has(Fields::CONCURRENCY) {
            self.concurrency = disk.concurrency;
        }
        if !keep.has(Fields::CHECK_UPDATES) {
            self.check_updates = disk.check_updates;
        }
        if !keep.has(Fields::UPDATE_CHANNEL) {
            self.update_channel = disk.update_channel;
        }
    }
}

/// Fields of [`Values`] (those written by `Values::apply`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fields(u16);

impl Fields {
    pub const NONE: Self = Self(0);
    pub const LANGUAGE: Self = Self(1);
    pub const CLOSE: Self = Self(1 << 1);
    pub const MULTIPLE: Self = Self(1 << 2);
    pub const MEMORY: Self = Self(1 << 3);
    pub const JVM_ARGS: Self = Self(1 << 4);
    pub const CONCURRENCY: Self = Self(1 << 5);
    pub const CHECK_UPDATES: Self = Self(1 << 7);
    pub const UPDATE_CHANNEL: Self = Self(1 << 8);
    pub const ALL: Self = Self(0x1FF);

    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The fields of `self` that are not in `other`.
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Does it include all the fields of `other`?
    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// `splitArgs`: argumentos separados por espacios.
pub fn split_args(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

/// A detected Java (`JavaView`).
#[derive(Clone, Debug, PartialEq)]
pub struct Java {
    pub major: u32,
    pub version: String,
    pub vendor: Option<String>,
    pub path: String,
    pub source: JavaSource,
}

impl From<lcore::java::JavaInstall> for Java {
    fn from(j: lcore::java::JavaInstall) -> Self {
        Self {
            major: j.major,
            version: j.version,
            vendor: j.vendor,
            path: j.path.display().to_string(),
            source: j.source,
        }
    }
}

/// Major versions offered for install (those Minecraft asks for).
pub const INSTALLABLE_JAVA: [u32; 4] = [8, 17, 21, 25];

/// Accents on offer (ARGB): amber and green. Their names are in settings.slint, in this order.
pub const ACCENT_PRESETS: [u32; 2] = [crate::theme::SHARD_AMBER, 0xFF4CC38A];

/// Accents that were on offer before. Whoever chose one keeps it, so they have to read as well.
#[cfg(test)]
pub const PAST_ACCENT_PRESETS: [u32; 8] = [
    0xFF35D69B, 0xFF4FA8FF, 0xFF9B7BFF, 0xFFFF6F91, 0xFFFFA94D, 0xFF3CC8E0, 0xFFE5C04A, 0xFFE879C6,
];

/// Maximums of the appearance sliders (the slider goes from 0 to 1).
pub const BLUR_MAX: f64 = 40.0;
pub const DIM_MAX: f64 = 0.85;

/// Delays before saving (sliders and text): core settings and `ui.json`, like Flutter.
pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
pub const PREFS_DEBOUNCE: Duration = Duration::from_millis(400);

/// What Settings requests outside the UI.
pub trait SettingsActions {
    /// Core settings → [`Settings::loaded`] with the same `req`.
    fn load(&self, req: u64);
    /// Saves into the core only `fields` (those edited here; the rest keeps whatever is on
    /// disk) → [`Settings::saved`] with the same `seq`.
    fn save(&self, values: &Values, fields: Fields, seq: u64);
    /// → [`Settings::java_listed`].
    fn list_java(&self);
    /// → [`Settings::java_installed`]. The progress events of this install carry `task_id`
    /// (from `lcore::install::next_task_id`).
    fn install_java(&self, major: u32, task_id: u64);
    /// Is there autostart on this system?
    fn autostart_supported(&self) -> bool {
        true
    }
    /// → [`Settings::autostart_loaded`].
    fn load_autostart(&self);
    /// → [`Settings::autostart_set`].
    fn set_autostart(&self, on: bool);
    /// Guarda `ui.json`.
    fn save_prefs(&self, prefs: &UiPrefs);
    /// Picks an image and copies it to the data folder → [`Settings::background_imported`].
    fn pick_background(&self);
    /// Acento de la imagen de fondo → `Appearance::set_image_accent`.
    fn image_accent(&self, path: &Path);
    /// `true` if it ended up on the clipboard.
    fn copy_text(&self, text: &str) -> bool;
    /// Looks for a new version (manual).
    fn check_update(&self);
}

thread_local! {
    static SETTINGS: RefCell<Option<Rc<Settings>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Settings controller.
pub fn post(f: impl FnOnce(&Rc<Settings>) + Send + 'static) {
    crate::slot::post_to(&SETTINGS, f);
}

/// `f` with the controller, already on the UI thread.
pub fn with(f: impl FnOnce(&Rc<Settings>)) {
    crate::slot::with_slot(&SETTINGS, f);
}

/// Notice of a change to `close_behavior` (the window applies it).
type CloseListener = Box<dyn Fn(CloseBehavior)>;

pub struct Settings {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn SettingsActions>,
    values: RefCell<Option<Values>>,
    /// Last save requested (old results do not overwrite).
    seq: Cell<u64>,
    /// Last save finished: until it reaches `seq`, a read from the core may be old and does not
    /// overwrite what was edited.
    saved_seq: Cell<u64>,
    /// Changes made here, the last read requested and how many changes there were then: only
    /// the answer to that read counts, and only if there were no changes.
    rev: Cell<u64>,
    load_req: Cell<u64>,
    load_rev: Cell<u64>,
    /// Fields edited here that have not been sent yet (or whose send failed).
    dirty: Cell<Fields>,
    /// Fields already sent in each save that the core has not confirmed yet. They are not
    /// resent: an external change that arrives meanwhile is not overwritten.
    in_flight: RefCell<Vec<(u64, Fields)>>,
    save_timer: slint::Timer,
    prefs_timer: slint::Timer,
    java: RefCell<Option<Result<Vec<Java>, Failure>>>,
    installing: Cell<Option<u32>>,
    /// Task of the install in progress: only its progress is the one shown in Settings.
    java_task: Cell<u64>,
    /// Progress of the Java install (done, total) in bytes.
    java_progress: Cell<(u64, u64)>,
    styles: RefCell<Vec<StyleCard>>,
    image_thumb: RefCell<Option<(PathBuf, Image)>>,
    /// Photo whose thumbnail is being decoded now on another thread.
    thumb_pending: RefCell<Option<PathBuf>>,
    /// The swatches: [`ACCENT_PRESETS`] and, if there is one, `own_accent`.
    presets: Rc<VecModel<slint::Color>>,
    /// The accent the person saved when it was on offer, if it no longer is.
    own_accent: Cell<Option<u32>>,
    javas: Rc<VecModel<JavaItem>>,
    installs: Rc<VecModel<JavaInstallItem>>,
    close_listeners: RefCell<Vec<CloseListener>>,
}

impl Settings {
    /// Creates the controller and registers it for [`post`]. `total_mb` = RAM of the machine;
    /// `data_dir` = data folder; `app_version` = version shown in About.
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        actions: Box<dyn SettingsActions>,
        total_mb: u64,
        data_dir: &str,
        app_version: &str,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            values: RefCell::default(),
            seq: Cell::new(0),
            saved_seq: Cell::new(0),
            rev: Cell::new(0),
            load_req: Cell::new(0),
            load_rev: Cell::new(0),
            dirty: Cell::new(Fields::NONE),
            in_flight: RefCell::default(),
            save_timer: slint::Timer::default(),
            prefs_timer: slint::Timer::default(),
            java: RefCell::default(),
            installing: Cell::new(None),
            java_task: Cell::new(0),
            java_progress: Cell::new((0, 0)),
            styles: RefCell::default(),
            image_thumb: RefCell::default(),
            thumb_pending: RefCell::default(),
            presets: Rc::new(VecModel::from(ACCENT_PRESETS.map(color).to_vec())),
            own_accent: Cell::default(),
            javas: Rc::new(VecModel::default()),
            installs: Rc::new(VecModel::default()),
            close_listeners: RefCell::default(),
        });
        SETTINGS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<SettingsState>();
        st.set_javas(ModelRc::from(me.javas.clone()));
        st.set_installs(ModelRc::from(me.installs.clone()));
        st.set_presets(ModelRc::from(me.presets.clone()));
        st.set_total_mb(total_mb.min(i32::MAX as u64) as i32);
        st.set_data_dir(data_dir.into());
        st.set_app_version(app_version.into());
        st.set_autostart_supported(me.actions.autostart_supported());

        on!(me, st, on_language_changed, |s, i| s.edit(false, |v| {
            v.language = match i {
                1 => Some("es".into()),
                2 => Some("en".into()),
                _ => None,
            }
        }));
        on!(me, st, on_close_changed, |s, i| s.edit(false, |v| {
            v.close = match i {
                1 => CloseBehavior::Tray,
                2 => CloseBehavior::Quit,
                _ => CloseBehavior::Ask,
            }
        }));
        on!(me, st, on_multiple_changed, |s, b| s
            .edit(false, |v| v.multiple = b));
        on!(me, st, on_memory_changed, |s, mb| s
            .edit(true, |v| v.memory_mb = mb.max(0) as u32));
        on!(me, st, on_jvm_changed, |s, t| s
            .edit(true, |v| v.jvm_args = split_args(&t)));
        on!(me, st, on_concurrency_changed, |s, n| s
            .edit(true, |v| v.concurrency = n.clamp(1, 32) as u32));
        on!(me, st, on_auto_updates_changed, |s, b| s
            .edit(false, |v| v.check_updates = b));
        on!(me, st, on_update_channel_changed, |s, i| s.edit(
            false,
            |v| {
                v.update_channel = if i == 1 {
                    UpdateChannel::Beta
                } else {
                    UpdateChannel::Stable
                }
            }
        ));
        on!(me, st, on_autostart_changed, |s, b| {
            s.set_state(|st| st.set_autostart(b));
            s.actions.set_autostart(b);
        });

        on!(me, st, on_style_changed, |s, i| s
            .prefs(false, |p| p.style = Style::ALL
                [(i.clamp(0, Style::ALL.len() as i32 - 1)) as usize]));
        on!(me, st, on_background_style, |s| s
            .prefs(false, |p| p.background_image = false));
        on!(me, st, on_background_image, |s| s
            .prefs(false, |p| p.background_image = true));
        on!(me, st, on_pick_image, |s| s.actions.pick_background());
        on!(me, st, on_accent_style, |s| s
            .prefs(false, |p| p.accent = AccentMode::Style));
        on!(me, st, on_accent_auto, |s| s
            .prefs(false, |p| p.accent = AccentMode::Auto));
        on!(me, st, on_accent_preset, |s, i| {
            let offered = ACCENT_PRESETS.get(i.max(0) as usize).copied();
            if let Some(c) = offered.or(s.own_accent.get()) {
                s.prefs(false, |p| {
                    p.accent = AccentMode::Preset;
                    p.accent_preset = c;
                });
            }
        });
        on!(me, st, on_blur_changed, |s, x| s.prefs(true, |p| p.blur =
            (x as f64).clamp(0.0, 1.0) * BLUR_MAX));
        on!(me, st, on_dim_changed, |s, x| s.prefs(true, |p| p.dim =
            (x as f64).clamp(0.0, 1.0) * DIM_MAX));
        on!(me, st, on_performance_changed, |s, b| s
            .prefs(false, |p| p.performance = b));

        on!(me, st, on_java_rescan, |s| s.rescan_java());
        on!(me, st, on_java_install, |s, major| s
            .install_java(major.max(0) as u32));
        on!(me, st, on_check_updates, |s| s.actions.check_update());
        on!(me, st, on_copy_data_dir, |s| {
            let dir =
                s.ui.upgrade()
                    .map(|u| u.global::<SettingsState>().get_data_dir().to_string())
                    .unwrap_or_default();
            if s.actions.copy_text(&dir) {
                s.toast(&i18n::text(&s.shell.lang(), "copied"), false);
            }
        });
        // The style cards and the appearance values are prepared when Settings opens; the photo
        // thumbnail is decoded right away, but on another thread, so the first frame does not
        // wait for the image.
        me.prewarm_thumb();
        me.refresh_java();
        me
    }

    /// Number of the last read requested (scenes and tests).
    pub fn last_load(&self) -> u64 {
        self.load_req.get()
    }

    /// Notifies of each change to «al cerrar la ventana» (on window close).
    pub fn on_close_changed(&self, f: impl Fn(CloseBehavior) + 'static) {
        self.close_listeners.borrow_mut().push(Box::new(f));
    }

    /// When entering Settings: re-reads everything (like the Flutter providers, which are
    /// created when the page opens).
    pub fn open(&self) {
        self.set_state(|st| st.set_scroll(0.0));
        if self.values.borrow().is_none() {
            self.set_state(|st| st.set_state(LoadState::Loading));
        }
        let req = self.load_req.get() + 1;
        self.load_req.set(req);
        self.load_rev.set(self.rev.get());
        self.actions.load(req);
        self.actions.load_autostart();
        self.rescan_java();
        crate::curseforge::recheck();
        self.refresh_prefs();
    }

    fn set_state(&self, f: impl FnOnce(&SettingsState)) {
        if let Some(ui) = self.ui.upgrade() {
            f(&ui.global::<SettingsState>());
        }
    }

    fn toast(&self, message: &str, error: bool) {
        self.shell.toast(message, error);
    }

    /// Core settings read.
    pub fn loaded(&self, req: u64, r: Result<Values, Failure>) {
        // The answer to an earlier read is never valid (the new one will arrive).
        if req != self.load_req.get() {
            return;
        }
        let pending = self.save_timer.running() || self.saved_seq.get() < self.seq.get();
        let stale = self.load_rev.get() != self.rev.get();
        if (pending || stale) && self.values.borrow().is_some() {
            return;
        }
        match r {
            Ok(v) => {
                let jvm = v.jvm_args.join(" ");
                *self.values.borrow_mut() = Some(v.clone());
                // What is shown is what is on disk: nothing is left to resend.
                self.dirty.set(Fields::NONE);
                self.in_flight.borrow_mut().clear();
                self.set_state(|st| st.set_jvm_args(jvm.into()));
                // What the CLI changed also reaches the window, not just the selector (with a save
                // in progress it does not get here).
                self.sync_outside(&v);
                self.refresh_values();
            }
            Err(f) => {
                if self.values.borrow().is_none() {
                    self.set_state(|st| {
                        st.set_error_message(f.message.as_str().into());
                        st.set_error_detail(f.detail.as_str().into());
                        st.set_state(LoadState::Failed);
                    });
                }
            }
        }
    }

    /// Changes a value and saves it (right away or after `SAVE_DEBOUNCE`).
    fn edit(self: &Rc<Self>, debounce: bool, f: impl FnOnce(&mut Values)) {
        let next = {
            let mut cur = self.values.borrow_mut();
            let Some(v) = cur.as_mut() else { return };
            let before = v.clone();
            f(v);
            if *v == before {
                return;
            }
            let changed = v.diff(&before);
            self.dirty.set(self.dirty.get().union(changed));
            v.clone()
        };
        self.rev.set(self.rev.get() + 1);
        self.sync_outside(&next);
        self.refresh_values();
        if debounce {
            let weak = Rc::downgrade(self);
            self.save_timer
                .start(slint::TimerMode::SingleShot, SAVE_DEBOUNCE, move || {
                    if let Some(s) = weak.upgrade() {
                        s.flush();
                    }
                });
        } else {
            self.save_timer.stop();
            self.flush();
        }
    }

    /// What outside this screen follows the values: the language is seen right away and the
    /// window applies "on close".
    fn sync_outside(&self, next: &Values) {
        let lang = i18n::resolve(next.language.as_deref(), i18n::system_locale().as_deref());
        if lang != self.shell.lang() {
            self.shell.set_language(lang);
            self.refresh_prefs();
            self.refresh_java();
        }
        for l in self.close_listeners.borrow().iter() {
            l(next.close);
        }
    }

    /// Saves what is pending now.
    pub fn flush(&self) {
        let Some(v) = self.values.borrow().clone() else {
            return;
        };
        self.save_timer.stop();
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        let fields = self.dirty.replace(Fields::NONE);
        self.in_flight.borrow_mut().push((seq, fields));
        self.actions.save(&v, fields, seq);
    }

    /// The app closes: what waits for its timer is saved now.
    pub fn finish(&self) {
        if self.save_timer.running() {
            self.flush();
        }
        if self.prefs_timer.running() {
            self.prefs_timer.stop();
            self.actions.save_prefs(&self.shell.appearance.prefs());
        }
    }

    /// Fields edited here that the core has not confirmed yet: what was not sent and what is
    /// in flight.
    fn unconfirmed(&self) -> Fields {
        self.in_flight
            .borrow()
            .iter()
            .fold(self.dirty.get(), |all, (_, f)| all.union(*f))
    }

    /// Resultado de guardar.
    pub fn saved(&self, seq: u64, r: Result<Values, Failure>) {
        self.saved_seq.set(self.saved_seq.get().max(seq));
        match r {
            Ok(disk) => {
                // Confirms what was sent up to `seq` (including the saves that the core merged with
                // this one); what was sent later and what was edited later stay pending.
                self.in_flight.borrow_mut().retain(|(s, _)| *s > seq);
                self.adopt(&disk);
            }
            Err(f) => {
                tracing::warn!(error = %f.detail, "no se pudieron guardar los ajustes");
                // What was not written goes back to pending, except what a later save already
                // carries with the newest value.
                let union =
                    |l: &[(u64, Fields)]| l.iter().fold(Fields::NONE, |all, (_, f)| all.union(*f));
                let mut in_flight = self.in_flight.borrow_mut();
                let (failed, later): (Vec<_>, Vec<_>) =
                    in_flight.drain(..).partition(|(s, _)| *s <= seq);
                *in_flight = later;
                let back = union(&failed).without(union(&in_flight));
                self.dirty.set(self.dirty.get().union(back));
                drop(in_flight);
                if seq == self.seq.get() {
                    self.toast(&i18n::text(&self.shell.lang(), "settingsSaveFailed"), true);
                }
            }
        }
    }

    /// What is on disk moves to the screen for everything that is not being edited here
    /// (changes from the CLI, the MCP or the close dialog).
    fn adopt(&self, disk: &Values) {
        let (before, after) = {
            let mut cur = self.values.borrow_mut();
            let Some(v) = cur.as_mut() else { return };
            let before = v.clone();
            v.adopt(disk, self.unconfirmed());
            (before, v.clone())
        };
        if before == after {
            return;
        }
        if before.jvm_args != after.jvm_args {
            let jvm = after.jvm_args.join(" ");
            self.set_state(|st| st.set_jvm_args(jvm.into()));
        }
        self.sync_outside(&after);
        self.refresh_values();
    }

    /// The close dialog remembered its choice: if Settings has values, the choice is one more
    /// edit (it goes out through the same save, in order with the others, and no old `saved`
    /// undoes it) and returns `true`. With no values loaded it returns `false` and the window
    /// saves it on its own.
    pub fn remember_close(self: &Rc<Self>, close: CloseBehavior) -> bool {
        if self.values.borrow().is_none() {
            return false;
        }
        self.edit(false, |v| v.close = close);
        // If the selector already said that, `edit` does not save, but the disk may have
        // something else.
        if !self.unconfirmed().has(Fields::CLOSE) {
            self.dirty.set(self.dirty.get().union(Fields::CLOSE));
            self.flush();
        }
        true
    }

    fn refresh_values(&self) {
        let Some(v) = self.values.borrow().clone() else {
            return;
        };
        self.set_state(|st| {
            st.set_language(match v.language.as_deref() {
                Some("es") => 1,
                Some("en") => 2,
                _ => 0,
            });
            st.set_close_behavior(match v.close {
                CloseBehavior::Ask => 0,
                CloseBehavior::Tray => 1,
                CloseBehavior::Quit => 2,
            });
            st.set_multiple_games(v.multiple);
            st.set_memory_mb(v.memory_mb.min(i32::MAX as u32) as i32);
            st.set_concurrency(v.concurrency.min(i32::MAX as u32) as i32);
            st.set_auto_updates(v.check_updates);
            st.set_update_channel(match v.update_channel {
                UpdateChannel::Stable => 0,
                UpdateChannel::Beta => 1,
            });
            st.set_state(LoadState::Ready);
        });
    }

    // --- Apariencia -----------------------------------------------------

    /// Changes `ui.json`, applies it to the window and saves it.
    fn prefs(self: &Rc<Self>, debounce: bool, f: impl FnOnce(&mut UiPrefs)) {
        let mut p = self.shell.appearance.prefs();
        let before = p.clone();
        f(&mut p);
        if p == before {
            return;
        }
        let needs_accent = p.accent == AccentMode::Auto
            && (before.accent != AccentMode::Auto || before.uses_image() != p.uses_image())
            && p.uses_image().is_some();
        self.shell.set_prefs(p.clone());
        if needs_accent && let Some(path) = p.uses_image() {
            self.actions.image_accent(path);
        }
        self.refresh_prefs();
        if debounce {
            let weak = Rc::downgrade(self);
            self.prefs_timer
                .start(slint::TimerMode::SingleShot, PREFS_DEBOUNCE, move || {
                    if let Some(s) = weak.upgrade() {
                        s.actions.save_prefs(&s.shell.appearance.prefs());
                    }
                });
        } else {
            self.prefs_timer.stop();
            self.actions.save_prefs(&p);
        }
    }

    /// Imagen elegida y copiada a la carpeta de datos (`None` = cancelada).
    pub fn background_imported(self: &Rc<Self>, r: Result<Option<PathBuf>, Failure>) {
        match r {
            Ok(Some(path)) => self.prefs(false, |p| {
                p.background_image = true;
                p.background_path = Some(path);
            }),
            Ok(None) => {}
            Err(f) => self.toast(&f.message, true),
        }
    }

    fn refresh_prefs(&self) {
        let p = self.shell.appearance.prefs();
        if self.styles.borrow().is_empty() {
            let scale = self
                .ui
                .upgrade()
                .map(|u| u.window().scale_factor())
                .unwrap_or(1.0) as f64;
            let lang = self.shell.lang();
            *self.styles.borrow_mut() = Style::ALL
                .iter()
                .map(|s| style_card(*s, &lang, scale))
                .collect();
            crate::stamp!("style_cards");
        }
        let has_image = p.background_path.as_deref().is_some_and(Path::exists);
        let image = p.background_image && has_image;
        let thumb = if has_image {
            p.background_path
                .as_deref()
                .and_then(|path| self.thumb(path))
        } else {
            None
        };
        // The name in the current language (it changes live).
        let lang = self.shell.lang();
        let styles: Vec<StyleCard> = self
            .styles
            .borrow()
            .iter()
            .zip(Style::ALL)
            .map(|(c, s)| StyleCard {
                name: i18n::text(&lang, style_key(s)).into(),
                ..c.clone()
            })
            .collect();
        // A saved accent that is not on offer has a swatch of its own, last. It stays there whatever
        // is chosen next, because the arrows choose at once and looking around must not lose it. The
        // default nobody chose is not one of them.
        let offered = ACCENT_PRESETS.iter().position(|c| *c == p.accent_preset);
        let chosen =
            p.accent == AccentMode::Preset || p.accent_preset != UiPrefs::default().accent_preset;
        if offered.is_none() && chosen {
            self.own_accent.set(Some(p.accent_preset));
        }
        let last = ACCENT_PRESETS.len();
        let own = self.own_accent.get().map(color);
        if let Some(c) = own
            && self.presets.row_data(last) != own
        {
            if self.presets.row_count() > last {
                self.presets.set_row_data(last, c);
            } else {
                self.presets.push(c);
            }
        }
        self.set_state(|st| {
            set_styles(st, styles);
            st.set_style(Style::ALL.iter().position(|s| *s == p.style).unwrap_or(0) as i32);
            st.set_has_image(has_image);
            st.set_uses_image(image);
            st.set_image_thumb(thumb.unwrap_or_default());
            st.set_accent_mode(match p.accent {
                AccentMode::Style => 0,
                AccentMode::Auto => 1,
                AccentMode::Preset => 2,
            });
            st.set_accent_fixed(p.style.fixed_accent());
            st.set_preset(offered.or(own.map(|_| last)).map_or(-1, |i| i as i32));
            st.set_blur((p.blur / BLUR_MAX) as f32);
            st.set_dim((p.dim / DIM_MAX) as f32);
            st.set_tunable(image || p.style == Style::Landscape);
            st.set_performance(p.performance);
        });
    }

    /// Thumbnail of the background image (360 wide, like `cacheWidth`). If a thread is already
    /// decoding it, `None` now and it arrives with [`Self::thumb_ready`]; if it is a new photo,
    /// it is decoded here.
    fn thumb(&self, path: &Path) -> Option<Image> {
        if let Some((p, img)) = self.image_thumb.borrow().as_ref()
            && p == path
        {
            return Some(img.clone());
        }
        if self.thumb_pending.borrow().as_deref() == Some(path) {
            return None;
        }
        let out = Image::from_rgba8(decode_thumb(path)?);
        *self.image_thumb.borrow_mut() = Some((path.to_owned(), out.clone()));
        Some(out)
    }

    /// Decodes the background photo thumbnail on another thread, if there is one.
    fn prewarm_thumb(&self) {
        let Some(path) = self
            .shell
            .appearance
            .prefs()
            .background_path
            .filter(|p| p.exists())
        else {
            return;
        };
        *self.thumb_pending.borrow_mut() = Some(path.clone());
        let spawned = std::thread::Builder::new()
            .name("ajustes-miniatura".into())
            .spawn({
                let path = path.clone();
                move || {
                    let buf = decode_thumb(&path);
                    post(move |s| s.thumb_ready(&path, buf));
                }
            });
        if spawned.is_err() {
            *self.thumb_pending.borrow_mut() = None;
        }
    }

    /// The thumbnail decoded on another thread arrives: it is stored and, if it is still the
    /// background photo, it is shown.
    fn thumb_ready(&self, path: &Path, buf: Option<SharedPixelBuffer<Rgba8Pixel>>) {
        if self.thumb_pending.borrow().as_deref() == Some(path) {
            *self.thumb_pending.borrow_mut() = None;
        }
        let Some(buf) = buf else { return };
        if self.shell.appearance.prefs().background_path.as_deref() != Some(path) || !path.exists()
        {
            return;
        }
        let img = Image::from_rgba8(buf);
        *self.image_thumb.borrow_mut() = Some((path.to_owned(), img.clone()));
        self.set_state(|st| st.set_image_thumb(img));
        crate::stamp!("miniatura");
    }

    // --- Java -----------------------------------------------------------

    fn rescan_java(&self) {
        *self.java.borrow_mut() = None;
        self.refresh_java();
        self.actions.list_java();
    }

    pub fn java_listed(&self, r: Result<Vec<Java>, Failure>) {
        *self.java.borrow_mut() = Some(r);
        self.refresh_java();
    }

    fn install_java(&self, major: u32) {
        if self.installing.get().is_some() {
            return;
        }
        self.installing.set(Some(major));
        self.java_progress.set((0, 0));
        // Launches also download Java with the "java" stage: the task is reserved beforehand so
        // it is not attributed to any of them.
        let task = lcore::install::next_task_id();
        self.java_task.set(task);
        self.shell.model.borrow_mut().launches.foreign_task(task);
        self.refresh_java();
        self.actions.install_java(major, task);
    }

    pub fn java_installed(&self, major: u32, r: Result<Java, Failure>) {
        self.installing.set(None);
        self.shell
            .model
            .borrow_mut()
            .launches
            .forget_foreign(self.java_task.replace(0));
        let lang = self.shell.lang();
        match r {
            Ok(j) => {
                let text = i18n::text(&lang, "javaInstalled")
                    .replace("{major}", &j.major.to_string())
                    .replace("{version}", &j.version);
                self.toast(&text, false);
                self.rescan_java();
            }
            Err(f) => {
                tracing::warn!(major, error = %f.detail, "no se pudo instalar Java");
                self.toast(&f.message, true);
                self.refresh_java();
            }
        }
    }

    /// Core events: progress of the Java install.
    pub fn on_event(&self, e: &Event) {
        if let Event::Progress {
            task_id,
            done,
            total,
            ..
        } = e
            && *task_id == self.java_task.get()
            && self.installing.get().is_some()
        {
            self.java_progress.set((*done, *total));
            self.refresh_java();
        }
    }

    fn refresh_java(&self) {
        let lang = self.shell.lang();
        let java = self.java.borrow();
        let list: Vec<Java> = match java.as_ref() {
            Some(Ok(l)) => l.clone(),
            _ => vec![],
        };
        let rows: Vec<JavaItem> = list
            .iter()
            .map(|j| JavaItem {
                major: j.major as i32,
                title: match &j.vendor {
                    Some(v) => format!("{} · {v}", j.version),
                    None => j.version.clone(),
                }
                .into(),
                path: j.path.as_str().into(),
                source: match j.source {
                    JavaSource::Managed => 0,
                    JavaSource::Override => 1,
                    JavaSource::System => 2,
                },
            })
            .collect();
        let installing = self.installing.get();
        let (done, total) = self.java_progress.get();
        let installs: Vec<JavaInstallItem> = INSTALLABLE_JAVA
            .iter()
            .map(|m| JavaInstallItem {
                major: *m as i32,
                installed: list
                    .iter()
                    .any(|j| j.major == *m && j.source == JavaSource::Managed),
                installing: installing == Some(*m),
                fraction: if installing == Some(*m) && total > 0 {
                    (done as f32 / total as f32).min(1.0)
                } else {
                    -1.0
                },
            })
            .collect();
        let description = match installing {
            None => i18n::text(&lang, "javaInstallDesc"),
            Some(m) if total == 0 => {
                i18n::text(&lang, "javaInstalling").replace("{major}", &m.to_string())
            }
            Some(m) => i18n::text(&lang, "javaInstallingProgress")
                .replace("{major}", &m.to_string())
                .replace("{done}", &i18n::format_bytes(&lang, done))
                .replace("{total}", &i18n::format_bytes(&lang, total)),
        };
        crate::controller::sync(&self.javas, rows);
        crate::controller::sync(&self.installs, installs);
        let state = match java.as_ref() {
            None => LoadState::Loading,
            Some(Ok(_)) => LoadState::Ready,
            Some(Err(_)) => LoadState::Failed,
        };
        let err = match java.as_ref() {
            Some(Err(f)) => Some(f.clone()),
            _ => None,
        };
        self.set_state(|st| {
            st.set_java_state(state);
            if let Some(f) = err {
                st.set_java_error(f.text(&lang).into());
                st.set_java_error_detail(f.detail.into());
            }
            st.set_java_installing(installing.is_some());
            st.set_install_description(description.into());
        });
    }

    // --- Autoarranque ------------------------------------

    pub fn autostart_loaded(&self, on: bool) {
        self.set_state(|st| st.set_autostart(on));
    }

    pub fn autostart_set(&self, r: Result<bool, Failure>) {
        match r {
            Ok(on) => self.autostart_loaded(on),
            Err(f) => {
                self.toast(&f.message, true);
                self.actions.load_autostart();
            }
        }
    }

    /// Scenes and tests: what is visible? (the page fixed at a scroll offset).
    pub fn scroll_to(&self, y: f32) {
        self.set_state(|st| st.set_scroll(-y));
    }

    /// The route changed: on entering Settings it is re-read; on leaving, what is pending is
    /// saved (`dispose` of the page).
    pub fn route_changed(&self, r: Route) {
        if r == Route::Settings {
            self.open();
        } else if self.save_timer.running() {
            self.flush();
        }
    }
}

/// 360 px thumbnail of a photo (the only thing seen of it in Settings).
fn decode_thumb(path: &Path) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let img = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let small = img.thumbnail(360, 360).to_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(
        small.as_raw(),
        small.width(),
        small.height(),
    ))
}

/// Thumbnail of a style (StylePreview): still style background, at the scale of the card
/// (1280 × 800 → 192 × 120 logical).
/// Sets the style cards reusing the model and its rows: if the whole model is replaced,
/// Slint rebuilds the cards and keyboard focus is lost when choosing a style with the
/// arrow keys.
fn set_styles(st: &SettingsState, styles: Vec<StyleCard>) {
    let model = st.get_styles();
    match model.as_any().downcast_ref::<VecModel<StyleCard>>() {
        Some(vec) if vec.row_count() == styles.len() => {
            for (i, card) in styles.into_iter().enumerate() {
                if vec.row_data(i).as_ref() != Some(&card) {
                    vec.set_row_data(i, card);
                }
            }
        }
        _ => st.set_styles(ModelRc::new(VecModel::from(styles))),
    }
}

pub fn style_card(style: Style, lang: &str, scale: f64) -> StyleCard {
    const K: f64 = 0.15;
    let c = Colors::for_style(style, None);
    let s = K * scale;
    // Shard: the plain page colour with the amber bar. Grafito: its rings, in Slint.
    let art = match style {
        Style::Shard | Style::Graphite => None,
        Style::Sebaspi => {
            let mut base = backdrop::sebaspi_base(c.accent.accent, 1280.0, 800.0, s);
            let f = backdrop::Sphere::new().frame(0.0, 1280.0, 800.0, s, c.accent.accent);
            over(
                &mut base,
                (f.width(), f.height(), f.bytes()),
                (f.x * s).round() as i64,
                (f.y * s).round() as i64,
            );
            Some(base.image())
        }
        Style::Landscape => Some(backdrop::landscape(1280.0, 800.0, s, 0.0).image()),
        Style::Aurora => {
            Some(backdrop::aurora(c.accent.glow, c.background_deep, 1280.0, 800.0, s).image())
        }
    };
    StyleCard {
        name: i18n::text(lang, style_key(style)).into(),
        atmosphere: style == Style::Graphite,
        art: art.unwrap_or_default(),
        background: color(c.background),
        accent: color(c.accent.accent),
        radius: style.radii().0,
    }
}

/// ARB key with the style name.
fn style_key(style: Style) -> &'static str {
    match style {
        Style::Shard => "styleShard",
        Style::Graphite => "styleGraphite",
        Style::Sebaspi => "styleSebaspi",
        Style::Landscape => "appearanceLandscape",
        Style::Aurora => "appearanceAurora",
    }
}

/// Paints `top` (non-premultiplied RGBA) over `base` at physical (x, y).
fn over(base: &mut backdrop::Pixels, top: (usize, usize, &[u8]), x: i64, y: i64) {
    let (top_w, top_h, top_px) = top;
    for ty in 0..top_h {
        let by = y + ty as i64;
        if by < 0 || by >= base.h as i64 {
            continue;
        }
        for tx in 0..top_w {
            let bx = x + tx as i64;
            if bx < 0 || bx >= base.w as i64 {
                continue;
            }
            let t = &top_px[(ty * top_w + tx) * 4..][..4];
            let a = t[3] as f32 / 255.0;
            if a == 0.0 {
                continue;
            }
            let i = (by as usize * base.w + bx as usize) * 4;
            for (b, t) in base.px[i..i + 3].iter_mut().zip(t) {
                *b = (*t as f32 * a + *b as f32 * (1.0 - a)).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argumentos_separados_por_espacios() {
        assert_eq!(
            split_args("  -Xss2M   -XX:+UseG1GC "),
            vec!["-Xss2M", "-XX:+UseG1GC"]
        );
        assert!(split_args("   ").is_empty());
    }

    #[test]
    fn valores_con_los_limites_del_bridge() {
        let mut core = lcore::settings::Settings::default();
        let mut v = Values::from_core(&core);
        v.memory_mb = 100;
        v.concurrency = 500;
        v.language = Some("en".into());
        v.apply(&mut core, Fields::ALL);
        assert_eq!(core.default_memory_mb, 512);
        assert_eq!(core.max_concurrent_downloads, 64);
        assert_eq!(core.language.as_deref(), Some("en"));
        assert_eq!(Values::from_core(&core).language.as_deref(), Some("en"));
    }
}
