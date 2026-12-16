//! Ajustes: lecturas y guardados que llegan fuera de orden no pisan lo que el
//! usuario acaba de editar.

use std::cell::RefCell;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use shard_ui::SettingsState;
use shard_ui::fixtures::{TOTAL_MB, sample_values};
use shard_ui::prefs::UiPrefs;
use shard_ui::settings::{SAVE_DEBOUNCE, Settings, SettingsActions, Values};
use slint::ComponentHandle;

use crate::comun;

#[derive(Debug, Clone)]
enum Ask {
    Load { req: u64 },
    Save { values: Values, seq: u64 },
}

#[derive(Clone, Default)]
struct Rec(Rc<RefCell<Vec<Ask>>>);

impl SettingsActions for Rec {
    fn load(&self, req: u64) {
        self.0.borrow_mut().push(Ask::Load { req });
    }
    fn save(&self, values: &Values, seq: u64) {
        self.0.borrow_mut().push(Ask::Save {
            values: values.clone(),
            seq,
        });
    }
    fn list_java(&self) {}
    fn install_java(&self, _: u32, _: u64) {}
    fn load_autostart(&self) {}
    fn set_autostart(&self, _: bool) {}
    fn save_prefs(&self, _: &UiPrefs) {}
    fn pick_background(&self) {}
    fn image_accent(&self, _: &std::path::Path) {}
    fn copy_text(&self, _: &str) -> bool {
        true
    }
    fn check_update(&self) {}
}

#[derive(Debug, Clone)]
enum Op {
    /// Entra en Ajustes (pide una lectura nueva).
    Open,
    /// Mueve el deslizador de memoria (se guarda tras una espera).
    Memory(u8),
    /// Invierte «varias partidas» (se guarda al momento).
    Toggle,
    /// Pasa el tiempo de la espera de guardado.
    Wait,
    /// Contesta una lectura (módulo las pendientes) con memoria y casilla dadas.
    Loaded(u8, u8, bool),
    /// Contesta un guardado (módulo los pendientes); `true` = bien.
    Saved(u8, bool),
    /// Contesta todos los guardados pendientes del más nuevo al más viejo (el
    /// acuse del último llega antes que los anteriores); `true` = bien.
    SavedNewestFirst(bool),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let actions = prop_oneof![
        3 => Just(Op::Open),
        1 => (0..8u8).prop_map(Op::Memory),
        5 => Just(Op::Toggle),
        1 => Just(Op::Wait),
    ];
    let answers = prop_oneof![
        5 => (any::<u8>(), 0..8u8, any::<bool>()).prop_map(|(i, m, b)| Op::Loaded(i, m, b)),
        1 => (any::<u8>(), any::<bool>()).prop_map(|(i, ok)| Op::Saved(i, ok)),
        4 => any::<bool>().prop_map(Op::SavedNewestFirst),
    ];
    comun::rounds(actions, answers)
}

fn values(memory: u8, multiple: bool) -> Values {
    Values {
        memory_mb: 1024 + 512 * memory as u32,
        multiple,
        ..sample_values(Some("es"))
    }
}

/// Para toda mezcla de entradas a Ajustes, ediciones y respuestas del núcleo
/// en cualquier orden:
/// - lo que se ve nunca vuelve a un valor anterior a una edición: una lectura
///   solo se acepta si es la última pedida, no hubo ediciones desde que se
///   pidió y no hay un guardado pendiente o en camino;
/// - el aviso de «no se pudo guardar» solo sale para el último guardado.
///
/// No cubre que los valores corregidos por el núcleo al guardar lleguen a la
/// pantalla: `saved` los ignora hoy (#236).
pub fn lecturas_y_guardados_viejos() {
    comun::run(100, ops(), caso);
}

