//! "Change version" dialog (change_version_dialog.dart): Minecraft version and loader of
//! the open instance, with an optional prior backup. It opens with
//! [`DetailEvent::ChangeVersion`] («Más opciones» menu, "More options"); when done it
//! notifies, reloads the list and the detail.
//!
//! The selector is the [`Picker`] from «Nueva instancia» ("New instance").

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lcore::content::types::loader_names;
use lcore::instance::{Edition, LoaderKind};
use slint::ComponentHandle;

use crate::accounts::fill;
use crate::backend::Backend;
use crate::create_instance::{
    LOADERS, Picker, Request, Version, core_loader_versions, core_versions, keep_rows,
    reload_instances, version_line,
};
use crate::errors::Failure;
use crate::instance::{Detail, DetailEvent, InstanceDetail};
use crate::{ChangeVersionState, MainWindow, i18n};

/// Current version of the instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub id: String,
    pub name: String,
    pub mc: String,
    pub loader: String,
    pub loader_version: Option<String>,
}

impl Current {
    pub fn from_detail(d: &Detail) -> Self {
        Self::from_instance(&d.instance)
    }

    fn from_instance(i: &lcore::instance::Instance) -> Self {
        Self {
            id: i.id.clone(),
            name: i.name.clone(),
            mc: i.game.mc.clone(),
            loader: i.game.loader.as_str().to_owned(),
            loader_version: i.game.loader_version.clone(),
        }
    }

    /// What the selector opens with: its own loader if it can be chosen, otherwise vanilla;
    /// and the snapshots if it is on one, so that its version is in the list.
    pub fn picker(&self) -> Picker {
        let loader = if LOADERS.contains(&self.loader.as_str()) {
            self.loader.as_str()
        } else {
            "vanilla"
        };
        let mut p = Picker::new(Some(self.mc.clone()), loader, self.loader_version.clone());
        p.snapshots = self.mc.contains('-') || release_number(&self.mc).is_none();
        p
    }

    /// «1.21.4 · Fabric 0.16.10» (what follows «Ahora:», "Now:").
    pub fn label(&self, lang: &str) -> String {
        let line = version_line(lang, &self.mc, &self.loader);
        match &self.loader_version {
            Some(v) => format!("{line} {v}"),
            None => line,
        }
    }
}

/// Does the choice change anything? (`_changed`): another version, another loader or
/// another loader version (except in vanilla).
pub fn changed(cur: &Current, p: &Picker) -> bool {
    p.mc.as_deref() != Some(cur.mc.as_str())
        || p.loader != cur.loader
        || (p.loader != "vanilla" && p.loader_version != cur.loader_version)
}

/// `1.21.5` and `1.21.5-rc-1` → `[1, 21, 5]`; `25w14a` → `None`.
fn release_number(mc: &str) -> Option<Vec<u32>> {
    let number = mc.split_once('-').map_or(mc, |(n, _)| n);
    number.split('.').map(|n| n.parse().ok()).collect()
}

/// Is going from `from` to `to` a downgrade, which can break worlds? Two different release
/// numbers decide by themselves, whatever the date: 26.1.2-rc-1 came out after
/// 26.2-snapshot-1. With the same number (26.4-snapshot-10 and 26.4-rc-1), or a name without
/// one (25w14a), the one that came out first is the older one. If that is not known, it
/// counts as a downgrade (better an extra warning than none).
pub fn downgrade(from: &str, to: &str, p: &Picker) -> bool {
    if from == to {
        return false;
    }
    match (release_number(from), release_number(to)) {
        (Some(a), Some(b)) if a != b => b < a,
        _ => p.came_before(from, to) != Some(true),
    }
}

/// Going to a newer Minecraft with the same loader: the mods of the old one stay, and most do not
/// open in the new one. There «Actualizar a la nueva versión» (Upgrade) does what is missing here.
pub fn leaves_mods_behind(cur: &Current, p: &Picker) -> bool {
    let newer = p.mc.as_deref().and_then(release_number) > release_number(&cur.mc);
    let moddable = LoaderKind::parse(&cur.loader).is_some_and(lcore::content::can_upgrade);
    let release = p.mc.as_deref().is_some_and(|mc| !mc.contains('-'));
    moddable && newer && release && p.loader == cur.loader
}

