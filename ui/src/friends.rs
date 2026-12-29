//! Friends tab (docs/jugar-con-amigos.md, «Java con e4mc»): prepare the instance with e4mc
//! (on Vanilla, switching it to Fabric first with a backup) and, with the game open, the
//! link e4mc gives when the world is opened to LAN, with «Copiar invitación».
//!
//! `Friends` runs on the UI thread and copies the state to `FriendsState`. The link arrives
//! with the core's `LanLink` and `LanLinkEnded` events (`Controller::on_event` passes them
//! here) or, if the game was opened by another process (the CLI, the MCP, a previous
//! session), it and its end are read from the log with [`FriendsActions::read_link`]. The
//! work with the core is done by a [`FriendsActions`] ([`CoreFriends`] in the app,
//! `fixtures::Recorder` in the tests) which delivers the results with [`post`].
//!
//! The own server arrives in another PR: this tab does not offer it yet.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use lcore::events::Event;
use lcore::instance::LoaderKind;
use lcore::lan::LanSetupOptions;
use slint::ComponentHandle;

use crate::backend::Backend;
use crate::errors::Failure;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::instances::{Phase, loader_label};
use crate::{FriendsState, FriendsView, InstanceTab, MainWindow, i18n};

/// «Qué es e4mc» ("What is e4mc").
pub const E4MC_URL: &str = "https://e4mc.link";

/// How often the log is checked while waiting for the link or for its end (only needed if the
/// game was opened by another process: those of this session notify with events).
pub const LINK_POLL: Duration = Duration::from_secs(5);

/// Whether the Friends tab appears on an instance with that loader: Vanilla (it is
/// switched to Fabric) and those that load Modrinth mods, as `lcore::lan` decides. Bedrock
/// and Horizon do not have it yet: theirs comes with the own servers.
pub fn available(loader: &str) -> bool {
    LoaderKind::parse(loader).is_some_and(|l| {
        l == LoaderKind::Vanilla || !lcore::content::types::loader_names(l, "").is_empty()
    })
}

/// What is known about e4mc on the instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// Installed and active, with a loader that loads it.
    Enabled,
    /// It is missing, disabled or the instance is Vanilla: it can be prepared.
    Missing,
    /// e4mc has no build for that loader and that Minecraft version.
    Unsupported { loader: String, mc: String },
}

/// `lan_unsupported` is not a failure of the tab: it is its "no build" state.
fn or_unsupported(e: lcore::Error) -> lcore::Result<Check> {
    match e {
        lcore::Error::LanUnsupported { loader, mc, .. } => Ok(Check::Unsupported { loader, mc }),
        e => Err(e),
    }
}

/// Game open: there is a process (still without a window or already playing).
fn running(phase: Phase) -> bool {
    matches!(phase, Phase::Starting | Phase::Running)
}

/// «Jugar» ("Play") in progress: preparing or downloading, still without a process.
fn launching(phase: Phase) -> bool {
    matches!(phase, Phase::Preparing | Phase::Downloading { .. })
}

/// The state of the «Java con e4mc» table that applies. With a link, the link (e4mc works
/// even if it was not checked); otherwise, according to e4mc and the game.
pub fn view(check: Option<&Check>, vanilla: bool, phase: Phase, link: bool) -> FriendsView {
    if link {
        return FriendsView::Link;
    }
    match check {
        None => FriendsView::Loading,
        Some(Check::Unsupported { .. }) => FriendsView::Unsupported,
        Some(Check::Missing) if vanilla => FriendsView::Vanilla,
        Some(Check::Missing) => FriendsView::Setup,
        Some(Check::Enabled) if running(phase) => FriendsView::Waiting,
        Some(Check::Enabled) => FriendsView::Ready,
    }
}

