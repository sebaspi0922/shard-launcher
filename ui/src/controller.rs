//! Joins the Rust state with the Slint UI. Runs on the UI thread: the work with the core
//! is done by `backend` in tokio and delivers the results here with
//! `slint::invoke_from_event_loop`.
//!
//! Rule: Rust is the source of truth. Slint only keeps view state (hover, focus); the
//! rest is copied from the models in `refresh`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use lcore::events::Event;
use lcore::instance::Edition;
use slint::{ComponentHandle, Image, Model as _, ModelRc, SharedPixelBuffer, VecModel};

use crate::appearance::Appearance;
use crate::cache::Capped;
use crate::home::{self, Server, Status};
use crate::instances::{self, Load, Phase, Record};
use crate::launch::{self, Failure};
use crate::notices::{CrashNotice, Crashes, StoppedGame, Update, UpdateStatus, UpdateView};
use crate::prefs::UiPrefs;
use crate::{
    AccountChip, Activity, ContentState, Fmt, HeroSun, HomeState, InstanceItem, InstanceState,
    InstanceTab, InstancesState, LaunchFailure, LaunchPhase, LaunchState, LoadState, MainWindow,
    Notices, OneLine, PillItem, Route, SelectMenu, ServerItem, SettingsState, StopState,
    UpdatePhase, art, errors, face, i18n,
};

/// What the UI asks to do outside itself (core, dialogs). The real app uses the core;
/// the tests, a recorder. Methods with a default body do nothing: whoever wants them
/// overrides them.
pub trait Actions {
    /// Instance detail (if there is no `Opener`; see `set_opener`).
    fn open_instance(&self, _id: &str) {}
    /// Launch (the controller already marked the instance as «Preparando», "Preparing").
    fn play(&self, id: &str);
    /// Close the running game.
    fn stop(&self, _id: &str) {}
    /// «Nueva instancia» ("New instance") (if there are no dialog hooks).
    fn new_instance(&self) {}
    /// Trash (if there are no dialog hooks).
    fn show_trash(&self) {}
    /// Reads the instances again («Reintentar», "Retry"). `false`: nobody will.
    fn load_instances(&self) -> bool {
        false
    }
    /// Launch going straight into a server, with its account if it has one.
    fn join_server(&self, instance_id: &str, _address: &str, _account: Option<&str>) {
        self.play(instance_id)
    }
    /// Add server.
    fn add_server(&self) {}
    /// Doctor.
    fn diagnose(&self, _instance_id: &str) {}
    /// The player says that the game that Stop closed had frozen: it is saved and Doctor opens.
    fn game_froze(&self, _game: &StoppedGame) {}
    /// Instance logs (phase 3: detail, Logs tab).
    fn show_logs(&self, instance_id: &str) {
        self.open_instance(instance_id)
    }
    /// Install the new version (AppImage).
    fn install_update(&self) {}
    /// Open the new AppImage and exit.
    fn restart_update(&self, _path: &std::path::Path) {}
    fn open_url(&self, _url: &str) {}
    /// `true` if it ended up on the clipboard.
    fn copy_text(&self, _text: &str) -> bool {
        false
    }
    /// Query the servers' status again (on entering Home and on coming back to the window).
    fn refresh_servers(&self) {}
    /// Save `ui.json` (the Library's edition filter).
    fn save_prefs(&self, _prefs: &UiPrefs) {}
}

/// Why a game was not stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopFailure {
    /// `shard doctor --bisect` is testing it: closing it would read as "this mod breaks it".
    Bisect,
    /// It is still open.
    StillOpen,
}

/// Whoever wants to hear about each model change (tray, etc.).
type Listener = Box<dyn Fn(&instances::Model)>;

/// Whoever opens an instance's detail (phase 3: `instance::InstanceDetail`).
type Opener = Box<dyn Fn(&str, Option<InstanceTab>)>;

/// Whoever opens a dialog (phase 3: create instance, trash).
type Hook = Box<dyn Fn()>;

/// Cap on the stored landscapes: each window size leaves a new one.
const ART_BYTES: usize = 64 << 20;
/// Seed of the landscape of Home without instances: amber sky over sand, the colours of the app.
const NO_INSTANCE_ART: &str = "shard-170";
/// Cap on server favicons (64×64 = 16 KiB each).
const FAVICON_BYTES: usize = 8 << 20;

/// Where «Entrar» takes an instance.
struct Join {
    /// Id of the saved server, if it is one.
    server: Option<String>,
    address: String,
    account: Option<String>,
}

impl Join {
    fn to(s: &Server) -> Self {
        Self {
            server: Some(s.id.clone()),
            address: s.address.clone(),
            account: s.account_id.clone(),
        }
    }
}

pub struct Controller {
    ui: slint::Weak<MainWindow>,
    lang: i18n::Lang,
    pub model: RefCell<instances::Model>,
    /// Current time in Unix seconds (fixed in the parity scenes).
    now: Box<dyn Fn() -> i64>,
    /// Landscapes already painted by (seed, block, physical width, physical height).
    art: RefCell<Capped<(String, u32, u32, u32)>>,
    items: Rc<VecModel<InstanceItem>>,
    editions: Rc<VecModel<PillItem>>,
    home_recent: Rc<VecModel<InstanceItem>>,
    home_picker: Rc<VecModel<InstanceItem>>,
    home_servers: Rc<VecModel<ServerItem>>,
    actions: Box<dyn Actions>,
    toast_timer: slint::Timer,
    /// Groups of ids that differ only in case that were already reported (see `case_conflicts`).
    case_conflicts: RefCell<Vec<Vec<String>>>,
    /// `created_at` of each instance in the lists read, to know when an id has passed to another.
    created: RefCell<HashMap<String, i64>>,
    listeners: RefCell<Vec<Listener>>,
    opener: RefCell<Option<Opener>>,
    new_instance_hook: RefCell<Option<Hook>>,
    trash_hook: RefCell<Option<Hook>>,
    /// The instance launched last from the tray and what brings the window to the front.
    from_tray: RefCell<Option<(String, Hook)>>,
    /// Instancia elegida en Inicio (`homeSelectionProvider`).
    selected: RefCell<Option<String>>,
    /// Saved servers (`None` = not read yet) and their status per address.
    servers: RefCell<Option<Vec<Server>>>,
    statuses: RefCell<HashMap<String, Status>>,
    /// Decoded favicons, by hash of the base64.
    favicons: RefCell<Capped<u64>>,
    hero_size: Cell<(f32, f32)>,
    /// Postpones the hero landscape until the size settles.
    hero_timer: slint::Timer,
    /// Landscapes actually painted (cached ones do not count).
    painted: Cell<usize>,
    /// Address and account of the last «Entrar» of each instance, for its «Reintentar».
    joins: RefCell<HashMap<String, Join>>,
    /// Temporizadores de «Iniciando» por instancia.
    starting: RefCell<HashMap<String, slint::Timer>>,
    pub update: RefCell<Update>,
    /// Progress of installing the new version (stage `update`).
    update_progress: Cell<f32>,
    pub crashes: RefCell<Crashes>,
    /// «¿Se congeló?» ("Did it freeze?"), while it is on the screen.
    stopped: RefCell<Option<StoppedGame>>,
    pub appearance: Rc<Appearance>,
}

fn phase_state(p: Phase) -> LaunchState {
    let (phase, done, total) = match p {
        Phase::Idle => (LaunchPhase::Idle, 0, 0),
        Phase::Preparing => (LaunchPhase::Preparing, 0, 0),
        Phase::Downloading { done, total } => (LaunchPhase::Downloading, done, total),
        Phase::Starting => (LaunchPhase::Starting, 0, 0),
        Phase::Running => (LaunchPhase::Running, 0, 0),
        Phase::Error => (LaunchPhase::Error, 0, 0),
    };
    let progress = if total > 0 {
        (done as f32 / total as f32).min(1.0)
    } else {
        -1.0
    };
    LaunchState {
        phase,
        done: done.min(i32::MAX as u64) as i32,
        total: total.min(i32::MAX as u64) as i32,
        progress,
        notice: Default::default(),
        stopping: false,
        outside: false,
        crashed: false,
    }
}