/// Can the mods that loaded with `from` stop loading with `to`? Changing the loader does not
/// touch the mods folder (`Core::change_instance_version`): the jars stay and the new loader
/// skips the ones that are not for it. Vanilla loads none, so leaving it does not lose any.
/// Each loader comes with its Minecraft version.
pub fn mods_at_risk((from, from_mc): (&str, &str), (to, to_mc): (&str, &str)) -> bool {
    let accepted =
        |l: &str, mc: &str| LoaderKind::parse(l).map_or_else(Vec::new, |l| loader_names(l, mc));
    if from == to || from == "vanilla" {
        return false;
    }
    let (before, after) = (accepted(from, from_mc), accepted(to, to_mc));
    // Empty: a loader whose mods are not known (custom, LabyMod).
    before.is_empty() || before.iter().any(|l| !after.contains(l))
}

/// What is requested from the core when applying.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub id: String,
    pub mc: String,
    pub loader: String,
    pub loader_version: Option<String>,
    /// Label of the prior backup («Antes de cambiar desde 1.21.4 · Fabric»); `None` = no
    /// backup.
    pub backup_label: Option<String>,
}

pub trait ChangeVersionActions {
    /// → [`ChangeVersion::versions_loaded`], through [`ChangeVersion::answer`] with the same
    /// `attempt`.
    fn list_versions(&self, snapshots: bool, attempt: u64);
    /// → [`ChangeVersion::loader_versions_loaded`], through [`ChangeVersion::answer`] with the
    /// same `attempt`.
    fn loader_versions(&self, loader: &str, mc: &str, attempt: u64);
    /// The version on disk when the dialog opens → [`ChangeVersion::current_read`], through
    /// [`ChangeVersion::answer`] with the same `attempt`. Without a core there is nothing to read.
    fn read_current(&self, _id: &str, _attempt: u64) {}
    /// Whether it has mods → [`ChangeVersion::mods_read`], like [`Self::read_current`].
    fn read_mods(&self, _id: &str, _attempt: u64) {}
    /// Backs up (if requested), changes, reloads the list and → [`ChangeVersion::done`].
    fn change(&self, change: &Change, attempt: u64);
}

