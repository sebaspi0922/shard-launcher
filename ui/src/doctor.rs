//! Doctor (doctor/doctor_dialog.dart): informe de la última partida de una
//! instancia, con arreglos automáticos.
//!
//! `Doctor` corre en el hilo de la UI y rellena `DoctorState`; el trabajo con
//! el núcleo lo hace un `DoctorActions` (`CoreDoctor` en la app, un registro
//! en los tests), que entrega los resultados con [`post`].

mod texts;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lcore::doctor::FixAction;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::controller::Controller;
use crate::errors::Failure;
use crate::{DiagnosisItem, DoctorState, LoadState, MainWindow, PlanItem, i18n};

/// El núcleo devuelve una frase en español para el CLI. La UI usa la
/// acción que se aplicó tras volver a analizar, incluso si cambió el informe.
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

/// Un diagnóstico (`DiagnosisView`).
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
    pub fix: Option<FixAction>,
}

/// `DoctorReportView`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Report {
    pub diagnoses: Vec<Diagnosis>,
    pub crash_excerpt: Option<String>,
    pub crash_report_path: Option<String>,
    /// Hay un «Identificar y arreglar» que se puede deshacer.
    pub can_undo: bool,
}

/// Una acción de «Identificar y arreglar».
#[derive(Clone, Debug, PartialEq)]
pub struct PlanAction {
    pub title: String,
    pub description: String,
    /// No se puede aplicar: por qué.
    pub error: Option<String>,
    /// Ya aplicada: (bien, mensaje).
    pub result: Option<(bool, String)>,
}

/// `FixPlan` del núcleo, para la UI.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Plan {
    pub actions: Vec<PlanAction>,
    /// Se aplicó (hay backup para deshacer).
    pub applied: bool,
    /// La identificación no tuvo red.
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
    /// «Deshacer» en vuelo: se ve como «aplicando» (3) pero su petición no
    /// lleva `seq`, así que `analyze` no la reinicia.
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

    /// Hay una petición de «Identificar y arreglar» o de «Deshacer» en camino.
    fn busy(self) -> bool {
        matches!(self, Auto::Planning | Auto::Applying | Auto::Undoing)
    }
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

/// Lo que Doctor pide fuera de la UI.
pub trait DoctorActions {
    /// Analiza → [`Doctor::report`] con el mismo `seq`.
    fn diagnose(&self, instance_id: &str, seq: u64);
    /// Aplica el arreglo de un diagnóstico → [`Doctor::fixed`] con la misma
    /// instancia.
    fn apply_fix(&self, instance_id: &str, diagnosis_id: &str);
    /// Abre el crash report con la aplicación del sistema.
    fn open_path(&self, path: &str);
    /// «Identificar y arreglar»: plan (`apply = false`) o plan aplicado con
    /// backup → [`Doctor::planned`] con el mismo `seq`.
    fn auto_fix(&self, instance_id: &str, seq: u64, apply: bool);
    /// Deshace el último «Identificar y arreglar» → [`Doctor::undone`].
    fn undo(&self, instance_id: &str);
}

thread_local! {
    static DOCTOR: RefCell<Option<Rc<Doctor>>> = const { RefCell::new(None) };
}

/// Ejecuta `f` en el hilo de la UI con el controlador de Doctor.
pub fn post(f: impl FnOnce(&Doctor) + Send + 'static) {
    crate::slot::post_to(&DOCTOR, move |x| f(x));
}

/// `f` con el controlador, ya en el hilo de la UI.
pub fn with(f: impl FnOnce(&Doctor)) {
    crate::slot::with_slot(&DOCTOR, |x| f(x));
}

pub struct Doctor {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn DoctorActions>,
    instance: RefCell<Option<String>>,
    /// Último análisis pedido (los viejos no pisan).
    seq: Cell<u64>,
    report: RefCell<Option<Report>>,
    /// Arreglo en curso: (instancia, diagnóstico). Sobrevive a cerrar el
    /// diálogo: hay uno a la vez.
    applying: RefCell<Option<(String, String)>>,
    items: Rc<VecModel<DiagnosisItem>>,
    auto: Cell<Auto>,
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