/// What the controller requests outside the UI. All of them respond with [`post`].
pub trait FriendsActions {
    /// Estado de e4mc → [`Friends::checked`].
    fn check(&self, instance: &str);
    /// «Preparar para amigos» ("Prepare for friends") (`lan_setup`; on Vanilla, with the
    /// switch to Fabric and a backup with `backup_label`) → [`Friends::set_up`].
    fn setup(&self, instance: &str, switch_to_fabric: bool, backup_label: &str);
    /// «Desactivar e4mc» (`lan_off`) → [`Friends::turned_off`].
    fn turn_off(&self, instance: &str);
    /// Link of the open game, read from its log (`lan_log`) → [`Friends::link_read`] with the
    /// same `epoch` ([`Friends::epoch`] when requesting it), unless the log does not say.
    fn read_link(&self, instance: &str, epoch: u64);
    /// The code for the friend: `domain` and, if they need mods, which ones (`lan_invite`) →
    /// [`Friends::invited`].
    fn invite(&self, instance: &str, domain: &str);
    /// Copies to the clipboard; `false` if it could not.
    fn copy(&self, text: &str) -> bool;
}

thread_local! {
    static FRIENDS: RefCell<Option<Rc<Friends>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Friends controller.
pub fn post(f: impl FnOnce(&Friends) + Send + 'static) {
    crate::slot::post_to(&FRIENDS, move |x| f(x));
}

/// `f` with the Friends controller, already on the UI thread.
pub fn with(f: impl FnOnce(&Friends)) {
    crate::slot::with_slot(&FRIENDS, |x| f(x));
}

pub struct Friends {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn FriendsActions>,
    /// Instance open in the detail.
    instance: RefCell<Option<String>>,
    /// e4mc on that instance (`None` = not known yet).
    check: RefCell<Option<Check>>,
    /// Instances installing or disabling e4mc. It does not depend on the open instance: when
    /// returning to one that is still in progress, the button is still busy.
    busy: RefCell<HashSet<String>>,
    /// Current link of each instance with the game open.
    links: RefCell<HashMap<String, String>>,
    /// Instances with the game open whose log was already read looking for the link.
    asked: RefCell<HashSet<String>>,
    /// How many `LanLink`/`LanLinkEnded` arrived per instance: a log read requested before one
    /// of them is no longer valid.
    epochs: RefCell<HashMap<String, u64>>,
    /// Checks the log again (see [`LINK_POLL`]).
    poll: slint::Timer,
}

impl Friends {
    pub fn new(
        ui: &MainWindow,
        detail: &Rc<InstanceDetail>,
        actions: Box<dyn FriendsActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            detail: detail.clone(),
            actions,
            instance: RefCell::default(),
            check: RefCell::default(),
            busy: RefCell::default(),
            links: RefCell::default(),
            asked: RefCell::default(),
            epochs: RefCell::default(),
            poll: slint::Timer::default(),
        });
        FRIENDS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<FriendsState>();
        on!(me, st, on_setup, |f| f.setup());
        on!(me, st, on_play, |f| {
            if let Some(id) = f.id() {
                // The button says «Jugar», also after an error: not «Reintentar».
                let c = f.detail.controller();
                c.model.borrow_mut().launches.dismiss(&id);
                c.play(&id);
            }
        });
        on!(me, st, on_copy, |f| f.copy());
        on!(me, st, on_copy_address, |f| f.copy_address());
        on!(me, st, on_turn_off, |f| f.turn_off());
        on!(me, st, on_about, |f| f
            .detail
            .controller()
            .actions()
            .open_url(E4MC_URL));
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            if let Some(f) = weak.upgrade() {
                f.on_detail(e);
            }
        });
        // Opening or closing the game changes the state; when it closes, the link goes away.
        let weak = Rc::downgrade(&me);
        detail.controller().on_refresh(move |m| {
            if let Some(f) = weak.upgrade() {
                f.links.borrow_mut().retain(|id, _| running(m.phase(id)));
                f.asked.borrow_mut().retain(|id| running(m.phase(id)));
                f.render();
            }
        });
        me
    }

    pub fn lang(&self) -> String {
        self.detail.lang()
    }

    fn id(&self) -> Option<String> {
        self.instance.borrow().clone()
    }

    fn busy(&self, id: &str) -> bool {
        self.busy.borrow().contains(id)
    }

    fn phase(&self, id: &str) -> Phase {
        self.detail.controller().model.borrow().phase(id)
    }

    /// Its game belongs to another process.
    fn outside(&self, id: &str) -> bool {
        let m = self.detail.controller().model.borrow();
        m.launches.outside(id)
    }

    /// How many link events arrived for `instance` (see [`Friends::link_read`]).
    pub fn epoch(&self, instance: &str) -> u64 {
        self.epochs.borrow().get(instance).copied().unwrap_or(0)
    }

    /// The Friends tab of `id` is in view.
    fn shown(&self, id: &str) -> bool {
        self.detail.tab() == InstanceTab::Friends && self.detail.id().as_deref() == Some(id)
    }

    fn on_detail(&self, e: &DetailEvent) {
        match *e {
            DetailEvent::Shown { id, tab } => {
                if self.instance.borrow().as_deref() != Some(id) {
                    self.reset(Some(id));
                }
                // Without the complete instance yet, `Loaded` requests it.
                if tab == InstanceTab::Friends && self.detail.detail().is_some() {
                    self.load();
                }
                self.render();
            }
            // Also after switching to Fabric or changing version from the menu.
            DetailEvent::Loaded(d) => {
                if self.shown(&d.instance.id) {
                    self.load();
                }
            }
            DetailEvent::Closed => self.reset(None),
            DetailEvent::ChangeVersion(_) | DetailEvent::Upgrade(..) => {}
        }
    }

    /// Another instance or back to the list: what belonged to the previous one is not valid.
    fn reset(&self, id: Option<&str>) {
        *self.instance.borrow_mut() = id.map(str::to_owned);
        *self.check.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<FriendsState>();
            st.set_confirm_open(false);
            st.set_menu_open(false);
        }
    }

    /// Requests e4mc's state (when the tab is shown or the instance changes).
    pub fn load(&self) {
        if let Some(id) = self.id() {
            self.actions.check(&id);
        }
    }

    /// Copies the state to the UI and, if needed, reads the link from the log.
    fn render(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(id) = self.id() else { return };
        let (phase, loader) = {
            let m = self.detail.controller().model.borrow();
            let loader = m.by_id(&id).map(|r| r.loader.clone()).unwrap_or_default();
            (m.phase(&id), loader)
        };
        let link = self.links.borrow().get(&id).cloned();
        let check = self.check.borrow().clone();
        let v = view(check.as_ref(), loader == "vanilla", phase, link.is_some());
        let st = ui.global::<FriendsState>();
        st.set_view(v);
        st.set_enabled(check == Some(Check::Enabled));
        st.set_busy(self.busy(&id));
        st.set_game_open(running(phase) || launching(phase));
        st.set_launching(launching(phase));
        let version = match &check {
            Some(Check::Unsupported { loader, mc }) => {
                format!("{} {mc}", loader_label(&self.lang(), loader))
            }
            _ => String::new(),
        };
        st.set_version(version.into());
        st.set_domain(link.unwrap_or_default().into());
        let follow = v == FriendsView::Waiting || (v == FriendsView::Link && self.outside(&id));
        self.watch_log(&id, follow && self.shown(&id));
    }

    /// With the tab in view and a link that can change in the log: it is read now (once per
    /// game, or when coming back to a link that may be old) and every [`LINK_POLL`]; otherwise,
    /// nothing.
    fn watch_log(&self, id: &str, follow: bool) {
        if !follow {
            self.poll.stop();
            return;
        }
        let back = !self.poll.running() && self.links.borrow().contains_key(id);
        if self.asked.borrow_mut().insert(id.to_owned()) || back {
            self.actions.read_link(id, self.epoch(id));
        }
        if !self.poll.running() {
            self.poll.start(slint::TimerMode::Repeated, LINK_POLL, || {
                with(|f| {
                    if let Some(id) = f.id() {
                        f.actions.read_link(&id, f.epoch(&id));
                    }
                })
            });
        }
    }

    fn setup(&self) {
        let Some(id) = self.id() else { return };
        if self.busy(&id) || *self.check.borrow() != Some(Check::Missing) {
            return;
        }
        // The notice could have stayed open while the game started: with the game open, nothing is
        // installed and the loader is not changed.
        let phase = self.phase(&id);
        if running(phase) || launching(phase) {
            return;
        }
        let vanilla = self
            .detail
            .controller()
            .model
            .borrow()
            .by_id(&id)
            .is_some_and(|r| r.loader == "vanilla");
        self.busy.borrow_mut().insert(id.clone());
        self.render();
        let label = i18n::text(&self.lang(), "friendsBackupLabel");
        self.actions.setup(&id, vanilla, &label);
    }

    fn turn_off(&self) {
        let Some(id) = self.id() else { return };
        // An open game has loaded e4mc: its world would stay open to whoever has the link.
        let phase = self.phase(&id);
        if running(phase) || launching(phase) {
            let msg = i18n::text(&self.lang(), "closeGameFirst");
            self.detail.controller().toast(&msg, true);
            return;
        }
        if !self.busy.borrow_mut().insert(id.clone()) {
            return;
        }
        self.render();
        self.actions.turn_off(&id);
    }

    /// The open instance and the link of its world.
    fn link(&self) -> Option<(String, String)> {
        let id = self.id()?;
        let link = self.links.borrow().get(&id).cloned()?;
        Some((id, link))
    }

    fn copy(&self) {
        if let Some((id, link)) = self.link() {
            self.actions.invite(&id, &link);
        }
    }

    fn copy_address(&self) {
        if let Some((_, link)) = self.link() {
            self.copy_text(&link, "friendsCopiedAddress");
        }
    }

    fn copy_text(&self, text: &str, copied: &str) {
        let ok = self.actions.copy(text);
        let key = if ok { copied } else { "friendsCopyFailed" };
        self.detail
            .controller()
            .toast(&i18n::text(&self.lang(), key), !ok);
    }

    /// Result of [`FriendsActions::invite`]: it is copied. If the mods could not be read, the
    /// address alone also takes the friend to the world.
    pub fn invited(&self, domain: &str, code: Result<String, Failure>) {
        let code = code.unwrap_or_else(|f| {
            tracing::debug!(error = %f.detail, "could not read the mods for the invite");
            domain.to_owned()
        });
        let copied = if code == domain {
            "friendsCopied"
        } else {
            "friendsCopiedMods"
        };
        self.copy_text(&code, copied);
    }

    /// Resultado de [`FriendsActions::check`].
    pub fn checked(&self, instance: &str, result: Result<Check, Failure>) {
        if self.id().as_deref() != Some(instance) {
            return;
        }
        match result {
            Ok(c) => *self.check.borrow_mut() = Some(c),
            Err(f) => {
                // It can be tried anyway: «Preparar» ("Prepare") says the real failure.
                *self.check.borrow_mut() = Some(Check::Missing);
                self.detail.controller().toast(&f.message, true);
            }
        }
        self.render();
    }

    /// Result of [`FriendsActions::setup`]: e4mc ready, no build, or the failure.
    pub fn set_up(&self, instance: &str, result: Result<Check, Failure>) {
        self.busy.borrow_mut().remove(instance);
        match result {
            // The notice belongs to the window: it is said with another instance in view too.
            Err(f) => self.detail.controller().toast(&f.message, true),
            Ok(_) if self.id().as_deref() != Some(instance) => return,
            Ok(c) => {
                *self.check.borrow_mut() = Some(c);
                // The loader may have switched to Fabric: header and labels up to date.
                self.detail.reload();
            }
        }
        self.render();
    }

    /// Resultado de [`FriendsActions::turn_off`].
    pub fn turned_off(&self, instance: &str, result: Result<Check, Failure>) {
        self.busy.borrow_mut().remove(instance);
        match result {
            // The notice belongs to the window: it is said with another instance in view too.
            Err(f) => self.detail.controller().toast(&f.message, true),
            Ok(_) if self.id().as_deref() != Some(instance) => return,
            Ok(c) => {
                *self.check.borrow_mut() = Some(c);
                // The open game already loaded the mod: its world stays published.
                let key = if self.links.borrow().contains_key(instance) {
                    "friendsTurnedOffOpen"
                } else {
                    "friendsTurnedOff"
                };
                let msg = i18n::text(&self.lang(), key);
                self.detail.controller().toast(&msg, false);
            }
        }
        self.render();
    }

    /// Result of [`FriendsActions::read_link`]. In a game of this session it only adds: the end of
    /// the publication arrives with `LanLinkEnded` or when the game closes, so a read that went out
    /// before a `LanLink` does not delete it. A game of another process sends no events: there, what
    /// the log says is what there is. If a `LanLink` or a `LanLinkEnded` arrived between the request
    /// and the response (another `epoch`), the read is old and does not bring back a link that
    /// already ended.
    pub fn link_read(&self, instance: &str, epoch: u64, result: Result<Option<String>, Failure>) {
        match result {
            Ok(Some(domain)) => {
                if running(self.phase(instance)) && epoch == self.epoch(instance) {
                    self.links.borrow_mut().insert(instance.to_owned(), domain);
                    self.render();
                }
            }
            Ok(None) => {
                if self.outside(instance) && epoch == self.epoch(instance) {
                    self.links.borrow_mut().remove(instance);
                    self.render();
                }
            }
            Err(f) => {
                tracing::debug!(instance, error = %f.detail, "no se pudo leer el link de e4mc")
            }
        }
    }

    /// A core event (already on the UI thread).
    pub fn on_event(&self, e: &Event) {
        match e {
            Event::LanLink {
                instance_id,
                domain,
                ..
            } => {
                self.bump(instance_id);
                self.links
                    .borrow_mut()
                    .insert(instance_id.clone(), domain.clone());
            }
            Event::LanLinkEnded { instance_id, .. } => {
                self.bump(instance_id);
                self.links.borrow_mut().remove(instance_id);
            }
            Event::GameExited { instance_id, .. } | Event::GameCrashed { instance_id, .. } => {
                self.links.borrow_mut().remove(instance_id);
            }
            _ => return,
        }
        self.render();
    }

    fn bump(&self, instance: &str) {
        *self
            .epochs
            .borrow_mut()
            .entry(instance.to_owned())
            .or_default() += 1;
    }
}

