//! «Actualizar a la nueva versión» (Upgrade): the instance goes to a new Minecraft with its modpack
//! and its mods. The dialog asks the core for a plan, shows it and applies that same plan, with a
//! backup first. It opens with [`DetailEvent::Upgrade`], from the button of the detail or from
//! «Cambiar versión» ("Change version").

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use lcore::content::{
    PackState, PackUpgrade, UpgradeAction, UpgradeItem, UpgradePlan, UpgradeReason,
};
use lcore::instance::GameVersion;
use lcore::notice::Notice;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::accounts::fill;
use crate::backend::Backend;
use crate::create_instance::{reload_instances, version_line};
use crate::errors::Failure;
use crate::inst_content::{plural, short_version};
use crate::instance::{Detail, DetailEvent, InstanceDetail};
use crate::{
    InstanceTab, MainWindow, UpgradeGroup, UpgradePhase, UpgradeRow, UpgradeState, core_notice,
    i18n,
};

/// What the dialog shows of an [`UpgradePlan`].
#[derive(Clone, Debug)]
pub struct Preview {
    pub from: GameVersion,
    pub to: GameVersion,
    pub pack: Option<PackUpgrade>,
    pub items: Vec<UpgradeItem>,
    /// How many files of the pack keep the changes of the person.
    pub kept: usize,
    pub warnings: Vec<Notice>,
    pub nothing: bool,
}

impl From<&UpgradePlan> for Preview {
    fn from(p: &UpgradePlan) -> Self {
        Self {
            from: p.from.clone(),
            to: p.to.clone(),
            pack: p.pack.clone(),
            items: p.items.clone(),
            kept: p.settings.kept.len(),
            warnings: p.warnings.to_vec(),
            nothing: p.is_empty(),
        }
    }
}

impl Preview {
    fn missing(&self) -> usize {
        let off = |i: &&UpgradeItem| i.action == UpgradeAction::TurnOff;
        self.items.iter().filter(off).count()
    }

    /// Its pack has no version for that Minecraft: it is better to wait.
    fn pack_is_late(&self) -> bool {
        (self.pack.as_ref()).is_some_and(|p| p.state == PackState::NotYet)
    }
}

pub trait UpgradeActions {
    /// The plan to go to `mc` (`None` = the newest one) → [`Upgrade::planned`], through
    /// [`Upgrade::answer`] with the same `attempt`.
    fn plan(&self, id: &str, mc: Option<&str>, attempt: u64);
    /// Applies the last plan → [`Upgrade::applied`], and meanwhile [`Upgrade::progress`].
    fn apply(&self, id: &str, backup_label: &str, attempt: u64);
    /// Stops what is under way. If it was [`UpgradeActions::apply`], → [`Upgrade::stopped`].
    fn stop(&self, id: &str, attempt: u64);
}

