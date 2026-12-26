//! Properties of what the UI knows about the core (no window, no core):
//!
//! - after `Launches::resync` with the sessions the core considers alive, each one is
//!   "Iniciando" or "En juego", and no instance stays in those phases because of a session
//!   that is no longer there; what does not depend on a session (preparing, downloading,
//!   error) is not touched and repeating it changes nothing;
//! - the instance list the UI shows is that of the read that started last, whatever order
//!   the responses arrive in.
//!
//! Limits: one session per instance and different session ids across instances (like the
//! core); the list reads are snapshots already taken (the race with the disk is not
//! simulated).

use lcore::events::{Event, LogStream, ProgressUnit};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::instances::{Load, Model, Phase, Record};
use shard_ui::launch::{Failure, Launches, Timer};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

const IDS: [&str; 3] = ["a", "b", "c"];

/// Session `k` of instance `i`: ids are not repeated across instances.
fn game(i: usize, k: u64) -> u64 {
    i as u64 * 10 + k
}

/// What could happen in the UI before losing events.
#[derive(Debug, Clone)]
enum Op {
    Begin(usize),
    Progress(usize, u64),
    TaskFinished(u64),
    Launched(usize, u64),
    Failed(usize),
    Dismiss(usize),
    Started(usize, u64),
    Ready(usize, u64),
    Exited(usize, u64, bool),
    Crashed(usize, u64),
    Restore(usize, u64),
    External(Vec<usize>),
}

fn op() -> impl Strategy<Value = Op> {
    let i = 0..IDS.len();
    let k = 1..=3u64;
    prop_oneof![
        i.clone().prop_map(Op::Begin),
        (i.clone(), 1..=3u64).prop_map(|(i, t)| Op::Progress(i, t)),
        (1..=3u64).prop_map(Op::TaskFinished),
        (i.clone(), k.clone()).prop_map(|(i, k)| Op::Launched(i, k)),
        i.clone().prop_map(Op::Failed),
        i.clone().prop_map(Op::Dismiss),
        (i.clone(), k.clone()).prop_map(|(i, k)| Op::Started(i, k)),
        (i.clone(), k.clone()).prop_map(|(i, k)| Op::Ready(i, k)),
        (i.clone(), k.clone(), any::<bool>()).prop_map(|(i, k, ok)| Op::Exited(i, k, ok)),
        (i.clone(), k.clone()).prop_map(|(i, k)| Op::Crashed(i, k)),
        (i.clone(), k).prop_map(|(i, k)| Op::Restore(i, k)),
        prop::collection::vec(i, 0..3).prop_map(Op::External),
    ]
}

fn apply(l: &mut Launches, op: &Op) {
    let id = |i: &usize| IDS[*i].to_owned();
    match op {
        Op::Begin(i) => {
            l.begin(IDS[*i]);
        }
        Op::Progress(i, t) => {
            let _ = i;
            l.on_event(&Event::Progress {
                task_id: *t,
                owner: None,
                stage: "assets".into(),
                done: 1,
                total: 9,
                unit: ProgressUnit::Files,
            });
        }
        Op::TaskFinished(t) => {
            l.on_event(&Event::TaskFinished {
                task_id: *t,
                ok: true,
                message: None,
            });
        }
        Op::Launched(i, k) => {
            l.launched(IDS[*i], game(*i, *k));
        }
        Op::Failed(i) => l.failed(
            IDS[*i],
            Failure::Crash {
                code: None,
                crash_report: None,
                signal: None,
            },
        ),
        Op::Dismiss(i) => l.dismiss(IDS[*i]),
        Op::Started(i, k) => {
            l.on_event(&Event::GameStarted {
                game_id: game(*i, *k),
                instance_id: id(i),
                pid: None,
            });
        }
        Op::Ready(i, k) => {
            let line = "[Render thread/INFO]: OpenAL initialized".to_owned();
            l.on_event(&Event::GameLog {
                game_id: game(*i, *k),
                stream: LogStream::Stdout,
                line,
            });
        }
        Op::Exited(i, k, ok) => {
            let code = Some(if *ok { 0 } else { 1 });
            l.on_event(&Event::GameExited {
                game_id: game(*i, *k),
                instance_id: id(i),
                code,
                seconds_played: 1,
            });
        }
        Op::Crashed(i, k) => {
            l.on_event(&Event::GameCrashed {
                game_id: game(*i, *k),
                instance_id: id(i),
                crash_report: None,
                signal: None,
            });
        }
        Op::Restore(i, k) => l.restore(IDS[*i], game(*i, *k)),
        Op::External(v) => {
            let ids: Vec<String> = v.iter().map(id).collect();
            l.sync_external(&ids);
        }
    }
}

fn en_partida(p: Phase) -> bool {
    matches!(p, Phase::Starting | Phase::Running)
}

