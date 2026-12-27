//! Doctor (doctor/doctor_dialog.dart): report on an instance's last game, with automatic
//! fixes.
//!
//! `Doctor` runs on the UI thread and fills `DoctorState`; the work with the core is done
//! by a `DoctorActions` (`CoreDoctor` in the app, a recorder in the tests), which delivers
//! the results with [`post`].

mod texts;
mod versions;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lcore::doctor::FixAction;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::controller::Controller;
use crate::errors::Failure;
use crate::{DiagnosisItem, DoctorState, LoadState, MainWindow, PlanItem, i18n};

/// The core returns a sentence in Spanish for the CLI. The UI uses the action that was
/// applied after re-analyzing, even if the report changed.
fn fix_text(lang: &str, fix: &FixAction, done: bool) -> String {
    use FixAction::*;
    let (name, value) = match fix {
        DisableMod { file_name } => ("DisableMod", file_name.clone()),
        SetMemory { mb } => ("SetMemory", mb.to_string()),
        InstallJava { major } => ("InstallJava", major.to_string()),
        RemoveJvmArg { arg } => ("RemoveJvmArg", arg.clone()),
        ClearJvmArgs => ("ClearJvmArgs", String::new()),
        DeleteInstanceFile { relative_path } => ("DeleteInstanceFile", relative_path.clone()),
        ReinstallLoader => ("ReinstallLoader", String::new()),
        UpdateLoader { at_least } => ("UpdateLoader", at_least.clone()),
        ClearWorldLocks => ("ClearWorldLocks", String::new()),
        InstallDependency { mod_id } => ("InstallDependency", mod_id.clone()),
        SelectResourcePack { file } => ("SelectResourcePack", file.clone()),
        SetShaderPack { file } => ("SetShaderPack", file.clone()),
        UpdateMod { mod_id, file_name } => {
            ("UpdateMod", file_name.as_ref().unwrap_or(mod_id).clone())
        }
    };
    let suffix = if done { "Done" } else { "" };
    i18n::text(lang, &format!("fix{name}{suffix}")).replace("{value}", &value)
}

/// The `-Xmx` and `-Xms` that the instance starts with, its own or the default ones.
async fn memory_args(core: &lcore::Core, id: &str) -> Vec<String> {
    let args = match core.get_instance(id).await {
        Ok(i) => i.java.jvm_args,
        Err(_) => return Vec::new(),
    };
    let mut args = match args {
        Some(args) => args,
        None => core.settings().await.default_jvm_args,
    };
    args.retain(|a| a.starts_with("-Xm"));
    args
}

/// [`fix_text`] of an applied fix. The memory one says the arguments it took out (`removed`): the
/// player wrote them.
fn done_text(lang: &str, fix: &FixAction, removed: &[String]) -> String {
    let done = fix_text(lang, fix, true);
    if removed.is_empty() || !matches!(fix, FixAction::SetMemory { .. }) {
        return done;
    }
    let args = i18n::text(lang, "fixSetMemoryArgs").replace("{value}", &removed.join(" "));
    format!("{done} {args}")
}

/// The fix that was applied, to say what it did: Vanilla also starts with a newer Java, and then
/// the one that was asked for is not installed.
async fn applied(core: &lcore::Core, fix: &FixAction) -> FixAction {
    if let FixAction::InstallJava { major } = fix
        && let Ok(Some(java)) = core.find_java(*major).await
    {
        return FixAction::InstallJava { major: java.major };
    }
    fix.clone()
}

/// A diagnosis (`DiagnosisView`).
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnosis {
    pub id: String,
    pub category: String,
    /// `critical`, `warning` o `info`.
    pub severity: String,
    pub title: String,
    pub explanation: String,
    pub confidence: u8,
    pub culprit: Option<String>,
    /// Log line that proves it.
    pub evidence: Option<String>,
    pub fix: Option<FixAction>,
}