/// Copies `new` into `model` touching only the rows that change (this way Slint does not
/// recreate the cards and the hover is not lost).
pub fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, new: Vec<T>) {
    while model.row_count() > new.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, row) in new.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if old == row => {}
            Some(_) => model.set_row_data(i, row),
            None => model.push(row),
        }
    }
}

/// `{nombre}` → value in an ARB text.
/// The file a URL points to (the last part of the path, without query or anchor).
pub(crate) fn nombre_de_url(url: &str) -> &str {
    let ruta = url.split(['?', '#']).next().unwrap_or(url);
    ruta.rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(ruta)
}

pub(crate) fn fill(text: String, args: &[(&str, &str)]) -> String {
    args.iter()
        .fold(text, |t, (k, v)| t.replace(&format!("{{{k}}}"), v))
}

/// The signal as shown: `SIGSEGV (11)`, or just the number if it has no common name.
fn signal_label(signal: i32) -> String {
    match lcore::launch::signal_name(signal) {
        Some(name) => format!("{name} ({signal})"),
        None => signal.to_string(),
    }
}

fn canvas_image(cv: &art::Canvas) -> Image {
    let mut px = cv.to_bgra();
    for p in px.as_chunks_mut::<4>().0.iter_mut() {
        p.swap(0, 2);
    }
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
        &px,
        cv.w as u32,
        cv.h as u32,
    ))
}

impl Controller {
    pub fn new(
        ui: &MainWindow,
        lang: &str,
        now: Box<dyn Fn() -> i64>,
        actions: Box<dyn Actions>,
    ) -> Rc<Self> {
        i18n::select(lang);
        let ctl = Rc::new(Self {
            ui: ui.as_weak(),
            lang: lang.into(),
            model: RefCell::new(instances::Model {
                grid: true,
                ..Default::default()
            }),
            now,
            art: RefCell::new(Capped::new(ART_BYTES)),
            items: Rc::new(VecModel::default()),
            editions: Rc::new(VecModel::default()),
            home_recent: Rc::new(VecModel::default()),
            home_picker: Rc::new(VecModel::default()),
            home_servers: Rc::new(VecModel::default()),
            actions,
            toast_timer: slint::Timer::default(),
            case_conflicts: RefCell::default(),
            created: RefCell::default(),
            listeners: RefCell::default(),
            opener: RefCell::default(),
            new_instance_hook: RefCell::default(),
            trash_hook: RefCell::default(),
            from_tray: RefCell::default(),
            selected: RefCell::default(),
            servers: RefCell::default(),
            statuses: RefCell::default(),
            favicons: RefCell::new(Capped::new(FAVICON_BYTES)),
            hero_size: Cell::new((0.0, 0.0)),
            hero_timer: slint::Timer::default(),
            painted: Cell::new(0),
            joins: RefCell::default(),
            starting: RefCell::default(),
            update: RefCell::default(),
            update_progress: Cell::new(-1.0),
            crashes: RefCell::default(),
            stopped: RefCell::default(),
            appearance: Appearance::new(ui),
        });
        ui.global::<Fmt>().set_decimal(i18n::decimal(lang).into());
        ui.global::<Fmt>().on_one_line(|text, cursor| {
            let before = text.get(..cursor as usize).unwrap_or(&text);
            OneLine {
                changed: text.contains('\r'),
                cursor: before.replace('\r', "").len() as i32,
                text: text.replace('\r', "").into(),
            }
        });
        ui.global::<SelectMenu>().on_label_of(|options, value| {
            let chosen = options.iter().find(|o| o.value == value);
            chosen.map(|o| o.label).unwrap_or_default()
        });
        let st = ui.global::<InstancesState>();
        st.set_items(ModelRc::from(ctl.items.clone()));
        st.set_edition_items(ModelRc::from(ctl.editions.clone()));
        on!(ctl, st, on_search, |c, q| {
            c.model.borrow_mut().query = q.to_string();
            c.refresh();
        });
        on!(ctl, st, on_grid_changed, |c, g| c.model.borrow_mut().grid =
            g);
        on!(ctl, st, on_edition_changed, |c, e| c.set_edition(&e));
        on!(ctl, st, on_open, |c, id| c.open_instance(&id, None));
        on!(ctl, st, on_play, |c, id| c.play(&id));
        on!(ctl, st, on_new_instance, |c| c.new_instance());
        on!(ctl, st, on_show_trash, |c| c.show_trash());
        on!(ctl, st, on_retry, |c| c.retry_instances());
        let weak = Rc::downgrade(&ctl);
        st.on_art(move |id, width, height| {
            weak.upgrade()
                .map(|c| c.landscape(&id, 12.0, width, height))
                .unwrap_or_default()
        });
        let weak = Rc::downgrade(&ctl);
        st.on_icon_art(move |id, side| {
            weak.upgrade()
                .map(|c| c.instance_icon(&id, side))
                .unwrap_or_default()
        });

        let hs = ui.global::<HomeState>();
        hs.set_recent(ModelRc::from(ctl.home_recent.clone()));
        hs.set_picker(ModelRc::from(ctl.home_picker.clone()));
        hs.set_servers(ModelRc::from(ctl.home_servers.clone()));
        on!(ctl, hs, on_select, |c, id| {
            *c.selected.borrow_mut() = Some(id.to_string());
            c.refresh();
        });
        on!(ctl, hs, on_play, |c, id| c.play(&id));
        on!(ctl, hs, on_dismiss_failure, |c, id| {
            c.model.borrow_mut().launches.dismiss(&id);
            c.refresh();
        });
        on!(ctl, hs, on_open, |c, id| c.open_instance(&id, None));
        on!(ctl, hs, on_see_all_instances, |c| c
            .navigate(Route::Instances));
        on!(ctl, hs, on_see_all_servers, |c| c.navigate(Route::Servers));
        on!(ctl, hs, on_join, |c, id| c.join(&id));
        on!(ctl, hs, on_new_instance, |c| c.new_instance());
        on!(ctl, hs, on_add_server, |c| c.actions.add_server());
        on!(ctl, hs, on_diagnose, |c, id| c.actions.diagnose(&id));
        on!(ctl, hs, on_show_logs, |c, id| c.show_logs(&id));
        on!(ctl, hs, on_hero_size, |c, w, h| {
            c.hero_size.set((w, h));
            // At startup several step sizes arrive in a row: only the last one is painted, on the
            // next turn of the loop.
            let weak = Rc::downgrade(&c);
            c.hero_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::ZERO,
                move || {
                    if let Some(c) = weak.upgrade() {
                        c.refresh_hero_art();
                    }
                },
            );
        });

