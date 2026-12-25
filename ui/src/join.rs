//! «Unirme a un amigo» (docs/jugar-con-amigos.md, "Joining a friend"): the friend's code goes to
//! `Core::join_plan`, which says the version of that world and the instance that fits. With
//! everything ready the game opens in the world; otherwise the dialog says what is missing, one
//! thing at a time, and offers to solve it.
//!
//! The code comes from someone else: nothing is created, installed or opened because of it
//! without a click on a button that says so, and mods are never installed from here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lcore::instance::LoaderKind;
use lcore::lan::{JoinInstance, JoinPlan};
use slint::ComponentHandle;

use crate::backend::Backend;
use crate::controller::{Controller, fill};
use crate::errors::Failure;
use crate::instances::loader_label;
use crate::{AccountsState, InstanceTab, JoinState, MainWindow, i18n};

/// What is missing to enter, in the order in which it is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// There is no code yet, or it did not work.
    Code,
    /// No Microsoft account: the world will not let the player in.
    Account,
    /// No instance for that world, which does not need mods.
    Prepare,
    /// No instance for that world, which needs mods.
    PrepareWithMods,
    /// The instance is there, without some of the mods.
    Mods,
    /// Nothing.
    Enter,
}

/// `without_account`: the player chose to go on without a Microsoft account.
pub fn step(plan: Option<&JoinPlan>, without_account: bool) -> Step {
    let Some(plan) = plan else { return Step::Code };
    if plan.account.is_none() && !without_account {
        return Step::Account;
    }
    match (&plan.instance, plan.lacks_mods()) {
        (None, false) => Step::Prepare,
        (None, true) => Step::PrepareWithMods,
        (Some(_), true) => Step::Mods,
        (Some(_), false) => Step::Enter,
    }
}

/// What the dialog requests outside the UI. `attempt` comes back with the answer: one from before
/// closing the dialog or changing the code no longer counts.
pub trait JoinActions {
    /// → [`JoinFriend::planned`].
    fn plan(&self, code: &str, attempt: u64);
    /// Creates the instance → [`JoinFriend::prepared`], with the list already read again.
    fn prepare(&self, plan: &JoinPlan, name: &str, attempt: u64);
}

