//! Detail of an instance (instance_detail_page.dart): which instance and which tab are
//! shown, the header (landscape, labels, Play), the «Más opciones» ("More options") menu
//! and «Eliminar instancia» ("Delete instance").
//!
//! `InstanceDetail` runs on the UI thread and copies the state to `InstanceState`. Each tab
//! has its own controller (modules `inst_content`, `worlds`, `friends`, `screenshots`,
//! `backups`, `console`, `inst_settings`) that learns what is shown through
//! [`InstanceDetail::on`]. The work with the core is done by an [`InstanceActions`]
//! ([`CoreInstance`] in the app, `fixtures::Recorder` in the tests) which delivers the
//! results with [`post`].

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lcore::instance::{GameVersion, LoaderKind};
use slint::ComponentHandle;

use crate::accounts::fill;
use crate::backend::Backend;
use crate::controller::Controller;
use crate::create_instance::{reload_instances, version_line};
use crate::errors::Failure;
use crate::instances::horizon_build;
use crate::{InstanceState, InstanceTab, MainWindow, Route, i18n};

/// What the detail needs from an instance besides `instances::Record` (which already has
/// name, version, time played...): the complete instance from the core and its game folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub instance: lcore::instance::Instance,
    /// Folder that «Abrir carpeta» ("Open folder") opens: `game/` or, in Bedrock, the engine's
    /// worlds folder (or the instance's, with its logs, if unknown).
    pub game_dir: PathBuf,
    /// Bedrock: the engine's worlds folder, if known.
    pub bedrock_worlds: Option<PathBuf>,
    /// BedrockOnLinux: its last launch needed the Xbox sign-in
    /// (`Core::bedrock_sign_in_needed`), so the detail offers «Iniciar sesión en Xbox».
    pub xbox_signed_out: bool,
}