/// What proves the finding: the file or mod to blame, unless the row already names it, and its
/// log line, unless the excerpt already has it. Empty if both are on screen.
fn detail(d: &Diagnosis, fix: &str, excerpt: &str) -> String {
    let in_excerpt = |e: &str| excerpt.contains(e) || (!excerpt.is_empty() && e.contains(excerpt));
    let evidence = d
        .evidence
        .as_deref()
        .filter(|e| !e.is_empty() && !in_excerpt(e))
        .unwrap_or_default();
    let row = [evidence, &d.title, &d.explanation, fix].map(str::to_lowercase);
    let culprit = d.culprit.as_deref().unwrap_or_default();
    if row.iter().any(|t| t.contains(&culprit.to_lowercase())) {
        evidence.to_owned()
    } else if evidence.is_empty() {
        culprit.to_owned()
    } else {
        format!("{culprit} · {evidence}")
    }
}

/// `DoctorReportView`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Report {
    pub diagnoses: Vec<Diagnosis>,
    pub crash_excerpt: Option<String>,
    pub crash_report_path: Option<String>,
    /// There is an «Identificar y arreglar» ("Identify and fix") that can be undone.
    pub can_undo: bool,
}

/// An action of «Identificar y arreglar» ("Identify and fix").
#[derive(Clone, Debug, PartialEq)]
pub struct PlanAction {
    pub title: String,
    pub description: String,
    /// It cannot be applied: why.
    pub error: Option<String>,
    /// Already applied: (ok, message).
    pub result: Option<(bool, String)>,
}

/// The core's `FixPlan`, for the UI.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Plan {
    pub actions: Vec<PlanAction>,
    /// It was applied (there is a backup to undo it).
    pub applied: bool,
    /// The identification had no network.
    pub offline: bool,
}

impl Plan {
    pub fn localized(p: &lcore::doctor::FixPlan, lang: &str) -> Self {
        let error = |(kind, cause)| i18n::text(lang, crate::errors::key(kind, cause));
        Self {
            actions: p
                .actions
                .iter()
                .map(|a| PlanAction {
                    title: p
                        .report
                        .diagnoses
                        .iter()
                        .find(|d| d.id == a.diagnosis_id)
                        .map(|d| texts::diagnosis(lang, d).0)
                        .unwrap_or_else(|| a.title.clone()),
                    description: texts::description(lang, a),
                    error: a.error_code.map(error),
                    result: p
                        .results
                        .iter()
                        .find(|r| r.diagnosis_id == a.diagnosis_id)
                        .map(|r| {
                            (
                                r.ok,
                                r.error_code
                                    .map(error)
                                    .unwrap_or_else(|| fix_text(lang, &a.fix, true)),
                            )
                        }),
                })
                .collect(),
            applied: p.backup.is_some(),
            offline: p.offline,
        }
    }
}

/// Fase de «Identificar y arreglar» (`DoctorState.auto-stage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Auto {
    Idle = 0,
    Planning = 1,
    Ready = 2,
    Applying = 3,
    Done = 4,
    /// «Deshacer» ("Undo") in flight: it is seen as "applying" (3) but its request carries no
    /// `seq`, so `analyze` does not reset it.
    Undoing = 5,
}

impl Auto {
    /// Valor de `DoctorState.auto-stage`.
    fn stage(self) -> i32 {
        match self {
            Auto::Undoing => Auto::Applying as i32,
            a => a as i32,
        }
    }

    /// There is an «Identificar y arreglar» ("Identify and fix") or «Deshacer» ("Undo")
    /// request in flight.
    fn busy(self) -> bool {
        matches!(self, Auto::Planning | Auto::Applying | Auto::Undoing)
    }
}

/// What is changing an instance.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    /// The fix of this diagnosis.
    Fix(String),
    /// The plan, requested with this `seq`.
    Plan(u64),
    Undo,
}

fn category(c: lcore::doctor::Category) -> &'static str {
    use lcore::doctor::Category::*;
    match c {
        Java => "java",
        Memory => "memory",
        JvmArgs => "jvm_args",
        ModConflict => "mod_conflict",
        MissingDependency => "missing_dependency",
        CorruptedFile => "corrupted_file",
        GraphicsDriver => "graphics_driver",
        Loader => "loader",
        Account => "account",
        Network => "network",
        System => "system",
        WorldCorruption => "world_corruption",
        Unknown => "unknown",
    }
}