/// [`FriendsActions`] against the core.
pub struct CoreFriends(pub Backend);

/// e4mc state: active and not for another version, or otherwise a trial `lan_setup` says whether there is a build
/// (without network it is assumed fine: «Preparar» ("Prepare") will say the failure).
pub async fn check_in_core(core: &lcore::Core, instance: &str) -> lcore::Result<Check> {
    if core.lan_status(instance).await?.enabled {
        return Ok(Check::Enabled);
    }
    let opts = LanSetupOptions {
        switch_to_fabric: true,
        dry_run: true,
        backup_label: None,
    };
    match core.lan_setup(instance, opts).await {
        Ok(_) => Ok(Check::Missing),
        Err(e) => or_unsupported(e).or_else(|e| {
            tracing::debug!(instance, error = %e, "no se pudo saber si e4mc tiene build");
            Ok(Check::Missing)
        }),
    }
}

fn fail(f: &Friends, e: &lcore::Error) -> Failure {
    Failure::new(&f.lang(), e)
}

impl FriendsActions for CoreFriends {
    fn check(&self, instance: &str) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = check_in_core(&core, &id).await;
            post(move |f| f.checked(&id, r.map_err(|e| fail(f, &e))));
        });
    }

    fn setup(&self, instance: &str, switch_to_fabric: bool, backup_label: &str) {
        let (core, id, label) = (
            self.0.core.clone(),
            instance.to_owned(),
            backup_label.to_owned(),
        );
        self.0.rt.spawn(async move {
            let opts = LanSetupOptions {
                switch_to_fabric,
                dry_run: false,
                backup_label: Some(label),
            };
            let r = match core.lan_setup(&id, opts).await {
                Ok(s) => {
                    if s.switched_to_fabric {
                        // The list also shows the loader.
                        crate::create_instance::reload_instances(&core).await;
                    }
                    Ok(if s.status.enabled {
                        Check::Enabled
                    } else {
                        Check::Missing
                    })
                }
                Err(e) => or_unsupported(e),
            };
            post(move |f| f.set_up(&id, r.map_err(|e| fail(f, &e))));
        });
    }

    fn turn_off(&self, instance: &str) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = core.lan_off(&id).await.map(|s| {
                if s.enabled {
                    Check::Enabled
                } else {
                    Check::Missing
                }
            });
            post(move |f| f.turned_off(&id, r.map_err(|e| fail(f, &e))));
        });
    }

    fn read_link(&self, instance: &str, epoch: u64) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = core.lan_domain(&id).await;
            post(move |f| f.link_read(&id, epoch, r.map_err(|e| fail(f, &e))));
        });
    }

    fn invite(&self, instance: &str, domain: &str) {
        let (core, id, domain) = (self.0.core.clone(), instance.to_owned(), domain.to_owned());
        self.0.rt.spawn(async move {
            let r = core.lan_invite(&id, &domain).await;
            post(move |f| f.invited(&domain, r.map_err(|e| fail(f, &e))));
        });
    }

    fn copy(&self, text: &str) -> bool {
        crate::clipboard::copy_text(text)
    }
}