/// Something that happened in the detail (for the controllers of the tabs and the dialogs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DetailEvent<'a> {
    /// `id` is shown on tab `tab` (when opening or changing tab).
    Shown { id: &'a str, tab: InstanceTab },
    /// Went back to the list.
    Closed,
    /// The complete data of the open instance arrived (or changed).
    Loaded(&'a Detail),
    /// «Cambiar versión» ("Change version") in the menu.
    ChangeVersion(&'a Detail),
    /// «Actualizar a la nueva versión» (Upgrade), to a Minecraft version (`None` = the newest one).
    Upgrade(&'a Detail, Option<&'a str>),
}

/// What the detail requests outside the UI.
pub trait InstanceActions {
    /// Instancia completa → [`InstanceDetail::loaded`].
    fn load(&self, id: &str);
    /// Open a folder in the file manager.
    fn open_folder(&self, path: &Path);
    /// Mover a la papelera → [`InstanceDetail::deleted`].
    fn delete(&self, id: &str, name: &str);
    /// «Actualizar loader» ("Update loader"), with a backup `label` first →
    /// [`InstanceDetail::loader_updated`].
    fn update_loader(&self, id: &str, label: &str);
    /// «Iniciar sesión en Xbox» ("Sign in to Xbox") on a BedrockOnLinux instance: its `login`,
    /// which opens its own Microsoft window → [`InstanceDetail::xbox_signed_in`].
    fn bedrock_sign_in(&self, _id: &str) {}
    /// Whether that BedrockOnLinux instance still has to sign in to Xbox
    /// (`Core::bedrock_sign_in_needed`) → [`InstanceDetail::xbox_state`] if it is still open.
    fn bedrock_sign_in_needed(&self, _instance: &lcore::instance::Instance) {}
}

thread_local! {
    static DETAIL: RefCell<Option<Rc<InstanceDetail>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the detail's controller.
pub fn post(f: impl FnOnce(&InstanceDetail) + Send + 'static) {
    crate::slot::post_to(&DETAIL, move |x| f(x));
}

/// `f` with the detail's controller, already on the UI thread.
pub fn with(f: impl FnOnce(&InstanceDetail)) {
    crate::slot::with_slot(&DETAIL, |x| f(x));
}

type Listener = Box<dyn Fn(&DetailEvent)>;

pub struct InstanceDetail {
    ui: slint::Weak<MainWindow>,
    ctl: Rc<Controller>,
    actions: Box<dyn InstanceActions>,
    /// Instancia abierta (`None` = la lista).
    current: RefCell<Option<String>>,
    tab: Cell<InstanceTab>,
    detail: RefCell<Option<Detail>>,
    /// Logical size of the header landscape.
    art_size: Cell<(f32, f32)>,
    /// Postpones the landscape until the size settles.
    art_timer: slint::Timer,
    listeners: RefCell<Vec<Listener>>,
    /// BedrockOnLinux's `login` is running. It is the engine's, not the instance's: it is
    /// not reset when another instance opens, so a second one cannot start.
    xbox_signing_in: Cell<bool>,
    /// Instances whose loader is being updated: it is not requested twice, whatever is read from
    /// disk meanwhile.
    updating_loader: RefCell<HashSet<String>>,
}

impl InstanceDetail {
    pub fn new(
        ui: &MainWindow,
        ctl: Rc<Controller>,
        actions: Box<dyn InstanceActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            ctl: ctl.clone(),
            actions,
            current: RefCell::default(),
            tab: Cell::new(InstanceTab::Settings),
            detail: RefCell::default(),
            art_size: Cell::new((0.0, 0.0)),
            art_timer: slint::Timer::default(),
            listeners: RefCell::default(),
            xbox_signing_in: Cell::new(false),
            updating_loader: RefCell::default(),
        });
        DETAIL.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<InstanceState>();
        on!(me, st, on_select_tab, |d, t| d.select_tab(t));
        on!(me, st, on_close, |d| d.close());
        on!(me, st, on_play, |d| {
            if let Some(id) = d.id() {
                d.ctl.play(&id);
            }
        });
        on!(me, st, on_open_folder, |d| {
            let dir = d.detail.borrow().as_ref().map(|x| x.game_dir.clone());
            if let Some(dir) = dir {
                d.actions.open_folder(&dir);
            }
        });
        on!(me, st, on_change_version, |d| {
            let detail = d.detail.borrow().clone();
            if let Some(x) = detail {
                d.emit(&DetailEvent::ChangeVersion(&x));
            }
        });
        on!(me, st, on_update_loader, |d| d.update_loader());
        on!(me, st, on_upgrade, |d| d.upgrade(None));
        on!(me, st, on_xbox_sign_in, |d| d.xbox_sign_in());
        on!(me, st, on_diagnose, |d| {
            if let Some(id) = d.id() {
                d.ctl.actions().diagnose(&id);
            }
        });
        on!(me, st, on_delete, |d| {
            if let Some(id) = d.id() {
                let name = d
                    .ctl
                    .model
                    .borrow()
                    .by_id(&id)
                    .map(|r| r.name.clone())
                    .unwrap_or_default();
                d.actions.delete(&id, &name);
            }
        });
        on!(me, st, on_dismiss_failure, |d| {
            if let Some(id) = d.id() {
                d.ctl.model.borrow_mut().launches.dismiss(&id);
                d.ctl.refresh();
            }
        });
        on!(me, st, on_art_size, |d, w, h| {
            d.art_size.set((w, h));
            // Only the last of a burst of sizes (like Home's hero).
            let weak = Rc::downgrade(&d);
            d.art_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::ZERO,
                move || {
                    if let Some(d) = weak.upgrade() {
                        d.refresh_art();
                    }
                },
            );
        });
        // Open from Instances, Home, the pill or «Ver registros» ("View logs").
        let weak = Rc::downgrade(&me);
        ctl.set_opener(move |id, tab| {
            if let Some(d) = weak.upgrade() {
                d.open(id, tab);
            }
        });
        let weak = Rc::downgrade(&me);
        ctl.on_refresh(move |_| {
            if let Some(d) = weak.upgrade() {
                d.refresh();
            }
        });
        me
    }

    /// Notifies `f` of whatever happens in the detail.
    pub fn on(&self, f: impl Fn(&DetailEvent) + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    fn emit(&self, e: &DetailEvent) {
        for f in self.listeners.borrow().iter() {
            f(e);
        }
    }

    /// Instancia abierta.
    pub fn id(&self) -> Option<String> {
        self.current.borrow().clone()
    }

    pub fn tab(&self) -> InstanceTab {
        self.tab.get()
    }

    /// Complete data of the open instance, if they have arrived.
    pub fn detail(&self) -> Option<Detail> {
        self.detail.borrow().clone()
    }

    pub fn controller(&self) -> &Rc<Controller> {
        &self.ctl
    }

    pub fn lang(&self) -> String {
        self.ctl.lang()
    }

    /// Opens the detail of `id` (`/instances/:id?tab=`; without a tab, Settings, like
    /// `parseTab`).
    pub fn open(&self, id: &str, tab: Option<InstanceTab>) {
        let Some(ui) = self.ui.upgrade() else { return };
        crate::stamp!(
            "instancia_abre",
            "id={id} tab={}",
            tab_name(tab.unwrap_or(InstanceTab::Settings))
        );
        let same = self.current.borrow().as_deref() == Some(id);
        if !same {
            *self.current.borrow_mut() = Some(id.to_owned());
            *self.detail.borrow_mut() = None;
            self.actions.load(id);
            if let Some(ui) = self.ui.upgrade() {
                ui.global::<InstanceState>().set_loader_version("".into());
                ui.global::<InstanceState>().set_loader_update("".into());
                ui.global::<InstanceState>().set_upgrade_to("".into());
                ui.global::<InstanceState>().set_bedrock_worlds("".into());
                ui.global::<InstanceState>().set_bedrock_handoff(false);
                ui.global::<InstanceState>().set_xbox_signed_out(false);
            }
        }
        // Bedrock only has Content (its own), Logs and Settings; Friends, only where e4mc can run.
        let loader = self
            .ctl
            .model
            .borrow()
            .by_id(id)
            .map(|r| r.loader.clone())
            .unwrap_or_default();
        let tab = match tab {
            Some(t @ (InstanceTab::Content | InstanceTab::Logs)) => Some(t),
            _ if loader == "bedrock" => None,
            Some(InstanceTab::Friends) if !crate::friends::available(&loader) => None,
            t => t,
        };
        let tab = tab.unwrap_or(InstanceTab::Settings);
        let again = self.tab.replace(tab) == tab && same && ui.get_route() == Route::Instances;
        let st = ui.global::<InstanceState>();
        st.set_confirm_delete(false);
        st.set_id(id.into());
        st.set_tab(tab);
        if ui.get_route() != Route::Instances {
            ui.set_route(Route::Instances);
            ui.invoke_route_changed(Route::Instances);
        }
        self.refresh();
        self.refresh_art();
        self.tab_shown(id, tab, again);
    }

    pub fn select_tab(&self, tab: InstanceTab) {
        let Some(id) = self.id() else { return };
        crate::stamp!("pestana", "tab={}", tab_name(tab));
        let again = self.tab.replace(tab) == tab;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<InstanceState>().set_tab(tab);
        }
        self.tab_shown(&id, tab, again);
    }

    /// `again` = it was already in view: the other tabs read their data again, but the Settings
    /// form stays as it is, with what was typed.
    fn tab_shown(&self, id: &str, tab: InstanceTab, again: bool) {
        if !(again && tab == InstanceTab::Settings) {
            self.emit(&DetailEvent::Shown { id, tab });
        }
    }

    /// Vuelve a la lista de Instancias.
    pub fn close(&self) {
        if self.current.borrow_mut().take().is_none() {
            return;
        }
        *self.detail.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<InstanceState>().set_id("".into());
        }
        self.emit(&DetailEvent::Closed);
    }

    /// Requests the complete instance again (after saving settings, changing version...).
    pub fn reload(&self) {
        if let Some(id) = self.id() {
            self.actions.load(&id);
        }
    }

    /// Resultado de [`InstanceActions::load`].
    pub fn loaded(&self, id: &str, result: Result<Detail, Failure>) {
        self.forget_if_gone(id, &result);
        if self.id().as_deref() != Some(id) {
            return;
        }
        match result {
            Ok(d) => {
                crate::stamp!("instancia_cargada", "id={id}");
                if let Some(ui) = self.ui.upgrade() {
                    let st = ui.global::<InstanceState>();
                    // In Bedrock `loader_version` is the engine and in Horizon the build's tag:
                    // both already appear in the version (`Record::meta`).
                    let v = match d.instance.game.loader.edition() {
                        lcore::instance::Edition::Java => {
                            d.instance.game.loader_version.clone().unwrap_or_default()
                        }
                        _ => String::new(),
                    };
                    st.set_loader_version(v.into());
                    let worlds = d
                        .bedrock_worlds
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    st.set_bedrock_worlds(worlds.into());
                    st.set_bedrock_handoff(is_handoff(&d));
                    st.set_xbox_signed_out(d.xbox_signed_out && is_bol(&d));
                    st.set_xbox_signing_in(self.xbox_signing_in.get());
                }
                *self.detail.borrow_mut() = Some(d.clone());
                self.emit(&DetailEvent::Loaded(&d));
            }
            Err(f) => tracing::warn!(id, error = %f.detail, "no se pudo leer la instancia"),
        }
    }

    /// Newest stable of `id`'s loader that can be switched to ("" = none): with it
    /// «Actualizar loader» ("Update loader") appears in the menu.
    pub fn loader_checked(&self, id: &str, to: &str) {
        if self.id().as_deref() == Some(id)
            && !self.updating_loader.borrow().contains(id)
            && let Some(ui) = self.ui.upgrade()
        {
            ui.global::<InstanceState>().set_loader_update(to.into());
        }
    }

    /// The Minecraft that `id` can be upgraded to with its mods ("" = there is nothing to upgrade):
    /// with it «Actualizar a la nueva versión» (Upgrade) appears.
    pub fn upgrade_checked(&self, id: &str, to: &str) {
        if self.id().as_deref() == Some(id)
            && let Some(ui) = self.ui.upgrade()
        {
            let st = ui.global::<InstanceState>();
            let same = (self.detail.borrow().as_ref()).is_some_and(|d| d.instance.game.mc == to);
            st.set_upgrade_same_mc(same);
            st.set_upgrade_to(to.into());
        }
    }

    /// Opens «Actualizar a la nueva versión» (Upgrade) to `mc` (`None` = the newest one).
    pub fn upgrade(&self, mc: Option<&str>) {
        let detail = self.detail.borrow().clone();
        if let Some(d) = detail {
            self.emit(&DetailEvent::Upgrade(&d, mc));
        }
    }

    /// «Actualizar loader» ("Update loader") from the menu, with a prior backup like «Cambiar
    /// versión» ("Change version").
    fn update_loader(&self) {
        let Some(d) = self.detail() else { return };
        let Some(ui) = self.ui.upgrade() else { return };
        let id = d.instance.id.clone();
        if !self.updating_loader.borrow_mut().insert(id) {
            return;
        }
        let lang = self.lang();
        let game = &d.instance.game;
        let mut old = version_line(&lang, &game.mc, game.loader.as_str());
        if let Some(v) = &game.loader_version {
            old = format!("{old} {v}");
        }
        let label = fill(&i18n::text(&lang, "changeVersionBackupLabel"), &old);
        // Out of the menu while it updates.
        ui.global::<InstanceState>().set_loader_update("".into());
        self.actions.update_loader(&d.instance.id, &label);
    }

    /// Result of [`InstanceActions::update_loader`]: the new version or the failure.
    pub fn loader_updated(&self, id: &str, result: Result<String, Failure>) {
        self.updating_loader.borrow_mut().remove(id);
        match result {
            Ok(to) => {
                let msg = fill(&i18n::text(&self.lang(), "instanceLoaderUpdated"), &to);
                self.ctl.toast(&msg, false);
                if self.id().as_deref() == Some(id) {
                    self.reload();
                }
            }
            Err(f) => {
                self.ctl.toast(&f.message, true);
                // Read again, it goes back into the menu.
                if self.id().as_deref() == Some(id) {
                    self.reload();
                }
            }
        }
    }

    /// «Iniciar sesión en Xbox» ("Sign in to Xbox"): one sign-in at a time.
    fn xbox_sign_in(&self) {
        if self.xbox_signing_in.get() {
            return;
        }
        let Some(id) = self.detail().filter(is_bol).map(|d| d.instance.id) else {
            return;
        };
        self.xbox_signing_in.set(true);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<InstanceState>().set_xbox_signing_in(true);
        }
        self.actions.bedrock_sign_in(&id);
    }

    /// Result of [`InstanceActions::bedrock_sign_in`]. If it failed, the notice stays.
    pub fn xbox_signed_in(&self, id: &str, result: Result<(), Failure>) {
        self.xbox_signing_in.set(false);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<InstanceState>().set_xbox_signing_in(false);
        }
        let lang = self.lang();
        match result {
            Ok(()) => {
                self.xbox_state(false);
                self.ctl
                    .toast(&i18n::text(&lang, "bedrockXboxSignedIn"), false);
            }
            Err(f) => {
                tracing::warn!(id, error = %f.detail, "BedrockOnLinux did not sign in");
                use lcore::bedrock::bol;
                let text = |key| i18n::text(&lang, key);
                let (msg, error) = match f.kind.as_str() {
                    // BoL ended without an account. The person closed its window, as the
                    // notice says they can: a cancel, not a failure.
                    "auth_unexpected" => match f.detail.split_once(bol::LOGIN_FAILED) {
                        Some((_, why)) if why.starts_with(bol::LOGIN_WINDOW_CLOSED) => {
                            (text("bedrockXboxSignInCanceled"), false)
                        }
                        // Microsoft refused, the window could not start…: BoL's own reason
                        // (in English: its CLI is not translated), since trying again does
                        // not fix every one of them.
                        Some((_, why)) => (
                            text("bedrockXboxSignInFailed").replace("{reason}", why),
                            true,
                        ),
                        // BoL printed nothing: no reason to quote.
                        None => (text("bedrockXboxSignInFailedQuiet"), true),
                    },
                    // Too old to sign in from Shard.
                    "invalid_input" if f.detail.contains(bol::LOGIN_TOO_OLD) => {
                        (text("bedrockXboxSignInTerminal"), true)
                    }
                    // The engine is not there any more: the core removed the marker, since
                    // nothing else could, so the notice goes too.
                    "invalid_input" => {
                        self.xbox_state(false);
                        (text("bedrockXboxSignInNoEngine"), true)
                    }
                    _ => (f.message, true),
                };
                self.ctl.toast(&msg, error);
            }
        }
    }

    /// Reads the Xbox state of the open BedrockOnLinux instance again: the relay lost events
    /// (`Lagged`), perhaps the one `Event::BedrockSignIn` of a launch.
    pub fn recheck_xbox(&self) {
        if let Some(d) = self.detail().filter(is_bol) {
            self.actions.bedrock_sign_in_needed(&d.instance);
        }
    }

    /// BedrockOnLinux said whether Xbox Live is signed out (`Event::BedrockSignIn`, or a
    /// sign-in that ended well). The state is the engine's: it shows on whichever
    /// BedrockOnLinux instance is open. `false` if none is open (nothing showed it).
    pub fn xbox_state(&self, needed: bool) -> bool {
        let mut detail = self.detail.borrow_mut();
        let Some(d) = detail.as_mut().filter(|d| is_bol(d)) else {
            return false;
        };
        d.xbox_signed_out = needed;
        drop(detail);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<InstanceState>().set_xbox_signed_out(needed);
        }
        true
    }

    /// The id of a deleted instance is free: nothing of it is left for the next one.
    fn forget(&self, id: &str) {
        // Not in the controller: there the id may already be of a modpack that has just ended.
        crate::content::with(|c| c.instance_deleted(id));
        self.ctl.instance_deleted(id);
    }

    fn forget_if_gone<T>(&self, id: &str, result: &Result<T, Failure>) {
        if matches!(result, Err(f) if f.kind == "instance_not_found") {
            self.forget(id);
        }
    }

    /// Resultado de [`InstanceActions::delete`]: aviso y vuelta a la lista.
    pub fn deleted(&self, id: &str, name: &str, result: Result<(), Failure>) {
        // Also if it was already gone (deleted from outside).
        self.forget_if_gone(id, &result);
        match result {
            Ok(()) => {
                self.forget(id);
                let msg = i18n::text(&self.lang(), "instanceDeleted").replace("{name}", name);
                self.ctl.toast(&msg, false);
                if self.id().as_deref() == Some(id) {
                    self.close();
                }
            }
            Err(f) => self.ctl.toast(&f.message, true),
        }
    }

    /// Copies the header from the Instances model.
    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(id) = self.id() else { return };
        let st = ui.global::<InstanceState>();
        let loading = matches!(
            self.ctl.model.borrow().load,
            crate::instances::Load::Loading
        );
        st.set_loading(loading);
        match self.ctl.instance_item(&id) {
            Some(item) => {
                st.set_found(true);
                st.set_friends(crate::friends::available(&item.loader));
                st.set_item(item);
                st.set_failure(self.ctl.launch_failure(&id));
            }
            None => st.set_found(false),
        }
    }

    fn refresh_art(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (w, h) = self.art_size.get();
        if let Some(id) = self.id()
            && w >= 1.0
            && h >= 1.0
        {
            ui.global::<InstanceState>()
                .set_art(self.ctl.landscape(&id, 16.0, w, h));
        }
    }
}