thread_local! {
    static JOIN: RefCell<Option<Rc<JoinFriend>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the dialog's controller.
pub fn post(f: impl FnOnce(&JoinFriend) + Send + 'static) {
    crate::slot::post_to(&JOIN, move |x| f(x));
}

pub struct JoinFriend {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn JoinActions>,
    open: Cell<bool>,
    busy: Cell<bool>,
    attempt: Cell<u64>,
    without_account: Cell<bool>,
    plan: RefCell<Option<JoinPlan>>,
    error: RefCell<String>,
}

impl JoinFriend {
    pub fn new(ui: &MainWindow, shell: Rc<Controller>, actions: Box<dyn JoinActions>) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            open: Cell::default(),
            busy: Cell::default(),
            attempt: Cell::default(),
            without_account: Cell::default(),
            plan: RefCell::default(),
            error: RefCell::default(),
        });
        JOIN.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<JoinState>();
        on!(me, st, on_show, |j| {
            j.open.set(true);
            j.reset();
        });
        on!(me, st, on_close, |j| j.forget());
        on!(me, st, on_edited, |j| j.reset());
        on!(me, st, on_accept, |j| j.accept());
        on!(me, st, on_skip, |j| j.skip());
        me
    }

    fn text(&self, key: &str) -> String {
        i18n::text(&self.shell.lang(), key)
    }

    fn step(&self) -> Step {
        step(self.plan.borrow().as_ref(), self.without_account.get())
    }

    /// The attempt that the requests made now carry.
    pub fn attempt(&self) -> u64 {
        self.attempt.get()
    }

    /// Back to only the code: what was known about another one is no longer valid.
    fn reset(&self) {
        self.attempt.set(self.attempt.get() + 1);
        self.busy.set(false);
        self.without_account.set(false);
        *self.plan.borrow_mut() = None;
        self.error.borrow_mut().clear();
        self.render();
    }

    /// The code stays: after adding an account or the mods, it is the same one.
    fn close(&self) {
        self.open.set(false);
        self.reset();
    }

    /// Closes for good. A friend's code changes every time, and an old one in the field could end
    /// up joined to the new one when pasting.
    fn forget(&self) {
        self.close();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<JoinState>().set_code("".into());
        }
    }

    /// The filled button.
    fn accept(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.busy.get() || !self.open.get() {
            return;
        }
        match self.step() {
            Step::Code => {
                self.error.borrow_mut().clear();
                self.busy.set(true);
                self.render();
                let code = ui.global::<JoinState>().get_code();
                self.actions.plan(&code, self.attempt.get());
            }
            Step::Account => {
                self.close();
                ui.global::<AccountsState>().set_panel_open(true);
            }
            Step::Prepare | Step::PrepareWithMods => {
                let Some(plan) = self.plan.borrow().clone() else {
                    return;
                };
                self.busy.set(true);
                self.render();
                let name = fill(self.text("joinInstanceName"), &[("version", &plan.mc)]);
                self.actions.prepare(&plan, &name, self.attempt.get());
            }
            Step::Mods => self.open_mods(),
            Step::Enter => self.enter(),
        }
    }

    /// Go on without what is missing.
    fn skip(&self) {
        if self.busy.get() {
            return;
        }
        match self.step() {
            Step::Account => {
                self.without_account.set(true);
                self.advance();
            }
            Step::Mods => self.enter(),
            _ => {}
        }
    }

    fn advance(&self) {
        if self.step() == Step::Enter {
            self.enter();
        } else {
            self.render();
        }
    }

    /// Closes the dialog and shows the content of the instance, where mods are added.
    fn open_mods(&self) {
        let instance = self.plan.borrow().as_ref().and_then(|p| p.instance.clone());
        self.close();
        if let Some(i) = instance {
            self.shell.open_instance(&i.id, Some(InstanceTab::Content));
        }
    }

    fn enter(&self) {
        let Some(plan) = self.plan.borrow().clone() else {
            return;
        };
        let Some(instance) = plan.instance else {
            return;
        };
        let named = [("instance", instance.name.as_str())];
        if self
            .shell
            .enter(&instance.id, &plan.address, plan.account.as_deref())
        {
            self.forget();
            // There the player sees how it is going and, if the game does not open, why.
            self.shell.open_instance(&instance.id, None);
            self.shell
                .toast(&fill(self.text("joinEntering"), &named), false);
        } else {
            // `enter` also says no to an instance that the list does not have.
            let key = match self.shell.instance_item(&instance.id) {
                Some(_) => "serverAlreadyRunning",
                None => "instanceNotFound",
            };
            *self.error.borrow_mut() = fill(self.text(key), &named);
            self.render();
        }
    }

    /// Result of [`JoinActions::plan`].
    pub fn planned(&self, attempt: u64, result: Result<JoinPlan, Failure>) {
        if attempt != self.attempt.get() {
            return;
        }
        self.busy.set(false);
        match result {
            Ok(plan) => *self.plan.borrow_mut() = Some(plan),
            Err(f) => *self.error.borrow_mut() = f.message,
        }
        self.advance();
    }

    /// Result of [`JoinActions::prepare`]: id and name of the new instance.
    pub fn prepared(&self, attempt: u64, result: Result<(String, String), Failure>) {
        if attempt != self.attempt.get() {
            return;
        }
        self.busy.set(false);
        match result {
            Ok((id, name)) => {
                if let Some(plan) = self.plan.borrow_mut().as_mut() {
                    plan.instance = Some(JoinInstance {
                        id,
                        name: name.clone(),
                    });
                }
                if self.step() == Step::Mods {
                    self.open_mods();
                    let text = fill(self.text("joinPrepared"), &[("instance", &name)]);
                    self.shell.toast(&text, false);
                    return;
                }
            }
            Err(f) => *self.error.borrow_mut() = f.message,
        }
        self.advance();
    }

    fn render(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<JoinState>();
        let plan = self.plan.borrow();
        let mods = plan.as_ref().map(|p| {
            let count = p.unnamed_mods.to_string();
            let args = [("mods", p.missing_mods.join(", ")), ("count", count)];
            let args = args.each_ref().map(|(k, v)| (*k, v.as_str()));
            match (p.missing_mods.is_empty(), p.unnamed_mods) {
                (_, 0) => args[0].1.to_owned(),
                (false, _) => fill(self.text("joinModsMore"), &args),
                (true, _) => fill(self.text("joinModsUnnamed"), &args),
            }
        });
        let version = plan.as_ref().map(|p| match p.loader {
            LoaderKind::Vanilla => format!("Minecraft {}", p.mc),
            l => format!("{} {}", loader_label(&self.shell.lang(), l.as_str()), p.mc),
        });
        let instance = plan
            .as_ref()
            .and_then(|p| p.instance.as_ref().map(|i| i.name.clone()));
        let args = [
            ("mods", mods.as_deref().unwrap_or_default()),
            ("version", version.as_deref().unwrap_or_default()),
            ("instance", instance.as_deref().unwrap_or_default()),
        ];
        let (note, action, skip) = match self.step() {
            Step::Code | Step::Enter => ("", "serverJoin", ""),
            // Without any account the game does not open at all.
            Step::Account if ui.get_account().present => {
                ("joinAccountBody", "joinAddAccount", "joinWithoutAccount")
            }
            Step::Account => ("joinAccountBody", "joinAddAccount", ""),
            Step::Prepare => ("joinPrepareBody", "joinPrepare", ""),
            Step::PrepareWithMods => ("joinPrepareModsBody", "joinPrepareMods", ""),
            Step::Mods => ("joinModsBody", "joinAddMods", "joinAnyway"),
        };
        let or_empty = |key: &str| match key {
            "" => String::new(),
            key => fill(self.text(key), &args),
        };
        st.set_open(self.open.get());
        st.set_busy(self.busy.get());
        st.set_error(self.error.borrow().as_str().into());
        st.set_note(or_empty(note).into());
        st.set_action(self.text(action).into());
        st.set_skip_label(or_empty(skip).into());
    }
}