thread_local! {
    static CHANGE: RefCell<Option<Rc<ChangeVersion>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the dialog's controller.
pub fn post(f: impl FnOnce(&ChangeVersion) + Send + 'static) {
    crate::slot::post_to(&CHANGE, move |x| f(x));
}

/// `f` with the dialog's controller, already on the UI thread.
pub fn with(f: impl FnOnce(&ChangeVersion)) {
    crate::slot::with_slot(&CHANGE, |x| f(x));
}

struct Session {
    current: Current,
    picker: Picker,
    backup: bool,
    has_mods: bool,
    busy: bool,
    error: Option<Failure>,
}

pub struct ChangeVersion {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn ChangeVersionActions>,
    session: RefCell<Option<Session>>,
    attempt: Cell<u64>,
}

impl ChangeVersion {
    pub fn new(
        ui: &MainWindow,
        detail: Rc<InstanceDetail>,
        actions: Box<dyn ChangeVersionActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            detail: detail.clone(),
            actions,
            session: RefCell::default(),
            attempt: Cell::new(0),
        });
        CHANGE.with(|c| *c.borrow_mut() = Some(me.clone()));
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            // Bedrock and Horizon bring their own Minecraft and none of these loaders is theirs: the
            // dialog would open with Vanilla chosen and turn them into Java instances.
            if let (Some(c), DetailEvent::ChangeVersion(d)) = (weak.upgrade(), e)
                && d.instance.game.loader.edition() == Edition::Java
            {
                c.open(Current::from_detail(d));
            }
        });
        let st = ui.global::<ChangeVersionState>();
        on!(me, st, on_cancel, |c| c.close());
        on!(me, st, on_apply, |c| c.apply());
        on!(me, st, on_with_mods, |c| c.with_mods());
        on!(me, st, on_backup_toggled, |c, v| c.update(|s| s.backup = v));
        on!(me, st, on_search_edited, |c, t| c
            .update(|s| s.picker.query = t.to_string()));
        on!(me, st, on_snapshots, |c, v| c
            .update(|s| s.picker.set_snapshots(v)));
        on!(me, st, on_select_version, |c, id| c
            .update(|s| s.picker.select_mc(&id)));
        on!(me, st, on_select_loader, |c, l| c
            .update(|s| s.picker.select_loader(&l)));
        on!(me, st, on_select_loader_version, |c, v| c
            .update(
                |s| s.picker.loader_version = (!v.is_empty()).then(|| v.to_string())
            ));
        me
    }

    fn lang(&self) -> String {
        self.detail.lang()
    }

    pub fn is_open(&self) -> bool {
        self.session.borrow().is_some()
    }

    /// Opens the dialog with the current version chosen and backup enabled.
    pub fn open(&self, current: Current) {
        self.attempt.set(self.attempt.get() + 1);
        let picker = current.picker();
        let id = current.id.clone();
        *self.session.borrow_mut() = Some(Session {
            current,
            picker,
            backup: true,
            has_mods: false,
            busy: false,
            error: None,
        });
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<ChangeVersionState>();
            st.set_search("".into());
            st.set_open(true);
        }
        self.update(|_| {});
        self.actions.read_current(&id, self.attempt.get());
        self.actions.read_mods(&id, self.attempt.get());
    }

    pub fn mods_read(&self, has_mods: bool) {
        self.update(|s| s.has_mods = has_mods);
    }

    /// The other way, that takes the mods too, to the version that was chosen here.
    fn with_mods(&self) {
        let mc = match self.session.borrow().as_ref() {
            Some(s) if !s.busy => s.picker.mc.clone(),
            _ => return,
        };
        self.close();
        self.detail.upgrade(mc.as_deref());
    }

    /// The CLI or an agent may have changed the version since the instance was opened: the dialog
    /// starts from what is on disk, unless something else was already chosen in it.
    pub fn current_read(&self, current: Current) {
        self.update(|s| {
            if s.busy || s.current == current {
                return;
            }
            if !changed(&s.current, &s.picker) {
                let query = std::mem::take(&mut s.picker.query);
                s.picker = current.picker();
                s.picker.query = query;
            }
            s.current = current;
        });
    }

    pub fn close(&self) {
        self.attempt.set(self.attempt.get() + 1);
        *self.session.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<ChangeVersionState>().set_open(false);
        }
    }

    fn update(&self, f: impl FnOnce(&mut Session)) {
        let requests = {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            f(s);
            s.picker.requests()
        };
        for r in requests {
            match r {
                Request::Versions { snapshots } => {
                    self.actions.list_versions(snapshots, self.attempt.get())
                }
                Request::LoaderVersions { loader, mc } => {
                    self.actions
                        .loader_versions(&loader, &mc, self.attempt.get())
                }
                // «Cambiar versión» ("Change version") does not offer Bedrock.
                Request::Engines => {}
            }
        }
        self.refresh();
    }

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let guard = self.session.borrow();
        let Some(s) = guard.as_ref() else { return };
        let lang = self.lang();
        let st = ui.global::<ChangeVersionState>();
        let is_changed = changed(&s.current, &s.picker);
        st.set_name(s.current.name.as_str().into());
        st.set_current(s.current.label(&lang).into());
        st.set_changed(is_changed && s.picker.mc.is_some());
        st.set_target(
            s.picker
                .mc
                .as_deref()
                .map(|mc| version_line(&lang, mc, &s.picker.loader))
                .unwrap_or_default()
                .into(),
        );
        st.set_target_loader(s.picker.loader.as_str().into());
        st.set_downgrade(
            s.picker
                .mc
                .as_deref()
                .is_some_and(|mc| downgrade(&s.current.mc, mc, &s.picker)),
        );
        st.set_mods_at_risk(mods_at_risk(
            (&s.current.loader, &s.current.mc),
            (&s.picker.loader, s.picker.mc.as_deref().unwrap_or_default()),
        ));
        st.set_mods_left_behind(s.has_mods && leaves_mods_behind(&s.current, &s.picker));
        st.set_picker(keep_rows(st.get_picker(), s.picker.view(&lang)));
        st.set_backup(s.backup);
        st.set_busy(s.busy);
        st.set_can_apply(
            !s.busy && s.picker.mc.is_some() && is_changed && !s.picker.without_loader_versions(),
        );
        st.set_error(
            s.error
                .as_ref()
                .map(|f| f.message.as_str())
                .unwrap_or_default()
                .into(),
        );
        st.set_error_detail(
            s.error
                .as_ref()
                .map(|f| f.detail.as_str())
                .unwrap_or_default()
                .into(),
        );
    }

    /// What would be requested when applying now (`None` = the button is disabled).
    pub fn pending(&self) -> Option<Change> {
        let guard = self.session.borrow();
        let s = guard.as_ref()?;
        let mc = s.picker.mc.clone()?;
        if s.busy || !changed(&s.current, &s.picker) || s.picker.without_loader_versions() {
            return None;
        }
        let lang = self.lang();
        let old = version_line(&lang, &s.current.mc, &s.current.loader);
        Some(Change {
            id: s.current.id.clone(),
            mc,
            loader: s.picker.loader.clone(),
            loader_version: s.picker.chosen_loader_version(),
            backup_label: s
                .backup
                .then(|| fill(&i18n::text(&lang, "changeVersionBackupLabel"), &old)),
        })
    }

    fn apply(&self) {
        let Some(change) = self.pending() else { return };
        self.update(|s| {
            s.busy = true;
            s.error = None;
        });
        self.actions.change(&change, self.attempt.get());
    }

    /// The attempt that the requests made now carry; it changes on open and on close.
    pub fn attempt(&self) -> u64 {
        self.attempt.get()
    }

    /// Runs the answer to a request made in `attempt` only if the dialog is still in that
    /// attempt: an answer that arrives after closing or reopening is dropped, so a late error
    /// does not cover the versions of the new dialog.
    pub fn answer(&self, attempt: u64, f: impl FnOnce(&Self)) {
        if attempt == self.attempt.get() {
            f(self);
        }
    }

    pub fn versions_loaded(&self, snapshots: bool, r: Result<Vec<Version>, Failure>) {
        self.update(|s| s.picker.set_versions(snapshots, r));
    }

    pub fn loader_versions_loaded(&self, loader: &str, mc: &str, r: Result<Vec<String>, Failure>) {
        self.update(|s| s.picker.set_loader_versions(loader, mc, r));
    }

    /// Resultado de [`ChangeVersionActions::change`]: `(mc, loader)` nuevos.
    pub fn done(&self, attempt: u64, r: Result<(String, String), Failure>) {
        if attempt != self.attempt.get() || !self.is_open() {
            // Closed before finishing: it may have changed anyway; the detail should see it.
            if r.is_ok() {
                self.detail.reload();
            }
            return;
        }
        match r {
            Ok((mc, loader)) => {
                self.close();
                let lang = self.lang();
                let msg = fill(
                    &i18n::text(&lang, "changeVersionDone"),
                    &version_line(&lang, &mc, &loader),
                );
                self.detail.controller().toast(&msg, false);
                self.detail.reload();
            }
            Err(f) => self.update(|s| {
                s.busy = false;
                s.error = Some(f);
            }),
        }
    }
}

