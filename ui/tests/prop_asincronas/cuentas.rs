//! Alta offline y login de Microsoft: respuestas de intentos viejos y
//! caducidad del código.

use proptest::prelude::*;
use shard_ui::AccountsState;
use shard_ui::accounts::{DeviceCode, Login};
use slint::ComponentHandle;

use crate::comun::{self, App, Req};

// --- Alta offline: un envío viejo no toca el diálogo nuevo -----------------

#[derive(Debug, Clone)]
enum OfflineOp {
    /// Abre el diálogo (limpio).
    Open,
    /// Pulsa «Añadir» con un nombre válido.
    Submit,
    /// Cierra el diálogo con el envío en vuelo.
    Close,
    /// Contesta el envío `i` (módulo los pendientes); `true` = alta correcta.
    Deliver(u8, bool),
}

fn offline_op() -> impl Strategy<Value = OfflineOp> {
    prop_oneof![
        3 => Just(OfflineOp::Open),
        4 => Just(OfflineOp::Submit),
        2 => Just(OfflineOp::Close),
        6 => (any::<u8>(), any::<bool>()).prop_map(|(i, ok)| OfflineOp::Deliver(i, ok)),
    ]
}

/// Para toda mezcla de aperturas, envíos, cierres y respuestas (en cualquier
/// orden), el diálogo solo reacciona a la respuesta del último envío y solo
/// si sigue abierto; la lista de cuentas se relee siempre que se guardó una.
pub fn alta_offline_viejas() {
    comun::run(48, prop::collection::vec(offline_op(), 1..30), |ops| {
        let a = comun::app(&["a1"]);
        a.rec.take();
        let st = a.ui.global::<AccountsState>();
        // Modelo: lo que debería verse y qué envío es el vigente.
        let (mut open, mut busy, mut error, mut current) = (false, false, false, None::<u64>);
        let mut pending: Vec<u64> = Vec::new();
        for op in ops {
            match op {
                OfflineOp::Open => {
                    st.invoke_add_offline();
                    (open, busy, error, current) = (true, false, false, None);
                }
                OfflineOp::Submit if open && !busy => {
                    st.invoke_offline_submit("Pruebas_01".into());
                    let asked = a.rec.take();
                    let [Req::AddOffline { attempt }] = asked[..] else {
                        return Err(TestCaseError::fail(format!(
                            "se esperaba un alta, no {asked:?}"
                        )));
                    };
                    pending.push(attempt);
                    (busy, current) = (true, Some(attempt));
                }
                OfflineOp::Submit => {}
                OfflineOp::Close => {
                    st.set_offline_open(false);
                    open = false;
                }
                OfflineOp::Deliver(i, ok) => {
                    if pending.is_empty() {
                        continue;
                    }
                    let attempt = pending.remove(i as usize % pending.len());
                    let result = if ok {
                        Ok("Pruebas_01".to_owned())
                    } else {
                        Err(comun::failure("io"))
                    };
                    a.acc.offline_added(attempt, result);
                    if current == Some(attempt) && open {
                        busy = false;
                        if ok {
                            open = false;
                        } else {
                            error = true;
                        }
                    }
                    let asked = a.rec.take();
                    prop_assert_eq!(
                        asked.contains(&Req::LoadAccounts),
                        ok,
                        "relectura de la lista tras {:?}",
                        op
                    );
                }
            }
            prop_assert_eq!(
                (
                    st.get_offline_open(),
                    st.get_offline_busy(),
                    !st.get_offline_error().is_empty()
                ),
                (open, busy, error),
                "tras {:?}",
                op
            );
        }
        Ok(())
    });
}

// --- Login de Microsoft: caducar no aborta -----------------------------------

#[derive(Debug, Clone)]
enum LoginOp {
    Start,
    Retry,
    Cancel,
    /// Llega el código: intento (0 vigente, 1 anterior, 2 inexistente) y segundos de vida.
    Code(u8, u8),
    /// Pasan segundos.
    Tick(u8),
    Done(u8),
    /// Falla: intento y motivo (0 red, 1 cancelado, 2 caducado).
    Failed(u8, u8),
}