/// A BedrockOnLinux instance (the engine as the core reads it).
fn is_bol(d: &Detail) -> bool {
    lcore::bedrock::engine_of(&d.instance.game).ok()
        == Some(lcore::bedrock::EngineId::BedrockOnLinux)
}

/// A Bedrock instance whose engine opens the game on its own: Shard does not follow it.
fn is_handoff(d: &Detail) -> bool {
    lcore::bedrock::engine_of(&d.instance.game)
        .is_ok_and(|e| e.launch_kind() == lcore::bedrock::LaunchKind::Handoff)
}

/// Name of the tab in the `timing` stamps.
pub fn tab_name(tab: InstanceTab) -> &'static str {
    match tab {
        InstanceTab::Content => "contenido",
        InstanceTab::Worlds => "mundos",
        InstanceTab::Friends => "amigos",
        InstanceTab::Screenshots => "capturas",
        InstanceTab::Backups => "copias",
        InstanceTab::Logs => "registros",
        InstanceTab::Settings => "ajustes",
    }
}

/// Opens `path` with what the system has for it: a folder in its file manager, a file in its
/// program. If nothing opens it, the notice says where it is.
pub fn open_path(path: &Path) {
    let path = path.to_owned();
    // It waits a moment to see whether it fails.
    std::thread::spawn(move || {
        // explorer ends with an error even when it works.
        #[cfg(target_os = "windows")]
        let r = std::process::Command::new("explorer").arg(&path).spawn();
        #[cfg(not(target_os = "windows"))]
        let r = open::that_detached(&path);
        if let Err(e) = r {
            tracing::warn!(path = %path.display(), error = %e, "no se pudo abrir");
            crate::backend::post(move |c| {
                let text = i18n::text(&c.lang(), "openPathFailed");
                c.toast(&fill(&text, &path.display().to_string()), true);
            });
        }
    });
}