        let nt = ui.global::<Notices>();
        on!(ctl, nt, on_update_dismiss, |c| {
            c.update.borrow_mut().dismissed = true;
            c.refresh_notices();
        });
        on!(ctl, nt, on_update_install, |c| {
            let ok = c.update.borrow_mut().begin_install();
            if ok {
                c.update_progress.set(-1.0);
                c.refresh_notices();
                c.actions.install_update();
            }
        });
        on!(ctl, nt, on_update_restart, |c| {
            // Restarting quits the app, and with it the modpack being installed.
            let running =
                c.ui.upgrade()
                    .map(|u| u.global::<ContentState>().get_modpack_running())
                    .unwrap_or_default();
            if !running.is_empty() {
                let msg = i18n::text(&c.lang(), "modpackRestartLater");
                c.toast(&fill(msg, &[("name", &running)]), true);
                return;
            }
            // And the import.
            if c.ui.upgrade().is_some_and(|u| u.get_busy()) {
                c.toast(&i18n::text(&c.lang(), "importRestartLater"), true);
                return;
            }
            let path = c.update.borrow().path.clone();
            if let Some(p) = path {
                c.actions.restart_update(&p);
            }
        });
        on!(ctl, nt, on_update_download, |c| {
            let url = c
                .update
                .borrow()
                .info
                .as_ref()
                .map(|i| i.download_url.clone());
            if let Some(u) = url {
                c.actions.open_url(&u);
            }
        });
        on!(ctl, nt, on_update_copy, |c| {
            let Some(ui) = c.ui.upgrade() else { return };
            let command = ui.global::<Notices>().get_update_command();
            let ok = c.actions.copy_text(&command);
            let key = if ok { "copied" } else { "updateCopyFailed" };
            c.toast(&i18n::text(&c.lang(), key), !ok);
        });
        on!(ctl, nt, on_update_notes, |c| {
            let url = c
                .update
                .borrow()
                .info
                .as_ref()
                .and_then(|i| i.notes_url.clone());
            if let Some(u) = url {
                c.actions.open_url(&u);
            }
        });
        on!(ctl, nt, on_crash_dismiss, |c| {
            c.crashes.borrow_mut().dismiss();
            c.refresh_notices();
        });
        on!(ctl, nt, on_crash_diagnose, |c| {
            if let Some(id) = c.take_crash() {
                c.actions.diagnose(&id);
            }
        });
        on!(ctl, nt, on_crash_logs, |c| {
            if let Some(id) = c.take_crash() {
                c.show_logs(&id);
            }
        });

        on!(ctl, nt, on_stopped_dismiss, |c| {
            c.stopped.take();
            c.refresh_notices();
        });
        on!(ctl, nt, on_stopped_froze, |c| {
            let game = c.stopped.take();
            c.refresh_notices();
            if let Some(game) = game {
                c.actions.game_froze(&game);
            }
        });

