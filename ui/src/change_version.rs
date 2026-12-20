//! "Change version" dialog (change_version_dialog.dart): Minecraft version and loader of
//! the open instance, with an optional prior backup. It opens with
//! [`DetailEvent::ChangeVersion`] («Más opciones» menu, "More options"); when done it
//! notifies, reloads the list and the detail.
//!
//! The selector is the [`Picker`] from «Nueva instancia» ("New instance").

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::accounts::fill;
use crate::backend::Backend;
use crate::create_instance::{
    LOADERS, Picker, Request, Version, core_loader_versions, core_versions, reload_instances,
    version_line,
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
        let i = &d.instance;
        Self {
            id: i.id.clone(),
            name: i.name.clone(),
            mc: i.game.mc.clone(),
            loader: i.game.loader.as_str().to_owned(),
            loader_version: i.game.loader_version.clone(),
        }
    }

    /// Loader the selector opens with: its own if it can be chosen, otherwise vanilla.
    pub fn picker(&self) -> Picker {
        let loader = if LOADERS.contains(&self.loader.as_str()) {
            self.loader.as_str()
        } else {
            "vanilla"
        };
        Picker::new(Some(self.mc.clone()), loader, self.loader_version.clone())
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
            if let (Some(c), DetailEvent::ChangeVersion(d)) = (weak.upgrade(), e) {
                c.open(Current::from_detail(d));
            }
        });
        let st = ui.global::<ChangeVersionState>();
        on!(me, st, on_cancel, |c| c.close());
        on!(me, st, on_apply, |c| c.apply());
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
        *self.session.borrow_mut() = Some(Session {
            current,
            picker,
            backup: true,
            busy: false,
            error: None,
        });
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<ChangeVersionState>();
            st.set_search("".into());
            st.set_open(true);
        }
        self.update(|_| {});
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
        st.set_current_loader(s.current.loader.as_str().into());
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
        st.set_picker(s.picker.view(&lang));
        st.set_backup(s.backup);
        st.set_busy(s.busy);
        st.set_can_apply(!s.busy && s.picker.mc.is_some() && is_changed);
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
        if s.busy || !changed(&s.current, &s.picker) {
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
        // Choosing the same version again goes back to "the latest": it changes.
        let mut p = c.picker();
        p.select_mc("1.21.4");
        assert!(changed(&c, &p));
        // In vanilla the loader version does not count.
        let v = current("vanilla", None);
        let mut p = v.picker();
        p.loader_version = Some("x".into());
        assert!(!changed(&v, &p));
    }

    #[test]
    fn loader_que_no_se_puede_elegir_abre_en_vanilla() {
        let c = current("labymod", None);
        let p = c.picker();
        assert_eq!(p.loader, "vanilla");
        assert!(changed(&c, &p), "como Flutter: ya cuenta como cambio");
    }
}
