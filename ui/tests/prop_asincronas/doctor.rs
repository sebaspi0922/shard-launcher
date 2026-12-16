//! Doctor: informe y plan de «Identificar y arreglar» con respuestas que
//! llegan en cualquier orden y diálogos que se abren para otra instancia.

use std::cell::RefCell;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use shard_ui::doctor::{Diagnosis, Doctor, DoctorActions, Plan, PlanAction, Report};
use shard_ui::{DoctorState, LoadState};
use slint::{ComponentHandle, Model};

use crate::comun;

#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Diagnose {
        instance: String,
        seq: u64,
    },
    Auto {
        instance: String,
        seq: u64,
        apply: bool,
    },
}

#[derive(Clone, Default)]
struct Rec(Rc<RefCell<Vec<Ask>>>);

impl DoctorActions for Rec {
    fn diagnose(&self, instance_id: &str, seq: u64) {
        self.0.borrow_mut().push(Ask::Diagnose {
            instance: instance_id.into(),
            seq,
        });
    }
    fn apply_fix(&self, _: &str, _: &str) {}
    fn open_path(&self, _: &str) {}
    fn auto_fix(&self, instance_id: &str, seq: u64, apply: bool) {
        self.0.borrow_mut().push(Ask::Auto {
            instance: instance_id.into(),
            seq,
            apply,
        });
    }
    fn undo(&self, _: &str) {}
}

const INSTANCES: [&str; 2] = ["survival-amigos", "create-aeronautica"];

#[derive(Debug, Clone)]
enum Op {
    Open(u8),
    Rerun,
    /// «Identificar y arreglar» (`false`) o «Aplicar» del plan (`true`).
    Auto(bool),
    /// «Cancelar» el plan.
    Cancel,
    Close,
    /// Contesta una petición en vuelo (módulo las que hay); `true` = bien.
    Deliver(u8, bool),
    /// Contesta la última pedida (la que sí vale); `true` = bien.
    Latest(bool),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let actions = prop_oneof![
        3 => (0..2u8).prop_map(Op::Open),
        2 => Just(Op::Rerun),
        4 => any::<bool>().prop_map(Op::Auto),
        1 => Just(Op::Cancel),
        1 => Just(Op::Close),
    ];
    let ok = || prop_oneof![3 => Just(true), 1 => Just(false)];
    let answers = prop_oneof![
        3 => (any::<u8>(), ok()).prop_map(|(i, ok)| Op::Deliver(i, ok)),
        2 => ok().prop_map(Op::Latest),
    ];
    comun::rounds(actions, answers)
}

fn report(tag: &str) -> Report {
    Report {
        diagnoses: vec![Diagnosis {
            id: tag.into(),
            category: "unknown".into(),
            severity: "warning".into(),
            title: tag.into(),
            explanation: String::new(),
            confidence: 50,
            culprit: None,
            fix: None,
        }],
        ..Default::default()
    }
}

fn plan(tag: &str, applied: bool) -> Plan {
    Plan {
        actions: vec![PlanAction {
            title: tag.into(),
            description: String::new(),
            error: None,
            result: None,
        }],
        applied,
        offline: false,
    }
}

/// Para toda mezcla de aperturas (de una u otra instancia), análisis, planes y
/// respuestas en cualquier orden: solo la respuesta a la última petición
/// pedida cambia lo que se ve (también si es un error: el aviso y el
/// «Falló» solo salen con el vigente); nunca se muestra el informe de una
/// instancia con la otra abierta; y mientras se busca o se aplica hay una petición
/// vigente en camino (la pantalla no se queda esperando una respuesta que
/// ya se descartó).
pub fn respuestas_viejas() {
    comun::run(150, ops(), caso);
}