/// What «Actualizar loader» ("Update loader") would move `id` to, as it is shown ("" = nothing):
/// only if its loader is already pinned and there is a newer stable one, or in Horizon a newer
/// build. The lists come from the cache if they are recent.
async fn newer_loader(core: &lcore::Core, id: &str) -> lcore::Result<String> {
    let game = core.get_instance(id).await?.game;
    if game.loader == LoaderKind::Horizon {
        let newer = core
            .newer_horizon_build(game.loader_version.as_deref().unwrap_or_default())
            .await?;
        return Ok(newer.map(|tag| horizon_build(&tag)).unwrap_or_default());
    }
    let u = core.update_loader(id, true, None).await?;
    Ok(if u.updated && u.from.is_some() {
        u.to
    } else {
        String::new()
    })
}

/// «Actualizar loader» ("Update loader"), with a backup `label` first; returns the new version as
/// it is shown. In Horizon it is the newest build, which brings its Minecraft version.
async fn update_loader_in_core(
    core: &lcore::Core,
    id: &str,
    label: String,
) -> lcore::Result<String> {
    if core.get_instance(id).await?.game.loader != LoaderKind::Horizon {
        return Ok(core.update_loader(id, false, Some(label)).await?.to);
    }
    let install = core.install_horizon_build("latest", false).await?;
    let build = install
        .build
        .ok_or_else(|| lcore::Error::InvalidInput("the build was not installed".into()))?;
    let to = horizon_build(&build.tag);
    // Read after the download, which can be long: another update may have finished.
    let game = core.get_instance(id).await?.game;
    if game.loader_version.as_deref() != Some(build.tag.as_str()) {
        let game = GameVersion {
            mc: build.info.minecraft,
            loader: LoaderKind::Horizon,
            loader_version: Some(build.tag),
            ..game
        };
        core.change_instance_version(id, game, Some(label)).await?;
    }
    Ok(to)
}