fn login_op() -> impl Strategy<Value = LoginOp> {
    prop_oneof![
        3 => Just(LoginOp::Start),
        1 => Just(LoginOp::Retry),
        1 => Just(LoginOp::Cancel),
        4 => (0..3u8, 1..4u8).prop_map(|(a, e)| LoginOp::Code(a, e)),
        5 => (1..5u8).prop_map(LoginOp::Tick),
        2 => (0..3u8).prop_map(LoginOp::Done),
        2 => (0..3u8, 0..3u8).prop_map(|(a, k)| LoginOp::Failed(a, k)),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shown {
    Closed,
    Requesting,
    Code { started: u64, life: u64 },
    Expired,
    Failed,
}

fn kind(l: &Login) -> &'static str {
    match l {
        Login::Closed => "Closed",
        Login::Requesting => "Requesting",
        Login::Code { .. } => "Code",
        Login::Expired => "Expired",
        Login::Failed(_) => "Failed",
    }
}

fn model_kind(s: &Shown) -> &'static str {
    match s {
        Shown::Closed => "Closed",
        Shown::Requesting => "Requesting",
        Shown::Code { .. } => "Code",
        Shown::Expired => "Expired",
        Shown::Failed => "Failed",
    }
}

/// Para toda mezcla de pasos del login, con el reloj adelantándose entre
/// medias: caducar el código solo cambia lo que se ve (nunca llama a
/// `cancel_login`: el núcleo puede estar terminando con Xbox), un login
/// terminado del intento vigente se acepta también caducado y deja la cuenta
/// guardada, y las respuestas de otros intentos no cambian nada.
pub fn login_caducar_no_aborta() {
    comun::run(32, prop::collection::vec(login_op(), 1..40), |ops| {
        let a: App = comun::app(&["a1"]);
        a.rec.take();
        let (mut attempt, mut now, mut shown) = (0u64, 0u64, Shown::Closed);
        let pick = |attempt: u64, sel: u8| match sel {
            0 => attempt,
            1 if attempt > 0 => attempt - 1,
            1 => 1000,
            _ => attempt + 7,
        };
        let st = a.ui.global::<AccountsState>();
        for op in ops {
            match op {
                LoginOp::Start => {
                    st.invoke_add_microsoft();
                    attempt += 1;
                    shown = Shown::Requesting;
                }
                LoginOp::Retry => {
                    st.invoke_login_retry();
                    attempt += 1;
                    shown = Shown::Requesting;
                }
                LoginOp::Cancel => {
                    st.invoke_login_cancel();
                    attempt += 1;
                    shown = Shown::Closed;
                }
                LoginOp::Code(sel, life) => {
                    let code = DeviceCode {
                        user_code: "K7QF-M2XP".into(),
                        verification_uri: "https://www.microsoft.com/link".into(),
                        expires_in: life as u64,
                    };
                    a.acc.login_code(pick(attempt, sel), code);
                    if pick(attempt, sel) == attempt {
                        shown = Shown::Code {
                            started: now,
                            life: life as u64,
                        };
                    }
                }
                LoginOp::Tick(secs) => {
                    now += secs as u64 * 1000;
                    a.clock.set(now);
                    // Solo corre el temporizador del código (el único activo).
                    if matches!(shown, Shown::Code { .. }) {
                        i_slint_backend_testing::testing_backend::mock_elapsed_time(
                            secs as u64 * 1000,
                        );
                    }
                    if let Shown::Code { started, life } = shown
                        && (now - started) / 1000 >= life
                    {
                        shown = Shown::Expired;
                    }
                }
                LoginOp::Done(sel) => {
                    a.acc.login_done(pick(attempt, sel), "NadiaK");
                    if pick(attempt, sel) == attempt {
                        shown = Shown::Closed;
                    }
                }
                LoginOp::Failed(sel, k) => {
                    let why = ["network", "cancelled", "auth_device_code_expired"][k as usize];
                    a.acc.login_failed(pick(attempt, sel), comun::failure(why));
                    if pick(attempt, sel) == attempt && why != "cancelled" {
                        shown = if why == "auth_device_code_expired" {
                            Shown::Expired
                        } else {
                            Shown::Failed
                        };
                    }
                }
            }
            let asked = a.rec.take();
            prop_assert_eq!(
                asked.iter().filter(|r| **r == Req::CancelLogin).count(),
                if matches!(op, LoginOp::Cancel) { 1 } else { 0 },
                "solo el usuario cancela el login; tras {:?} se pidió {:?}",
                op,
                asked
            );
            let shown_loads = asked.iter().filter(|r| **r == Req::LoadAccounts).count();
            prop_assert_eq!(
                shown_loads,
                if matches!(op, LoginOp::Done(s) if pick(attempt, s) == attempt) {
                    1
                } else {
                    0
                },
                "tras {:?}",
                op
            );
            let real = a.acc.login_state();
            prop_assert_eq!(
                kind(&real),
                model_kind(&shown),
                "tras {:?}; se pidió {:?}",
                op,
                asked
            );
        }
        prop_assert_eq!(a.rec.take().len(), 0);
        Ok(())
    });
}