/// [`JoinActions`] against the core.
pub struct CoreJoin(pub Backend);

impl JoinActions for CoreJoin {
    fn plan(&self, code: &str, attempt: u64) {
        let (core, code) = (self.0.core.clone(), code.to_owned());
        self.0.rt.spawn(async move {
            let r = core.join_plan(&code).await;
            if r.is_ok() {
                // The plan reads the disk: it may choose an instance that the CLI just created.
                crate::create_instance::reload_instances(&core).await;
            }
            post(move |j| j.planned(attempt, r.map_err(|e| Failure::new(&j.shell.lang(), &e))));
        });
    }

    fn prepare(&self, plan: &JoinPlan, name: &str, attempt: u64) {
        let (core, plan, name) = (self.0.core.clone(), plan.clone(), name.to_owned());
        self.0.rt.spawn(async move {
            let r = core.join_prepare(&plan, &name).await;
            if r.is_ok() {
                crate::create_instance::reload_instances(&core).await;
            }
            let r = r.map(|i| (i.id, i.name));
            post(move |j| j.prepared(attempt, r.map_err(|e| Failure::new(&j.shell.lang(), &e))));
        });
    }
}

impl JoinActions for crate::fixtures::Recorder {
    fn plan(&self, code: &str, _attempt: u64) {
        self.push(format!("join-plan {code}"));
    }
    fn prepare(&self, plan: &JoinPlan, name: &str, _attempt: u64) {
        self.push(format!(
            "join-prepare {} {} {name}",
            plan.mc,
            plan.loader.as_str()
        ));
    }
}
