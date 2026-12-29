//! First-run wizard (first_run/first_run_page.dart): language, import from Roxy, from
//! `.minecraft` and from other launchers (simulating first), account and summary. The import is also
//! a dialog of Instances ([`FirstRun::open_import`]).
//!
//! `FirstRun` runs on the UI thread and fills `FirstRunState`; the work with the core is
//! done by a `FirstRunActions` (`CoreFirstRun` in the app, a recorder in the tests), which
//! delivers the results with [`post`].

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lcore::events::Event;
use lcore::notice::Notice;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::controller::Controller;
use crate::errors::Failure;
use crate::inst_content::plural;
use crate::other_launchers::{self, OtherSource};
use crate::prefs::UiPrefs;
use crate::{
    FirstRunState, InstancesState, LoadState, MainWindow, OtherCard, Route, RoxyRow, core_notice,
    i18n,
};

/// How long a window opened while something was being imported waits to know whether it was cut.
const CUT_IMPORT_WAIT: Duration = Duration::from_secs(30);
const CUT_IMPORT_POLL: Duration = Duration::from_millis(500);

/// Seed of the landscape: a green hill under an amber sky, dark where the steps are written.
pub const ART_SEED: &str = "amanecer";

/// Must the wizard be shown? Explicitly pending, or unmarked and with no instances or
/// accounts (`needsFirstRun`). Pending and with an import running, it is the one of another window
/// (or was: [`FirstRun::start`]); unmarked, no window has shown it and the import is the
/// CLI's.
pub fn needs_first_run(
    prefs: &UiPrefs,
    import_running: bool,
    has_instances: bool,
    has_accounts: bool,
) -> bool {
    match prefs.first_run_done {
        Some(done) => !done && !import_running,
        None => !has_instances && !has_accounts,
    }
}

/// Sources found (`ImportSourcesView`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Sources {
    pub roxy: Option<String>,
    pub minecraft: Option<String>,
    /// Whose `.minecraft` it is: the card names it.
    pub minecraft_launcher: lcore::import::minecraft::DotMinecraftLauncher,
    /// That `.minecraft` is already in the library (the wizard was closed before the end): again
    /// would be a second instance.
    pub minecraft_in: bool,
    /// CurseForge, Modrinth App, Prism, PolyMC, MultiMC and ATLauncher.
    pub others: Vec<OtherSource>,
}

/// A source of [`Sources::others`], or one chosen by hand.
struct Other {
    source: OtherSource,
    selected: bool,
    plan: Option<Result<RoxyPlan, Failure>>,
}

/// Instance of the Roxy plan (`PlannedInstanceView`).
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub original_id: String,
    pub name: String,
    pub mc: String,
    pub loader: String,
    pub bytes: u64,
    pub backups: u32,
    /// Why it is not imported; the text comes out in the UI's language when drawn.
    pub skipped: Option<Notice>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct RoxyPlan {
    pub instances: Vec<Planned>,
    pub shared_bytes: u64,
    pub warnings: Vec<Notice>,
    /// Something could not be read or brought, so another try may still bring it.
    pub unread: bool,
}

/// Section of the `.minecraft` plan (`SectionView`).
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub section: String,
    pub present: bool,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MinecraftPlan {
    pub name: String,
    pub mc: String,
    pub loader: String,
    pub bytes: u64,
    pub sections: Vec<Section>,
    pub warnings: Vec<Notice>,
}

impl RoxyPlan {
    fn new(p: lcore::import::ImportPlan, unread: bool) -> Self {
        Self {
            warnings: p.warnings.into_iter().collect(),
            unread,
            instances: p
                .instances
                .into_iter()
                .map(|i| Planned {
                    original_id: i.original_id,
                    name: i.name,
                    mc: i.mc,
                    loader: i.loader,
                    bytes: i.bytes,
                    backups: i.backups as u32,
                    skipped: i.skipped_notice,
                })
                .collect(),
            shared_bytes: p.shared.libraries_bytes + p.shared.assets_bytes,
        }
    }
}

impl From<lcore::import::DotMinecraftPlan> for MinecraftPlan {
    fn from(p: lcore::import::DotMinecraftPlan) -> Self {
        Self {
            name: p.name,
            mc: p.game.mc,
            loader: p.game.loader.as_str().into(),
            bytes: p.bytes,
            sections: p
                .sections
                .into_iter()
                .map(|s| Section {
                    section: s.section.as_str().into(),
                    present: s.present,
                    bytes: s.bytes,
                })
                .collect(),
            warnings: p.warnings.into_iter().collect(),
        }
    }
}