/// [`ChangeVersionActions`] against the core.
pub struct CoreChangeVersion(pub Backend);

impl ChangeVersionActions for CoreChangeVersion {
    fn list_versions(&self, snapshots: bool, attempt: u64) {
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let r = core_versions(&core, snapshots).await;
            post(move |c| {
                c.answer(attempt, |c| {
                    c.versions_loaded(snapshots, r.map_err(|e| Failure::new(&c.lang(), &e)))
                })
            });
        });
    }

    fn loader_versions(&self, loader: &str, mc: &str, attempt: u64) {
        let core = self.0.core.clone();
        let (loader, mc) = (loader.to_owned(), mc.to_owned());
        self.0.rt.spawn(async move {
            let r = core_loader_versions(&core, &loader, &mc).await;
            post(move |c| {
                c.answer(attempt, |c| {
                    c.loader_versions_loaded(
                        &loader,
                        &mc,
                        r.map_err(|e| Failure::new(&c.lang(), &e)),
                    )
                })
            });
        });
    }

    fn read_current(&self, id: &str, attempt: u64) {
        let (core, id) = (self.0.core.clone(), id.to_owned());
        self.0.rt.spawn(async move {
            if let Ok(i) = core.get_instance(&id).await {
                let current = Current::from_instance(&i);
                post(move |c| c.answer(attempt, |c| c.current_read(current)));
            }
        });
    }

    fn read_mods(&self, id: &str, attempt: u64) {
        let (core, id) = (self.0.core.clone(), id.to_owned());
        self.0.rt.spawn(async move {
            let list = core.list_content(&id).await.unwrap_or_default();
            let has = (list.iter()).any(|c| c.kind == lcore::content::ContentKind::Mod);
            post(move |c| c.answer(attempt, |c| c.mods_read(has)));
        });
    }

    fn change(&self, change: &Change, attempt: u64) {
        let core = self.0.core.clone();
        let change = change.clone();
        self.0.rt.spawn(async move {
            let r = change_in_core(&core, change).await;
            if r.is_ok() {
                reload_instances(&core).await;
            }
            let r = r.map(|i| (i.game.mc, i.game.loader.as_str().to_owned()));
            post(move |c| c.done(attempt, r.map_err(|e| Failure::new(&c.lang(), &e))));
        });
    }
}