#[test]
fn tras_el_resync_las_fases_coinciden_con_las_partidas_vivas() {
    // Per instance: the live session (one from 1 to 3) or none.
    let strategy = (
        prop::collection::vec(op(), 0..30),
        prop::collection::vec(prop::option::of(1..=3u64), IDS.len()),
    );
    TestRunner::new(config(500))
        .run(&strategy, |(ops, vivas)| {
            let mut l = Launches::default();
            for o in &ops {
                apply(&mut l, o);
            }
            let antes: Vec<_> = IDS.iter().map(|id| l.state(id)).collect();
            let live: Vec<(String, u64)> = vivas
                .iter()
                .enumerate()
                .filter_map(|(i, k)| k.map(|k| (IDS[i].to_owned(), game(i, k))))
                .collect();

            let timers = l.resync(&live);

            for (i, id) in IDS.iter().enumerate() {
                let s = l.state(id);
                match vivas[i] {
                    Some(k) => {
                        prop_assert!(
                            en_partida(s.phase),
                            "{id} con partida viva está {:?}",
                            s.phase
                        );
                        prop_assert_eq!(s.game_id, Some(game(i, k)));
                    }
                    None => {
                        // With no live session there is no "Iniciando", nor "En juego" because of a
                        // session.
                        prop_assert!(
                            !(en_partida(s.phase) && s.game_id.is_some()),
                            "{} sigue en {:?} por la partida {:?}, que ya no está",
                            id,
                            s.phase,
                            s.game_id
                        );
                        // What does not depend on a session is not touched.
                        if !en_partida(antes[i].phase) {
                            prop_assert_eq!(&s, &antes[i]);
                        }
                    }
                }
                // If it stopped being "Iniciando", its timer is cancelled; if it started, it is
                // started.
                let ahora = s.phase == Phase::Starting;
                let antes_starting = antes[i].phase == Phase::Starting;
                if antes_starting && !ahora {
                    prop_assert!(
                        timers.contains(&Timer::Cancel((*id).to_owned())),
                        "{id} dejó «Iniciando» sin cancelar su temporizador"
                    );
                }
                if ahora && !(antes_starting && antes[i].game_id == s.game_id) {
                    prop_assert!(
                        timers.contains(&Timer::Start((*id).to_owned())),
                        "{id} pasó a «Iniciando» sin temporizador"
                    );
                }
            }
            // Repeating it changes nothing.
            let tras: Vec<_> = IDS.iter().map(|id| l.state(id)).collect();
            prop_assert!(l.resync(&live).is_empty());
            prop_assert_eq!(tras, IDS.iter().map(|id| l.state(id)).collect::<Vec<_>>());
            Ok(())
        })
        .unwrap();
}

fn rec(id: &str) -> Record {
    Record {
        id: id.into(),
        name: id.to_uppercase(),
        mc: "1.21.5".into(),
        loader: "vanilla".into(),
        edition: "java".into(),
        meta: "1.21.5 · Vanilla".into(),
        created_at: 1,
        last_played: None,
        playtime_seconds: 0,
    }
}

/// What a read answered: the list (ids) or a failure.
type Lectura = Result<Vec<usize>, String>;

fn ids_de(m: &Model) -> Vec<String> {
    let mut v: Vec<String> = m.all.iter().map(|r| r.id.clone()).collect();
    v.sort();
    v
}

#[test]
fn la_lista_es_la_de_la_lectura_iniciada_mas_tarde() {
    let lectura = prop_oneof![
        4 => prop::collection::btree_set(0..5usize, 0..5).prop_map(|s| Ok(s.into_iter().collect::<Vec<_>>())),
        1 => "[a-z]{1,5}".prop_map(Err),
    ];
    // Reads in start order and the order in which their responses arrive.
    let strategy = prop::collection::vec(lectura, 1..7).prop_flat_map(|l| {
        let n = l.len();
        (Just(l), Just((0..n).collect::<Vec<_>>()).prop_shuffle())
    });
    TestRunner::new(config(500))
        .run(
            &strategy,
            |(lecturas, llegada): (Vec<Lectura>, Vec<usize>)| {
                let mut m = Model::default();
                let mut mas_reciente: Option<usize> = None;
                for &k in &llegada {
                    let seq = k as u64 + 1;
                    match &lecturas[k] {
                        Ok(ids) => {
                            m.set_all_read(
                                seq,
                                ids.iter().map(|i| rec(&format!("i{i}"))).collect(),
                            );
                        }
                        Err(msg) => {
                            m.fail_read(
                                seq,
                                shard_ui::errors::Failure {
                                    kind: "io".into(),
                                    cause: None,
                                    message: msg.clone(),
                                    detail: String::new(),
                                },
                            );
                        }
                    }
                    mas_reciente = Some(mas_reciente.map_or(k, |p| p.max(k)));
                    // After each response, the UI shows the latest read among those that arrived.
                    match &lecturas[mas_reciente.unwrap()] {
                        Ok(ids) => {
                            let mut esperada: Vec<String> =
                                ids.iter().map(|i| format!("i{i}")).collect();
                            esperada.sort();
                            prop_assert_eq!(ids_de(&m), esperada);
                            prop_assert!(matches!(m.load, Load::Ready), "{:?}", m.load);
                        }
                        Err(msg) => {
                            let fallo = matches!(&m.load, Load::Failed(f) if f.message == *msg);
                            prop_assert!(
                                fallo,
                                "la lista muestra {:?} y la última lectura falló con {:?}",
                                m.load,
                                msg
                            );
                        }
                    }
                }
                Ok(())
            },
        )
        .unwrap();
}