/// Display name of a `.minecraft` section (`_section`).
fn section_key(s: &str) -> Option<&'static str> {
    Some(match s {
        "saves" => "sectionSaves",
        "mods" => "sectionMods",
        "config" => "sectionConfig",
        "resourcepacks" => "sectionResourcepacks",
        "shaderpacks" => "sectionShaderpacks",
        "screenshots" => "sectionScreenshots",
        "options" => "sectionOptions",
        "servers" => "sectionServers",
        _ => return None,
    })
}

/// What the wizard requests outside the UI.
pub trait FirstRunActions {
    /// → [`FirstRun::sources`].
    fn detect(&self);
    /// → [`FirstRun::roxy_plan`].
    fn plan_roxy(&self);
    /// → [`FirstRun::minecraft_plan`].
    fn plan_minecraft(&self);
    /// Imports what was chosen, in order → [`FirstRun::importing`] per source,
    /// [`FirstRun::source_failed`] if it could not be, and [`FirstRun::imported`] at the end.
    fn import(&self, roxy: bool, minecraft: bool, others: Vec<OtherSource>);
    /// → [`FirstRun::other_plan`].
    fn plan_other(&self, source: OtherSource);
    /// Asks for a folder → [`FirstRun::picked`], unless none is chosen.
    fn pick_folder(&self);
    /// Saves the language (`None` = the system's).
    fn save_language(&self, language: Option<String>);
    /// Saves in `ui.json` whether the wizard is done.
    fn save_prefs(&self, prefs: &UiPrefs);
    /// Reads the instances again (after importing).
    fn reload(&self);
    /// → [`FirstRun::import_cut`], if what another process is importing ends soon and leaves the
    /// wizard pending.
    fn watch_import(&self);
}