thread_local! {
    static UPGRADE: RefCell<Option<Rc<Upgrade>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the dialog's controller.
pub fn post(f: impl FnOnce(&Upgrade) + Send + 'static) {
    crate::slot::post_to(&UPGRADE, move |x| f(x));
}

/// `f` with the dialog's controller, already on the UI thread.
pub fn with(f: impl FnOnce(&Upgrade)) {
    crate::slot::with_slot(&UPGRADE, |x| f(x));
}

enum Phase {
    Planning,
    Failed(Failure),
    /// With the failure of the last time it was applied.
    Plan(Option<Failure>),
    Working,
    Stopping,
    Done,
}

/// (stage, done, total).
type Step = (String, u64, u64);

struct Session {
    id: String,
    name: String,
    mc: Option<String>,
    phase: Phase,
    preview: Option<Preview>,
    step: Option<Step>,
    /// Why there is another plan: the instance changed after the one that was shown.
    changed: Option<Failure>,
}

pub struct Upgrade {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn UpgradeActions>,
    session: RefCell<Option<Session>>,
    attempt: Cell<u64>,
}

impl Upgrade {
    pub fn new(
        ui: &MainWindow,
        detail: Rc<InstanceDetail>,
        actions: Box<dyn UpgradeActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            detail: detail.clone(),
            actions,
            session: RefCell::default(),
            attempt: Cell::new(0),
        });
        UPGRADE.with(|c| *c.borrow_mut() = Some(me.clone()));
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            if let (Some(c), DetailEvent::Upgrade(d, mc)) = (weak.upgrade(), e) {
                c.open(d, *mc);
            }
        });
        let st = ui.global::<UpgradeState>();
        on!(me, st, on_close, |c| c.close());
        on!(me, st, on_retry, |c| c.plan());
        on!(me, st, on_apply, |c| c.apply());
        on!(me, st, on_stop, |c| c.stop());
        on!(me, st, on_choose_other, |c| c.choose_other());
        on!(me, st, on_show_backups, |c| c.show_backups());
        me
    }

    fn lang(&self) -> String {
        self.detail.lang()
    }

    pub fn is_open(&self) -> bool {
        self.session.borrow().is_some()
    }

    /// Opens the dialog for an instance and asks for its plan. `mc`: `None` = the newest one.
    pub fn open(&self, d: &Detail, mc: Option<&str>) {
        *self.session.borrow_mut() = Some(Session {
            id: d.instance.id.clone(),
            name: d.instance.name.clone(),
            mc: mc.map(str::to_owned),
            phase: Phase::Planning,
            preview: None,
            step: None,
            changed: None,
        });
        self.plan();
    }

    fn plan(&self) {
        self.attempt.set(self.attempt.get() + 1);
        let asked = {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            s.phase = Phase::Planning;
            s.step = None;
            (s.id.clone(), s.mc.clone())
        };
        self.refresh();
        self.actions
            .plan(&asked.0, asked.1.as_deref(), self.attempt.get());
    }

    /// The Minecraft that the pack does have.
    fn choose_other(&self) {
        if let Some(s) = self.session.borrow_mut().as_mut()
            && let Some(p) = &s.preview
        {
            s.mc = other_mc(p);
        }
        self.plan();
    }

    /// While it changes the instance it has to be stopped first.
    pub fn close(&self) {
        let planning = match self.session.borrow().as_ref().map(|s| &s.phase) {
            None | Some(Phase::Working | Phase::Stopping) => return,
            Some(phase) => matches!(phase, Phase::Planning),
        };
        if planning {
            let id = self.session.borrow().as_ref().map(|s| s.id.clone());
            self.actions
                .stop(&id.unwrap_or_default(), self.attempt.get());
        }
        self.leave();
    }

    fn leave(&self) {
        self.attempt.set(self.attempt.get() + 1);
        *self.session.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<UpgradeState>().set_open(false);
        }
    }

    fn show_backups(&self) {
        let id = self.session.borrow().as_ref().map(|s| s.id.clone());
        self.close();
        if let Some(id) = id {
            self.detail.open(&id, Some(InstanceTab::Backups));
        }
    }

    fn apply(&self) {
        let asked = {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            let (Phase::Plan(_), Some(p)) = (&s.phase, &s.preview) else {
                return;
            };
            if p.nothing {
                return;
            }
            let label = backup_label(&self.lang(), &p.from);
            s.phase = Phase::Working;
            s.step = None;
            (s.id.clone(), label)
        };
        self.refresh();
        self.actions.apply(&asked.0, &asked.1, self.attempt.get());
    }

    fn stop(&self) {
        let id = {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            if !matches!(s.phase, Phase::Working) {
                return;
            }
            s.phase = Phase::Stopping;
            s.id.clone()
        };
        self.refresh();
        self.actions.stop(&id, self.attempt.get());
    }

    /// The attempt that the requests made now carry; it changes with each plan and on close.
    pub fn attempt(&self) -> u64 {
        self.attempt.get()
    }

    /// Runs the answer to a request made in `attempt` only if the dialog is still in that attempt.
    pub fn answer(&self, attempt: u64, f: impl FnOnce(&Self)) {
        if attempt == self.attempt.get() {
            f(self);
        }
    }

    /// Result of [`UpgradeActions::plan`].
    pub fn planned(&self, r: Result<Preview, Failure>) {
        if let Some(s) = self.session.borrow_mut().as_mut() {
            match r {
                Ok(p) => {
                    if let Some(ui) = self.ui.upgrade() {
                        let groups = model(groups(&self.lang(), &p));
                        ui.global::<UpgradeState>().set_groups(groups);
                    }
                    s.preview = Some(p);
                    s.phase = Phase::Plan(s.changed.take());
                }
                Err(f) => s.phase = Phase::Failed(f),
            }
        }
        self.refresh();
    }

    pub fn progress(&self, stage: &str, done: u64, total: u64) {
        if let Some(s) = self.session.borrow_mut().as_mut() {
            s.step = Some((stage.to_owned(), done, total));
        }
        self.refresh();
    }

    /// Result of [`UpgradeActions::apply`]. `changed`: the instance is no longer the one of the plan.
    pub fn applied(&self, r: Result<(), (Failure, bool)>) {
        let changed = matches!(&r, Err((_, true)));
        {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            if !matches!(s.phase, Phase::Working | Phase::Stopping) {
                return;
            }
            match r {
                Ok(()) => s.phase = Phase::Done,
                Err((f, true)) => s.changed = Some(f),
                Err((f, false)) => s.phase = Phase::Plan(Some(f)),
            }
        }
        if changed {
            self.plan();
            return;
        }
        self.finished();
    }

    /// After [`UpgradeActions::stop`]: `done` if it was too late and the instance is already the new
    /// one.
    pub fn stopped(&self, done: bool) {
        if done {
            self.applied(Ok(()));
            return;
        }
        if !matches!(
            self.session.borrow().as_ref().map(|s| &s.phase),
            Some(Phase::Stopping)
        ) {
            return;
        }
        self.leave();
        let msg = i18n::text(&self.lang(), "upgradeCancelled");
        self.detail.controller().toast(&msg, false);
    }

    fn finished(&self) {
        self.refresh();
        let id = match self.session.borrow().as_ref() {
            Some(s) if matches!(s.phase, Phase::Done) => s.id.clone(),
            _ => return,
        };
        self.detail.upgrade_checked(&id, "");
        if self.detail.id().as_deref() == Some(id.as_str()) {
            self.detail.reload();
        }
    }

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let guard = self.session.borrow();
        let Some(s) = guard.as_ref() else { return };
        let lang = self.lang();
        let t = |key: &str| i18n::text(&lang, key);
        let st = ui.global::<UpgradeState>();
        st.set_name(s.name.as_str().into());
        let failure = match &s.phase {
            Phase::Failed(f) => Some(f),
            Phase::Plan(f) => f.as_ref(),
            _ => None,
        };
        st.set_error(
            failure
                .map(|f| f.message.as_str())
                .unwrap_or_default()
                .into(),
        );
        st.set_error_detail(
            failure
                .map(|f| f.detail.as_str())
                .unwrap_or_default()
                .into(),
        );
        st.set_cancelling(matches!(s.phase, Phase::Stopping));
        let (status, progress) = status(&lang, &s.phase, s.step.as_ref());
        st.set_status(status.into());
        st.set_progress(progress);
        if let Some(p) = &s.preview {
            let missing = p.missing();
            let wait = p.pack_is_late();
            let done = matches!(s.phase, Phase::Done);
            st.set_from(line(&lang, &p.from).into());
            st.set_to(line(&lang, &p.to).into());
            let (verdict, advice) = if done {
                done_text(&lang, &s.name, p)
            } else {
                verdict(&lang, p)
            };
            st.set_verdict(verdict.into());
            st.set_advice(advice.into());
            let notes = if done {
                done_notes(&lang, p)
            } else {
                notes(&lang, p)
            };
            st.set_notes(model(notes.into_iter().map(SharedString::from).collect()));
            st.set_missing(missing > 0);
            st.set_wait(wait);
            st.set_nothing(p.nothing);
            st.set_other_mc(other_mc(p).unwrap_or_default().into());
            st.set_go_label(
                match missing {
                    0 if wait => t("upgradeGoOn"),
                    0 => t("upgradeApply"),
                    n => plural(&lang, "upgradeGoOnWithout", n),
                }
                .into(),
            );
        }
        st.set_phase(match s.phase {
            Phase::Planning => UpgradePhase::Planning,
            Phase::Failed(_) => UpgradePhase::Failed,
            Phase::Plan(_) => UpgradePhase::Plan,
            Phase::Working | Phase::Stopping => UpgradePhase::Working,
            Phase::Done => UpgradePhase::Done,
        });
        st.set_open(true);
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