        on!(ctl, ui, on_activity_clicked, |c, id| c
            .open_instance(&id, None));
        on!(ctl, ui, on_activity_logs, |c, id| c.show_logs(&id));
        let stop = ui.global::<StopState>();
        on!(ctl, stop, on_ask, |c, id| c.ask_stop(&id));
        on!(ctl, stop, on_accept, |c| c.accept_stop());
        on!(ctl, ui, on_route_changed, |c, r| {
            if r == Route::Home {
                c.actions.refresh_servers();
            }
            // «Hace 2 horas» is worked out when it is painted: hours may have passed.
            if matches!(r, Route::Home | Route::Instances) {
                c.refresh();
            }
            // Outside Skins the viewer's depth buffer is not needed.
            if r != Route::Skins {
                crate::skin_mesh::soltar_profundidad();
            }
            crate::settings::with(|s| s.route_changed(r));
            crate::content::route_changed();
        });
        on!(ctl, ui, on_resized, |c, w, h| {
            // The system also maximizes and restores, without the button.
            if let Some(ui) = c.ui.upgrade() {
                ui.set_is_maximized(ui.window().is_maximized());
            }
            c.appearance.resized(w, h);
        });
        ctl.appearance.set_prefs(UiPrefs::default());
        ctl.refresh();
        ctl.refresh_notices();
        ctl
    }

    /// The person comes back to the window: meanwhile the hours have passed and the servers may
    /// have changed (the core keeps each ping for 30 s).
    pub fn came_back(&self) {
        self.refresh();
        let seen = self
            .ui
            .upgrade()
            .is_some_and(|ui| matches!(ui.get_route(), Route::Home | Route::Servers));
        // At startup the list is on its way, with its statuses.
        if seen && self.servers.borrow().is_some() {
            self.actions.refresh_servers();
        }
    }

    /// Calls `f` every time the model changes (tray, etc.).
    pub fn on_refresh(&self, f: impl Fn(&instances::Model) + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    /// What the UI asks for outside itself (for the controllers of other screens: Doctor,
    /// links...).
    pub fn actions(&self) -> &dyn Actions {
        self.actions.as_ref()
    }

    /// Who opens an instance's detail; without it, `Actions::open_instance`.
    pub fn set_opener(&self, f: impl Fn(&str, Option<InstanceTab>) + 'static) {
        *self.opener.borrow_mut() = Some(Box::new(f));
    }

    /// Who opens «Nueva instancia» ("New instance") and the trash; without them, `Actions`.
    pub fn set_dialog_hooks(&self, new_instance: impl Fn() + 'static, trash: impl Fn() + 'static) {
        *self.new_instance_hook.borrow_mut() = Some(Box::new(new_instance));
        *self.trash_hook.borrow_mut() = Some(Box::new(trash));
    }

    /// Opens the detail of `id` (on `tab` or on the default tab).
    pub fn open_instance(&self, id: &str, tab: Option<InstanceTab>) {
        match self.opener.borrow().as_ref() {
            Some(f) => f(id, tab),
            None => self.actions.open_instance(id),
        }
    }

    /// «Ver registros» ("View logs"): the detail on the Logs tab.
    pub fn show_logs(&self, id: &str) {
        if self.opener.borrow().is_some() {
            self.open_instance(id, Some(InstanceTab::Logs));
        } else {
            self.actions.show_logs(id);
        }
    }

    pub fn new_instance(&self) {
        match self.new_instance_hook.borrow().as_ref() {
            Some(f) => f(),
            None => self.actions.new_instance(),
        }
    }

    pub fn show_trash(&self) {
        match self.trash_hook.borrow().as_ref() {
            Some(f) => f(),
            None => self.actions.show_trash(),
        }
    }

    /// The instance `id` as the UI paints it (`None` = it is not there).
    /// Loader of an instance in the list (`horizon`, `fabric`...).
    pub fn loader_of(&self, id: &str) -> Option<String> {
        self.model.borrow().by_id(id).map(|r| r.loader.clone())
    }

    pub fn instance_item(&self, id: &str) -> Option<InstanceItem> {
        let m = self.model.borrow();
        m.by_id(id).map(|r| self.item(&m, r))
    }

    /// Last launch failure of `id` (note under the header).
    pub fn launch_failure(&self, id: &str) -> LaunchFailure {
        let m = self.model.borrow();
        let edition = m.by_id(id).map_or("", |r| r.edition.as_str());
        self.failure(m.launches.state(id).failure.as_ref(), edition)
    }

    fn navigate(&self, r: Route) {
        if let Some(ui) = self.ui.upgrade() {
            ui.set_route(r);
            ui.invoke_route_changed(r);
        }
    }

    /// Another instance may take the id of a deleted one: neither its launch, its error, its
    /// console nor its unexpected-exit notice are for it.
    pub fn instance_deleted(&self, id: &str) {
        crate::console::with(|c| c.forget(id));
        self.created.borrow_mut().remove(id);
        self.model.borrow_mut().launches.forget(id);
        let mut crashes = self.crashes.borrow_mut();
        if crashes.notice.as_ref().is_some_and(|n| n.instance_id == id) {
            crashes.dismiss();
        }
        drop(crashes);
        self.stopped.borrow_mut().take_if(|g| g.instance_id == id);
        self.refresh();
        self.refresh_notices();
    }

    /// There is an account to play with: the launches that failed for lack of one no longer say so.
    pub fn account_available(&self) {
        self.dismiss_launches(&["account_not_found"]);
    }

    /// The account that plays has just signed in, or is another one: the launches that asked to
    /// sign in no longer do.
    pub fn account_signed_in(&self) {
        self.model.borrow_mut().launches.session_changed();
        self.dismiss_launches(&launch::SESSION_KINDS);
    }

    fn dismiss_launches(&self, kinds: &[&str]) {
        if self.model.borrow_mut().launches.dismiss_kinds(kinds) {
            self.refresh();
        }
    }

    /// Closes the unexpected-exit notice and returns its instance.
    fn take_crash(&self) -> Option<String> {
        let id = self
            .crashes
            .borrow()
            .notice
            .as_ref()
            .map(|n| n.instance_id.clone());
        self.crashes.borrow_mut().dismiss();
        self.refresh_notices();
        id
    }

    /// Launches an instance («Jugar» button or tray menu). After a launch that failed, the button
    /// is «Reintentar»: if it was entering a server, it enters it again.
    pub fn play(&self, id: &str) {
        let failure = self.model.borrow().launches.state(id).failure;
        let begun = self.model.borrow_mut().launches.begin(id);
        if !begun {
            return;
        }
        self.from_tray.take();
        self.refresh();
        let join = self.joins.borrow_mut().remove(id);
        match join.filter(|_| matches!(failure, Some(Failure::Launch { .. }))) {
            Some(join) => match self.join_again(join) {
                Some(join) => self.join_server(id, join),
                None => self.actions.play(id),
            },
            None => self.actions.play(id),
        }
    }

    /// «Jugar …» in the tray menu. The window may be hidden: `show` brings it to the front if
    /// there is something to say about this launch.
    pub fn play_from_tray(&self, id: &str, show: impl Fn() + 'static) {
        self.play(id);
        *self.from_tray.borrow_mut() = Some((id.to_owned(), Box::new(show)));
    }

    /// `true` if `id` was launched from the tray: the window comes to the front.
    fn show_if_from_tray(&self, id: &str) -> bool {
        let launch = self.from_tray.borrow_mut().take_if(|(i, _)| i == id);
        if let Some((_, show)) = &launch {
            show();
        }
        launch.is_some()
    }

    /// The Join to repeat: a saved server, as it is now (it may have been edited because of the
    /// failure). `None` if it is no longer saved.
    fn join_again(&self, join: Join) -> Option<Join> {
        let Some(id) = &join.server else {
            return Some(join);
        };
        let servers = self.servers.borrow();
        servers.iter().flatten().find(|s| s.id == *id).map(Join::to)
    }

    fn join_server(&self, id: &str, join: Join) {
        self.actions
            .join_server(id, &join.address, join.account.as_deref());
        self.joins.borrow_mut().insert(id.to_owned(), join);
    }

    /// Any Stop button: opens the question.
    pub fn ask_stop(&self, id: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let m = self.model.borrow();
        if m.phase(id) != Phase::Running || m.launches.stopping(id) {
            return;
        }
        let Some(r) = m.by_id(id) else { return };
        let st = ui.global::<StopState>();
        st.set_name(r.name.as_str().into());
        st.set_bedrock(r.edition == Edition::Bedrock.as_str());
        st.set_id(id.into());
    }

    /// The question was answered yes.
    pub fn accept_stop(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<StopState>();
        let id = st.get_id();
        st.set_id("".into());
        let begun = self.model.borrow_mut().launches.begin_stop(&id);
        if begun {
            self.refresh();
            self.actions.stop(&id);
        }
    }

    /// Result of `Core::stop_instance` (`false` = it saw no game to close). Closed, the
    /// phase changes with the event of the core or with the poll of other processes.
    pub fn stop_done(&self, id: &str, result: Result<bool, StopFailure>) {
        if !matches!(result, Ok(true)) {
            self.model.borrow_mut().launches.end_stop(id);
        }
        if let Err(f) = result {
            let key = match f {
                StopFailure::Bisect => "stopBisect",
                StopFailure::StillOpen => "stopFailed",
            };
            self.toast_about(id, key, true);
        }
        self.refresh();
    }

    /// Asks whether the game that Stop just closed had frozen.
    pub fn ask_froze(&self, game: StoppedGame) {
        *self.stopped.borrow_mut() = Some(game);
        self.forget_stopped();
        self.refresh_notices();
    }

    /// The question is about the last game of the instance: it goes away when there is another one.
    /// `true` if it did.
    fn forget_stopped(&self) -> bool {
        let m = self.model.borrow();
        let again = |g: &mut StoppedGame| {
            let id = &g.instance_id;
            // The event that says that the game ended may still be on its way.
            m.launches.state(id).busy() || m.phase(id) == Phase::Running && !m.launches.stopping(id)
        };
        self.stopped.borrow_mut().take_if(again).is_some()
    }

    /// The core opened the game. Without a process, it is in an app that Shard cannot follow
    /// (Microsoft Store and the like): it says so, since Play comes back at once.
    pub fn launched(&self, id: &str, game: &lcore::launch::GameInfo) {
        self.launch_done(id, Ok(game.game_id));
        if game.pid.is_none() {
            self.toast_about(id, "launchOutside", false);
        }
    }

    /// Toast with a text about an instance (`{name}`).
    fn toast_about(&self, id: &str, key: &str, error: bool) {
        let msg = i18n::text(&self.lang(), key);
        self.toast(&fill(msg, &[("name", &self.name_of(id))]), error);
    }

    fn name_of(&self, id: &str) -> String {
        let m = self.model.borrow();
        m.by_id(id).map_or(id, |r| r.name.as_str()).to_owned()
    }

    /// What was chosen is on screen, but the next start will not have it.
    pub fn settings_not_saved(&self) {
        self.toast(&i18n::text(&self.lang(), "settingsSaveFailed"), true);
    }

    /// Those of one pass, in a single notice: each one would take the place of the previous one.
    pub fn automatic_backups_failed(&self, failed: &[(String, lcore::Error)]) {
        let (mut names, mut errors) = (Vec::new(), Vec::new());
        for (id, e) in failed {
            let name = self.model.borrow().by_id(id).map(|r| r.name.clone());
            names.push(name.unwrap_or_else(|| id.clone()));
            let (error, _) = errors::describe(&self.lang(), e);
            if !errors.contains(&error) {
                errors.push(error);
            }
        }
        let (key, arg) = match names.len() {
            1 => ("backupAutoFailed", "name"),
            _ => ("backupAutoFailedMany", "names"),
        };
        self.toast(
            &fill(
                i18n::text(&self.lang(), key),
                &[(arg, &names.join(", ")), ("error", &errors.join(" "))],
            ),
            true,
        );
    }

    /// «Entrar» de un servidor (Inicio y Servidores).
    pub fn join(&self, server_id: &str) {
        let server = self
            .servers
            .borrow()
            .as_ref()
            .and_then(|l| l.iter().find(|s| s.id == server_id).cloned());
        let Some(s) = server else { return };
        let Some(id) = s.instance_id.clone() else {
            return;
        };
        self.begin_join(&id, Join::to(&s));
    }

    /// Opens the game of an instance in that address. `false`: the instance is not there or
    /// cannot enter a server, or it is already open or opening.
    pub fn enter(&self, instance: &str, address: &str, account: Option<&str>) -> bool {
        let join = Join {
            server: None,
            address: address.to_owned(),
            account: account.map(str::to_owned),
        };
        self.begin_join(instance, join)
    }

    fn begin_join(&self, instance: &str, join: Join) -> bool {
        let can_enter = self
            .model
            .borrow()
            .by_id(instance)
            .is_some_and(Record::enters_servers);
        if !can_enter {
            return false;
        }
        let begun = self.model.borrow_mut().launches.begin(instance);
        if begun {
            self.refresh();
            self.join_server(instance, join);
        }
        begun
    }

    /// Answer of the `Core::launch` that `holder` (`Launches::holder`) asked for: if that instance
    /// was deleted meanwhile, it is for nobody.
    pub fn launch_answered(
        &self,
        id: &str,
        holder: u64,
        result: Result<lcore::launch::GameInfo, Failure>,
    ) {
        if self.model.borrow().launches.holder(id) != holder {
            return;
        }
        match result {
            Ok(game) => self.launched(id, &game),
            Err(f) => self.launch_done(id, Err(f)),
        }
    }

    /// Resultado de `Core::launch`.
    pub fn launch_done(&self, id: &str, result: Result<u64, Failure>) {
        let failed = result.is_err();
        let mut outdated = false;
        let timers = match result {
            Ok(game) => self.model.borrow_mut().launches.launched(id, game),
            Err(f) => {
                let launches = &mut self.model.borrow_mut().launches;
                outdated = launches.outdated(id, &f);
                launches.failed(id, f);
                vec![]
            }
        };
        self.timers(timers);
        if failed && (outdated || !self.shows_failure(id)) {
            let name = self.name_of(id);
            let why = self.launch_failure(id).detail;
            let msg = i18n::text(&self.lang(), "launchFailedWhy");
            self.toast(&fill(msg, &[("reason", &why), ("name", &name)]), true);
        }
        // It does not stay as a note next to an account that can play.
        if outdated {
            self.model.borrow_mut().launches.dismiss(id);
        }
        self.refresh();
        if failed {
            self.show_if_from_tray(id);
        }
    }

    /// The page in view says why `id` did not open: the big card of Home and the page of the
    /// instance do; a card or a row only says that it failed.
    fn shows_failure(&self, id: &str) -> bool {
        let Some(ui) = self.ui.upgrade() else {
            return false;
        };
        match ui.get_route() {
            Route::Home => self.home_instance_id().as_deref() == Some(id),
            Route::Instances => ui.global::<InstanceState>().get_id() == id,
            _ => false,
        }
    }

    fn timers(&self, list: Vec<launch::Timer>) {
        for t in list {
            match t {
                launch::Timer::Start(id) => {
                    let timer = slint::Timer::default();
                    let key = id.clone();
                    let weak = self.ui.clone();
                    timer.start(
                        slint::TimerMode::SingleShot,
                        launch::STARTING_TIMEOUT,
                        move || {
                            if weak.upgrade().is_none() {
                                return;
                            }
                            crate::backend::with_controller(|c| c.starting_timeout(&key));
                        },
                    );
                    self.starting.borrow_mut().insert(id, timer);
                }
                launch::Timer::Cancel(id) => {
                    self.starting.borrow_mut().remove(&id);
                }
            }
        }
    }

    /// «Iniciando» ("Starting") expired: the game is considered open.
    pub fn starting_timeout(&self, id: &str) {
        let more = self.model.borrow_mut().launches.running(id);
        self.timers(more);
        self.refresh();
    }

    /// A core event (already on the UI thread).
    pub fn on_event(&self, e: &Event) {
        let timers = self.model.borrow_mut().launches.on_event(e);
        self.timers(timers);
        let crash_changed = self.crashes.borrow_mut().on_event(e);
        if self.update_progress_from(e) {
            self.refresh_notices();
        }
        if crash_changed {
            // A new one takes the place of the question.
            if self.crashes.borrow().notice.is_some() {
                self.stopped.take();
            }
            self.refresh_notices();
        }
        self.refresh();
        // The e4mc link (`LanLink`, `LanLinkEnded`) belongs to the Friends tab.
        crate::friends::with(|f| f.on_event(e));
        // The first game of Bedrock creates the folder of its worlds, and any of them can leave
        // new ones.
        if let Event::GameExited { instance_id, .. } = e {
            crate::bedrock_content::with(|b| b.game_ended(instance_id));
        }
        // BedrockOnLinux's Xbox sign-in, on the detail of whichever of its instances is open.
        if let Event::BedrockSignIn {
            instance_id,
            needed,
            ..
        } = e
        {
            let mut shown = false;
            crate::instance::with(|d| shown = d.xbox_state(*needed));
            // Launched from Home, the list or the tray: the notice and its button are on the
            // instance's page, so say it here (once per launch).
            if *needed && !shown {
                let name = self
                    .instance_item(instance_id)
                    .map_or_else(|| instance_id.clone(), |i| i.name.to_string());
                let msg = i18n::text(&self.lang(), "bedrockXboxSignedOutLaunched")
                    .replace("{name}", &name);
                self.toast(&msg, false);
            }
            if *needed {
                self.show_if_from_tray(instance_id);
            }
        }
    }

    /// A batch of `Progress` events already on the UI thread: the state of each one, as if
    /// they had arrived one by one, and a single repaint at the end (a `Progress` does not
    /// change the unexpected-exit notices).
    pub fn on_progress(&self, events: &[Event]) {
        let mut update = false;
        for e in events {
            let timers = self.model.borrow_mut().launches.on_event(e);
            self.timers(timers);
            update |= self.update_progress_from(e);
        }
        if update {
            self.refresh_notices();
        }
        self.refresh();
    }

    /// Saves the app update's progress if `e` is its own (stage `update`). `true` if it was.
    fn update_progress_from(&self, e: &Event) -> bool {
        if let Event::Progress {
            stage, done, total, ..
        } = e
            && stage == "update"
            && *total > 0
        {
            self.update_progress
                .set((*done as f32 / *total as f32).min(1.0));
            return true;
        }
        false
    }

    pub fn lang(&self) -> String {
        self.lang.get()
    }

    /// The language as it is at each moment, for the actions against the core.
    pub fn shared_lang(&self) -> i18n::Lang {
        self.lang.clone()
    }

    /// "Now" in Unix seconds (fixed in the scenes and the tests).
    pub fn now(&self) -> i64 {
        (self.now)()
    }

    pub fn set_language(&self, lang: &str) {
        self.lang.set(lang);
        i18n::select(lang);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Fmt>().set_decimal(i18n::decimal(lang).into());
        }
        self.refresh();
        self.refresh_notices();
    }

    /// New list without a read order (tests and scenes).
    pub fn set_instances(&self, list: Vec<Record>) {
        let n = list.len();
        self.model.borrow_mut().set_all(list);
        self.listed(n);
    }

    /// List brought by read number `seq` (see `backend::begin_read`), with its groups of ids
    /// that differ only in case: if a read that started later was already applied, everything
    /// is discarded, the notice too.
    pub fn set_instances_read(&self, seq: u64, list: Vec<Record>, conflicts: Vec<Vec<String>>) {
        let n = list.len();
        if self.model.borrow_mut().set_all_read(seq, list) {
            self.listed(n);
            self.case_conflicts(conflicts);
        }
    }

    fn listed(&self, n: usize) {
        self.forget_replaced();
        self.refresh();
        crate::timing::ready(n);
        // The name of the notice's instance may have arrived now.
        self.refresh_notices();
    }

    /// Deleted from outside (CLI, MCP) and created again with the same id: nobody else says it.
    /// One that is only missing may come back from the trash, and its launch goes on.
    fn forget_replaced(&self) {
        let mut replaced = vec![];
        for r in &self.model.borrow().all {
            let before = self.created.borrow_mut().insert(r.id.clone(), r.created_at);
            if before.is_some_and(|b| b != r.created_at) {
                replaced.push((r.id.clone(), r.created_at));
            }
        }
        for (id, created_at) in replaced {
            self.instance_deleted(&id);
            self.created.borrow_mut().insert(id, created_at);
        }
    }

    pub fn set_failed(&self, message: String, detail: String) {
        self.model.borrow_mut().load = Load::Failed(errors::Failure {
            kind: "io".into(),
            cause: None,
            message,
            detail,
        });
        self.refresh();
    }

    /// «Reintentar» ("Retry") after a failed read of the list.
    pub fn retry_instances(&self) {
        if self.actions.load_instances() {
            self.model.borrow_mut().load = Load::Loading;
            self.refresh();
        }
    }

    /// Like `set_failed`, for the failure of read number `seq`.
    pub fn set_failed_read(&self, seq: u64, error: errors::Failure) {
        if self.model.borrow_mut().fail_read(seq, error) {
            self.refresh();
        }
    }

    /// Sets an instance's phase (tests and scenes; `debugSet` in Flutter).
    pub fn set_phase(&self, id: &str, phase: Phase) {
        self.model.borrow_mut().launches.force(id, phase, None);
        self.refresh();
    }

    /// Like `set_phase`, with the reason for a failure.
    pub fn set_failure(&self, id: &str, failure: Failure) {
        self.model
            .borrow_mut()
            .launches
            .force(id, Phase::Error, Some(failure));
        self.refresh();
    }

    /// Game open when the app started.
    pub fn restore_game(&self, id: &str, game_id: u64) {
        self.model.borrow_mut().launches.restore(id, game_id);
        self.refresh();
    }

    /// After losing core events: the games that are still alive (see `Launches::resync`).
    pub fn resync_games(&self, live: &[(String, u64)]) {
        let timers = self.model.borrow_mut().launches.resync(live);
        self.timers(timers);
        self.refresh();
    }

    /// Instances with a live game from another process (see `Launches::sync_external`). It
    /// only repaints if something changed: it is called every few seconds forever.
    pub fn sync_external_games(&self, running: &[String]) {
        let outside = |id: &&String| self.model.borrow().launches.outside(id);
        let others: Vec<&String> = running.iter().filter(|id| !outside(id)).collect();
        if self.model.borrow_mut().launches.sync_external(running) {
            for id in others.into_iter().filter(outside) {
                crate::console::with(|k| k.forget(id));
            }
            self.refresh();
        }
    }

    /// Warns (without an error) if the list read has ids that differ only in case
    /// (`lcore::instance::case_conflicts`). Only when they change: the list is re-read often.
    fn case_conflicts(&self, groups: Vec<Vec<String>>) {
        if *self.case_conflicts.borrow() == groups {
            return;
        }
        if !groups.is_empty() {
            let ids = groups
                .iter()
                .map(|g| g.join(" / "))
                .collect::<Vec<_>>()
                .join(", ");
            self.toast(
                &fill(
                    i18n::text(&self.lang(), "instancesCaseConflict"),
                    &[("ids", &ids)],
                ),
                false,
            );
        }
        *self.case_conflicts.borrow_mut() = groups;
    }

    /// Aviso breve abajo (SnackBar), 4 s.
    pub fn toast(&self, message: &str, error: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_toast_message(message.into());
        ui.set_toast_error(error);
        ui.set_toast_shown(true);
        let weak = self.ui.clone();
        self.toast_timer.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_secs(4),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_toast_shown(false);
                }
            },
        );
    }

    /// Active account of the rail (`None` = no account).
    pub fn set_account(&self, name: Option<&str>) {
        let Some(ui) = self.ui.upgrade() else { return };
        // The face painted at the size of the avatar (inside its 1 px border).
        let scale = ui.window().scale_factor() as f64;
        ui.set_account(match name {
            Some(n) => AccountChip {
                present: true,
                name: n.into(),
                face: face::painted_face(n, 38.0, scale),
            },
            None => AccountChip::default(),
        });
    }

    pub fn set_servers(&self, list: Vec<Server>) {
        *self.servers.borrow_mut() = Some(list);
        self.refresh();
    }

    pub fn set_statuses(&self, list: Vec<(String, Status)>) {
        self.statuses.borrow_mut().extend(list);
        self.refresh();
    }

    /// Saved servers (`None` while they have not been read).
    pub fn servers(&self) -> Option<Vec<Server>> {
        self.servers.borrow().clone()
    }

    /// Last known status of an address.
    pub fn status(&self, address: &str) -> Option<Status> {
        self.statuses.borrow().get(address).cloned()
    }

    /// Forgets the statuses (they are queried again: «Consultando…» ("Checking...") is shown).
    pub fn clear_statuses(&self) {
        self.statuses.borrow_mut().clear();
        self.refresh();
    }

    /// Home instance (the chosen one or the last one played).
    pub fn home_instance_id(&self) -> Option<String> {
        let selected = self.selected.borrow().clone();
        home::home_instance(&self.model.borrow().all, selected.as_deref()).map(|r| r.id.clone())
    }

    /// Preferencias de apariencia (`ui.json`).
    pub fn set_prefs(&self, p: UiPrefs) {
        let edition = p.library_edition.clone();
        self.appearance.set_prefs(p);
        if std::mem::replace(&mut self.model.borrow_mut().edition, edition.clone()) != edition {
            self.refresh();
        }
    }

    /// Chose an edition chip in the Library: it filters and remembers it in `ui.json`.
    fn set_edition(&self, edition: &str) {
        self.model.borrow_mut().edition = edition.to_owned();
        self.refresh();
        self.actions
            .save_prefs(&self.appearance.set_library_edition(edition));
    }

    /// Edition that Content browses without a target (the last one chosen, from `ui.json`).
    pub fn content_edition(&self) -> String {
        self.appearance.prefs().content_edition
    }

    /// Chose an edition chip in Content: it remembers it in `ui.json`.
    pub fn set_content_edition(&self, edition: &str) {
        self.actions
            .save_prefs(&self.appearance.set_content_edition(edition));
    }

    /// `false` if the result is discarded (an installation is in progress).
    pub fn update_checked(&self, info: Option<UpdateView>, manual: bool) -> bool {
        let accepted = self.update.borrow_mut().checked(info, manual);
        self.refresh_notices();
        accepted
    }

    /// Another update channel: the offered version belonged to the previous one.
    pub fn update_forget(&self) {
        self.update.borrow_mut().forget();
        self.refresh_notices();
    }

    /// Manual check in progress («Buscando…», "Searching..."). `false` if there is nothing to
    /// check: with an installation in progress or a `checked` list it would discard the
    /// response, so it is not even requested and the state stays as it was.
    pub fn update_checking(&self) -> bool {
        let consulta = {
            let mut u = self.update.borrow_mut();
            let consulta = !matches!(u.status, UpdateStatus::Installing | UpdateStatus::Ready);
            if consulta {
                u.status = UpdateStatus::Checking;
            }
            consulta
        };
        self.refresh_notices();
        consulta
    }

    pub fn update_check_failed(&self, error: errors::Failure, manual: bool) {
        self.update.borrow_mut().check_failed(error, manual);
        self.refresh_notices();
    }

    pub fn update_installed(&self, result: Result<std::path::PathBuf, errors::Failure>) {
        {
            let mut u = self.update.borrow_mut();
            match result {
                Ok(p) => {
                    u.status = UpdateStatus::Ready;
                    u.path = Some(p);
                }
                Err(e) => {
                    u.status = UpdateStatus::Failed;
                    u.error = Some(e);
                }
            }
        }
        self.refresh_notices();
    }

    /// Aviso de cierre inesperado (escenas; `debugShow`).
    pub fn show_crash(&self, n: CrashNotice) {
        self.crashes.borrow_mut().notice = Some(n);
        self.refresh_notices();
    }

    /// Block landscape (art.dart) at a logical size, painted at the window scale and stored so
    /// as not to repeat it.
    pub fn landscape(&self, seed: &str, block: f64, width: f32, height: f32) -> Image {
        let scale = self
            .ui
            .upgrade()
            .map(|u| u.window().scale_factor())
            .unwrap_or(1.0) as f64;
        let (w, h) = ((width as f64).max(1.0), (height as f64).max(1.0));
        let key = (
            seed.to_owned(),
            (block * 10.0) as u32,
            (w * scale).round() as u32,
            (h * scale).round() as u32,
        );
        if let Some(img) = self.art.borrow_mut().get(&key) {
            return img;
        }
        self.painted.set(self.painted.get() + 1);
        let img = canvas_image(&art::landscape(seed, block, w, h, scale));
        self.art.borrow_mut().insert(key, img.clone());
        img
    }

    /// Square of an instance's landscape, for its icon: a 96 × 96 scene painted at the physical
    /// size of the icon. In one of 22 × 22 the sun, never smaller than 5 px of radius, would
    /// fill half of it. It shares the cache of the landscapes, whose block is never 0, and
    /// `landscapes_painted` does not count it.
    pub fn instance_icon(&self, id: &str, side: f32) -> Image {
        const SCENE: f64 = 96.0;
        let scale = self
            .ui
            .upgrade()
            .map(|u| u.window().scale_factor())
            .unwrap_or(1.0);
        let px = (side * scale).round().max(1.0) as u32;
        let key = (id.to_owned(), 0, px, px);
        if let Some(img) = self.art.borrow_mut().get(&key) {
            return img;
        }
        let scene = art::landscape(id, 12.0, SCENE, SCENE, px as f64 / SCENE);
        let img = canvas_image(&scene);
        self.art.borrow_mut().insert(key, img.clone());
        img
    }

    /// How many landscapes have been painted (not counting the cached ones).
    pub fn landscapes_painted(&self) -> usize {
        self.painted.get()
    }

    fn refresh_hero_art(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (w, h) = self.hero_size.get();
        if w >= 1.0 && h >= 1.0 {
            let hs = ui.global::<HomeState>();
            let seed = if hs.get_has_hero() {
                hs.get_hero().id
            } else {
                NO_INSTANCE_ART.into()
            };
            let sun = art::sun(&seed, w as f64, h as f64);
            hs.set_hero_sun(HeroSun {
                x: sun.x as f32,
                y: sun.y as f32,
                half: sun.half as f32,
                sky: sun.sky.into(),
            });
            hs.set_hero_art(self.landscape(&seed, 18.0, w, h));
        }
    }

    fn item(&self, m: &instances::Model, r: &Record) -> InstanceItem {
        let now = (self.now)();
        let (from, to) = art::icon_colors(&r.id);
        InstanceItem {
            id: r.id.as_str().into(),
            name: r.name.as_str().into(),
            mc: r.mc.as_str().into(),
            loader: r.loader.as_str().into(),
            edition: r.edition.as_str().into(),
            meta: instances::display_meta(&self.lang(), r).into(),
            playtime: r.playtime_seconds.min(i32::MAX as u64) as i32,
            last_ago: r
                .last_played
                .map(|t| (now - t).clamp(0, i32::MAX as i64) as i32)
                .unwrap_or(-1),
            initials: art::initials(&r.name).into(),
            icon_from: from.into(),
            icon_to: to.into(),
            launch: LaunchState {
                notice: self.launch_notice(m.launches.unverified(&r.id)).into(),
                stopping: m.launches.stopping(&r.id),
                outside: m.launches.outside(&r.id),
                crashed: matches!(m.launches.state(&r.id).failure, Some(Failure::Crash { .. })),
                ..phase_state(m.phase(&r.id))
            },
        }
    }

    /// The detail line of a preparation with unverified downloads ("" if there are none).
    fn launch_notice(&self, unverified: &[String]) -> String {
        let Some(first) = unverified.first() else {
            return String::new();
        };
        let lang = self.lang();
        let file = nombre_de_url(first);
        match unverified.len() - 1 {
            0 => fill(i18n::text(&lang, "launchUnverified"), &[("file", file)]),
            n => fill(
                i18n::text(&lang, "launchUnverifiedMore"),
                &[("file", file), ("n", &n.to_string())],
            ),
        }
    }

    fn failure(&self, f: Option<&Failure>, edition: &str) -> LaunchFailure {
        let lang = self.lang();
        let t = |k| i18n::text(&lang, k);
        match f {
            None => LaunchFailure::default(),
            Some(Failure::Launch {
                kind,
                cause,
                message,
            }) => LaunchFailure {
                present: true,
                title: t("launchFailed").into(),
                detail: t(errors::key(kind, cause.as_deref())).into(),
                tech: if message.is_empty() {
                    String::new()
                } else {
                    errors::tech(kind, cause.as_deref(), message)
                }
                .into(),
                crashed: false,
                can_diagnose: false,
            },
            Some(Failure::Crash {
                code,
                crash_report,
                signal,
            }) => {
                let mut lines = vec![];
                if let Some(c) = code {
                    lines.push(fill(t("launchExitCode"), &[("code", &c.to_string())]));
                }
                if let Some(s) = signal {
                    lines.push(fill(t("launchSignal"), &[("signal", &signal_label(*s))]));
                }
                let report = crash_report
                    .as_ref()
                    .map(|p| fill(t("launchCrashReport"), &[("path", p)]));
                LaunchFailure {
                    present: true,
                    title: t("launchCrashed").into(),
                    detail: lines.join("\n").into(),
                    tech: report.unwrap_or_default().into(),
                    crashed: true,
                    can_diagnose: edition != Edition::Bedrock.as_str(),
                }
            }
        }
    }

    fn server_item(&self, m: &instances::Model, s: &Server) -> ServerItem {
        let lang = self.lang();
        let statuses = self.statuses.borrow();
        let st = statuses.get(&s.address);
        let instance = crate::servers::joins_with(m, s);
        let ls = instance
            .map(|r| m.launches.state(&r.id))
            .unwrap_or_default();
        let running = ls.phase == Phase::Running;
        let tooltip = match instance {
            None => i18n::text(&lang, "serverNoInstance"),
            Some(r) if !r.enters_servers() => fill(
                i18n::text(&lang, "serverBedrockInstance"),
                &[("instance", &r.name)],
            ),
            Some(r) if running => fill(
                i18n::text(&lang, "serverAlreadyRunning"),
                &[("instance", &r.name)],
            ),
            Some(r) => fill(
                i18n::text(&lang, "serverJoinWith"),
                &[("instance", &r.name)],
            ),
        };
        let favicon = st
            .and_then(|st| st.favicon_png_base64.as_deref())
            .and_then(|b64| self.favicon(b64));
        ServerItem {
            id: s.id.as_str().into(),
            name: s.name.as_str().into(),
            status: home::status_line(&lang, st).into(),
            icon: favicon.unwrap_or_else(|| self.instance_icon(&s.address, 40.0)),
            can_join: instance.is_some_and(Record::enters_servers) && !ls.busy() && !running,
            busy: ls.busy(),
            running,
            tooltip: tooltip.into(),
        }
    }

    /// PNG favicon in base64 from the ping (`faviconProvider`).
    pub fn favicon(&self, b64: &str) -> Option<Image> {
        let key = {
            use std::hash::{BuildHasher as _, BuildHasherDefault, DefaultHasher};
            BuildHasherDefault::<DefaultHasher>::default().hash_one(b64)
        };
        if let Some(img) = self.favicons.borrow_mut().get(&key) {
            return Some(img);
        }
        use base64::Engine as _;
        let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(clean)
            .ok()?;
        let rgba = crate::media::decode_rgba(&bytes)?;
        let img = Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
        ));
        self.favicons.borrow_mut().insert(key, img.clone());
        Some(img)
    }

    /// Copies the state of the notices to the UI.
    pub fn refresh_notices(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let lang = self.lang();
        let t = |k| i18n::text(&lang, k);
        let nt = ui.global::<Notices>();
        let u = self.update.borrow();
        nt.set_update_shown(u.visible());
        if let Some(info) = &u.info {
            let (version, current) = info.labels();
            nt.set_update_version(version.into());
            nt.set_update_can_install(info.can_install);
            nt.set_update_has_notes(info.notes_url.is_some());
            nt.set_update_phase(match u.status {
                UpdateStatus::Installing => UpdatePhase::Installing,
                UpdateStatus::Ready => UpdatePhase::Ready,
                UpdateStatus::Failed => UpdatePhase::Failed,
                _ => UpdatePhase::Available,
            });
            let mut shown_command = "";
            let status = match (&u.status, &u.error) {
                (UpdateStatus::Installing, _) => t("updateInstalling"),
                (UpdateStatus::Ready, _) => t("updateReady"),
                (UpdateStatus::Failed, Some(f)) => {
                    format!("{}: {}", t("updateFailed"), f.text(&lang))
                }
                _ if let Some(command) = &info.install_command => {
                    shown_command = command;
                    fill(t("updateDebHint"), &[("command", command)])
                }
                _ if !info.can_install => t("updateManualHint"),
                _ => info
                    .notes
                    .clone()
                    .unwrap_or_else(|| fill(t("updateAvailableBody"), &[("current", current)])),
            };
            // The notes may have several lines and the strip has one. The command has its own.
            let line = status.strip_suffix(shown_command).unwrap_or(&status);
            let line: Vec<_> = line.split_whitespace().collect();
            nt.set_update_line(line.join(" ").into());
            nt.set_update_status(status.into());
            nt.set_update_command(shown_command.into());
        }
        nt.set_update_progress(self.update_progress.get());
        // The row of a new version in Ajustes › Actualizaciones.
        let ss = ui.global::<SettingsState>();
        ss.set_update_details(u.info.is_some() && u.status != UpdateStatus::Checking);
        ss.set_update_checking(u.status == UpdateStatus::Checking);
        ss.set_update_description(
            match (&u.status, &u.error) {
                (UpdateStatus::Checking, _) => t("settingsUpdatesChecking"),
                (UpdateStatus::UpToDate, _) => t("settingsUpdatesUpToDate"),
                (UpdateStatus::Failed, Some(f)) => {
                    format!("{}: {}", t("updateFailed"), f.text(&lang))
                }
                _ => String::new(),
            }
            .into(),
        );
        let c = self.crashes.borrow();
        nt.set_crash_shown(c.notice.is_some());
        if let Some(n) = &c.notice {
            let m = self.model.borrow();
            let name = m.by_id(&n.instance_id).map(|r| r.name.clone());
            let mut parts = vec![name.clone().unwrap_or_else(|| n.instance_id.clone())];
            if let Some(code) = n.code {
                parts.push(fill(t("crashBannerCode"), &[("code", &code.to_string())]));
            }
            if let Some(signal) = n.signal {
                parts.push(fill(
                    t("crashBannerSignal"),
                    &[("signal", &signal_label(signal))],
                ));
            }
            nt.set_crash_line(parts.join(" · ").into());
            nt.set_crash_has_instance(name.is_some());
            nt.set_crash_bedrock(
                m.by_id(&n.instance_id)
                    .is_some_and(|r| r.edition == Edition::Bedrock.as_str()),
            );
        }
        let stopped = self.stopped.borrow();
        nt.set_stopped_shown(stopped.is_some());
        if let Some(g) = stopped.as_ref() {
            let name = (self.model.borrow().by_id(&g.instance_id)).map(|r| r.name.clone());
            nt.set_stopped_line(name.unwrap_or_else(|| g.instance_id.clone()).into());
            nt.set_stopped_game(format!("{} {}", g.started_at, g.instance_id).into());
        }
    }

    /// Copies the Rust model to the UI.
    pub fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.forget_stopped() {
            self.refresh_notices();
        }
        let lang = self.lang();
        let m = self.model.borrow();
        let st = ui.global::<InstancesState>();
        let items: Vec<InstanceItem> = m
            .visible(&lang)
            .into_iter()
            .map(|r| self.item(&m, r))
            .collect();
        sync(&self.items, items);
        st.set_total(m.all.len() as i32);
        st.set_grid(m.grid);
        let pills: Vec<PillItem> = m
            .edition_chips(&lang)
            .into_iter()
            .map(|(value, label, count)| PillItem {
                value: value.into(),
                label: label.into(),
                count: count as i32,
            })
            .collect();
        st.set_show_editions(m.shows_editions());
        st.set_edition(m.edition_filter().map_or("all", Edition::as_str).into());
        // In place: a new model would drop the pill that has the focus.
        sync(&self.editions, pills);
        let state = match &m.load {
            Load::Loading => LoadState::Loading,
            Load::Ready => LoadState::Ready,
            Load::Failed(f) => {
                st.set_error_message(f.text(&lang).into());
                st.set_error_detail(f.detail.as_str().into());
                LoadState::Failed
            }
        };
        st.set_state(state);

        // Inicio.
        let hs = ui.global::<HomeState>();
        hs.set_state(state);
        if let Load::Failed(f) = &m.load {
            hs.set_error_message(f.text(&lang).into());
            hs.set_error_detail(f.detail.as_str().into());
        }
        let selected = self.selected.borrow().clone();
        let hero = home::home_instance(&m.all, selected.as_deref());
        let shown = hs.get_has_hero().then(|| hs.get_hero().id);
        let hero_changed = hero.map(|r| r.id.as_str()) != shown.as_deref();
        hs.set_has_hero(hero.is_some());
        if let Some(h) = hero {
            hs.set_hero(self.item(&m, h));
            hs.set_hero_failure(self.failure(m.launches.state(&h.id).failure.as_ref(), &h.edition));
        }
        let live = |r: &Record| !matches!(m.phase(&r.id), Phase::Idle | Phase::Error);
        let recent: Vec<InstanceItem> =
            home::recent_cards(&m.all, hero.map(|r| r.id.as_str()), live)
                .into_iter()
                .map(|r| self.item(&m, r))
                .collect();
        sync(&self.home_recent, recent);
        sync(
            &self.home_picker,
            m.all.iter().map(|r| self.item(&m, r)).collect(),
        );
        let servers: Vec<ServerItem> = self
            .servers
            .borrow()
            .iter()
            .flatten()
            .take(3)
            .map(|s| self.server_item(&m, s))
            .collect();
        sync(&self.home_servers, servers);

        for f in self.listeners.borrow().iter() {
            f(&m);
        }
        // The game whose stop is being confirmed ended: a late «Parar» must not close the next
        // one.
        let st = ui.global::<StopState>();
        let asked = st.get_id();
        if !asked.is_empty() && m.phase(&asked) != Phase::Running {
            st.set_id("".into());
        }
        ui.set_activity(match m.active() {
            Some((r, p)) => {
                let s = phase_state(p);
                Activity {
                    present: true,
                    instance_id: r.id.as_str().into(),
                    name: r.name.as_str().into(),
                    phase: s.phase,
                    progress: s.progress,
                    stopping: m.launches.stopping(&r.id),
                    others: m
                        .all
                        .iter()
                        .filter(|o| o.id != r.id)
                        .filter(|o| live(o))
                        .count() as i32,
                }
            }
            None => Activity::default(),
        });
        drop(m);
        if hero_changed {
            self.refresh_hero_art();
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    use super::*;

    #[test]
    fn el_nombre_de_una_url_es_su_archivo() {
        assert_eq!(
            nombre_de_url("https://m/org/q/lib/1/lib-1.jar"),
            "lib-1.jar"
        );
        assert_eq!(nombre_de_url("https://m/a/lib-1.jar?x=a/b#c"), "lib-1.jar");
        // Without a file at the end, the whole path first of all.
        assert_eq!(nombre_de_url("https://m/a/"), "https://m/a/");
        assert_eq!(nombre_de_url(""), "");
    }

    proptest! {
        #![proptest_config(Config { cases: 256, rng_seed: RngSeed::Fixed(0x53_4841_5244), failure_persistence: None, ..Config::default() })]

        /// What the card paints: a fraction from 0 to 1 (or -1 with no total) and bytes that fit
        /// in Slint's `int`, with any `done` and `total`.
        #[test]
        fn el_progreso_pintado_es_una_fraccion_o_menos_uno(done in any::<u64>(), total in any::<u64>()) {
            let s = phase_state(Phase::Downloading { done, total });
            prop_assert!(s.progress == -1.0 || (0.0..=1.0).contains(&s.progress), "{}", s.progress);
            prop_assert_eq!(s.progress == -1.0, total == 0);
            prop_assert!(s.done >= 0 && s.total >= 0);
        }
    }
}
