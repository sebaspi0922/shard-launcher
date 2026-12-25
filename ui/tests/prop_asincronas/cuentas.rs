//! Offline sign-up and Microsoft login: responses of old attempts and code expiry.

use proptest::prelude::*;
use shard_ui::AccountsState;
use shard_ui::accounts::{DeviceCode, Login};
use slint::ComponentHandle;

use crate::comun::{self, App, Req};

// --- Offline sign-up: an old submit does not touch the new dialog ----------

#[derive(Debug, Clone)]
enum OfflineOp {
    /// Opens the dialog (clean).
    Open,
    /// Presses «Añadir» with a valid name.
    Submit,
    /// Closes the dialog with the submit in flight.
    Close,
    /// Answers submit `i` (modulo the pending ones); `true` = sign-up ok.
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

/// For any mix of openings, submits, closings and responses (in any order), the dialog only
/// reacts to the response of the last submit and only if it is still open; the account list
/// is always read again when one was saved.
pub fn alta_offline_viejas() {
    comun::run(48, prop::collection::vec(offline_op(), 1..30), |ops| {
        let a = comun::app(&["a1"]);
        a.rec.take();
        let st = a.ui.global::<AccountsState>();
        // Model: what should be seen and which submit is the current one.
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
    /// The code arrives: attempt (0 current, 1 previous, 2 nonexistent) and seconds of life.
    Code(u8, u8),
    /// Pasan segundos.
    Tick(u8),
    Done(u8),
    /// Fails: attempt and reason (0 network, 1 cancelled, 2 expired).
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

/// For any mix of login steps, with the clock advancing in between: the code expiring only
/// changes what is seen (it never calls `cancel_login`: the core may be finishing with
/// Xbox), a finished login of the current attempt is accepted even if expired and leaves
/// the account saved, and responses of other attempts change nothing. The current attempt
/// is the one the UI sends in `begin_login`; after cancelling there is none, so any
/// response (also the one for the last attempt) is old.
pub fn login_caducar_no_aborta() {
    comun::run(32, prop::collection::vec(login_op(), 1..40), |ops| {
        let a: App = comun::app(&["a1"]);
        a.rec.take();
        let (mut now, mut shown) = (0u64, Shown::Closed);
        // Last attempt the UI sent with `begin_login` (until the first sign-up there is none to
        // answer) and whether it is still current (it was not cancelled).
        let (mut last, mut live) = (None::<u64>, false);
        // Attempt that response `sel` answers: 0 the last known, 1 an earlier one, other
        // nonexistent. Only the first can be the current one.
        let pick = |last: u64, sel: u8| match sel {
            0 => last,
            1 if last > 0 => last - 1,
            1 => 1000,
            _ => last + 7,
        };
        let st = a.ui.global::<AccountsState>();
        for op in ops {
            let mut asked = Vec::new();
            match op {
                LoginOp::Start | LoginOp::Retry => {
                    if matches!(op, LoginOp::Start) {
                        st.invoke_add_microsoft();
                    } else {
                        st.invoke_login_retry();
                    }
                    asked = a.rec.take();
                    let begun: Vec<u64> = asked
                        .iter()
                        .filter_map(|r| match r {
                            Req::BeginLogin { attempt } => Some(*attempt),
                            _ => None,
                        })
                        .collect();
                    let [attempt] = begun[..] else {
                        return Err(TestCaseError::fail(format!(
                            "se esperaba un intento nuevo, no {asked:?}"
                        )));
                    };
                    prop_assert!(
                        last.is_none_or(|l| attempt != l),
                        "el intento nuevo repite el anterior"
                    );
                    (last, live) = (Some(attempt), true);
                    shown = Shown::Requesting;
                }
                LoginOp::Cancel => {
                    st.invoke_login_cancel();
                    live = false;
                    shown = Shown::Closed;
                }
                // With no known attempt there is nobody to answer.
                LoginOp::Code(..) | LoginOp::Done(_) | LoginOp::Failed(..) if last.is_none() => {
                    continue;
                }
                LoginOp::Code(sel, life) => {
                    let (sent, current) = (pick(last.unwrap(), sel), live && sel == 0);
                    let code = DeviceCode {
                        user_code: "K7QF-M2XP".into(),
                        verification_uri: "https://www.microsoft.com/link".into(),
                        expires_in: life as u64,
                    };
                    a.acc.login_code(sent, code);
                    if current {
                        shown = Shown::Code {
                            started: now,
                            life: life as u64,
                        };
                    }
                }
                LoginOp::Tick(secs) => {
                    now += secs as u64 * 1000;
                    a.clock.set(now);
                    // Only the code timer runs (the only active one).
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
                    a.acc.login_done(pick(last.unwrap(), sel), "a1", "NadiaK");
                    if live && sel == 0 {
                        shown = Shown::Closed;
                    }
                }
                LoginOp::Failed(sel, k) => {
                    let why = ["network", "cancelled", "auth_device_code_expired"][k as usize];
                    a.acc
                        .login_failed(pick(last.unwrap(), sel), comun::failure(why));
                    if live && sel == 0 && why != "cancelled" {
                        shown = if why == "auth_device_code_expired" {
                            Shown::Expired
                        } else {
                            Shown::Failed
                        };
                    }
                }
            }
            asked.extend(a.rec.take());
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
                if matches!(op, LoginOp::Done(0)) && live {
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