/// «1.21.4 · Fabric».
fn line(lang: &str, game: &GameVersion) -> String {
    version_line(lang, &game.mc, game.loader.as_str())
}

fn backup_label(lang: &str, from: &GameVersion) -> String {
    fill(
        &i18n::text(lang, "changeVersionBackupLabel"),
        &line(lang, from),
    )
}

/// The newest Minecraft that a late pack does have, if going there is an upgrade.
fn other_mc(p: &Preview) -> Option<String> {
    let newest = p.pack.as_ref()?.newest_mc.clone()?;
    (p.pack_is_late() && newest != p.from.mc && newest != p.to.mc).then_some(newest)
}

fn status(lang: &str, phase: &Phase, step: Option<&Step>) -> (String, f32) {
    let t = |key: &str| i18n::text(lang, key);
    let ratio = |done: u64, total: u64| {
        if total == 0 {
            -1.0
        } else {
            (done as f64 / total as f64).min(1.0) as f32
        }
    };
    let count = |key: &str, done: u64, total: u64| {
        t(key)
            .replace("{done}", &done.to_string())
            .replace("{total}", &total.to_string())
    };
    match (phase, step) {
        (Phase::Stopping, _) => (t("upgradeStopping"), -1.0),
        (Phase::Planning, Some((stage, done, total))) if stage == "upgrade" => (
            count("upgradeChecking", *done, *total),
            ratio(*done, *total),
        ),
        (Phase::Planning, _) => (t("upgradePlanning"), -1.0),
        (_, Some((stage, done, total))) if stage == "upgrade" => (
            count("upgradeDownloading", *done, *total),
            ratio(*done, *total),
        ),
        (_, Some((stage, done, total))) if stage == "backup" => {
            (t("upgradeBackingUp"), ratio(*done, *total))
        }
        _ => (t("upgradeStarting"), -1.0),
    }
}