fn caso(ops: Vec<Op>) -> Result<(), TestCaseError> {
    let (ui, ctl) = comun::shell();
    let rec = Rec::default();
    let doctor = Doctor::new(&ui, ctl, Box::new(rec.clone()));
    ui.show().unwrap();
    let st = ui.global::<DoctorState>();

    let mut inst: Option<usize> = None;
    // Informe mostrado (id de su etiqueta) y plan (etiqueta, resumen aplicado).
    let (mut report_tag, mut plan_tag, mut stage) = (None::<String>, None::<String>, 0);
    // El último análisis vigente falló (y nada lo ha refrescado después).
    let mut failed = false;
    let mut asked: Vec<Ask> = Vec::new();
    let mut pending: Vec<usize> = Vec::new();
    let mut tags = 0u64;
    for op in ops {
        ui.set_toast_message("".into());
        let mut toast_expected = false;
        match op {
            Op::Open(k) => {
                doctor.open(INSTANCES[k as usize]);
                (inst, stage, plan_tag, report_tag, failed) =
                    (Some(k as usize), 0, None, None, false);
            }
            // Se ofrece con el informe a la vista y sin plan en marcha: con
            // «Identificar y arreglar» buscando o aplicando, volver a analizar
            // descarta el plan que viene en camino y la pantalla se queda en
            // «buscando» (fallo aparte, anotado en #148).
            Op::Rerun
                if inst.is_some()
                    && st.get_state() != LoadState::Loading
                    && !matches!(stage, 1 | 3) =>
            {
                st.invoke_rerun();
                (report_tag, failed) = (None, false);
            }
            Op::Auto(false)
                if inst.is_some()
                    && st.get_state() == LoadState::Ready
                    && st.get_diagnoses().row_count() > 0
                    && stage == 0 =>
            {
                st.invoke_auto_fix();
                (stage, failed) = (1, false);
            }
            Op::Auto(true) if inst.is_some() && stage == 2 => {
                st.invoke_auto_apply();
                (stage, failed) = (3, false);
            }
            Op::Cancel if stage == 2 => {
                st.invoke_auto_cancel();
                (stage, plan_tag, failed) = (0, None, false);
            }
            Op::Close => {
                st.set_open(false);
                st.invoke_closed();
                inst = None;
            }
            Op::Deliver(..) | Op::Latest(_) => {
                if pending.is_empty() {
                    continue;
                }
                let (at, ok) = match op {
                    Op::Deliver(i, ok) => (i as usize % pending.len(), ok),
                    Op::Latest(ok) => (pending.len() - 1, ok),
                    _ => unreachable!(),
                };
                let n = pending.remove(at);
                let latest = asked.len() - 1 == n;
                tags += 1;
                match asked[n].clone() {
                    Ask::Diagnose { instance, seq } => {
                        let tag = format!("{instance}#{tags}");
                        if ok {
                            doctor.report(seq, Ok(report(&tag)));
                        } else {
                            doctor.report(seq, Err(comun::failure("io")));
                        }
                        if latest {
                            failed = !ok;
                            if ok {
                                report_tag = Some(tag);
                            }
                        }
                    }
                    Ask::Auto {
                        instance,
                        seq,
                        apply,
                    } => {
                        let tag = format!("{instance}#{tags}");
                        if ok {
                            doctor.planned(seq, Ok(plan(&tag, apply)));
                        } else {
                            doctor.planned(seq, Err(comun::failure("io")));
                        }
                        if latest {
                            failed = false;
                            // Aviso: el error vigente y «hecho» al aplicar.
                            toast_expected = !ok || apply;
                            (plan_tag, stage) = if ok {
                                (Some(tag), if apply { 4 } else { 2 })
                            } else {
                                (None, 0)
                            };
                        }
                    }
                }
            }
            Op::Rerun | Op::Auto(_) | Op::Cancel => {}
        }
        // Lo pedido por la operación, y por un plan aplicado (nuevo análisis).
        let new: Vec<Ask> = rec.0.borrow_mut().drain(..).collect();
        for a in new {
            asked.push(a);
            pending.push(asked.len() - 1);
        }

        prop_assert_eq!(
            st.get_auto_stage(),
            stage,
            "fase de «Identificar y arreglar» tras {:?}",
            op
        );
        let ids: Vec<String> = st
            .get_diagnoses()
            .iter()
            .map(|d| d.id.to_string())
            .collect();
        prop_assert_eq!(
            &ids,
            &report_tag.iter().cloned().collect::<Vec<_>>(),
            "informe tras {:?}",
            op
        );
        let titles: Vec<String> = st.get_plan().iter().map(|p| p.title.to_string()).collect();
        prop_assert_eq!(
            &titles,
            &plan_tag.iter().cloned().collect::<Vec<_>>(),
            "plan tras {:?}",
            op
        );
        let want_state = if failed {
            LoadState::Failed
        } else if report_tag.is_some() {
            LoadState::Ready
        } else {
            LoadState::Loading
        };
        prop_assert_eq!(st.get_state(), want_state, "estado tras {:?}", op);
        prop_assert_eq!(
            !ui.get_toast_message().is_empty(),
            toast_expected,
            "aviso tras {:?}",
            op
        );
        if let (Some(i), Some(tag)) = (inst, &report_tag) {
            prop_assert!(
                tag.starts_with(INSTANCES[i]),
                "informe de otra instancia ({tag}) con {} abierta",
                INSTANCES[i]
            );
        }
        if matches!(stage, 1 | 3) {
            let last = asked.len() - 1;
            prop_assert!(
                pending.contains(&last),
                "«buscando»/«aplicando» sin petición vigente en camino tras {:?}",
                op
            );
        }
    }
    Ok(())
}