impl FriendsActions for crate::fixtures::Recorder {
    fn check(&self, instance: &str) {
        self.push(format!("lan-status {instance}"));
    }
    fn setup(&self, instance: &str, switch_to_fabric: bool, backup_label: &str) {
        self.push(format!(
            "lan-setup {instance} switch={switch_to_fabric} {backup_label}"
        ));
    }
    fn turn_off(&self, instance: &str) {
        self.push(format!("lan-off {instance}"));
    }
    fn read_link(&self, instance: &str, _epoch: u64) {
        self.push(format!("lan-link {instance}"));
    }
    fn invite(&self, instance: &str, domain: &str) {
        self.push(format!("lan-invite {instance} {domain}"));
    }
    fn copy(&self, text: &str) -> bool {
        self.push(format!("copy {text}"));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pestana_solo_donde_e4mc_puede_ir() {
        for l in ["vanilla", "fabric", "quilt", "forge", "neoforge"] {
            assert!(available(l), "{l}");
        }
        for l in ["bedrock", "horizon", "labymod", "custom", "otro"] {
            assert!(!available(l), "{l}");
        }
    }

    #[test]
    fn estados_de_la_tabla() {
        let missing = Some(&Check::Missing);
        let on = Some(&Check::Enabled);
        let none = Some(&Check::Unsupported {
            loader: "forge".into(),
            mc: "1.21.1".into(),
        });
        assert_eq!(view(None, false, Phase::Idle, false), FriendsView::Loading);
        assert_eq!(view(missing, false, Phase::Idle, false), FriendsView::Setup);
        assert_eq!(
            view(missing, true, Phase::Idle, false),
            FriendsView::Vanilla
        );
        assert_eq!(
            view(none, false, Phase::Idle, false),
            FriendsView::Unsupported
        );
        assert_eq!(view(on, false, Phase::Idle, false), FriendsView::Ready);
        assert_eq!(view(on, false, Phase::Preparing, false), FriendsView::Ready);
        assert_eq!(
            view(on, false, Phase::Starting, false),
            FriendsView::Waiting
        );
        assert_eq!(view(on, false, Phase::Running, false), FriendsView::Waiting);
        assert_eq!(view(on, false, Phase::Running, true), FriendsView::Link);
        // The link takes precedence even if e4mc has not been checked yet.
        assert_eq!(view(None, false, Phase::Running, true), FriendsView::Link);
    }

    #[test]
    fn sin_build_es_un_estado_y_lo_demas_un_fallo() {
        let e = lcore::Error::LanUnsupported {
            loader: "forge".into(),
            mc: "1.21.1".into(),
            dependency: None,
        };
        assert_eq!(
            or_unsupported(e).unwrap(),
            Check::Unsupported {
                loader: "forge".into(),
                mc: "1.21.1".into()
            }
        );
        assert!(or_unsupported(lcore::Error::Offline { url: "x".into() }).is_err());
    }

    /// An instance that went from 26.3 to 26.4.1 with e4mc active: the tab says that there is no
    /// version for it, not «Listo». Without Modrinth's answer, it stays ready.
    #[test]
    fn an_active_e4mc_for_another_version_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let core = lcore::Core::open(lcore::Options {
                data_dir: Some(dir.path().to_path_buf()),
                offline: true,
                ..Default::default()
            })
            .await
            .unwrap();
            let id = core
                .create_instance(lcore::instance::NewInstance {
                    name: "Humo".into(),
                    game: lcore::instance::GameVersion {
                        mc: "26.4.1".into(),
                        loader: LoaderKind::Fabric,
                        loader_version: None,
                        extra: Default::default(),
                    },
                })
                .await
                .unwrap()
                .id;
            let write = |path: String, body: String| {
                let path = dir.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, body).unwrap();
            };
            write(format!("instances/{id}/game/mods/e4mc.jar"), "jar".into());
            let index = serde_json::json!({"schema": 1, "files": [{
                "type": "mod", "file": "e4mc.jar", "enabled": true, "source": "modrinth",
                "project_id": "qANg5Jrr", "version_id": "RNDvrMAd",
            }]});
            write(format!("instances/{id}/content.json"), index.to_string());
            assert_eq!(check_in_core(&core, &id).await.unwrap(), Check::Enabled);