/// The answer and what to do about it.
fn verdict(lang: &str, p: &Preview) -> (String, String) {
    let t = |key: &str| i18n::text(lang, key);
    let missing = p.missing();
    if p.nothing {
        return (t("upgradeNothing"), String::new());
    }
    if let Some(pack) = p.pack.as_ref().filter(|_| p.pack_is_late()) {
        let said = t("upgradePackLate")
            .replace("{mc}", &p.to.mc)
            .replace("{pack}", &pack.name);
        let advice = match other_mc(p) {
            Some(mc) => fill(&t("upgradePackLateOther"), &mc),
            None => t("upgradePackLateAdvice"),
        };
        return (said, advice);
    }
    if missing > 0 {
        return (
            plural(lang, "upgradeMissing", missing),
            t("upgradeMissingAdvice"),
        );
    }
    (t("upgradeReady"), String::new())
}

fn notes(lang: &str, p: &Preview) -> Vec<String> {
    let t = |key: &str| i18n::text(lang, key);
    let mut out = Vec::new();
    match &p.pack {
        None => out.push(t("upgradeNoPack")),
        Some(pack) if pack.state == PackState::Unknown => {
            out.push(fill(&t("upgradePackUnknown"), &pack.name));
        }
        Some(pack) if pack.detected => out.push(fill(&t("upgradePackDetected"), &pack.name)),
        Some(_) => {}
    }
    if p.kept > 0 {
        out.push(plural(lang, "upgradeKept", p.kept));
    }
    out.extend(p.warnings.iter().map(|n| core_notice::text(lang, n)));
    if !p.nothing {
        out.push(t("upgradeBackupFirst"));
    }
    out
}

fn done_text(lang: &str, name: &str, p: &Preview) -> (String, String) {
    let said = i18n::text(lang, "upgradeDone")
        .replace("{version}", &line(lang, &p.to))
        .replace("{name}", name);
    let missing = p.missing();
    let off = if missing > 0 {
        plural(lang, "upgradeDoneOff", missing)
    } else {
        String::new()
    };
    (said, off)
}

fn done_notes(lang: &str, p: &Preview) -> Vec<String> {
    vec![fill(
        &i18n::text(lang, "upgradeGoBack"),
        &backup_label(lang, &p.from),
    )]
}

