//! Propiedades de las máquinas de estado puras de la UI que reciben
//! respuestas asíncronas: el botón «Jugar» (`Launches`) y el aviso de versión
//! nueva (`Update`). Las secuencias mezclan acciones del usuario y respuestas
//! que llegan en cualquier posición, y comprueban lo que se ve (fase, estado,
//! ruta del paquete), no cómo se guarda por dentro.

use lcore::events::{Event, LogStream, ProgressUnit};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::instances::Phase;
use shard_ui::launch::{Failure, Launches};
use shard_ui::notices::{Update, UpdateStatus, UpdateView};

/// Semilla fija y sin persistencia: CI determinista.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

// --- Botón «Jugar»: la respuesta de `launch` no pisa un cierre rápido ------

/// Cómo termina una ronda de lanzamiento.
#[derive(Debug, Clone)]
enum Ending {
    /// `Core::launch` falla.
    Fails,
    /// El juego arranca; luego, opcionalmente, da la ventana por lista y cierra.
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

/// Un paso de una ronda: evento del núcleo, respuesta de `launch` o temporizador.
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
    /// Posición de la respuesta de `launch` entre los eventos del juego. Si
    /// pasa del final y la partida cierra, cae en la ronda siguiente, después
    /// de su «Jugar» (se reduce al largo real).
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

/// Pasos de la ronda `n` de una instancia. Los eventos del juego respetan el
/// orden causal (arranque antes que cierre); la respuesta de `launch` cae en
/// cualquier punto, también después del cierre. Si cae más allá, se devuelve
/// aparte, con su posición en la ronda siguiente (1 = justo tras su «Jugar»).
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
    // Un error se descarta antes de volver a intentarlo.
    out.push(Step::Dismiss);
    (out, late)
}

/// ¿Esta ronda deja el juego cerrado (o sin abrir)?
fn ends_closed(r: &Round) -> bool {
    matches!(r.ending, Ending::Fails | Ending::Game { exit: Some(_), .. })
}

proptest! {
    #![proptest_config(config(256))]

    /// Para toda mezcla de rondas de dos instancias, con la respuesta de
    /// `launch` en cualquier posición respecto a los eventos del juego:
    /// tras el cierre de una partida la instancia queda libre (inactiva o con
    /// error) hasta el próximo «Jugar», nunca retrocede de «En juego» a
    /// «Iniciando», y la respuesta tardía de una partida ya cerrada no pisa
    /// el «Jugar» siguiente.
    #[test]
    fn la_respuesta_de_launch_no_pisa_un_cierre_rapido(
        a in prop::collection::vec(round(), 1..4),
        b in prop::collection::vec(round(), 1..4),
        choices in prop::collection::vec(any::<bool>(), 0..64),
    ) {
        // Rondas de cada instancia, en orden; solo la última puede quedar abierta.
        let mut streams: Vec<(String, Vec<Step>)> = Vec::new();
        for (id, rounds) in [("a", &a), ("b", &b)] {
            let mut flat = Vec::new();
            let mut late: Option<(usize, Step)> = None;
            for (n, r) in rounds.iter().enumerate() {
                let is_last = n + 1 == rounds.len();
                if !is_last && !ends_closed(r) {
                    continue;
                }
                // Los ids de partida no se repiten entre instancias.
                let k = n as u64 + if id == "a" { 0 } else { 100 };
                let (mut s, next) = steps(id, k, r);
                // La respuesta tardía de la ronda anterior, tras este «Jugar».
                if let Some((at, step)) = late.take() {
                    s.insert(at.min(s.len()), step);
                }
                late = next;
                flat.extend(s);
            }
            // Sin ronda siguiente, la respuesta llega al final.
            flat.extend(late.map(|(_, s)| s));
            streams.push((id.to_owned(), flat));
        }

        let mut l = Launches::default();
        let mut cursors = [0usize, 0usize];
        // Por instancia: la partida actual ya se cerró (no puede volver a abrirse).
        let mut closed = [false, false];
        let mut prev = [Phase::Idle, Phase::Idle];
        // Partida de la ronda en curso de cada instancia.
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
                        // Respuesta de una partida ya cerrada: no cambia nada.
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

// --- Aviso de versión: ninguna consulta pisa la instalación ----------------

#[derive(Debug, Clone)]
enum Op {
    /// `checked`: versión nueva (0 = ninguna, 1..=3) y si la pidió el usuario.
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
    }
}

/// Lo que hace `Controller::update_installed` al terminar la instalación.
fn install_done(u: &mut Update, ok: bool) {
    if ok {
        u.status = UpdateStatus::Ready;
        u.path = Some("/tmp/Shard.AppImage".into());
    } else {
        u.status = UpdateStatus::Failed;
        u.error = Some(("falló".into(), "detalle".into()));
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Mientras se instala o el paquete está listo, ninguna consulta
    /// (automática o manual, resultado o fallo) cambia lo que se ve, y
    /// `checked` avisa de que la descartó (#219: el manifiesto no va firmado
    /// y uno viejo ofrecería una versión menor que la ya instalada).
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
                    u.check_failed(("sin red".into(), "network".into()), *manual);
                    if busy {
                        prop_assert_eq!(&u, &before, "un fallo de consulta cambió la instalación");
                    }
                }
                Op::Checking => {
                    // El controlador solo lanza consultas manuales desde Ajustes,
                    // que no se ofrecen durante la instalación.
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
            // Una instalación lista conserva la ruta del paquete aunque
            // lleguen consultas.
            if before.status == UpdateStatus::Ready && matches!(o, Op::Check(..) | Op::CheckFailed(_)) {
                prop_assert_eq!(&u.path, &before.path);
            }
        }
    }
}