impl Report {
    pub fn localized(r: &lcore::doctor::DoctorReport, lang: &str) -> Self {
        Self {
            diagnoses: r
                .diagnoses
                .iter()
                .map(|d| {
                    let (title, explanation) = texts::diagnosis(lang, d);
                    Diagnosis {
                        id: d.id.clone(),
                        category: category(d.category).into(),
                        severity: d.severity.as_str().into(),
                        title,
                        explanation,
                        confidence: d.confidence,
                        culprit: d.culprit.clone(),
                        evidence: d.evidence.as_ref().map(|e| e.text.clone()),
                        fix: d.fix.clone(),
                    }
                })
                .collect(),
            crash_excerpt: r.crash_excerpt.clone(),
            crash_report_path: r
                .crash_report_path
                .as_ref()
                .map(|p| p.display().to_string()),
            can_undo: false,
        }
    }
}

/// What Doctor requests outside the UI.
pub trait DoctorActions {
    /// Analyzes → [`Doctor::report`] with the same `seq`.
    fn diagnose(&self, instance_id: &str, seq: u64);
    /// Applies the fix of a diagnosis → [`Doctor::fixed`] with the same instance.
    fn apply_fix(&self, instance_id: &str, diagnosis_id: &str);
    /// Opens the crash report with the system application.
    fn open_path(&self, path: &str);
    /// «Identificar y arreglar» ("Identify and fix"): plan (`apply = false`) or plan applied
    /// with a backup → [`Doctor::planned`] with the same `seq`.
    fn auto_fix(&self, instance_id: &str, seq: u64, apply: bool);
    /// Undoes the last «Identificar y arreglar» ("Identify and fix") → [`Doctor::undone`].
    fn undo(&self, instance_id: &str);
}