/// The pack's and the person's, each with those that are missing first.
fn groups(lang: &str, p: &Preview) -> Vec<UpgradeGroup> {
    let title = |pack: &PackUpgrade| match (&pack.from_version, &pack.to_version) {
        (Some(a), Some(b)) if a != b => {
            format!("{} {a} → {}", pack.name, short_version(Some(a), b))
        }
        _ => pack.name.clone(),
    };
    let yours = match &p.pack {
        Some(_) => i18n::text(lang, "upgradeYours"),
        None => String::new(),
    };
    let pack = p.pack.as_ref().map(title).unwrap_or_default();
    [(true, pack), (false, yours)]
        .into_iter()
        .filter_map(|(from_pack, title)| {
            let items: Vec<&UpgradeItem> = (p.items.iter())
                .filter(|i| i.from_pack == from_pack)
                .collect();
            (!items.is_empty()).then(|| group(lang, title, &items))
        })
        .collect()
}

fn group(lang: &str, title: String, items: &[&UpgradeItem]) -> UpgradeGroup {
    let row = |i: &&UpgradeItem| UpgradeRow {
        name: i.name.as_str().into(),
        note: note(lang, i).into(),
    };
    let (missing, rest): (Vec<_>, Vec<_>) =
        (items.iter().copied()).partition(|i| i.action == UpgradeAction::TurnOff);
    let counts = [
        (UpgradeAction::Update, "upgradeCountUpdate"),
        (UpgradeAction::Add, "upgradeCountAdd"),
        (UpgradeAction::Remove, "upgradeCountRemove"),
        (UpgradeAction::Keep, "upgradeCountKeep"),
    ];
    let summary: Vec<String> = (counts.iter())
        .filter_map(|(action, key)| {
            let n = rest.iter().filter(|i| i.action == *action).count();
            (n > 0).then(|| plural(lang, key, n))
        })
        .collect();
    UpgradeGroup {
        title: title.into(),
        missing: model(missing.iter().map(row).collect()),
        summary: summary.join(", ").into(),
        rest: model(rest.iter().map(row).collect()),
    }
}

/// What happens to a mod, or why.
fn note(lang: &str, i: &UpgradeItem) -> String {
    let t = |key: &str| i18n::text(lang, key);
    let why = i.reason.as_ref().map(|r| match r {
        UpgradeReason::NoVersion => t("upgradeNoVersion"),
        UpgradeReason::OnlyBeta => t("upgradeOnlyBeta"),
        UpgradeReason::OtherMinecraft { asks } => fill(&t("upgradeOtherMinecraft"), asks),
        UpgradeReason::UndeclaredMinecraft => t("upgradeUndeclared"),
        UpgradeReason::OtherLoader => t("upgradeOtherLoader"),
        UpgradeReason::LoaderTooOld => t("upgradeLoaderTooOld"),
        UpgradeReason::Needs { name } => fill(&t("upgradeNeeds"), name),
        UpgradeReason::Clash { name } => fill(&t("upgradeClash"), name),
        UpgradeReason::InPack { .. } => t("upgradeInPack"),
        UpgradeReason::NotInPack => t("upgradeNotInPack"),
        UpgradeReason::DependencyOf { name } => fill(&t("upgradeDependencyOf"), name),
    });
    match (i.action, why) {
        (UpgradeAction::Update, _) => match (&i.from_version, &i.to_version) {
            (Some(a), Some(b)) if a != b => {
                let short = short_version(Some(a), b);
                format!("{} → {short}", short_version(Some(b), a))
            }
            (_, Some(b)) => b.clone(),
            _ => t("upgradeUpdated"),
        },
        (_, Some(why)) => why,
        (UpgradeAction::Add, None) => t("upgradeAdded"),
        (UpgradeAction::Remove, None) => t("upgradeRemoved"),
        (UpgradeAction::Keep, None) if !i.enabled => t("upgradeStaysOff"),
        (UpgradeAction::Keep | UpgradeAction::TurnOff, None) => t("upgradeStays"),
    }
}

/// [`UpgradeActions`] against the core.
pub struct CoreUpgrade {
    backend: Backend,
    /// The one that is shown: it is applied as it is.
    plan: Arc<Mutex<Option<UpgradePlan>>>,
    task: RefCell<Option<tokio::task::AbortHandle>>,
}