/// Prior backup (if requested) and change: `Core::change_instance_version`.
pub async fn change_in_core(
    core: &lcore::Core,
    c: Change,
) -> lcore::Result<lcore::instance::Instance> {
    let game = lcore::instance::GameVersion {
        mc: c.mc,
        loader: lcore::instance::LoaderKind::parse_or_err(&c.loader)?,
        loader_version: c.loader_version,
        extra: Default::default(),
    };
    let (instance, _) = core
        .change_instance_version(&c.id, game, c.backup_label)
        .await?;
    Ok(instance)
}

impl ChangeVersionActions for crate::fixtures::Recorder {
    fn list_versions(&self, snapshots: bool, _attempt: u64) {
        self.push(format!("versions {snapshots}"));
    }
    fn loader_versions(&self, loader: &str, mc: &str, _attempt: u64) {
        self.push(format!("loader-versions {loader} {mc}"));
    }
    fn change(&self, c: &Change, attempt: u64) {
        let lv = c.loader_version.as_deref().unwrap_or("-");
        let backup = c.backup_label.as_deref().unwrap_or("-");
        self.push(format!(
            "change {}|{}|{}|{lv}|{backup} #{attempt}",
            c.id, c.mc, c.loader
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current(loader: &str, lv: Option<&str>) -> Current {
        Current {
            id: "survival-amigos".into(),
            name: "Survival con amigos".into(),
            mc: "1.21.4".into(),
            loader: loader.into(),
            loader_version: lv.map(String::from),
        }
    }

    #[test]
    fn sin_cambios_al_abrir() {
        let c = current("fabric", Some("0.16.10"));
        let p = c.picker();
        assert!(!changed(&c, &p));
        assert_eq!(c.label("es"), "1.21.4 · Fabric 0.16.10");
        assert_eq!(current("vanilla", None).label("en"), "1.21.4 · Vanilla");
    }

    #[test]
    fn que_cuenta_como_cambio() {
        let c = current("fabric", Some("0.16.10"));
        let mut p = c.picker();
        p.loader_version = Some("0.16.14".into());
        assert!(changed(&c, &p), "otra versión del loader");
        let mut p = c.picker();
        p.select_loader("neoforge");
        assert!(changed(&c, &p));
        let mut p = c.picker();
        p.select_mc("1.21.5");
        assert!(changed(&c, &p));
        // The version and the loader it already has, chosen again or after passing by others.
        let mut p = c.picker();
        p.select_mc("1.21.4");
        assert!(!changed(&c, &p));
        p.select_loader("quilt");
        p.select_loader("fabric");
        assert!(!changed(&c, &p), "{:?}", p.loader_version);
        p.select_mc("1.21.5");
        p.select_loader("quilt");
        p.select_mc("1.21.4");
        assert_eq!(p.loader_version, None, "another loader");
        p.select_loader("fabric");
        assert!(!changed(&c, &p), "{:?}", p.loader_version);
        // «La más reciente» chosen by hand does change it.
        p.loader_version = None;
        assert!(changed(&c, &p));
        // In vanilla the loader version does not count.
        let v = current("vanilla", None);
        let mut p = v.picker();
        p.loader_version = Some("x".into());
        assert!(!changed(&v, &p));
    }

    #[test]
    fn bajar_de_version() {
        // The numbers settle it, also without a list.
        let p = current("vanilla", None).picker();
        for (from, to) in [
            ("1.21.4", "1.21.3"),
            ("1.21.4", "1.21"),
            ("1.21.10", "1.21.9"),
            ("26.1", "1.21.11"),
            ("26.4-snapshot-10", "26.3"),
        ] {
            assert!(downgrade(from, to, &p), "{from} → {to}");
            assert!(!downgrade(to, from, &p), "{to} → {from}");
        }
        assert!(!downgrade("1.21.4", "1.21.4", &p));
        // Not in the list: it warns.
        assert!(downgrade("25w14a", "1.21.5", &p));
        assert!(downgrade("1.21.4", "25w14a", &p));
    }

    #[test]
    fn bajar_de_version_con_snapshots() {
        // In the manifest's order, newest first.
        let list = [
            "26.4",
            "26.4-rc-2",
            "26.4-rc-1",
            "26.4-snapshot-10",
            "26.4-snapshot-9",
            "26.1.2-rc-1",
            "26.2-snapshot-1",
            "1.21.5",
            "25w14a",
            "1.21.4",
            "24w10a",
            "1.14.2 Pre-Release 4",
        ];
        let mut p = current("vanilla", None).picker();
        p.set_versions(
            true,
            Ok(list.iter().map(|v| Version::new(v, "snapshot")).collect()),
        );
        for (i, to) in list.iter().enumerate() {
            for from in &list[i + 1..] {
                // The only pair whose numbers go against the dates.
                let backwards = (*from, *to) == ("26.2-snapshot-1", "26.1.2-rc-1");
                assert_eq!(downgrade(from, to, &p), backwards, "{from} → {to}");
                assert_eq!(downgrade(to, from, &p), !backwards, "{to} → {from}");
            }
        }
    }

    /// The version of the instance is in the list it opens with.
    #[test]
    fn desde_una_snapshot_abre_con_snapshots() {
        for (mc, snapshots) in [
            ("1.21.4", false),
            ("26.4", false),
            ("26.4-rc-1", true),
            ("25w14a", true),
            ("1.14.2 Pre-Release 4", true),
        ] {
            let c = Current {
                mc: mc.into(),
                ..current("vanilla", None)
            };
            assert_eq!(c.picker().snapshots, snapshots, "{mc}");
        }
    }

    #[test]
    fn mods_que_pueden_no_cargar() {
        let at_risk = |from, to, mc| mods_at_risk((from, mc), (to, mc));
        for (from, to) in [
            ("fabric", "neoforge"),
            ("forge", "neoforge"),
            ("quilt", "fabric"),
            ("fabric", "vanilla"),
            // What they load is not known.
            ("custom", "vanilla"),
            ("labymod", "fabric"),
        ] {
            assert!(at_risk(from, to, "1.21.1"), "{from} → {to}");
        }
        for (from, to) in [
            ("fabric", "fabric"),
            ("custom", "custom"),
            // Quilt also loads the Fabric ones.
            ("fabric", "quilt"),
            // Vanilla was not loading any.
            ("vanilla", "fabric"),
        ] {
            assert!(!at_risk(from, to, "1.21.1"), "{from} → {to}");
        }
        // NeoForge loads the Forge ones on 1.20.1.
        assert!(!at_risk("forge", "neoforge", "1.20.1"));
        assert!(mods_at_risk(("forge", "1.20.1"), ("neoforge", "1.21.1")));
    }

    #[test]
    fn going_up_leaves_the_mods_behind() {
        let left = |loader: &str, mc: &str, to_loader: &str| {
            let c = current(loader, None);
            let mut p = c.picker();
            p.select_mc(mc);
            p.select_loader(to_loader);
            leaves_mods_behind(&c, &p)
        };
        assert!(left("fabric", "1.21.5", "fabric"));
        assert!(left("neoforge", "26.1", "neoforge"));
        assert!(!left("fabric", "1.21.4", "fabric"), "the same Minecraft");
        assert!(!left("fabric", "1.21.3", "fabric"), "an older one");
        assert!(!left("fabric", "1.21.5", "neoforge"), "another loader");
        assert!(!left("fabric", "26.1-rc-1", "fabric"), "not a release");
        assert!(!left("vanilla", "1.21.5", "vanilla"), "without mods");
    }

    #[test]
    fn loader_que_no_se_puede_elegir_abre_en_vanilla() {
        let c = current("labymod", None);
        let p = c.picker();
        assert_eq!(p.loader, "vanilla");
        assert!(changed(&c, &p), "como Flutter: ya cuenta como cambio");
    }
}