thread_local! {
    static FIRST_RUN: RefCell<Option<Rc<FirstRun>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the wizard.
pub fn post(f: impl FnOnce(&FirstRun) + Send + 'static) {
    crate::slot::post_to(&FIRST_RUN, move |x| f(x));
}

pub fn with(f: impl FnOnce(&FirstRun)) {
    crate::slot::with_slot(&FIRST_RUN, |x| f(x));
}

pub struct FirstRun {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn FirstRunActions>,
    language: RefCell<Option<String>>,
    sources: RefCell<Option<Sources>>,
    roxy: RefCell<Option<Result<RoxyPlan, Failure>>>,
    minecraft: RefCell<Option<Result<MinecraftPlan, Failure>>>,
    others: RefCell<Vec<Other>>,
    /// The import that runs, or the last one, was asked for in the wizard.
    from_wizard: Cell<bool>,
    import_error: RefCell<Option<Failure>>,
    /// 0 eligiendo, 1 importando, 2 hecho.
    phase: Cell<i32>,
    /// Source being imported now: `roxy`, `minecraft` or the key of another one.
    current: RefCell<Option<String>>,
    /// Sources already imported: trying again leaves them alone, or `.minecraft` would come in
    /// twice.
    done: RefCell<Vec<String>>,
    /// Sources that failed the last time they were tried.
    failed: RefCell<Vec<String>>,
    started: Cell<bool>,
    rows: Rc<VecModel<RoxyRow>>,
    other_cards: Rc<VecModel<OtherCard>>,
    art_size: Cell<(f32, f32)>,
    /// Postpones the landscape until the size settles.
    art_timer: slint::Timer,
}

impl FirstRun {
    /// `language` = the core's current setting (`None` = the system's).
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        actions: Box<dyn FirstRunActions>,
        language: Option<String>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            language: RefCell::new(language),
            sources: RefCell::default(),
            roxy: RefCell::default(),
            minecraft: RefCell::default(),
            import_error: RefCell::default(),
            phase: Cell::new(0),
            others: RefCell::default(),
            from_wizard: Cell::new(false),
            current: RefCell::default(),
            done: RefCell::default(),
            failed: RefCell::default(),
            started: Cell::new(false),
            rows: Rc::new(VecModel::default()),
            other_cards: Rc::new(VecModel::default()),
            art_size: Cell::new((0.0, 0.0)),
            art_timer: slint::Timer::default(),
        });
        FIRST_RUN.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<FirstRunState>();
        st.set_roxy_rows(ModelRc::from(me.rows.clone()));
        st.set_others(ModelRc::from(me.other_cards.clone()));
        let weak = Rc::downgrade(&me);
        st.on_language_changed(move |i| {
            if let Some(f) = weak.upgrade() {
                f.set_language(match i {
                    1 => Some("es".into()),
                    2 => Some("en".into()),
                    _ => None,
                });
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_finish(move || {
            if let Some(f) = weak.upgrade() {
                f.finish();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_create_instance(move || {
            if let Some(f) = weak.upgrade() {
                f.finish();
                f.shell.new_instance();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_art_size(move |w, h| {
            let Some(f) = weak.upgrade() else { return };
            f.art_size.set((w, h));
            // Only the last of a burst of sizes (like Home's hero).
            let weak = weak.clone();
            f.art_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::ZERO,
                move || {
                    if let Some(f) = weak.upgrade() {
                        f.refresh_art();
                    }
                },
            );
        });
        let weak = Rc::downgrade(&me);
        st.on_run_import(move || {
            if let Some(f) = weak.upgrade() {
                f.run_import();
            }
        });
        // A source's plan is computed when it is chosen.
        let weak = Rc::downgrade(&me);
        st.on_roxy_toggled(move |_| {
            if let Some(f) = weak.upgrade() {
                f.refresh();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_minecraft_toggled(move |on| {
            if let Some(f) = weak.upgrade() {
                if on && f.minecraft.borrow().is_none() {
                    f.actions.plan_minecraft();
                }
                f.refresh();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_other_toggled(move |i, on| {
            if let Some(f) = weak.upgrade() {
                f.select_other(i as usize, on);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_pick_folder(move || {
            if let Some(f) = weak.upgrade() {
                f.actions.pick_folder();
            }
        });
        let weak = Rc::downgrade(&me);
        ui.global::<InstancesState>().on_import(move || {
            if let Some(f) = weak.upgrade() {
                f.open_import();
            }
        });
        me.refresh();
        me
    }

    /// The import on its own, for who already uses Shard. One that is still running is shown as it
    /// goes; if not, everything is looked for again.
    pub fn open_import(&self) {
        if self.phase.get() != 1 {
            self.phase.set(0);
            self.sources.take();
            self.roxy.take();
            self.minecraft.take();
            self.others.take();
            self.done.take();
            self.failed.take();
            self.set_state(|st| {
                st.set_sources_state(LoadState::Loading);
                st.set_roxy_selected(true);
                st.set_minecraft_selected(false);
                st.set_import_count(0);
            });
            *self.import_error.borrow_mut() = None;
            self.actions.detect();
        }
        self.set_state(|st| st.set_import_open(true));
        self.refresh();
    }

    fn select_other(&self, i: usize, on: bool) {
        let plan = {
            let mut others = self.others.borrow_mut();
            let Some(o) = others.get_mut(i) else { return };
            o.selected = on;
            (on && o.plan.is_none()).then(|| o.source.clone())
        };
        if let Some(source) = plan {
            self.actions.plan_other(source);
        }
        self.set_state(|st| st.set_last_other(i as i32));
        self.refresh();
    }

    /// The folder chosen by hand: whose it is, or why nothing can be imported from it. It comes in
    /// ticked.
    pub fn picked(&self, r: Result<OtherSource, Failure>) {
        let source = match r {
            Ok(source) => source,
            Err(f) => return self.shell.toast(&f.message, true),
        };
        let known = |o: &Other| o.source.path == source.path;
        let found = self.others.borrow().iter().position(known);
        let i = found.unwrap_or_else(|| {
            // First, so that it is in view.
            self.others.borrow_mut().insert(
                0,
                Other {
                    source,
                    selected: false,
                    plan: None,
                },
            );
            0
        });
        self.select_other(i, true);
    }

    pub fn other_plan(&self, key: &str, r: Result<RoxyPlan, Failure>) {
        let mut others = self.others.borrow_mut();
        if let Some(o) = others.iter_mut().find(|o| o.source.key() == key) {
            o.plan = Some(r);
        }
        drop(others);
        self.refresh();
    }

    /// Shows the wizard at `step` (0 = welcome) and starts looking for what to import.
    pub fn show(&self, step: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<FirstRunState>().set_step(step);
        ui.set_first_run(true);
        if !self.started.replace(true) {
            // From here to the end it is pending, whatever is added on the way: an account would
            // be enough for the next start to take this for an old install.
            self.set_done(false);
            self.actions.detect();
        }
        self.refresh();
    }

    /// The start of the app: `shown` is what [`needs_first_run`] says. Pending and not shown,
    /// another process was importing. It may be one that was killed: until the system ends the copy
    /// it was at, it still holds the lock of the import.
    pub fn start(&self, shown: bool, prefs: &UiPrefs) {
        if shown {
            self.show(0);
        } else if prefs.first_run_done == Some(false) {
            self.actions.watch_import();
        }
    }

    /// That import ended without finishing the wizard: it comes back, unless the person already
    /// went somewhere else or is using Home.
    pub fn import_cut(&self) {
        let free = self
            .ui
            .upgrade()
            .is_some_and(|ui| ui.get_route() == Route::Home && !ui.get_home_in_use());
        if free {
            self.show(0);
        }
    }

    fn set_language(&self, language: Option<String>) {
        if *self.language.borrow() == language {
            return;
        }
        *self.language.borrow_mut() = language.clone();
        let lang = i18n::resolve(language.as_deref(), i18n::system_locale().as_deref());
        if lang != self.shell.lang() {
            self.shell.set_language(lang);
        }
        self.actions.save_language(language);
        self.refresh();
    }

    fn refresh_art(&self) {
        let (w, h) = self.art_size.get();
        if w >= 1.0 && h >= 1.0 {
            let art = self.shell.landscape(ART_SEED, 18.0, w, h);
            self.set_state(|st| st.set_art(art));
        }
    }

    /// Saves whether the wizard is done. Pending, it comes back on the next start. Also if it was
    /// so already: with a full disk it could not be saved the first time.
    fn set_done(&self, done: bool) {
        let mut p = self.shell.appearance.prefs();
        p.first_run_done = Some(done);
        self.shell.set_prefs(p.clone());
        self.actions.save_prefs(&p);
    }

    /// Skip or «Ir a Inicio» ("Go to Home"): it is marked done and goes to Home. While something
    /// is being copied it stays pending, until `imported` says how it went.
    fn finish(&self) {
        if self.phase.get() != 1 {
            self.set_done(true);
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.set_first_run(false);
            ui.set_route(Route::Home);
            ui.invoke_route_changed(Route::Home);
        }
    }

    pub fn sources(&self, r: Result<Sources, Failure>) {
        match r {
            Ok(s) => {
                let roxy = s.roxy.is_some();
                let minecraft = s.minecraft.is_some();
                if s.minecraft_in && !self.is_done("minecraft") {
                    self.done.borrow_mut().push("minecraft".into());
                }
                let mut others = self.others.borrow_mut();
                for source in &s.others {
                    if others.iter().all(|o| o.source.path != source.path) {
                        others.push(Other {
                            source: source.clone(),
                            selected: false,
                            plan: None,
                        });
                    }
                }
                drop(others);
                *self.sources.borrow_mut() = Some(s);
                if roxy {
                    self.actions.plan_roxy();
                }
                let wants_mc = self
                    .ui
                    .upgrade()
                    .is_some_and(|u| u.global::<FirstRunState>().get_minecraft_selected());
                if minecraft && wants_mc {
                    self.actions.plan_minecraft();
                }
                self.set_state(|st| st.set_sources_state(LoadState::Ready));
            }
            Err(f) => self.set_state(|st| {
                st.set_sources_error(f.message.as_str().into());
                st.set_sources_error_detail(f.detail.as_str().into());
                st.set_sources_state(LoadState::Failed);
            }),
        }
        self.refresh();
    }

    pub fn roxy_plan(&self, r: Result<RoxyPlan, Failure>) {
        *self.roxy.borrow_mut() = Some(r);
        self.refresh();
    }

    pub fn minecraft_plan(&self, r: Result<MinecraftPlan, Failure>) {
        *self.minecraft.borrow_mut() = Some(r);
        self.refresh();
    }

    fn run_import(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<FirstRunState>();
        let s = self.sources.borrow().clone().unwrap_or_default();
        let left = |source: &str| !self.is_done(source);
        let roxy = st.get_roxy_selected() && s.roxy.is_some() && left("roxy");
        let minecraft = st.get_minecraft_selected() && s.minecraft.is_some() && left("minecraft");
        let others: Vec<OtherSource> = self
            .others
            .borrow()
            .iter()
            .filter(|o| o.selected && left(&o.source.key()))
            .map(|o| o.source.clone())
            .collect();
        if self.phase.get() == 1 || !(roxy || minecraft || !others.is_empty()) {
            return;
        }
        self.from_wizard.set(ui.get_first_run());
        // If the app is closed before the end, the wizard comes back: only it imports. Again,
        // because it may be done with an earlier import.
        if self.from_wizard.get() {
            self.set_done(false);
        }
        self.phase.set(1);
        // One that failed and is left out now still did.
        self.failed.borrow_mut().retain(|f| match f.as_str() {
            "roxy" => !roxy,
            "minecraft" => !minecraft,
            key => others.iter().all(|o| o.key() != key),
        });
        st.set_import_done(0);
        st.set_import_total(0);
        *self.import_error.borrow_mut() = None;
        self.refresh();
        self.actions.import(roxy, minecraft, others);
    }

    fn is_done(&self, source: &str) -> bool {
        self.done.borrow().iter().any(|d| d == source)
    }

    /// The source being imported, if there was one and it did not fail, is in.
    fn close_current(&self) {
        self.done.borrow_mut().extend(self.current.take());
    }

    /// Starts importing `source` (`roxy`, `minecraft` or the key of another one).
    pub fn importing(&self, source: &str) {
        self.close_current();
        *self.current.borrow_mut() = Some(source.to_owned());
        self.set_state(|st| {
            st.set_import_done(0);
            st.set_import_total(0);
        });
        self.refresh();
    }

    /// The source being imported could not be.
    pub fn source_failed(&self) {
        self.failed.borrow_mut().extend(self.current.take());
        self.refresh();
    }

    /// Finished: new instances and the first error, if there was one.
    pub fn imported(&self, count: u32, error: Option<Failure>) {
        self.phase.set(2);
        self.close_current();
        self.set_state(|st| {
            // With what an earlier try brought.
            st.set_import_count(st.get_import_count() + count as i32);
        });
        *self.import_error.borrow_mut() = error.clone();
        self.actions.reload();
        self.refresh();
        if !self.from_wizard.get() {
            // What the wizard left behind is in.
            if error.is_none() && self.shell.appearance.prefs().first_run_done == Some(false) {
                self.set_done(true);
            }
            // Closed while this was being copied, only a notice can say how it went.
            let closed = self
                .ui
                .upgrade()
                .is_some_and(|ui| !ui.global::<FirstRunState>().get_import_open());
            if closed {
                let lang = self.shell.lang();
                match error {
                    Some(f) => {
                        let text = i18n::text(&lang, "firstRunImportCut");
                        self.shell
                            .toast(&text.replace("{reason}", &f.text(&lang)), true);
                    }
                    None => {
                        let count = count as usize;
                        self.shell
                            .toast(&plural(&lang, "firstRunImported", count), false);
                    }
                }
            }
            return;
        }
        // With everything in, closing the app on the next steps does not bring the wizard back.
        // Skipped while this was being copied, only a notice can say how it went.
        let skipped = self.ui.upgrade().is_some_and(|ui| !ui.get_first_run());
        match error {
            None if skipped || self.failed.borrow().is_empty() => self.set_done(true),
            Some(f) if skipped => {
                // Another window may have been told that it was done.
                self.set_done(false);
                let lang = self.shell.lang();
                let text = i18n::text(&lang, "firstRunImportCut");
                self.shell
                    .toast(&text.replace("{reason}", &f.text(&lang)), true);
            }
            _ => {}
        }
    }

    /// Import progress (stage `import`).
    pub fn on_event(&self, e: &Event) {
        if let Event::Progress {
            stage, done, total, ..
        } = e
            && stage == "import"
            && self.phase.get() == 1
        {
            let (d, t) = (*done, *total);
            self.set_state(|st| {
                st.set_import_done(d.min(i32::MAX as u64) as i32);
                st.set_import_total(t.min(i32::MAX as u64) as i32);
            });
        }
    }

    fn set_state(&self, f: impl FnOnce(&FirstRunState)) {
        if let Some(ui) = self.ui.upgrade() {
            f(&ui.global::<FirstRunState>());
        }
    }

    fn refresh_others(&self, st: &FirstRunState, lang: &str, status: &dyn Fn(&str) -> i32) {
        let (mut chosen, mut first_failed) = (false, None);
        let running = self.phase.get() == 1;
        let home = std::env::home_dir();
        let mut cards = Vec::new();
        for o in self.others.borrow().iter() {
            let key = o.source.key();
            let mut card = OtherCard {
                title: o.source.launcher.title().into(),
                path: short_path(&o.source.path, home.as_deref()).into(),
                status: status(&key),
                selected: o.selected,
                plan_state: LoadState::Loading,
                ..Default::default()
            };
            // Something of it can still come in.
            let mut left = true;
            match &o.plan {
                None => {}
                Some(Err(f)) => {
                    card.plan_error = f.text(lang).into();
                    card.plan_state = LoadState::Failed;
                }
                Some(Ok(p)) => {
                    let todo = p.instances.iter().filter(|i| i.skipped.is_none());
                    let (count, bytes) = todo.fold((0, 0), |(n, b), i| (n + 1, b + i.bytes));
                    left = count > 0 || p.unread;
                    card.count = count;
                    card.unread = p.unread;
                    card.size = i18n::format_bytes(lang, bytes).into();
                    card.rows = ModelRc::new(VecModel::from(rows(lang, p)));
                    card.warnings = strings(&notices(lang, &p.warnings));
                    card.warnings_total = p.warnings.len() as i32;
                    card.plan_state = LoadState::Ready;
                }
            }
            if o.selected && !running && card.status != 2 {
                chosen |= left || card.status == 3;
                if card.status == 3 {
                    first_failed.get_or_insert(cards.len() as i32);
                }
            }
            cards.push(card);
        }
        crate::controller::sync(&self.other_cards, cards);
        st.set_others_chosen(chosen);
        st.set_failed_other(first_failed.unwrap_or(-1));
    }

    /// Copies the state to the UI.
    pub fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<FirstRunState>();
        let lang = self.shell.lang();
        st.set_language(match self.language.borrow().as_deref() {
            Some("es") => 1,
            Some("en") => 2,
            _ => 0,
        });
        let s = self.sources.borrow().clone().unwrap_or_default();
        st.set_roxy_path(s.roxy.clone().unwrap_or_default().into());
        st.set_minecraft_path(s.minecraft.clone().unwrap_or_default().into());
        st.set_minecraft_launcher({
            use lcore::import::minecraft::DotMinecraftLauncher as L;
            match s.minecraft_launcher {
                L::Official => 0,
                L::Tlauncher => 1,
                L::Sklauncher => 2,
            }
        });
        let phase = self.phase.get();
        st.set_import_phase(phase);
        let status = |source: &str| -> i32 {
            if self.current.borrow().as_deref() == Some(source) {
                1
            } else if self.is_done(source) {
                2
            } else if self.failed.borrow().iter().any(|f| f == source) {
                3
            } else {
                0
            }
        };
        st.set_roxy_status(status("roxy"));
        st.set_minecraft_status(status("minecraft"));
        self.refresh_others(&st, &lang, &status);
        match self.import_error.borrow().as_ref() {
            Some(f) => {
                st.set_import_error(f.text(&lang).into());
                st.set_import_error_detail(f.detail.as_str().into());
            }
            None => st.set_import_error("".into()),
        }

        match self.roxy.borrow().as_ref() {
            None => st.set_roxy_plan_state(LoadState::Loading),
            Some(Err(f)) => {
                st.set_roxy_plan_error(f.text(&lang).into());
                st.set_roxy_plan_state(LoadState::Failed);
            }
            Some(Ok(p)) => {
                let todo: Vec<&Planned> =
                    p.instances.iter().filter(|i| i.skipped.is_none()).collect();
                st.set_roxy_count(todo.len() as i32);
                st.set_roxy_unread(p.unread);
                st.set_roxy_size(
                    i18n::format_bytes(&lang, todo.iter().map(|i| i.bytes).sum()).into(),
                );
                st.set_roxy_shared(i18n::format_bytes(&lang, p.shared_bytes).into());
                crate::controller::sync(&self.rows, rows(&lang, p));
                st.set_roxy_warnings(strings(&notices(&lang, &p.warnings)));
                st.set_roxy_warnings_total(p.warnings.len() as i32);
                st.set_roxy_plan_state(LoadState::Ready);
            }
        }
        match self.minecraft.borrow().as_ref() {
            None => st.set_minecraft_plan_state(LoadState::Loading),
            Some(Err(f)) => {
                st.set_minecraft_plan_error(f.text(&lang).into());
                st.set_minecraft_plan_state(LoadState::Failed);
            }
            Some(Ok(p)) => {
                st.set_minecraft_name(p.name.as_str().into());
                st.set_minecraft_mc(p.mc.as_str().into());
                st.set_minecraft_loader(p.loader.as_str().into());
                st.set_minecraft_size(i18n::format_bytes(&lang, p.bytes).into());
                let tags: Vec<String> = p
                    .sections
                    .iter()
                    .filter(|s| s.present)
                    .map(|s| {
                        let name = section_key(&s.section)
                            .map(|k| i18n::text(&lang, k))
                            .unwrap_or_else(|| s.section.clone());
                        // A line never breaks between a name, its number and its unit.
                        let size = i18n::format_bytes(&lang, s.bytes);
                        format!("{name} {size}").replace(' ', "\u{a0}")
                    })
                    .collect();
                st.set_minecraft_tags(tags.join("\u{a0}· ").into());
                st.set_minecraft_warnings(strings(&notices(&lang, &p.warnings)));
                st.set_minecraft_warnings_total(p.warnings.len() as i32);
                st.set_minecraft_plan_state(LoadState::Ready);
            }
        }
    }
}

/// The instances of a plan, one per row.
fn rows(lang: &str, p: &RoxyPlan) -> Vec<RoxyRow> {
    p.instances
        .iter()
        .map(|i| RoxyRow {
            name: i.name.as_str().into(),
            mc: i.mc.as_str().into(),
            loader: i.loader.as_str().into(),
            size: i18n::format_bytes(lang, i.bytes).into(),
            backups: i.backups as i32,
            skipped: i
                .skipped
                .as_ref()
                .map(|n| core_notice::text(lang, n))
                .unwrap_or_default()
                .into(),
        })
        .collect()
}

/// How many notices of a source its card shows.
const MAX_NOTICES: usize = 20;

/// The core's notices in the UI's language: the first ones, and how many more there are.
fn notices(lang: &str, list: &[Notice]) -> Vec<String> {
    let shown = list.iter().take(MAX_NOTICES);
    let mut out: Vec<String> = shown.map(|n| core_notice::text(lang, n)).collect();
    if let more @ 1.. = list.len().saturating_sub(MAX_NOTICES) {
        out.push(plural(lang, "modpackMoreWarnings", more));
    }
    out
}

fn strings(list: &[String]) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        list.iter()
            .map(|s| s.as_str().into())
            .collect::<Vec<slint::SharedString>>(),
    ))
}

/// A path as it is shown: `~/…` under the home folder, whole anywhere else and on Windows.
fn short_path(path: &Path, home: Option<&Path>) -> String {
    let rest = home
        .filter(|_| !cfg!(windows))
        .and_then(|h| path.strip_prefix(h).ok());
    match rest {
        Some(r) => Path::new("~").join(r).display().to_string(),
        None => path.display().to_string(),
    }
}

/// The wizard against the core (replaces `api/import.rs`).
pub struct CoreFirstRun {
    pub backend: crate::backend::Backend,
    pub lang: i18n::Lang,
}

impl FirstRunActions for CoreFirstRun {
    fn detect(&self) {
        let core = self.backend.core.clone();
        self.backend.rt.spawn(async move {
            let roxy = lcore::import::roxy::default_source_root();
            let roxy_ok = tokio::fs::metadata(roxy.join("game").join("accounts"))
                .await
                .is_ok_and(|m| m.is_dir());
            // The first one found: the one `plan_minecraft` and `import` use
            // (`find_source_root`).
            let mc = tokio::task::spawn_blocking(|| {
                lcore::import::minecraft::find_sources().into_iter().next()
            })
            .await
            .ok()
            .flatten();
            let minecraft_in = match &mc {
                Some(f) => core.dot_minecraft_in(&f.path).await.unwrap_or(false),
                None => false,
            };
            // Only to show them: the import finds its folders by itself.
            let home = std::env::home_dir();
            let short = |p: &Path| short_path(p, home.as_deref());
            let s = Sources {
                minecraft_in,
                roxy: roxy_ok.then(|| short(&roxy)),
                minecraft: mc.as_ref().map(|f| short(&f.path)),
                minecraft_launcher: mc.map(|f| f.launcher).unwrap_or_default(),
                others: other_launchers::detect().await,
            };
            post(move |f| f.sources(Ok(s)));
        });
    }

    fn plan_roxy(&self) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let opts = lcore::import::RoxyImportOptions {
                dry_run: true,
                ..Default::default()
            };
            let r = core
                .import_roxy(&opts)
                .await
                .map(|r| RoxyPlan::new(r.plan, r.failed.is_some()))
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |f| f.roxy_plan(r));
        });
    }

    fn plan_minecraft(&self) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let mut opts = lcore::import::DotMinecraftImport::new(
                lcore::import::minecraft::find_source_root(),
            );
            opts.dry_run = true;
            let r = core
                .import_dot_minecraft(&opts)
                .await
                .map(|r| MinecraftPlan::from(r.plan))
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |f| f.minecraft_plan(r));
        });
    }

    fn plan_other(&self, source: OtherSource) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let r = other_launchers::import(&core, &source, true)
                .await
                .map(RoxyPlan::from)
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |f| f.other_plan(&source.key(), r));
        });
    }

    fn pick_folder(&self) {
        let lang = self.lang.clone();
        self.backend.rt.spawn(async move {
            let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await else {
                return;
            };
            let r = other_launchers::identify(folder.path()).await.map_err(|e| {
                let mut f = Failure::new(&lang.get(), &e);
                if matches!(e, lcore::Error::InvalidInput(_)) {
                    f.message = i18n::text(&lang.get(), "importNotALauncher");
                }
                f
            });
            post(move |f| f.picked(r));
        });
    }

    fn import(&self, roxy: bool, minecraft: bool, others: Vec<OtherSource>) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let mut count = 0u32;
            let mut error = None;
            if roxy {
                post(|f| f.importing("roxy"));
                let opts = lcore::import::RoxyImportOptions {
                    dry_run: false,
                    ..Default::default()
                };
                let failed = match core.import_roxy(&opts).await {
                    Ok(r) => {
                        count += r.imported.len() as u32;
                        // What came in and what was left out, instead of what was foreseen.
                        let plan = RoxyPlan::new(r.plan, r.failed.is_some());
                        post(move |f| f.roxy_plan(Ok(plan)));
                        r.failed
                    }
                    Err(e) => Some(e),
                };
                if let Some(e) = failed {
                    post(|f| f.source_failed());
                    error = Some(Failure::new(&lang.get(), &e));
                }
            }
            if minecraft {
                post(|f| f.importing("minecraft"));
                let mut opts = lcore::import::DotMinecraftImport::new(
                    lcore::import::minecraft::find_source_root(),
                );
                opts.once = true;
                match core.import_dot_minecraft(&opts).await {
                    Ok(r) => count += u32::from(r.imported.is_some()),
                    Err(e) => {
                        post(|f| f.source_failed());
                        error = error.or(Some(Failure::new(&lang.get(), &e)));
                    }
                }
            }
            for source in others {
                let key = source.key();
                post(move |f| f.importing(&key));
                let failed = match other_launchers::import(&core, &source, false).await {
                    Ok(mut r) => {
                        count += r.imported.len() as u32;
                        let e = r.failed.take();
                        // What came in and what was left out, instead of what was foreseen.
                        let mut plan = RoxyPlan::from(r);
                        plan.unread = e.is_some();
                        post(move |f| f.other_plan(&source.key(), Ok(plan)));
                        e
                    }
                    Err(e) => Some(e),
                };
                if let Some(e) = failed {
                    post(|f| f.source_failed());
                    error = error.or(Some(Failure::new(&lang.get(), &e)));
                }
            }
            post(move |f| f.imported(count, error));
        });
    }

    fn save_language(&self, language: Option<String>) {
        let core = self.backend.core.clone();
        let saving = crate::backend::Saving::start();
        self.backend.rt.spawn(async move {
            let _saving = saving;
            if let Err(e) = core.update_settings(|s| s.language = language).await {
                tracing::warn!(error = %e, "no se pudo guardar el idioma");
                crate::backend::post(Controller::settings_not_saved);
            }
        });
    }

    fn save_prefs(&self, prefs: &UiPrefs) {
        // On the UI thread, like Settings: no crossed writes.
        if let Err(e) = crate::prefs::save_first_run(self.backend.core.paths().root(), prefs) {
            tracing::warn!(error = %e, "no se pudo guardar ui.json");
            crate::backend::post(Controller::settings_not_saved);
        }
    }

    fn reload(&self) {
        self.backend.load();
    }

    fn watch_import(&self) {
        let core = self.backend.core.clone();
        self.backend.rt.spawn(async move {
            let start = Instant::now();
            // Free twice in a row: between two sources the lock is free for a moment, and another
            // window marks the wizard right after the last one.
            let mut free = 0;
            while free < 2 {
                if start.elapsed() > CUT_IMPORT_WAIT {
                    return;
                }
                tokio::time::sleep(CUT_IMPORT_POLL).await;
                free = if core.import_running() { 0 } else { free + 1 };
            }
            let prefs = crate::prefs::load(core.paths().root(), || true);
            if prefs.first_run_done == Some(false) {
                post(|f| f.import_cut());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of thousands is taller than what the software renderer can draw, and it panics.
    #[test]
    fn miles_de_avisos_se_resumen() {
        let list: Vec<_> = (0..3000).map(lcore::notice::unreadable_skipped).collect();
        let shown = super::notices("es", &list);
        assert_eq!(shown.len(), MAX_NOTICES + 1);
        assert_eq!(
            shown[MAX_NOTICES],
            format!("Y {} avisos más", 3000 - MAX_NOTICES)
        );
        assert_eq!(
            super::notices("es", &list[..MAX_NOTICES]).len(),
            MAX_NOTICES
        );
    }

    #[test]
    fn asistente_solo_la_primera_vez() {
        let mut p = UiPrefs::default();
        assert!(needs_first_run(&p, false, false, false));
        assert!(
            needs_first_run(&p, true, false, false),
            "nobody has shown it: the import is the CLI's"
        );
        assert!(
            !needs_first_run(&p, false, true, false),
            "con instancias, sin marca: no"
        );
        assert!(
            !needs_first_run(&p, false, false, true),
            "con cuentas, sin marca: no"
        );
        p.first_run_done = Some(false);
        assert!(
            needs_first_run(&p, false, true, true),
            "pendiente a mano: sí"
        );
        assert!(
            !needs_first_run(&p, true, true, true),
            "another window is importing"
        );
        p.first_run_done = Some(true);
        assert!(!needs_first_run(&p, false, false, false));
    }

    #[cfg(unix)]
    #[test]
    fn ruta_corta() {
        let short = |p: &str, home: Option<&str>| short_path(Path::new(p), home.map(Path::new));
        let home = Some("/home/a");
        assert_eq!(short("/home/a/.minecraft", home), "~/.minecraft");
        // Another folder that starts the same.
        assert_eq!(short("/home/ab/x", home), "/home/ab/x");
        assert_eq!(short("/home/a/.minecraft", None), "/home/a/.minecraft");
    }
}