impl CoreUpgrade {
    pub fn new(backend: Backend) -> Self {
        Self {
            backend,
            plan: Arc::default(),
            task: RefCell::default(),
        }
    }

    /// Forwards the progress of the instance until the returned task is aborted.
    fn watch(&self, id: &str, attempt: u64) -> tokio::task::AbortHandle {
        use lcore::events::Event;
        use tokio::sync::broadcast::error::RecvError;
        let mut rx = self.backend.core.subscribe();
        let id = id.to_owned();
        let forward = async move {
            loop {
                match rx.recv().await {
                    Ok(Event::Progress {
                        owner,
                        stage,
                        done,
                        total,
                        ..
                    }) if (stage == "upgrade" || stage == "backup")
                        && owner.as_deref() == Some(id.as_str()) =>
                    {
                        post(move |c| c.answer(attempt, |c| c.progress(&stage, done, total)));
                    }
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                }
            }
        };
        self.backend.rt.spawn(forward).abort_handle()
    }
}

/// Stops a task when the one that has it ends, also if that one is stopped.
struct StopWith(tokio::task::AbortHandle);

impl Drop for StopWith {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl UpgradeActions for CoreUpgrade {
    fn plan(&self, id: &str, mc: Option<&str>, attempt: u64) {
        let (core, plan) = (self.backend.core.clone(), self.plan.clone());
        let (id, mc) = (id.to_owned(), mc.map(str::to_owned));
        let watch = StopWith(self.watch(&id, attempt));
        *plan.lock().unwrap() = None;
        let task = self.backend.rt.spawn(async move {
            let _watch = watch;
            let r = core.plan_upgrade(&id, mc.as_deref()).await;
            let r = r.map(|p| {
                let preview = Preview::from(&p);
                *plan.lock().unwrap() = Some(p);
                preview
            });
            post(move |c| {
                c.answer(attempt, |c| {
                    c.planned(r.map_err(|e| Failure::new(&c.lang(), &e)))
                })
            });
        });
        *self.task.borrow_mut() = Some(task.abort_handle());
    }

    fn apply(&self, id: &str, backup_label: &str, attempt: u64) {
        let Some(plan) = self.plan.lock().unwrap().clone() else {
            return;
        };
        let (core, label) = (self.backend.core.clone(), backup_label.to_owned());
        let watch = StopWith(self.watch(id, attempt));
        let task = self.backend.rt.spawn(async move {
            let _watch = watch;
            // The button said how many are turned off.
            let r = core.apply_upgrade(&plan, true, Some(label)).await;
            if r.is_ok() {
                reload_instances(&core).await;
            }
            let r = r.map(|_| ());
            post(move |c| {
                c.answer(attempt, |c| {
                    c.applied(r.map_err(|e| {
                        let changed = matches!(e, lcore::Error::UpgradeChanged(_));
                        (Failure::new(&c.lang(), &e), changed)
                    }))
                })
            });
        });
        *self.task.borrow_mut() = Some(task.abort_handle());
    }

    fn stop(&self, _id: &str, attempt: u64) {
        if let Some(task) = self.task.borrow_mut().take() {
            task.abort();
        }
        let Some(plan) = self.plan.lock().unwrap().clone() else {
            return;
        };
        let core = self.backend.core.clone();
        self.backend.rt.spawn(async move {
            let done = core.upgrade_was_done(&plan).await.unwrap_or_else(|e| {
                tracing::warn!(error = %e, "could not tell how an upgrade ended");
                false
            });
            if done {
                reload_instances(&core).await;
            }
            post(move |c| c.answer(attempt, |c| c.stopped(done)));
        });
    }
}

impl UpgradeActions for crate::fixtures::Recorder {
    fn plan(&self, id: &str, mc: Option<&str>, attempt: u64) {
        let mc = mc.unwrap_or("-");
        self.push(format!("upgrade-plan {id} {mc} #{attempt}"));
    }
    fn apply(&self, id: &str, backup_label: &str, attempt: u64) {
        self.push(format!("upgrade {id}|{backup_label} #{attempt}"));
    }
    fn stop(&self, id: &str, attempt: u64) {
        self.push(format!("upgrade-stop {id} #{attempt}"));
    }
}