    /// Abre Doctor para una instancia (`showDoctor`).
    pub fn open(&self, instance_id: &str) {
        let name = self
            .shell
            .model
            .borrow()
            .by_id(instance_id)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| instance_id.to_owned());
        *self.instance.borrow_mut() = Some(instance_id.to_owned());
        self.reset_auto();
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<DoctorState>();
            st.set_instance_name(name.into());
            st.set_open(true);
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
        // `seq` descarta la respuesta de «Identificar y arreglar» que venía en
        // camino: sin esto, la pantalla se quedaría esperándola (#148).
        if matches!(self.auto.get(), Auto::Planning | Auto::Applying) {
            self.reset_auto();
        }
        *self.report.borrow_mut() = None;
        self.refresh(None);
        self.actions.diagnose(&id, seq);
    }

    /// Resultado del análisis.
    pub fn report(&self, seq: u64, r: Result<Report, Failure>) {
        if seq != self.seq.get() {
            return;
        }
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

    /// Pide el plan (o aplicarlo). Comparte `seq` con el análisis: si se vuelve
    /// a analizar o se cambia de instancia, el resultado viejo no pisa.
    fn start_auto(&self, apply: bool) {
        if self.applying.borrow().is_some() || self.auto.get().busy() {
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
        self.refresh(None);
        self.actions.auto_fix(&id, seq, apply);
    }

    /// Resultado de «Identificar y arreglar».
    pub fn planned(&self, seq: u64, r: Result<Plan, Failure>) {
        if seq != self.seq.get() {
            return;
        }
        match r {
            Ok(plan) => {
                let applied = plan.applied;
                *self.plan.borrow_mut() = Some(plan);
                self.auto
                    .set(if applied { Auto::Done } else { Auto::Ready });
                if applied {
                    let lang = self.shell.lang();
                    self.shell
                        .toast(&i18n::text(&lang, "doctorAutoDone"), false);
                    // El informe cambia: se analiza otra vez sin perder el resumen.
                    if let Some(id) = self.instance.borrow().clone() {
                        let seq = self.seq.get() + 1;
                        self.seq.set(seq);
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

    fn start_undo(&self) {
        if self.applying.borrow().is_some() || self.auto.get().busy() {
            return;
        }
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        self.auto.set(Auto::Undoing);
        self.refresh(None);
        self.actions.undo(&id);
    }

    /// Resultado de «Deshacer».
    pub fn undone(&self, instance_id: &str, r: Result<(), Failure>) {
        if self.instance.borrow().as_deref() != Some(instance_id) {
            return;
        }
        let lang = self.shell.lang();
        match r {
            Ok(()) => self.shell.toast(&i18n::text(&lang, "doctorUndone"), false),
            Err(f) => self.shell.toast(&f.message, true),
        }
        self.reset_auto();
        self.analyze();
    }

    fn apply(&self, diagnosis_id: &str) {
        if self.applying.borrow().is_some() {
            return;
        }
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        *self.applying.borrow_mut() = Some((id.clone(), diagnosis_id.to_owned()));
        self.refresh(None);
        self.actions.apply_fix(&id, diagnosis_id);
    }

    /// Resultado del arreglo: aviso y nuevo análisis (memoria, JVM o loader
    /// cambian la instancia: la lista se recarga en `CoreDoctor`).
    pub fn fixed(&self, instance_id: &str, r: Result<String, Failure>) {
        *self.applying.borrow_mut() = None;
        // Solo se vuelve a analizar si el diálogo sigue en esa instancia.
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
        // Otra instancia abierta: sus botones vuelven a estar libres; su
        // informe (o su error) no se toca.
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<DoctorState>().set_applying(false);
        }
    }

    fn refresh(&self, error: Option<Failure>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<DoctorState>();
        let report = self.report.borrow();
        let applying = self.applying.borrow().clone();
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
        st.set_applying(applying.is_some() || self.auto.get().busy());
        st.set_can_undo(r.can_undo);
        st.set_auto_stage(self.auto.get().stage());
        let plan = self.plan.borrow();
        let empty_plan = Plan::default();
        let p = plan.as_ref().unwrap_or(&empty_plan);
        st.set_plan_offline(p.offline);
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
        let items: Vec<DiagnosisItem> = r
            .diagnoses
            .iter()
            .map(|d| DiagnosisItem {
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
                culprit: d.culprit.clone().unwrap_or_default().into(),
                fix: d
                    .fix
                    .as_ref()
                    .map(|f| fix_text(&lang, f, false))
                    .unwrap_or_default()
                    .into(),
                applying: applying.as_ref().is_some_and(|(i, a)| {
                    self.instance.borrow().as_deref() == Some(i.as_str()) && *a == d.id
                }),
            })
            .collect();
        crate::controller::sync(&self.items, items);
    }
}

/// Doctor contra el núcleo.
pub struct CoreDoctor {
    pub backend: crate::backend::Backend,
    pub lang: String,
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
            .map_err(|e| Failure::new(&lang, &e));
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
            // Como el bridge: se vuelve a analizar y se aplica el arreglo de
            // ese diagnóstico si sigue ahí.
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
                b.core.apply_fix(&id, fix).await.map(|_| fix.clone())
            }
            .await
            .map_err(|e| Failure::new(&lang, &e));
            if r.is_ok() {
                b.load();
            }
            post(move |d| d.fixed(&id, r.map(|fix| fix_text(&d.shell.lang(), &fix, true))));
        });
    }

    fn auto_fix(&self, instance_id: &str, seq: u64, apply: bool) {
        let b = self.backend.clone();
        let (lang, id) = (self.lang.clone(), instance_id.to_owned());
        self.backend.rt.spawn(async move {
            let r = b
                .core
                .identify_and_fix(&id, !apply)
                .await
                .map_err(|e| Failure::new(&lang, &e));
            if apply && r.is_ok() {
                b.load();
            }
            post(move |d| d.planned(seq, r.map(|p| Plan::localized(&p, &d.shell.lang()))));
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
                .map_err(|e| Failure::new(&lang, &e));
            if r.is_ok() {
                b.load();
            }
            post(move |d| d.undone(&id, r));
        });
    }

    fn open_path(&self, path: &str) {
        if let Err(e) = open::that_detached(path) {
            tracing::warn!(path, error = %e, "no se pudo abrir el crash report");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
