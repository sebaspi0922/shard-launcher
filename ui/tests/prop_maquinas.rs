//! Properties of the UI's pure state machines that receive async responses: the «Jugar»
//! button (`Launches`) and the new-version notice (`Update`). The sequences mix user actions
//! and responses that arrive at any position, and check what is seen (phase, state, package
//! path), not how it is stored internally.

use lcore::events::{Event, LogStream, ProgressUnit};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::instances::Phase;
use shard_ui::launch::{Failure, Launches};
use shard_ui::notices::{Update, UpdateStatus, UpdateView};

/// Fixed seed and no persistence: deterministic CI.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

// --- «Jugar» button: the `launch` response does not overwrite a quick close ------

/// How a launch round ends.
#[derive(Debug, Clone)]
enum Ending {
    /// `Core::launch` fails.
    Fails,
    /// The game starts; then, optionally, it marks the window as ready and closes.
    Game {
        ready: Option<bool>,
        exit: Option<Exit>,
    },
}

#[derive(Debug, Clone)]
enum Exit {
    Code(i32),
    Crash,
}

/// A step of a round: core event, `launch` response or timer.
#[derive(Debug, Clone)]
enum Step {
    Event(Event),
    Launched(u64),
    Failed,
    TimerRunning,
    Dismiss,
    /// «Jugar» de la ronda cuya partida es la indicada.
    Begin(u64),
}

#[derive(Debug, Clone)]
struct Round {
    downloads: u8,
    ending: Ending,
    /// Position of the `launch` response among the game's events. If it goes past the end and
    /// the session closes, it falls in the next round, after its «Jugar» (reduced to the real
    /// length).
    reply_at: usize,
}

fn round() -> impl Strategy<Value = Round> {
    let exit = prop_oneof![
        Just(None),
        (-3..4i32).prop_map(|c| Some(Exit::Code(c))),
        Just(Some(Exit::Crash))
    ];
    let ending = prop_oneof![
        1 => Just(Ending::Fails),
        6 => (prop_oneof![Just(None), any::<bool>().prop_map(Some)], exit).prop_map(|(ready, exit)| Ending::Game { ready, exit }),
    ];
    (0..3u8, ending, 0..10usize).prop_map(|(downloads, ending, reply_at)| Round {
        downloads,
        ending,
        reply_at,
    })
}

/// Steps of round `n` of an instance. The game's events respect causal order (start before
/// close); the `launch` response falls at any point, also after the close. If it falls
/// beyond, it is returned separately, with its position in the next round (1 = right after
/// its «Jugar»).
fn steps(id: &str, n: u64, r: &Round) -> (Vec<Step>, Option<(usize, Step)>) {
    let game = n + 1;
    let mut out = vec![Step::Begin(game)];
    let mut late = None;
    for d in 0..r.downloads {
        let task = n * 10 + d as u64;
        out.push(Step::Event(Event::Progress {
            task_id: task,
            owner: None,
            stage: "assets".into(),
            done: 1,
            total: 4,
            unit: ProgressUnit::Files,
        }));
        out.push(Step::Event(Event::TaskFinished {
            task_id: task,
            ok: true,
            message: None,
        }));
    }
    match &r.ending {
        Ending::Fails => out.push(Step::Failed),
        Ending::Game { ready, exit } => {
            let mut game_steps = vec![Step::Event(Event::GameStarted {
                game_id: game,
                instance_id: id.into(),
                pid: None,
            })];
            match ready {
                Some(true) => game_steps.push(Step::Event(Event::GameLog {
                    game_id: game,
                    stream: LogStream::Stdout,
                    line: "Sound engine started".into(),
                })),
                Some(false) => game_steps.push(Step::TimerRunning),
                None => {}
            }
            match exit {
                Some(Exit::Code(c)) => game_steps.push(Step::Event(Event::GameExited {
                    game_id: game,
                    instance_id: id.into(),
                    code: Some(*c),
                    seconds_played: 1,
                })),
                Some(Exit::Crash) => game_steps.push(Step::Event(Event::GameCrashed {
                    game_id: game,
                    instance_id: id.into(),
                    crash_report: None,
                    signal: None,
                })),
                None => {}
            }
            if exit.is_some() && r.reply_at > game_steps.len() {
                late = Some((r.reply_at - game_steps.len(), Step::Launched(game)));
            } else {
                let at = r.reply_at.min(game_steps.len());
                game_steps.insert(at, Step::Launched(game));
            }
            out.extend(game_steps);
        }
    }
    // An error is discarded before trying again.
    out.push(Step::Dismiss);
    (out, late)
}