            // Modrinth's answers in the HTTP cache; each file is named after the SHA-256 of its
            // URL: the e4mc builds for Fabric 26.4.1 (none) and the entry of the installed one.
            let build = serde_json::json!({
                "id": "RNDvrMAd", "project_id": "qANg5Jrr",
                "game_versions": ["26.1", "26.2", "26.3"], "loaders": ["fabric", "quilt"],
            });
            for (hash, body) in [
                ("c4875ea04e2e975639818e28482356a2", "[]".to_owned()),
                ("4a63c05cb711c06666deb7e96f6f6245", build.to_string()),
            ] {
                let entry = serde_json::json!({
                    "url": "", "etag": null, "last_modified": null, "fetched_at": 0, "body": body,
                });
                write(format!("cache/http/{hash}.json"), entry.to_string());
            }
            let check = check_in_core(&core, &id).await.unwrap();
            assert_eq!(
                check,
                Check::Unsupported {
                    loader: "fabric".into(),
                    mc: "26.4.1".into()
                }
            );
            assert_eq!(
                view(Some(&check), false, Phase::Idle, false),
                FriendsView::Unsupported
            );
        });
    }

    /// From 1.21.4 to 1.21.11 with e4mc active: the same e4mc build lists both, but the installed
    /// Fabric API is only for 1.21.4 and `lan_setup` would replace it. The tab offers «Preparar
    /// para amigos», it does not say «Listo».
    #[test]
    fn an_old_fabric_api_can_be_replaced_from_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let core = lcore::Core::open(lcore::Options {
                data_dir: Some(dir.path().to_path_buf()),
                offline: true,
                ..Default::default()
            })
            .await
            .unwrap();
            let id = core
                .create_instance(lcore::instance::NewInstance {
                    name: "Humo".into(),
                    game: lcore::instance::GameVersion {
                        mc: "1.21.11".into(),
                        loader: LoaderKind::Fabric,
                        loader_version: None,
                        extra: Default::default(),
                    },
                })
                .await
                .unwrap()
                .id;
            let write = |path: String, body: String| {
                let path = dir.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, body).unwrap();
            };
            for jar in ["e4mc.jar", "fabric-api.jar"] {
                write(format!("instances/{id}/game/mods/{jar}"), "jar".into());
            }
            let index = serde_json::json!({"schema": 1, "files": [
                {"type": "mod", "file": "e4mc.jar", "enabled": true, "source": "modrinth",
                 "project_id": "qANg5Jrr", "version_id": "8wsUJ306"},
                {"type": "mod", "file": "fabric-api.jar", "enabled": true, "source": "modrinth",
                 "project_id": "P7dR8mSH", "version_id": "fapi-1214"},
            ]});
            write(format!("instances/{id}/content.json"), index.to_string());
            // Modrinth's answers in the HTTP cache (named after the SHA-256 of their URL): the
            // builds of e4mc and of Fabric API for Fabric 1.21.11.
            let e4mc = serde_json::json!([{
                "id": "8wsUJ306", "project_id": "qANg5Jrr",
                "game_versions": ["1.21.4", "1.21.11"], "loaders": ["fabric", "quilt"],
                "dependencies": [{"project_id": "P7dR8mSH", "dependency_type": "required"}],
            }]);
            let fabric_api = serde_json::json!([{
                "id": "fapi-12111", "project_id": "P7dR8mSH",
                "game_versions": ["1.21.11"], "loaders": ["fabric"],
            }]);
            for (hash, body) in [
                ("720209c36d3ad4072cfdf6bb48c8546c", e4mc),
                ("01f953464f3a415067a9153342c2a2b4", fabric_api),
            ] {
                let entry = serde_json::json!({
                    "url": "", "etag": null, "last_modified": null, "fetched_at": 0,
                    "body": body.to_string(),
                });
                write(format!("cache/http/{hash}.json"), entry.to_string());
            }
            let opts = LanSetupOptions {
                dry_run: true,
                ..Default::default()
            };
            let plan = core.lan_setup(&id, opts).await.unwrap();
            assert_eq!(plan.removed, ["fabric-api.jar"]);

            let check = check_in_core(&core, &id).await.unwrap();
            assert_eq!(check, Check::Missing);
        });
    }
}