fn caso(ops: Vec<Op>) -> Result<(), TestCaseError> {
    let (ui, ctl) = comun::shell();
    let rec = Rec::default();
    let settings = Settings::new(
        &ui,
        ctl,
        Box::new(rec.clone()),
        TOTAL_MB,
        "/tmp/shard",
        "0.0.0",
    );
    ui.show().unwrap();
    let st = ui.global::<SettingsState>();

    // Lo mostrado (memoria, casilla).
    let mut shown: Option<(u32, bool)>;
    let mut asked: Vec<Ask> = Vec::new();
    // Ediciones hechas; para cada lectura, las que había al pedirla.
    let mut edits = 0u64;
    let mut read_at: Vec<(u64, u64)> = Vec::new(); // (req, ediciones al pedirla)
    let mut latest_req = 0u64;
    let mut pending_loads: Vec<usize> = Vec::new();
    let mut pending_saves: Vec<usize> = Vec::new();
    let mut waiting_edit = false;
    let mut latest_save = 0u64;
    let mut latest_done = true;

    let drain = |asked: &mut Vec<Ask>,
                 read_at: &mut Vec<(u64, u64)>,
                 latest_req: &mut u64,
                 edits: u64,
                 pl: &mut Vec<usize>,
                 ps: &mut Vec<usize>,
                 latest_save: &mut u64,
                 latest_done: &mut bool| {
        for a in rec.0.borrow_mut().drain(..) {
            match &a {
                Ask::Load { req } => {
                    read_at.push((*req, edits));
                    *latest_req = *req;
                    pl.push(asked.len());
                }
                Ask::Save { seq, .. } => {
                    *latest_save = *seq;
                    *latest_done = false;
                    ps.push(asked.len());
                }
            }
            asked.push(a);
        }
    };

    // Ajustes ya abiertos y leídos una vez (sin eso no hay nada que editar).
    settings.open();
    drain(
        &mut asked,
        &mut read_at,
        &mut latest_req,
        edits,
        &mut pending_loads,
        &mut pending_saves,
        &mut latest_save,
        &mut latest_done,
    );
    pending_loads.clear();
    settings.loaded(latest_req, Ok(values(2, false)));
    shown = Some((values(2, false).memory_mb, false));

    for op in ops {
        ui.set_toast_message("".into());
        let mut toast_expected = false;
        match op {
            Op::Open => settings.open(),
            Op::Memory(m) => {
                if let Some((mem, _)) = shown.as_mut() {
                    let new = values(m, false).memory_mb;
                    if *mem != new {
                        *mem = new;
                        edits += 1;
                        waiting_edit = true;
                    }
                    st.invoke_memory_changed(new as i32);
                }
            }
            Op::Toggle => {
                if let Some((_, multi)) = shown.as_mut() {
                    *multi = !*multi;
                    edits += 1;
                    // Guarda al momento, con lo que hubiera de la memoria.
                    waiting_edit = false;
                    st.invoke_multiple_changed(*multi);
                }
            }
            Op::Wait => {
                if waiting_edit {
                    // La espera de guardado más un margen.
                    let wait = SAVE_DEBOUNCE + std::time::Duration::from_millis(100);
                    i_slint_backend_testing::testing_backend::mock_elapsed_time(
                        wait.as_millis() as u64
                    );
                    waiting_edit = false;
                }
            }
            Op::Loaded(i, m, b) => {
                if pending_loads.is_empty() {
                    continue;
                }
                let n = pending_loads.remove(i as usize % pending_loads.len());
                let Ask::Load { req } = asked[n] else {
                    unreachable!()
                };
                settings.loaded(req, Ok(values(m, b)));
                let at = read_at
                    .iter()
                    .find(|(r, _)| *r == req)
                    .map(|(_, e)| *e)
                    .unwrap();
                // El núcleo escribe en orden y el último guardado gana: con el
                // último hecho, lo anterior que quede en camino ya no cuenta.
                let in_flight = waiting_edit || !latest_done;
                if req == latest_req && (shown.is_none() || (at == edits && !in_flight)) {
                    shown = Some((values(m, b).memory_mb, b));
                }
            }
            Op::Saved(..) | Op::SavedNewestFirst(_) => {
                if pending_saves.is_empty() {
                    continue;
                }
                // Los guardados que se contestan ahora, por orden de entrega.
                let (order, ok) = match op {
                    Op::Saved(i, ok) => {
                        let n = pending_saves.remove(i as usize % pending_saves.len());
                        (vec![n], ok)
                    }
                    Op::SavedNewestFirst(ok) => {
                        let mut all = std::mem::take(&mut pending_saves);
                        all.reverse();
                        (all, ok)
                    }
                    _ => unreachable!(),
                };
                for n in order {
                    let Ask::Save { seq, ref values } = asked[n] else {
                        unreachable!()
                    };
                    let result = if ok {
                        Ok(values.clone())
                    } else {
                        Err(comun::failure("io"))
                    };
                    settings.saved(seq, result);
                    toast_expected |= !ok && seq == latest_save;
                    if seq == latest_save {
                        latest_done = true;
                    }
                }
            }
        }
        drain(
            &mut asked,
            &mut read_at,
            &mut latest_req,
            edits,
            &mut pending_loads,
            &mut pending_saves,
            &mut latest_save,
            &mut latest_done,
        );
        prop_assert_eq!(
            !ui.get_toast_message().is_empty(),
            toast_expected,
            "aviso de guardado fallido tras {:?}",
            op
        );
        if let Some((mem, multi)) = shown {
            prop_assert_eq!(
                (st.get_memory_mb() as u32, st.get_multiple_games()),
                (mem, multi),
                "valores mostrados tras {:?}",
                op
            );
        }
    }
    Ok(())
}