/// [`InstanceActions`] against the core.
pub struct CoreInstance(pub Backend);

impl InstanceActions for CoreInstance {
    fn load(&self, id: &str) {
        let core = self.0.core.clone();
        let id = id.to_owned();
        self.0.rt.spawn(async move {
            let r =
                async {
                    let instance = core.get_instance(&id).await?;
                    if instance.game.loader == lcore::instance::LoaderKind::Bedrock {
                        let worlds = core.bedrock_worlds_dir(&instance).await.unwrap_or_else(|e| {
                        tracing::debug!(id, error = %e, "no se sabe dónde están los mundos");
                        None
                    });
                        let game_dir = match &worlds {
                            Some(w) => w.clone(),
                            None => core.instance_dir(&id)?,
                        };
                        let xbox_signed_out = core.bedrock_sign_in_needed(&instance).await;
                        return Ok(Detail {
                            instance,
                            game_dir,
                            bedrock_worlds: worlds,
                            xbox_signed_out,
                        });
                    }
                    let game_dir = core.instance_game_dir(&id)?;
                    Ok::<_, lcore::Error>(Detail {
                        instance,
                        game_dir,
                        bedrock_worlds: None,
                        xbox_signed_out: false,
                    })
                }
                .await;
            let ok = r.is_ok();
            let gone = matches!(r, Err(lcore::Error::InstanceNotFound(_)));
            let id2 = id.clone();
            post(move |d| d.loaded(&id2, r.map_err(|e| Failure::new(&d.lang(), &e))));
            if gone {
                // Deleted from outside: without its card, the page says that it no longer exists.
                crate::create_instance::reload_instances(&core).await;
            }
            if !ok {
                return;
            }
            // If it cannot be known, it is not offered.
            let to = newer_loader(&core, &id).await.unwrap_or_else(|e| {
                tracing::debug!(id, error = %e, "no se pudo mirar si hay un loader más nuevo");
                String::new()
            });
            {
                let id = id.clone();
                post(move |d| d.loader_checked(&id, &to));
            }
            let to = core.upgrade_available(&id).await.unwrap_or_else(|e| {
                tracing::debug!(id, error = %e, "could not tell whether it can be upgraded");
                None
            });
            post(move |d| d.upgrade_checked(&id, &to.unwrap_or_default()));
        });
    }