/// Does this round leave the game closed (or unopened)?
fn ends_closed(r: &Round) -> bool {
    matches!(r.ending, Ending::Fails | Ending::Game { exit: Some(_), .. })
}

proptest! {
    #![proptest_config(config(256))]

    /// For any mix of rounds of two instances, with the `launch` response at any position
    /// relative to the game's events: after a session closes the instance is free (idle or with
    /// an error) until the next «Jugar», it never goes back from «En juego» to «Iniciando», and
    /// the late response of an already closed session does not overwrite the next «Jugar».
    #[test]
    fn la_respuesta_de_launch_no_pisa_un_cierre_rapido(
        a in prop::collection::vec(round(), 1..4),
        b in prop::collection::vec(round(), 1..4),
        choices in prop::collection::vec(any::<bool>(), 0..64),
    ) {
        // Rounds of each instance, in order; only the last one can stay open.
        let mut streams: Vec<(String, Vec<Step>)> = Vec::new();
        for (id, rounds) in [("a", &a), ("b", &b)] {
            let mut flat = Vec::new();
            let mut late: Option<(usize, Step)> = None;
            for (n, r) in rounds.iter().enumerate() {
                let is_last = n + 1 == rounds.len();
                if !is_last && !ends_closed(r) {
                    continue;
                }
                // Session ids are not repeated across instances.
                let k = n as u64 + if id == "a" { 0 } else { 100 };
                let (mut s, next) = steps(id, k, r);
                // The late response of the previous round, after this «Jugar».
                if let Some((at, step)) = late.take() {
                    s.insert(at.min(s.len()), step);
                }
                late = next;
                flat.extend(s);
            }
            // With no next round, the response arrives at the end.
            flat.extend(late.map(|(_, s)| s));
            streams.push((id.to_owned(), flat));
        }

        let mut l = Launches::default();
        let mut cursors = [0usize, 0usize];
        // Per instance: the current session has already closed (it cannot be opened again).
        let mut closed = [false, false];
        let mut prev = [Phase::Idle, Phase::Idle];
        // Session of the current round of each instance.
        let mut game = [0u64, 0u64];
        let mut pick = choices.iter().copied();
        loop {
            let remaining: Vec<usize> = (0..2).filter(|i| cursors[*i] < streams[*i].1.len()).collect();
            let Some(&first) = remaining.first() else { break };
            let i = if remaining.len() == 2 && pick.next().unwrap_or(false) { remaining[1] } else { first };
            let (id, flat) = &streams[i];
            let step = flat[cursors[i]].clone();
            cursors[i] += 1;
            let before = l.state(id);
            match step.clone() {
                Step::Begin(g) => {
                    prop_assert!(l.begin(id), "{id}: «Jugar» debería poder pulsarse; fase {:?}", l.phase(id));
                    closed[i] = false;
                    game[i] = g;
                }
                Step::Event(e) => {
                    if matches!(e, Event::GameExited { .. } | Event::GameCrashed { .. }) {
                        closed[i] = true;
                    }
                    l.on_event(&e);
                }
                Step::Launched(g) => {
                    let timers = l.launched(id, g);
                    if g != game[i] {
                        // Response of an already closed session: it changes nothing.
                        prop_assert_eq!(&l.state(id), &before, "{}: la respuesta tardía de la partida {} pisó la ronda {}", id, g, game[i]);
                        prop_assert!(timers.is_empty());
                    }
                }
                Step::Failed => {
                    l.failed(id, Failure::Launch { kind: "io".into(), cause: None, message: "x".into() });
                    closed[i] = true;
                }
                Step::TimerRunning => {
                    l.running(id);
                }
                Step::Dismiss => l.dismiss(id),
            }
            let phase = l.phase(id);
            if matches!(phase, Phase::Starting | Phase::Running) {
                prop_assert_eq!(l.state(id).game_id, Some(game[i]), "{}: muestra otra partida que la de la ronda", id);
            }
            if closed[i] {
                prop_assert!(
                    matches!(phase, Phase::Idle | Phase::Error),
                    "{id}: la partida ya cerró y la fase es {phase:?} tras {step:?}"
                );
                prop_assert!(!l.state(id).busy(), "{id}: sigue ocupada tras cerrar");
            }
            if prev[i] == Phase::Running {
                prop_assert!(
                    matches!(phase, Phase::Running | Phase::Idle | Phase::Error),
                    "{id}: retrocedió de En juego a {phase:?} tras {step:?}"
                );
            }
            prev[i] = phase;
        }
    }
}