thread_local! {
    static DOCTOR: RefCell<Option<Rc<Doctor>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Doctor controller.
pub fn post(f: impl FnOnce(&Doctor) + Send + 'static) {
    crate::slot::post_to(&DOCTOR, move |x| f(x));
}

/// `f` with the controller, already on the UI thread.
pub fn with(f: impl FnOnce(&Doctor)) {
    crate::slot::with_slot(&DOCTOR, |x| f(x));
}

pub struct Doctor {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn DoctorActions>,
    instance: RefCell<Option<String>>,
    /// Last analysis requested (old ones do not overwrite).
    seq: Cell<u64>,
    report: RefCell<Option<Report>>,
    /// Change in progress and its instance. It survives closing the dialog: there is one at a
    /// time.
    applying: RefCell<Option<(String, Change)>>,
    items: Rc<VecModel<DiagnosisItem>>,
    auto: Cell<Auto>,
    /// The analysis that follows an applied plan is on its way: the findings on screen are the
    /// old ones, so nothing else starts from them.
    rechecking: Cell<bool>,
    plan: RefCell<Option<Plan>>,
    plan_items: Rc<VecModel<PlanItem>>,
}

impl Doctor {
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        actions: Box<dyn DoctorActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            instance: RefCell::default(),
            seq: Cell::new(0),
            report: RefCell::default(),
            applying: RefCell::default(),
            items: Rc::new(VecModel::default()),
            auto: Cell::new(Auto::Idle),
            rechecking: Cell::new(false),
            plan: RefCell::default(),
            plan_items: Rc::new(VecModel::default()),
        });
        DOCTOR.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<DoctorState>();
        st.set_diagnoses(ModelRc::from(me.items.clone()));
        st.set_plan(ModelRc::from(me.plan_items.clone()));
        let weak = Rc::downgrade(&me);
        st.on_auto_fix(move || {
            if let Some(d) = weak.upgrade() {
                d.start_auto(false);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_auto_apply(move || {
            if let Some(d) = weak.upgrade() {
                d.start_auto(true);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_auto_cancel(move || {
            if let Some(d) = weak.upgrade() {
                d.reset_auto();
                d.refresh(None);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_undo(move || {
            if let Some(d) = weak.upgrade() {
                d.start_undo();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_rerun(move || {
            if let Some(d) = weak.upgrade() {
                d.analyze();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_apply(move |id| {
            if let Some(d) = weak.upgrade() {
                d.apply(&id);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_open_report(move || {
            if let Some(d) = weak.upgrade()
                && let Some(p) = d
                    .report
                    .borrow()
                    .as_ref()
                    .and_then(|r| r.crash_report_path.clone())
            {
                d.actions.open_path(&p);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_closed(move || {
            if let Some(d) = weak.upgrade() {
                *d.instance.borrow_mut() = None;
            }
        });
        me
    }

    /// Opens Doctor for an instance (`showDoctor`).
    pub fn open(&self, instance_id: &str) {
        // Bedrock keeps its logs and packs elsewhere, and no signature is for them.
        let (name, bedrock) = self
            .shell
            .model
            .borrow()
            .by_id(instance_id)
            .map(|r| {
                (
                    r.name.clone(),
                    r.loader == lcore::instance::LoaderKind::Bedrock.as_str(),
                )
            })
            .unwrap_or_else(|| (instance_id.to_owned(), false));
        *self.instance.borrow_mut() = Some(instance_id.to_owned());
        self.reset_auto();
        if self.applying_here(|c| *c == Change::Undo) {
            self.auto.set(Auto::Undoing);
        }
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<DoctorState>();
            st.set_instance_name(name.into());
            st.set_unsupported(bedrock);
            st.set_open(true);
        }
        if bedrock {
            // A late answer of another instance must not land here.
            self.seq.set(self.seq.get() + 1);
            self.rechecking.set(false);
            *self.report.borrow_mut() = None;
            self.refresh(None);
            return;
        }
        self.analyze();
    }

    pub fn is_open(&self) -> bool {
        self.ui
            .upgrade()
            .is_some_and(|u| u.global::<DoctorState>().get_open())
    }

    fn analyze(&self) {
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        // `seq` discards the «Identificar y arreglar» ("Identify and fix") response that was in
        // flight: without this, the screen would stay waiting for it (#148). A plan not applied
        // was made from the findings that go away now. One being applied goes on: `applying` has
        // it.
        if matches!(
            self.auto.get(),
            Auto::Planning | Auto::Ready | Auto::Applying
        ) {
            self.reset_auto();
        }
        self.rechecking.set(false);
        *self.report.borrow_mut() = None;
        self.refresh(None);
        self.actions.diagnose(&id, seq);
    }

    /// Result of the analysis.
    pub fn report(&self, seq: u64, r: Result<Report, Failure>) {
        if seq != self.seq.get() {
            return;
        }
        self.rechecking.set(false);
        match r {
            Ok(rep) => {
                *self.report.borrow_mut() = Some(rep);
                self.refresh(None);
            }
            Err(f) => self.refresh(Some(f)),
        }
    }

    fn reset_auto(&self) {
        self.auto.set(Auto::Idle);
        *self.plan.borrow_mut() = None;
    }

    /// Requests the plan (or applying it). It shares `seq` with the analysis: if it is
    /// analyzed again or the instance changes, the old result does not overwrite.
    fn start_auto(&self, apply: bool) {
        // A new `seq` during `rechecking` would discard the analysis that is on its way.
        if self.applying.borrow().is_some() || self.auto.get().busy() || self.rechecking.get() {
            return;
        }
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        self.auto.set(if apply {
            Auto::Applying
        } else {
            Auto::Planning
        });
        if apply {
            *self.applying.borrow_mut() = Some((id.clone(), Change::Plan(seq)));
        }
        self.refresh(None);
        self.actions.auto_fix(&id, seq, apply);
    }

    /// Resultado de «Identificar y arreglar».
    pub fn planned(&self, seq: u64, r: Result<Plan, Failure>) {
        let applied_to = self
            .applying
            .borrow_mut()
            .take_if(|(_, c)| *c == Change::Plan(seq))
            .map(|(id, _)| id);
        if seq != self.seq.get() {
            // The dialog was opened or analyzed again meanwhile: the files changed all the same.
            if let Some(id) = applied_to {
                match &r {
                    Ok(plan) => self.tell_applied(plan, false),
                    Err(f) => self.shell.toast(&f.message, true),
                }
                self.changed(&id);
            }
            return;
        }
        match r {
            Ok(plan) => {
                let applied = plan.applied;
                if applied {
                    self.tell_applied(&plan, self.instance.borrow().is_some());
                }
                *self.plan.borrow_mut() = Some(plan);
                self.auto
                    .set(if applied { Auto::Done } else { Auto::Ready });
                if applied {
                    // The report changes: it is analyzed again without losing the summary.
                    if let Some(id) = self.instance.borrow().clone() {
                        let seq = self.seq.get() + 1;
                        self.seq.set(seq);
                        self.rechecking.set(true);
                        self.actions.diagnose(&id, seq);
                    }
                }
            }
            Err(f) => {
                self.shell.toast(&f.message, true);
                self.reset_auto();
            }
        }
        self.refresh(None);
    }

    /// Notice of an applied plan. If every fix failed, the list of the dialog says why, or the
    /// notice does if the list is not on screen.
    fn tell_applied(&self, plan: &Plan, listed: bool) {
        let mut results = plan.actions.iter().filter_map(|a| a.result.as_ref());
        if results.clone().any(|(ok, _)| *ok) {
            let lang = self.shell.lang();
            self.shell
                .toast(&i18n::text(&lang, "doctorAutoDone"), false);
        } else if !listed && let Some((_, why)) = results.next() {
            self.shell.toast(why, true);
        }
    }

    /// The change in progress is of the open instance and is `what`.
    fn applying_here(&self, what: impl Fn(&Change) -> bool) -> bool {
        self.applying
            .borrow()
            .as_ref()
            .is_some_and(|(id, c)| self.instance.borrow().as_ref() == Some(id) && what(c))
    }

    /// A change of `instance_id` ended: it is analyzed again if it is the open one. If not, the
    /// buttons are free again and the report (or its error) of the other is not touched.
    fn changed(&self, instance_id: &str) {
        if self.instance.borrow().as_deref() == Some(instance_id) {
            self.analyze();
        } else if let Some(ui) = self.ui.upgrade() {
            ui.global::<DoctorState>().set_applying(false);
        }
    }

    fn start_undo(&self) {
        if self.applying.borrow().is_some() || self.auto.get().busy() {
            return;
        }
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        self.auto.set(Auto::Undoing);
        *self.applying.borrow_mut() = Some((id.clone(), Change::Undo));
        self.refresh(None);
        self.actions.undo(&id);
    }

    /// Resultado de «Deshacer».
    pub fn undone(&self, instance_id: &str, r: Result<(), Failure>) {
        *self.applying.borrow_mut() = None;
        let lang = self.shell.lang();
        match r {
            Ok(()) => self.shell.toast(&i18n::text(&lang, "doctorUndone"), false),
            Err(f) => self.shell.toast(&f.message, true),
        }
        if self.instance.borrow().as_deref() == Some(instance_id) {
            self.reset_auto();
        }
        self.changed(instance_id);
    }

    fn apply(&self, diagnosis_id: &str) {
        if self.applying.borrow().is_some() {
            return;
        }
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        *self.applying.borrow_mut() = Some((id.clone(), Change::Fix(diagnosis_id.to_owned())));
        self.refresh(None);
        self.actions.apply_fix(&id, diagnosis_id);
    }

    /// Result of the fix: notice and new analysis (memory, JVM or loader change the instance:
    /// the list and its page are reloaded in `CoreDoctor`).
    pub fn fixed(&self, instance_id: &str, r: Result<String, Failure>) {
        *self.applying.borrow_mut() = None;
        // It is only analyzed again if the dialog is still on that instance.
        let current = self.instance.borrow().as_deref() == Some(instance_id);
        let lang = self.shell.lang();
        match r {
            Ok(msg) => {
                let text = if msg.is_empty() {
                    i18n::text(&lang, "doctorFixApplied")
                } else {
                    msg
                };
                self.shell.toast(&text, false);
                if current {
                    self.analyze();
                    return;
                }
            }
            Err(f) => {
                self.shell.toast(&f.message, true);
                if current {
                    self.refresh(None);
                    return;
                }
            }
        }
        // Another instance is open: its buttons are free again; its report (or its error) is not
        // touched.
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<DoctorState>().set_applying(false);
        }
    }

    fn refresh(&self, error: Option<Failure>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<DoctorState>();
        let report = self.report.borrow();
        let state = match (&*report, &error) {
            (_, Some(f)) => {
                st.set_error_message(f.message.as_str().into());
                st.set_error_detail(f.detail.as_str().into());
                LoadState::Failed
            }
            (Some(_), None) => LoadState::Ready,
            (None, None) => LoadState::Loading,
        };
        st.set_state(state);
        let empty = Report::default();
        let r = report.as_ref().unwrap_or(&empty);
        let count = |s: &str| r.diagnoses.iter().filter(|d| d.severity == s).count() as i32;
        st.set_critical(count("critical"));
        st.set_warnings(count("warning"));
        st.set_notes(count("info"));
        st.set_crash_excerpt(r.crash_excerpt.clone().unwrap_or_default().into());
        st.set_has_report(r.crash_report_path.is_some());
        st.set_applying(
            self.applying.borrow().is_some() || self.auto.get().busy() || self.rechecking.get(),
        );
        st.set_applying_plan(self.applying_here(|c| matches!(c, Change::Plan(_))));
        st.set_rechecking(self.rechecking.get());
        st.set_undoing(self.auto.get() == Auto::Undoing);
        st.set_can_fix(
            r.diagnoses
                .iter()
                .any(|d| d.fix.is_some() && d.severity != "info"),
        );
        st.set_can_undo(r.can_undo);
        st.set_auto_stage(self.auto.get().stage());
        let plan = self.plan.borrow();
        let empty_plan = Plan::default();
        let p = plan.as_ref().unwrap_or(&empty_plan);
        st.set_plan_offline(p.offline);
        st.set_play_again(
            p.actions
                .iter()
                .any(|a| matches!(a.result, Some((true, _)))),
        );
        st.set_plan_runnable(p.actions.iter().filter(|a| a.error.is_none()).count() as i32);
        let plan_items: Vec<PlanItem> = p
            .actions
            .iter()
            .map(|a| PlanItem {
                title: a.title.as_str().into(),
                description: a.description.as_str().into(),
                error: a.error.clone().unwrap_or_default().into(),
                done: a.result.is_some(),
                ok: a.result.as_ref().is_some_and(|(ok, _)| *ok),
                result: a
                    .result
                    .as_ref()
                    .map(|(_, m)| m.clone())
                    .unwrap_or_default()
                    .into(),
            })
            .collect();
        crate::controller::sync(&self.plan_items, plan_items);
        let lang = self.shell.lang();
        let excerpt = r.crash_excerpt.as_deref().unwrap_or_default();
        let item = |d: &Diagnosis| {
            let fix = d
                .fix
                .as_ref()
                .map(|f| fix_text(&lang, f, false))
                .unwrap_or_default();
            DiagnosisItem {
                id: d.id.as_str().into(),
                category: d.category.as_str().into(),
                severity: match d.severity.as_str() {
                    "critical" => 0,
                    "warning" => 1,
                    _ => 2,
                },
                title: d.title.as_str().into(),
                explanation: d.explanation.as_str().into(),
                confidence: d.confidence as i32,
                detail: detail(d, &fix, excerpt).into(),
                fix: fix.into(),
                applying: self.applying_here(|c| matches!(c, Change::Fix(f) if *f == d.id)),
            }
        };
        let items: Vec<DiagnosisItem> = r.diagnoses.iter().map(item).collect();
        crate::controller::sync(&self.items, items);
    }
}

/// Doctor against the core.
pub struct CoreDoctor {
    pub backend: crate::backend::Backend,
    pub lang: i18n::Lang,
}

/// A fix or an undo changed `id`: the list is read again and, if its page is open behind the
/// dialog, so are its settings, its content and its backups.
fn instance_changed(b: &crate::backend::Backend, id: &str) {
    b.load();
    let id = id.to_owned();
    crate::instance::post(move |d| {
        if d.id().as_deref() == Some(id.as_str()) {
            d.reload();
        }
        crate::inst_content::with(|c| c.changed_outside(&id));
        crate::bedrock_content::with(|c| c.changed_outside(&id));
        crate::backups::with(|b| b.changed_outside(&id));
    });
}

impl DoctorActions for CoreDoctor {
    fn diagnose(&self, instance_id: &str, seq: u64) {
        let (core, lang, id) = (
            self.backend.core.clone(),
            self.lang.clone(),
            instance_id.to_owned(),
        );
        self.backend.rt.spawn(async move {
            let r = async {
                let report = core.diagnose(&id).await?;
                let can_undo = core.doctor_undo_info(&id).await?.is_some();
                Ok::<_, lcore::Error>((report, can_undo))
            }
            .await
            .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |d| {
                let report = r.map(|(report, can_undo)| Report {
                    can_undo,
                    ..Report::localized(&report, &d.shell.lang())
                });
                d.report(seq, report);
            });
        });
    }

    fn apply_fix(&self, instance_id: &str, diagnosis_id: &str) {
        let b = self.backend.clone();
        let (lang, id, did) = (
            self.lang.clone(),
            instance_id.to_owned(),
            diagnosis_id.to_owned(),
        );
        self.backend.rt.spawn(async move {
            // Like the bridge: it is analyzed again and that diagnosis's fix is applied if it is
            // still there.
            let r = async {
                let report = b.core.diagnose(&id).await?;
                let d = report
                    .diagnoses
                    .iter()
                    .find(|d| d.id == did)
                    .ok_or_else(|| {
                        lcore::Error::InvalidInput(format!(
                            "diagnosis {did:?} is no longer in the report"
                        ))
                    })?;
                let fix = d.fix.as_ref().ok_or_else(|| {
                    lcore::Error::InvalidInput(format!("diagnosis {did:?} has no automatic fix"))
                })?;
                let mut removed = memory_args(&b.core, &id).await;
                b.core.apply_fix(&id, fix).await?;
                let kept = memory_args(&b.core, &id).await;
                removed.retain(|a| !kept.contains(a));
                Ok((applied(&b.core, fix).await, removed))
            }
            .await
            .map_err(|e| Failure::new(&lang.get(), &e));
            // Also after a failure: the backup, and what was done before it, stay.
            instance_changed(&b, &id);
            post(move |d| {
                let r = r.map(|(fix, removed)| done_text(&d.shell.lang(), &fix, &removed));
                d.fixed(&id, r);
            });
        });
    }

    fn auto_fix(&self, instance_id: &str, seq: u64, apply: bool) {
        let b = self.backend.clone();
        let (lang, id) = (self.lang.clone(), instance_id.to_owned());
        self.backend.rt.spawn(async move {
            let mut removed = memory_args(&b.core, &id).await;
            let r = b
                .core
                .identify_and_fix(&id, !apply)
                .await
                .map_err(|e| Failure::new(&lang.get(), &e));
            if apply {
                instance_changed(&b, &id);
            }
            let kept = memory_args(&b.core, &id).await;
            removed.retain(|a| !kept.contains(a));
            post(move |d| {
                let lang = d.shell.lang();
                let plan = r.map(|p| {
                    let mut plan = Plan::localized(&p, &lang);
                    // The list shows what each action does, and the result only of a failed one.
                    for (a, shown) in p.actions.iter().zip(&mut plan.actions) {
                        if !removed.is_empty() && matches!(a.fix, FixAction::SetMemory { .. }) {
                            shown.description = done_text(&lang, &a.fix, &removed);
                        }
                    }
                    plan
                });
                d.planned(seq, plan);
            });
        });
    }

    fn undo(&self, instance_id: &str) {
        let b = self.backend.clone();
        let (lang, id) = (self.lang.clone(), instance_id.to_owned());
        self.backend.rt.spawn(async move {
            let r = b
                .core
                .undo_doctor_fix(&id)
                .await
                .map(|_| ())
                .map_err(|e| Failure::new(&lang.get(), &e));
            // Also after a failure: the backup, and what was done before it, stay.
            instance_changed(&b, &id);
            post(move |d| d.undone(&id, r));
        });
    }

    fn open_path(&self, path: &str) {
        crate::instance::open_path(path.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vanilla also starts with a newer Java than the one that was asked for: the notice names it.
    #[cfg(unix)]
    #[test]
    fn the_notice_names_the_java_that_is_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let core = lcore::Core::open(lcore::Options {
                data_dir: Some(dir.path().to_path_buf()),
                offline: true,
                secrets: Some(std::sync::Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            })
            .await
            .unwrap();
            let bin = core.paths().java_dir().join("21/bin/java");
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            let script = "#!/bin/sh\necho '    java.version = 21.0.1' >&2\n";
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            for asked in [18, 21] {
                let fix = applied(&core, &FixAction::InstallJava { major: asked }).await;
                let text = done_text("es", &fix, &[]);
                assert_eq!(text, "Java 21 ya está disponible.");
            }
        });
    }

    #[test]
    fn detalle_sin_repetir_lo_que_ya_se_ve() {
        let d = |evidence: Option<&str>, culprit: Option<&str>| Diagnosis {
            id: "x".into(),
            category: "mod_conflict".into(),
            severity: "critical".into(),
            title: String::new(),
            explanation: "Falla otro.jar".into(),
            confidence: 90,
            culprit: culprit.map(Into::into),
            evidence: evidence.map(Into::into),
            fix: None,
        };
        let excerpt = "Description: boom\nMod a requires b";
        // A line that does not name the culprit goes after it: «java.lang.VerifyError: …» says
        // that a mod is broken, not which one.
        let both = d(Some("Error loading a"), Some("a.jar"));
        assert_eq!(detail(&both, "", excerpt), "a.jar · Error loading a");
        assert_eq!(detail(&both, "", ""), "a.jar · Error loading a");
        // The line, the title or the fix already names it, in any case.
        let named = d(Some("Error loading A.jar"), Some("a.jar"));
        assert_eq!(detail(&named, "", excerpt), "Error loading A.jar");
        assert_eq!(detail(&both, "Desactivar a.jar", ""), "Error loading a");
        let title = Diagnosis {
            title: "Falla a.jar".into(),
            ..both
        };
        assert_eq!(detail(&title, "", ""), "Error loading a");
        // The excerpt already says it, or the line holds the whole excerpt.
        let repeated = d(Some("Mod a requires b"), Some("a.jar"));
        assert_eq!(detail(&repeated, "", excerpt), "a.jar");
        assert_eq!(detail(&repeated, "", "a requires b"), "a.jar");
        // The culprit is in the fix or in the explanation.
        assert_eq!(detail(&repeated, "Desactivar a.jar", excerpt), "");
        assert_eq!(detail(&d(None, Some("otro.jar")), "", excerpt), "");
        assert_eq!(detail(&d(Some(""), None), "", excerpt), "");
        assert_eq!(detail(&d(None, None), "", ""), "");
    }

    #[test]
    fn categorias_con_los_nombres_del_bridge() {
        assert_eq!(
            category(lcore::doctor::Category::MissingDependency),
            "missing_dependency"
        );
        assert_eq!(
            category(lcore::doctor::Category::WorldCorruption),
            "world_corruption"
        );
    }
}