    fn open_folder(&self, path: &Path) {
        open_path(path);
    }

    fn delete(&self, id: &str, name: &str) {
        let b = self.0.clone();
        let (id, name) = (id.to_owned(), name.to_owned());
        self.0.rt.spawn(async move {
            let r = b.core.delete_instance(&id).await.map(|_| ());
            if r.is_ok() {
                // Its saved screenshot thumbnails do not come back (if it is restored, they are
                // rebuilt).
                let (paths, id) = (b.core.paths().clone(), id.clone());
                tokio::task::spawn_blocking(move || {
                    crate::screenshots::ThumbCache::forget_instance(&paths, &id)
                });
            }
            // Also if it was already gone (deleted from outside): its card goes away.
            if matches!(r, Ok(()) | Err(lcore::Error::InstanceNotFound(_))) {
                b.load();
            }
            post(move |d| d.deleted(&id, &name, r.map_err(|e| Failure::new(&d.lang(), &e))));
        });
    }

    fn update_loader(&self, id: &str, label: &str) {
        let core = self.0.core.clone();
        let (id, label) = (id.to_owned(), label.to_owned());
        self.0.rt.spawn(async move {
            let r = update_loader_in_core(&core, &id, label).await;
            if r.is_ok() {
                // The header's version comes from the list, and a Horizon build changes it.
                reload_instances(&core).await;
            }
            post(move |d| d.loader_updated(&id, r.map_err(|e| Failure::new(&d.lang(), &e))));
        });
    }

    fn bedrock_sign_in_needed(&self, instance: &lcore::instance::Instance) {
        let core = self.0.core.clone();
        let instance = instance.clone();
        self.0.rt.spawn(async move {
            let needed = core.bedrock_sign_in_needed(&instance).await;
            post(move |d| {
                if d.id().as_deref() == Some(instance.id.as_str()) {
                    d.xbox_state(needed);
                }
            });
        });
    }

    fn bedrock_sign_in(&self, id: &str) {
        let core = self.0.core.clone();
        let id = id.to_owned();
        // It waits for the person in BoL's window, for as long as it takes; the UI thread
        // does not.
        self.0.rt.spawn(async move {
            let r = core
                .bedrock_login(|line| tracing::info!(target: "bedrock_on_linux", "{line}"))
                .await
                .map(|_| ());
            post(move |d| d.xbox_signed_in(&id, r.map_err(|e| Failure::new(&d.lang(), &e))));
        });
    }
}