// --- Version notice: no check overwrites the installation ----------------

#[derive(Debug, Clone)]
enum Op {
    /// `checked`: new version (0 = none, 1..=3) and whether the user requested it.
    Check(u8, bool),
    CheckFailed(bool),
    /// Consulta manual en marcha.
    Checking,
    BeginInstall,
    InstallDone(bool),
    Dismiss,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (0..4u8, any::<bool>()).prop_map(|(v, m)| Op::Check(v, m)),
        2 => any::<bool>().prop_map(Op::CheckFailed),
        1 => Just(Op::Checking),
        2 => Just(Op::BeginInstall),
        2 => any::<bool>().prop_map(Op::InstallDone),
        1 => Just(Op::Dismiss),
    ]
}

fn view(v: u8) -> UpdateView {
    UpdateView {
        version: format!("0.{v}"),
        current: "0.0".into(),
        notes: None,
        notes_url: None,
        can_install: v != 3,
        download_url: format!("https://example.test/{v}"),
        install_command: None,
    }
}

fn failure(message: &str) -> shard_ui::errors::Failure {
    shard_ui::errors::Failure {
        kind: "network".into(),
        cause: None,
        message: message.into(),
        detail: "detalle".into(),
    }
}

/// What `Controller::update_installed` does when the installation finishes.
fn install_done(u: &mut Update, ok: bool) {
    if ok {
        u.status = UpdateStatus::Ready;
        u.path = Some("/tmp/Shard.AppImage".into());
    } else {
        u.status = UpdateStatus::Failed;
        u.error = Some(failure("falló"));
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// While installing or when the package is ready, no check (automatic or manual, result or
    /// failure) changes what is seen, and `checked` reports that it discarded it (#219: the
    /// manifest is not signed and an old one would offer a version lower than the one already
    /// installed).
    #[test]
    fn ninguna_consulta_pisa_la_instalacion(ops in prop::collection::vec(op(), 1..40)) {
        let mut u = Update::default();
        for o in ops {
            let before = u.clone();
            let busy = matches!(before.status, UpdateStatus::Installing | UpdateStatus::Ready);
            match &o {
                Op::Check(v, manual) => {
                    let accepted = u.checked((*v != 0).then(|| view(*v)), *manual);
                    prop_assert_eq!(accepted, !busy, "{:?} desde {:?}", o, before.status);
                    if !accepted {
                        prop_assert_eq!(&u, &before, "una consulta descartada cambió el estado");
                    } else if *v == 0 {
                        prop_assert_eq!(u.status, UpdateStatus::UpToDate);
                    } else {
                        prop_assert_eq!(u.status, UpdateStatus::Available);
                        prop_assert_eq!(u.info.as_ref().map(|i| i.version.clone()), Some(format!("0.{v}")));
                    }
                }
                Op::CheckFailed(manual) => {
                    u.check_failed(failure("sin red"), *manual);
                    if busy {
                        prop_assert_eq!(&u, &before, "un fallo de consulta cambió la instalación");
                    }
                }
                Op::Checking => {
                    // The controller only launches manual checks from Ajustes, which are not
                    // offered during the installation.
                    if busy {
                        continue;
                    }
                    u.status = UpdateStatus::Checking;
                }
                Op::BeginInstall => {
                    u.begin_install();
                }
                Op::InstallDone(ok) => {
                    if before.status != UpdateStatus::Installing {
                        continue;
                    }
                    install_done(&mut u, *ok);
                }
                Op::Dismiss => u.dismissed = true,
            }
            // A ready installation keeps the package path even if checks arrive.
            if before.status == UpdateStatus::Ready && matches!(o, Op::Check(..) | Op::CheckFailed(_)) {
                prop_assert_eq!(&u.path, &before.path);
            }
        }
    }
}
