//! State of the «Jugar» ("Play") button per instance (`app/lib/core/launch.dart`):
//! Preparing → Downloading x/y → Starting → In game → (idle | error). Pure logic: `backend`
//! passes it the core's events and the result of `Core::launch`, and runs the timers it
//! asks for.

use std::collections::{HashMap, HashSet};

use lcore::events::Event;

pub use crate::instances::Phase;

/// Progress stages emitted by launch preparation. Those of content, modpacks or backups do
/// not count.
pub const LAUNCH_STAGES: [&str; 3] = ["libraries", "assets", "java"];

/// `Error::kind` of the launches that ask to sign in again.
pub const SESSION_KINDS: [&str; 2] = ["auth_session_expired", "auth_refresh_token_missing"];

/// After this time in «Iniciando» ("Starting") the game is considered open.
pub const STARTING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Motivo de un fallo de lanzamiento o de partida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The core rejected the launch (`Error::kind`, `cause` and `detail`).
    Launch {
        kind: String,
        cause: Option<String>,
        message: String,
    },
    /// The game closed with a crash report, a nonzero code or a Unix signal that Shard did not
    /// request.
    Crash {
        code: Option<i32>,
        crash_report: Option<String>,
        signal: Option<i32>,
    },
}

impl Failure {
    pub fn from_error(e: &lcore::Error) -> Self {
        Self::Launch {
            kind: e.kind().to_owned(),
            cause: crate::errors::cause(e).map(str::to_owned),
            message: e.detail(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    pub phase: Phase,
    pub game_id: Option<u64>,
    pub failure: Option<Failure>,
}

impl State {
    fn of(phase: Phase) -> Self {
        Self {
            phase,
            ..Default::default()
        }
    }

    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Preparing | Phase::Downloading { .. } | Phase::Starting
        )
    }
}

/// What the caller has to do after a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Timer {
    /// Start (or restart) the instance's «Iniciando» ("Starting") timer.
    Start(String),
    Cancel(String),
}

/// Does this line say that the game window is already up?
pub fn is_ready_line(line: &str) -> bool {
    const PLAIN: [&str; 4] = [
        "Sound engine started",
        "OpenAL initialized",
        "Backend library: LWJGL",
        "Reloading ResourceManager",
    ];
    if PLAIN.iter().any(|p| line.contains(p)) {
        return true;
    }
    // `Created: \d+x\d+`
    line.match_indices("Created: ").any(|(i, m)| {
        let rest = &line[i + m.len()..];
        let w = rest.chars().take_while(char::is_ascii_digit).count();
        w > 0
            && rest[w..]
                .strip_prefix('x')
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
    })
}

#[derive(Debug, Default)]
pub struct Launches {
    states: HashMap<String, State>,
    /// Launches waiting for the response of `Core::launch`, in order. An instance can appear
    /// twice: its game closed before the response and there is already another «Jugar» ("Play")
    /// being prepared.
    pending: Vec<String>,
    /// Progress task → instance that claimed it.
    task_owner: HashMap<u64, String>,
    /// Tasks that the UI opened on its own (Settings › Java): they belong to no launch even if
    /// their stage is one of the launch stages.
    foreign: HashSet<u64>,
    games: HashMap<u64, String>,
    /// Games already closed (→ instance) whose `launch` response may still arrive. They are
    /// forgotten when the instance is not waiting for any.
    closed: HashMap<u64, String>,
    /// Instances that are «En juego» ("In game") because of a game from another process (with
    /// no end event).
    external: HashSet<String>,
    /// Games whose end the state already shows (their `GameCrashed` arrived, or `resync` found
    /// them gone) and whose last event may still be on its way. That late event only adds the
    /// exit code to the game's own error; it never touches a later «Jugar» ("Play").
    ended: HashSet<u64>,
    /// Downloads that the core reported as unverified (`Event::Notice`), per instance and in
    /// order of arrival, while its launch is being prepared.
    unverified: HashMap<String, Vec<String>>,
    /// Running instances whose game Shard asked to close and is still there. A mark beside
    /// the phase, not a phase: Worlds, Backups and the servers stay locked until it is gone.
    stopping: HashSet<String>,
    /// Launches that were being prepared when the account that plays signed in or changed.
    session_changed: HashSet<String>,
    /// How many times an instance with this id was deleted (see `holder`).
    deleted: HashMap<String, u64>,
}

impl Launches {
    pub fn state(&self, id: &str) -> State {
        self.states.get(id).cloned().unwrap_or_default()
    }

    pub fn phase(&self, id: &str) -> Phase {
        self.states.get(id).map(|s| s.phase).unwrap_or_default()
    }

    /// Unverified downloads of `id`'s preparation in progress (the URLs, without repeats).
    pub fn unverified(&self, id: &str) -> &[String] {
        self.unverified.get(id).map_or(&[], Vec::as_slice)
    }

    /// Ids with something to show (not idle).
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.states
            .iter()
            .filter(|(_, s)| s.phase != Phase::Idle)
            .map(|(k, _)| k.as_str())
    }

    fn set(&mut self, id: &str, s: State) {
        // The notice is a detail of the preparation: it does not outlive it.
        if !matches!(s.phase, Phase::Preparing | Phase::Downloading { .. }) {
            self.unverified.remove(id);
            self.session_changed.remove(id);
        }
        if s.phase != Phase::Running {
            self.stopping.remove(id);
        }
        if s.phase == Phase::Idle {
            self.states.remove(id);
        } else {
            self.states.insert(id.to_owned(), s);
        }
    }

    /// Only for tests and scenes (`debugSet`).
    pub fn force(&mut self, id: &str, phase: Phase, failure: Option<Failure>) {
        self.set(
            id,
            State {
                phase,
                failure,
                game_id: None,
            },
        );
    }

    /// Game open when the app started.
    pub fn restore(&mut self, id: &str, game_id: u64) {
        self.games.insert(game_id, id.to_owned());
        self.set(
            id,
            State {
                phase: Phase::Running,
                game_id: Some(game_id),
                failure: None,
            },
        );
    }

    /// The core says which games are still alive (`live`: instance and game): the UI catches up
    /// after losing events (`Lagged`). A live one with no game phase goes to «Iniciando»
    /// ("Starting"), as if its `GameStarted` arrived, and an instance «Iniciando» or «En juego»
    /// ("In game") because of a game that no longer exists is considered finished, as if its
    /// `GameExited` arrived with code 0 (without `Failure::Crash`: the exit code is not known).
    /// It does not touch what does not depend on a game (preparing, downloading, error, another
    /// process).
    pub fn resync(&mut self, live: &[(String, u64)]) -> Vec<Timer> {
        let mut timers = Vec::new();
        for (id, game_id) in live {
            self.games.insert(*game_id, id.clone());
            let s = self.state(id);
            match (s.phase, s.game_id) {
                (Phase::Starting | Phase::Running, Some(g)) if g == *game_id => {}
                // Already «En juego» ("In game") (from another process or because of an earlier
                // game): it stays that way, with this game.
                (Phase::Running, _) => self.set(
                    id,
                    State {
                        phase: Phase::Running,
                        game_id: Some(*game_id),
                        failure: None,
                    },
                ),
                _ => timers.extend(self.starting(id, *game_id)),
            }
        }
        let gone: Vec<String> = self
            .states
            .iter()
            .filter(|(_, s)| matches!(s.phase, Phase::Starting | Phase::Running))
            .filter(|(_, s)| {
                s.game_id
                    .is_some_and(|g| !live.iter().any(|(_, l)| *l == g))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            if let Some(g) = self.state(&id).game_id {
                self.games.remove(&g);
                self.closed_game(g, &id);
                self.ended.insert(g);
            }
            self.set(&id, State::default());
            timers.push(Timer::Cancel(id));
        }
        timers
    }

    /// Live games that this session did not launch (another process or a previous session of
    /// the app), according to the core. It moves them to «En juego» ("In game") and, when one
    /// stops being alive, returns it to idle: no `GameExited` arrives for those living in
    /// another process. What this session launches or prepares is not touched. Returns `true`
    /// if some phase changed (otherwise there is nothing to repaint).
    pub fn sync_external(&mut self, running: &[String]) -> bool {
        let mut changed = false;
        for id in running {
            if matches!(self.phase(id), Phase::Idle | Phase::Error) {
                self.set(
                    id,
                    State {
                        phase: Phase::Running,
                        game_id: None,
                        failure: None,
                    },
                );
                self.external.insert(id.clone());
                changed = true;
            }
        }
        let gone: Vec<String> = self
            .external
            .iter()
            .filter(|id| !running.contains(id))
            .cloned()
            .collect();
        for id in gone {
            self.external.remove(&id);
            if self.state(&id).phase == Phase::Running && self.state(&id).game_id.is_none() {
                self.set(&id, State::default());
                changed = true;
            }
        }
        changed
    }

    /// Requests a launch. `false` if it is already running or being prepared.
    pub fn begin(&mut self, id: &str) -> bool {
        let s = self.state(id);
        if s.busy() || s.phase == Phase::Running {
            return false;
        }
        self.pending.push(id.to_owned());
        self.set(id, State::of(Phase::Preparing));
        true
    }

    /// `Core::launch` returned the game.
    pub fn launched(&mut self, id: &str, game_id: u64) -> Vec<Timer> {
        // The game's events can arrive before this response: GameStarted (already in «Iniciando»
        // or «En juego») or, if it closed very fast, GameCrashed/GameExited, and after the close
        // perhaps another «Jugar». It only advances from preparation and with a game that did not
        // close.
        let timers = if !self.closed.contains_key(&game_id)
            && matches!(self.phase(id), Phase::Preparing | Phase::Downloading { .. })
        {
            self.games.insert(game_id, id.to_owned());
            self.starting(id, game_id)
        } else {
            vec![]
        };
        self.finish_pending(id);
        timers
    }

    /// `Core::launch` failed.
    pub fn failed(&mut self, id: &str, failure: Failure) {
        self.set(
            id,
            State {
                phase: Phase::Error,
                failure: Some(failure),
                game_id: None,
            },
        );
        self.finish_pending(id);
    }

    /// A `launch` response arrived: it closes one of `id`'s pending launches (the other, if
    /// there is one, is the new «Jugar» ("Play")).
    fn finish_pending(&mut self, id: &str) {
        if let Some(k) = self.pending.iter().position(|p| p == id) {
            self.pending.remove(k);
        }
        if !self.pending.iter().any(|p| p == id) {
            self.closed.retain(|_, owner| owner != id);
        }
        // Its tasks only count while it is being prepared.
        if !matches!(self.phase(id), Phase::Preparing | Phase::Downloading { .. }) {
            self.task_owner.retain(|_, owner| owner != id);
        }
    }

    /// Game `game_id` of `id` ended: if its `launch` response has not arrived yet, it is
    /// remembered so as not to mistake it for the next «Jugar»'s ("Play").
    fn closed_game(&mut self, game_id: u64, id: &str) {
        if self.pending.iter().any(|p| p == id) {
            self.closed.insert(game_id, id.to_owned());
        }
    }

    /// Asks to stop `id`. `false` if it is not running or it was already asked.
    pub fn begin_stop(&mut self, id: &str) -> bool {
        self.phase(id) == Phase::Running && self.stopping.insert(id.to_owned())
    }

    /// The game did not close: it can be asked again.
    pub fn end_stop(&mut self, id: &str) {
        self.stopping.remove(id);
    }

    /// Shard asked its game to close and it is still there.
    pub fn stopping(&self, id: &str) -> bool {
        self.stopping.contains(id)
    }

    /// It is running, but another process opened it: its output does not reach this session.
    pub fn outside(&self, id: &str) -> bool {
        self.phase(id) == Phase::Running && self.external.contains(id)
    }

    /// Back to idle (when closing the error notice).
    pub fn dismiss(&mut self, id: &str) {
        if self.phase(id) == Phase::Error {
            self.set(id, State::default());
        }
    }

    /// Which of the instances that have had this id has it now. A launch keeps it, to know at the
    /// end whether its answer is still for the instance that asked for it.
    pub fn holder(&self, id: &str) -> u64 {
        self.deleted.get(id).copied().unwrap_or_default()
    }

    /// The instance was deleted and its id is free: its launch and its error are not for the next
    /// one.
    pub fn forget(&mut self, id: &str) {
        *self.deleted.entry(id.to_owned()).or_default() += 1;
        self.pending.retain(|p| p != id);
        self.closed.retain(|_, owner| owner != id);
        // Its downloads go on for a while.
        self.task_owner.retain(|task, owner| {
            if owner == id {
                self.foreign.insert(*task);
            }
            owner != id
        });
        // A game that is already open ends with its own event.
        if !matches!(self.phase(id), Phase::Starting | Phase::Running) {
            self.set(id, State::default());
        }
    }

    /// The account that plays has just signed in, or is another one.
    pub fn session_changed(&mut self) {
        let preparing = |s: &State| matches!(s.phase, Phase::Preparing | Phase::Downloading { .. });
        let ids = self.states.iter().filter(|(_, s)| preparing(s));
        self.session_changed.extend(ids.map(|(id, _)| id.clone()));
    }

    /// Does this failure of `id` ask to sign in, when that session is no longer the one that plays?
    pub fn outdated(&self, id: &str, failure: &Failure) -> bool {
        self.session_changed.contains(id)
            && matches!(failure, Failure::Launch { kind, .. } if SESSION_KINDS.contains(&kind.as_str()))
    }

    /// Dismisses the failures of these `Error::kind`; `true` if there was any.
    pub fn dismiss_kinds(&mut self, kinds: &[&str]) -> bool {
        let before = self.states.len();
        self.states.retain(|_, s| {
            !matches!(&s.failure, Some(Failure::Launch { kind, .. }) if kinds.contains(&kind.as_str()))
        });
        self.states.len() != before
    }

    fn starting(&mut self, id: &str, game_id: u64) -> Vec<Timer> {
        self.set(
            id,
            State {
                phase: Phase::Starting,
                game_id: Some(game_id),
                failure: None,
            },
        );
        vec![Timer::Start(id.to_owned())]
    }

    /// The «Iniciando» ("Starting") timer expired, or there was a "ready" line.
    pub fn running(&mut self, id: &str) -> Vec<Timer> {
        let s = self.state(id);
        if s.phase == Phase::Starting {
            self.set(
                id,
                State {
                    phase: Phase::Running,
                    game_id: s.game_id,
                    failure: None,
                },
            );
        }
        vec![Timer::Cancel(id.to_owned())]
    }

    /// The UI is going to open task `task_id` (with an id from `lcore::install::next_task_id`)
    /// and its progress does not belong to a launch.
    pub fn foreign_task(&mut self, task_id: u64) {
        self.foreign.insert(task_id);
    }

    /// That task already finished (with or without `TaskFinished`: an early error does not emit
    /// it).
    pub fn forget_foreign(&mut self, task_id: u64) {
        self.foreign.remove(&task_id);
    }

    /// Instance a progress task belongs to, if it belongs to a launch. If the event carries
    /// `owner` (the instance that requested it), that is it. If not, a new task of the launch
    /// stages is claimed by the first instance in preparation without another active task; if
    /// all have one, the oldest.
    fn owner_of(&mut self, task_id: u64, stage: &str, owner: Option<&str>) -> Option<String> {
        if let Some(o) = self.task_owner.get(&task_id) {
            return Some(o.clone());
        }
        if self.foreign.contains(&task_id) || !LAUNCH_STAGES.contains(&stage) {
            return None;
        }
        if let Some(id) = owner {
            // An owner that is no longer preparing (canceled or failed) claims nothing and is not
            // handed to another instance.
            if !self.pending.iter().any(|p| p == id) {
                return None;
            }
            self.task_owner.insert(task_id, id.to_owned());
            return Some(id.to_owned());
        }
        let candidates: Vec<&String> = self
            .pending
            .iter()
            .filter(|id| matches!(self.phase(id), Phase::Preparing | Phase::Downloading { .. }))
            .collect();
        let first = (*candidates.first()?).clone();
        let owner = candidates
            .iter()
            .find(|id| !self.task_owner.values().any(|o| o == **id))
            .map(|s| (*s).clone())
            .unwrap_or(first);
        self.task_owner.insert(task_id, owner.clone());
        Some(owner)
    }

    /// A core event. Returns the timers to touch.
    pub fn on_event(&mut self, e: &Event) -> Vec<Timer> {
        match e {
            Event::Progress {
                task_id,
                owner,
                stage,
                done,
                total,
                ..
            } => {
                if let Some(id) = self.owner_of(*task_id, stage, owner.as_deref())
                    && matches!(
                        self.phase(&id),
                        Phase::Preparing | Phase::Downloading { .. }
                    )
                {
                    self.set(
                        &id,
                        State::of(Phase::Downloading {
                            done: *done,
                            total: *total,
                        }),
                    );
                }
                vec![]
            }
            Event::Notice {
                task_id,
                stage,
                target,
                ..
            } => {
                // The notice carries no `owner`: the owner its task already has from the progress
                // is valid or, if it has none yet, the usual assignment.
                if let Some(id) = self.owner_of(*task_id, stage, None)
                    && matches!(
                        self.phase(&id),
                        Phase::Preparing | Phase::Downloading { .. }
                    )
                {
                    let lista = self.unverified.entry(id).or_default();
                    if !lista.contains(target) {
                        lista.push(target.clone());
                    }
                }
                vec![]
            }
            Event::TaskFinished { task_id, .. } => {
                self.foreign.remove(task_id);
                // When a download finishes it goes back to «Preparando» ("Preparing") until the
                // next one.
                if let Some(id) = self.task_owner.remove(task_id)
                    && matches!(self.phase(&id), Phase::Downloading { .. })
                {
                    self.set(&id, State::of(Phase::Preparing));
                }
                vec![]
            }
            Event::GameStarted {
                game_id,
                instance_id,
                ..
            } => {
                self.games.insert(*game_id, instance_id.clone());
                if self.phase(instance_id) != Phase::Running {
                    return self.starting(instance_id, *game_id);
                }
                vec![]
            }
            Event::GameLog { game_id, line, .. } => match self.games.get(game_id).cloned() {
                Some(id) if self.phase(&id) == Phase::Starting && is_ready_line(line) => {
                    self.running(&id)
                }
                _ => vec![],
            },
            Event::GameCrashed {
                game_id,
                instance_id,
                crash_report,
                signal,
            } => {
                if !self.ended.insert(*game_id) {
                    return vec![];
                }
                self.games.remove(game_id);
                self.closed_game(*game_id, instance_id);
                let report = crash_report
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned());
                // The code arrives later, in `GameExited` of the same game.
                self.set(
                    instance_id,
                    State {
                        phase: Phase::Error,
                        failure: Some(Failure::Crash {
                            code: None,
                            crash_report: report,
                            signal: *signal,
                        }),
                        game_id: Some(*game_id),
                    },
                );
                vec![Timer::Cancel(instance_id.clone())]
            }
            Event::GameExited {
                game_id,
                instance_id,
                code,
                ..
            } => {
                let s = self.state(instance_id);
                if self.ended.remove(game_id) && s.game_id != Some(*game_id) {
                    return vec![];
                }
                self.games.remove(game_id);
                self.closed_game(*game_id, instance_id);
                let failed = code.filter(|c| *c != 0);
                if s.phase != Phase::Error {
                    let s = match failed {
                        Some(_) => State {
                            phase: Phase::Error,
                            failure: Some(Failure::Crash {
                                code: failed,
                                crash_report: None,
                                signal: None,
                            }),
                            game_id: None,
                        },
                        None => State::default(),
                    };
                    self.set(instance_id, s);
                } else if let (
                    Some(code),
                    Some(Failure::Crash {
                        code: None,
                        crash_report,
                        signal,
                    }),
                    true,
                ) = (failed, &s.failure, s.game_id == Some(*game_id))
                {
                    // This game's `GameCrashed` already left the error: the code is added to it.
                    let failure = Some(Failure::Crash {
                        code: Some(code),
                        crash_report: crash_report.clone(),
                        signal: *signal,
                    });
                    self.set(instance_id, State { failure, ..s });
                }
                vec![Timer::Cancel(instance_id.clone())]
            }
            // The e4mc link and BedrockOnLinux's Xbox sign-in do not change the launch state.
            Event::AccountsChanged
            | Event::LanLink { .. }
            | Event::LanLinkEnded { .. }
            | Event::BedrockSignIn { .. } => vec![],
        }
    }

    /// Most relevant launch (activity pill): the first busy one or, if there is none, one in
    /// game. `order` = ids in "recents" order.
    pub fn active<'a>(&self, order: impl IntoIterator<Item = &'a str>) -> Option<(&'a str, Phase)> {
        let mut best = None;
        for id in order {
            let s = self.state(id);
            if s.busy() {
                return Some((id, s.phase));
            }
            if s.phase == Phase::Running && best.is_none() {
                best = Some((id, s.phase));
            }
        }
        best
    }
}

/// What to close in the registry of games from other processes, poll by poll.
///
/// When a game dies, the CLI that watches it (`shard launch X` without `--detach`) closes
/// its record and adds the time milliseconds later. If the poll reconciled it in the same
/// cycle in which it sees it die, both would add. That is why one cycle is waited: only
/// those that were already dead in the previous poll and are still not alive are
/// reconciled.
#[derive(Debug, Default)]
pub struct Vigilante {
    vivas: Vec<String>,
    muertas: Vec<String>,
}

impl Vigilante {
    /// With the live games of this poll, returns the instances to reconcile now.
    pub fn sondeo(&mut self, ahora: &[String]) -> Vec<String> {
        let toca: Vec<String> = std::mem::take(&mut self.muertas)
            .into_iter()
            .filter(|id| !ahora.contains(id))
            .collect();
        self.muertas = self
            .vivas
            .iter()
            .filter(|id| !ahora.contains(id))
            .cloned()
            .collect();
        self.vivas = ahora.to_vec();
        toca
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(task_id: u64, stage: &str, done: u64, total: u64) -> Event {
        Event::Progress {
            task_id,
            owner: None,
            stage: stage.into(),
            done,
            total,
            unit: lcore::events::ProgressUnit::Files,
        }
    }

    #[test]
    fn flujo_completo_con_descargas() {
        let mut l = Launches::default();
        assert!(l.begin("a"));
        assert!(!l.begin("a"), "no se lanza dos veces");
        assert_eq!(l.phase("a"), Phase::Preparing);
        l.on_event(&progress(7, "assets", 10, 40));
        assert_eq!(
            l.phase("a"),
            Phase::Downloading {
                done: 10,
                total: 40
            }
        );
        l.on_event(&Event::TaskFinished {
            task_id: 7,
            ok: true,
            message: None,
        });
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert_eq!(l.launched("a", 3), vec![Timer::Start("a".into())]);
        assert_eq!(l.phase("a"), Phase::Starting);
        l.on_event(&Event::GameLog { game_id: 3, stream: lcore::events::LogStream::Stdout, line: "[Render thread/INFO]: Created: 1024x512x4 minecraft:textures/atlas/blocks.png-atlas".into() });
        assert_eq!(l.phase("a"), Phase::Running);
        l.on_event(&Event::GameExited {
            game_id: 3,
            instance_id: "a".into(),
            code: Some(0),
            seconds_played: 5,
        });
        assert_eq!(l.phase("a"), Phase::Idle);
    }

    fn aviso(task_id: u64, stage: &str, target: &str) -> Event {
        Event::Notice {
            task_id,
            stage: stage.into(),
            kind: lcore::events::NoticeKind::UnverifiedDownload,
            target: target.into(),
        }
    }

    #[test]
    fn el_aviso_de_descarga_sin_verificar_acompana_a_la_preparacion() {
        let mut l = Launches::default();
        l.begin("a");
        l.begin("b");
        // It arrives before the task's first progress: the first instance claims it.
        l.on_event(&aviso(7, "libraries", "https://m/x/a.jar"));
        l.on_event(&aviso(7, "libraries", "https://m/x/b.jar"));
        l.on_event(&aviso(7, "libraries", "https://m/x/a.jar"));
        l.on_event(&progress(7, "libraries", 1, 4));
        assert_eq!(
            l.unverified("a"),
            ["https://m/x/a.jar", "https://m/x/b.jar"]
        );
        assert!(l.unverified("b").is_empty());
        // It continues while it is being prepared, also between two downloads.
        l.on_event(&Event::TaskFinished {
            task_id: 7,
            ok: true,
            message: None,
        });
        assert_eq!(l.unverified("a").len(), 2);
        // On moving to «Iniciando» ("Starting") there is no task left to talk about.
        l.launched("a", 3);
        assert!(l.unverified("a").is_empty());
    }

    #[test]
    fn el_aviso_se_va_con_el_error_y_no_pasa_al_siguiente_lanzamiento() {
        let mut l = Launches::default();
        l.begin("a");
        l.on_event(&aviso(7, "libraries", "https://m/x/a.jar"));
        l.failed(
            "a",
            Failure::Launch {
                kind: "network".into(),
                cause: None,
                message: String::new(),
            },
        );
        assert!(l.unverified("a").is_empty());
        l.dismiss("a");
        l.begin("a");
        assert!(l.unverified("a").is_empty());
    }

    #[test]
    fn el_aviso_de_una_tarea_ajena_no_es_de_ninguna_instancia() {
        let mut l = Launches::default();
        l.begin("a");
        l.foreign_task(9);
        l.on_event(&aviso(9, "libraries", "https://m/x/a.jar"));
        // Nor of a stage that is not a launch one.
        l.on_event(&aviso(10, "content", "https://m/x/b.jar"));
        assert!(l.unverified("a").is_empty());
    }

    #[test]
    fn el_aviso_de_xbox_no_cambia_la_fase() {
        let mut l = Launches::default();
        l.begin("a");
        l.launched("a", 3);
        let timers = l.on_event(&Event::BedrockSignIn {
            game_id: 3,
            instance_id: "a".into(),
            needed: true,
        });
        assert!(timers.is_empty());
        assert_eq!(l.phase("a"), Phase::Starting);
    }

    #[test]
    fn etapas_ajenas_al_lanzamiento_no_cuentan() {
        let mut l = Launches::default();
        l.begin("a");
        l.on_event(&progress(1, "modpack", 1, 2));
        assert_eq!(l.phase("a"), Phase::Preparing);
    }

    #[test]
    fn cada_tarea_nueva_va_a_una_instancia_libre() {
        let mut l = Launches::default();
        l.begin("a");
        l.begin("b");
        l.on_event(&progress(1, "libraries", 1, 10));
        l.on_event(&progress(2, "libraries", 2, 20));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 1, total: 10 });
        assert_eq!(l.phase("b"), Phase::Downloading { done: 2, total: 20 });
    }

    fn progress_de(owner: &str, task_id: u64, stage: &str, done: u64, total: u64) -> Event {
        Event::Progress {
            task_id,
            owner: Some(owner.into()),
            stage: stage.into(),
            done,
            total,
            unit: lcore::events::ProgressUnit::Files,
        }
    }

    #[test]
    fn el_dueno_del_evento_manda_sobre_el_orden_de_llegada() {
        let mut l = Launches::default();
        l.begin("a");
        l.begin("b");
        // «b»'s task notifies first: without an owner «a» would keep it.
        l.on_event(&progress_de("b", 2, "libraries", 5, 10));
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert_eq!(l.phase("b"), Phase::Downloading { done: 5, total: 10 });
        l.on_event(&progress_de("a", 1, "assets", 3, 40));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 3, total: 40 });
        // When «b»'s finishes, only «b» goes back to «Preparando» ("Preparing").
        l.on_event(&Event::TaskFinished {
            task_id: 2,
            ok: true,
            message: None,
        });
        assert_eq!(l.phase("b"), Phase::Preparing);
        assert_eq!(l.phase("a"), Phase::Downloading { done: 3, total: 40 });
    }

    #[test]
    fn un_dueno_que_ya_no_prepara_no_pasa_su_progreso_a_otra_instancia() {
        let mut l = Launches::default();
        l.begin("a");
        l.on_event(&progress_de("b", 2, "libraries", 5, 10));
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert_eq!(l.phase("b"), Phase::Idle);
    }

    #[test]
    fn sin_dueno_se_reparte_como_siempre() {
        let mut l = Launches::default();
        l.begin("a");
        l.begin("b");
        l.on_event(&progress(1, "libraries", 1, 10));
        l.on_event(&progress_de("b", 2, "libraries", 2, 20));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 1, total: 10 });
        assert_eq!(l.phase("b"), Phase::Downloading { done: 2, total: 20 });
    }

    #[test]
    fn fallo_al_lanzar_y_cerrar_el_aviso() {
        let mut l = Launches::default();
        l.begin("a");
        l.failed(
            "a",
            Failure::Launch {
                kind: "java_required".into(),
                cause: None,
                message: "x".into(),
            },
        );
        assert_eq!(l.phase("a"), Phase::Error);
        assert!(l.begin("a"), "reintentar desde el error");
        l.failed(
            "a",
            Failure::Launch {
                kind: "io".into(),
                cause: None,
                message: "x".into(),
            },
        );
        l.dismiss("a");
        assert_eq!(l.phase("a"), Phase::Idle);
    }

    #[test]
    fn el_fallo_al_lanzar_guarda_la_causa_y_el_detalle() {
        let e = lcore::Error::HttpStatus {
            status: 429,
            url: "https://meta.example/v1/x".into(),
        };
        let Failure::Launch {
            kind,
            cause,
            message,
        } = Failure::from_error(&e)
        else {
            panic!()
        };
        assert_eq!(
            (kind.as_str(), cause.as_deref()),
            ("http_status", Some("rate_limited"))
        );
        assert!(message.contains("https://meta.example/v1/x"), "{message}");
    }

    #[test]
    fn salida_con_codigo_es_un_fallo_y_el_crash_no_se_pisa() {
        let mut l = Launches::default();
        l.on_event(&Event::GameStarted {
            game_id: 9,
            instance_id: "a".into(),
            pid: None,
        });
        assert_eq!(l.phase("a"), Phase::Starting);
        l.on_event(&Event::GameCrashed {
            game_id: 9,
            instance_id: "a".into(),
            crash_report: Some("c.txt".into()),
            signal: None,
        });
        l.on_event(&Event::GameExited {
            game_id: 9,
            instance_id: "a".into(),
            code: Some(1),
            seconds_played: 1,
        });
        assert_eq!(
            l.state("a").failure,
            Some(Failure::Crash {
                code: Some(1),
                crash_report: Some("c.txt".into()),
                signal: None
            })
        );
        let mut l = Launches::default();
        l.restore("b", 2);
        l.on_event(&Event::GameExited {
            game_id: 2,
            instance_id: "b".into(),
            code: Some(-1),
            seconds_played: 1,
        });
        assert_eq!(
            l.state("b").failure,
            Some(Failure::Crash {
                code: Some(-1),
                crash_report: None,
                signal: None
            })
        );
    }

    #[test]
    fn el_temporizador_da_el_juego_por_abierto() {
        let mut l = Launches::default();
        l.begin("a");
        l.launched("a", 1);
        l.running("a");
        assert_eq!(l.phase("a"), Phase::Running);
        // GameStarted before `launch` returns: it does not go back.
        let mut l = Launches::default();
        l.begin("b");
        l.on_event(&Event::GameStarted {
            game_id: 4,
            instance_id: "b".into(),
            pid: None,
        });
        l.running("b");
        assert_eq!(l.launched("b", 4), vec![]);
        assert_eq!(l.phase("b"), Phase::Running);
    }

    #[test]
    fn un_cierre_que_llega_antes_que_la_respuesta_no_se_pisa() {
        let mut l = Launches::default();
        l.begin("a");
        l.on_event(&Event::GameStarted {
            game_id: 5,
            instance_id: "a".into(),
            pid: None,
        });
        l.on_event(&Event::GameExited {
            game_id: 5,
            instance_id: "a".into(),
            code: Some(1),
            seconds_played: 0,
        });
        assert_eq!(l.launched("a", 5), vec![]);
        assert_eq!(l.phase("a"), Phase::Error);
        // Normal close before the response: it ends up idle.
        l.begin("a");
        l.on_event(&Event::GameExited {
            game_id: 6,
            instance_id: "a".into(),
            code: Some(0),
            seconds_played: 0,
        });
        assert_eq!(l.launched("a", 6), vec![]);
        assert_eq!(l.phase("a"), Phase::Idle);
    }

    #[test]
    fn la_respuesta_de_una_partida_cerrada_no_pisa_el_jugar_nuevo() {
        let mut l = Launches::default();
        l.begin("a");
        l.on_event(&Event::GameStarted {
            game_id: 1,
            instance_id: "a".into(),
            pid: None,
        });
        l.on_event(&Event::GameExited {
            game_id: 1,
            instance_id: "a".into(),
            code: Some(0),
            seconds_played: 1,
        });
        assert!(l.begin("a"));
        // The response of the first «Jugar» ("Play") arrives late: its game already closed.
        assert_eq!(l.launched("a", 1), vec![]);
        assert_eq!(l.state("a"), State::of(Phase::Preparing));
        // The second is still pending: its downloads and its response count.
        l.on_event(&progress(3, "assets", 1, 4));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 1, total: 4 });
        assert_eq!(l.launched("a", 2), vec![Timer::Start("a".into())]);
        assert_eq!(
            (l.phase("a"), l.state("a").game_id),
            (Phase::Starting, Some(2))
        );
    }

    #[test]
    fn el_cierre_tardio_de_una_partida_vieja_no_pisa_el_jugar_nuevo() {
        let crash = |game_id| Event::GameCrashed {
            game_id,
            instance_id: "a".into(),
            crash_report: None,
            signal: None,
        };
        let exit = |game_id| Event::GameExited {
            game_id,
            instance_id: "a".into(),
            code: Some(1),
            seconds_played: 1,
        };
        // The crash of game 1 is shown; the notice is closed and «Jugar» ("Play") pressed again
        // before that game's `GameExited` arrives.
        let mut l = Launches::default();
        l.begin("a");
        l.on_event(&Event::GameStarted {
            game_id: 1,
            instance_id: "a".into(),
            pid: None,
        });
        l.on_event(&crash(1));
        l.dismiss("a");
        assert!(l.begin("a"));
        assert_eq!(l.on_event(&exit(1)), vec![]);
        assert_eq!(l.state("a"), State::of(Phase::Preparing));
        // The same while the new game is already starting: its timer is not cancelled.
        let mut l = Launches::default();
        l.begin("a");
        l.launched("a", 1);
        l.on_event(&crash(1));
        l.dismiss("a");
        assert!(l.begin("a"));
        assert_eq!(l.launched("a", 2), vec![Timer::Start("a".into())]);
        assert_eq!(l.on_event(&exit(1)), vec![]);
        assert_eq!(
            (l.phase("a"), l.state("a").game_id),
            (Phase::Starting, Some(2))
        );

        // A game that `resync` already gave up for gone closes late.
        let mut l = Launches::default();
        l.begin("a");
        l.launched("a", 3);
        l.resync(&[]);
        assert_eq!(l.phase("a"), Phase::Idle);
        assert!(l.begin("a"));
        assert_eq!(l.on_event(&crash(3)), vec![]);
        assert_eq!(l.on_event(&exit(3)), vec![]);
        assert_eq!(l.state("a"), State::of(Phase::Preparing));
    }

    #[test]
    fn un_fallo_del_jugar_nuevo_no_deja_viva_la_respuesta_vieja() {
        let mut l = Launches::default();
        l.begin("a");
        l.on_event(&Event::GameStarted {
            game_id: 1,
            instance_id: "a".into(),
            pid: None,
        });
        l.on_event(&Event::GameExited {
            game_id: 1,
            instance_id: "a".into(),
            code: Some(0),
            seconds_played: 1,
        });
        l.begin("a");
        l.failed(
            "a",
            Failure::Launch {
                kind: "io".into(),
                cause: None,
                message: "x".into(),
            },
        );
        assert_eq!(l.launched("a", 1), vec![]);
        assert_eq!(l.phase("a"), Phase::Error);
        // And the next «Jugar» ("Play") starts clean.
        l.dismiss("a");
        assert!(l.begin("a"));
        l.on_event(&progress(4, "libraries", 1, 2));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 1, total: 2 });
        assert_eq!(l.launched("a", 3), vec![Timer::Start("a".into())]);
    }

    // --- The game that ends, as the core emits it -------------------
    // The core emits `GameCrashed` (if there is a report, code ≠ 0 or signal) and then
    // `GameExited` with the code: the card and the notice have to carry the code and the
    // report path together.

    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    use crate::notices::{CrashNotice, Crashes};

    fn config(cases: u32) -> Config {
        Config {
            cases,
            rng_seed: RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Config::default()
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum Arranque {
        /// `Core::launch` responds and then `GameStarted` arrives.
        Normal,
        /// The whole cycle arrives before `Core::launch` responds.
        EventosPrimero,
        /// Game open when the app started.
        Restaurada,
    }

    /// Events of the end of the game, in the order of `core/src/launch.rs`.
    fn cierre(
        game_id: u64,
        code: Option<i32>,
        report: Option<&str>,
        signal: Option<i32>,
    ) -> Vec<Event> {
        let mut out = vec![];
        if report.is_some() || code.is_some_and(|c| c != 0) || signal.is_some() {
            out.push(Event::GameCrashed {
                game_id,
                instance_id: "a".into(),
                crash_report: report.map(Into::into),
                signal,
            });
        }
        out.push(Event::GameExited {
            game_id,
            instance_id: "a".into(),
            code,
            seconds_played: 4,
        });
        out
    }

    fn salida() -> impl Strategy<Value = Option<i32>> {
        prop_oneof![
            Just(None),
            Just(Some(0)),
            Just(Some(1)),
            Just(Some(-1)),
            any::<i32>().prop_map(Some)
        ]
    }

    proptest! {
        #![proptest_config(config(256))]

        /// When a game ends with code ≠ 0, with a report or by a signal, the card (`Launches`) and
        /// the notice (`Crashes`) carry the code, the path and the signal; if it exited fine,
        /// nothing is left.
        #[test]
        fn el_cierre_muestra_el_codigo_y_el_informe(
            arranque in prop_oneof![Just(Arranque::Normal), Just(Arranque::EventosPrimero), Just(Arranque::Restaurada)],
            code in salida(),
            report in proptest::option::of("[a-z/._-]{1,12}"),
            signal in proptest::option::of(1i32..65),
            listo in any::<bool>(),
            game in 1u64..1000,
        ) {
            let mut l = Launches::default();
            let mut c = Crashes::default();
            let started = Event::GameStarted { game_id: game, instance_id: "a".into(), pid: None };
            let ready = Event::GameLog { game_id: game, stream: lcore::events::LogStream::Stdout, line: "Sound engine started".into() };
            let feed = |l: &mut Launches, c: &mut Crashes, e: &Event| {
                c.on_event(e);
                l.on_event(e)
            };
            match arranque {
                Arranque::Normal => {
                    prop_assert!(l.begin("a"));
                    l.launched("a", game);
                    feed(&mut l, &mut c, &started);
                    if listo { feed(&mut l, &mut c, &ready); }
                }
                Arranque::EventosPrimero => {
                    prop_assert!(l.begin("a"));
                    feed(&mut l, &mut c, &started);
                }
                Arranque::Restaurada => l.restore("a", game),
            }
            let mut ultimo = vec![];
            for e in cierre(game, code, report.as_deref(), signal) {
                ultimo = feed(&mut l, &mut c, &e);
            }
            if matches!(arranque, Arranque::EventosPrimero) {
                l.launched("a", game);
            }
            prop_assert_eq!(ultimo, vec![Timer::Cancel("a".into())], "sin temporizador de «Iniciando» tras el cierre");

            let fallo = report.is_some() || code.is_some_and(|c| c != 0) || signal.is_some();
            let code_visible = code.filter(|c| *c != 0);
            if fallo {
                prop_assert_eq!(l.phase("a"), Phase::Error);
                prop_assert_eq!(l.state("a").failure, Some(Failure::Crash { code: code_visible, crash_report: report.clone(), signal }));
                prop_assert_eq!(
                    c.notice,
                    Some(CrashNotice { game_id: game, instance_id: "a".into(), code: code_visible, crash_report: report, signal })
                );
            } else {
                prop_assert_eq!(l.state("a"), State::default());
                prop_assert_eq!(c.notice, None);
            }
        }
    }

    // --- State machine: interleaved steps of several instances --------

    const IDS: [&str; 2] = ["a", "b"];

    /// Progress task from the model: who really opened it.
    struct Tarea {
        id: u64,
        /// `Some(instance)` if its launch opened it; `None` if it is foreign (Settings › Java,
        /// backups, modpacks...).
        dueno: Option<usize>,
        stage: &'static str,
        terminada: bool,
    }

    #[derive(Debug, Clone)]
    enum Paso {
        Begin(usize),
        /// Task of that instance's preparation (`LAUNCH_STAGES`).
        TareaDeLanzamiento(usize, usize),
        /// Foreign task: stage 0 = java, the rest are not launch ones.
        TareaAjena(usize),
        Progress(usize),
        Finish(usize),
        Launched(usize),
        Failed(usize),
        Started(usize),
        Ready(usize),
        Exit(usize, Option<i32>, bool),
        Dismiss(usize),
        Timeout(usize),
    }

    fn paso() -> impl Strategy<Value = Paso> {
        let i = 0..IDS.len();
        prop_oneof![
            3 => i.clone().prop_map(Paso::Begin),
            3 => (i.clone(), 0..LAUNCH_STAGES.len()).prop_map(|(i, s)| Paso::TareaDeLanzamiento(i, s)),
            3 => (0..4usize).prop_map(Paso::TareaAjena),
            4 => (0..8usize).prop_map(Paso::Progress),
            2 => (0..8usize).prop_map(Paso::Finish),
            2 => i.clone().prop_map(Paso::Launched),
            1 => i.clone().prop_map(Paso::Failed),
            2 => i.clone().prop_map(Paso::Started),
            1 => i.clone().prop_map(Paso::Ready),
            2 => (i.clone(), salida(), any::<bool>()).prop_map(|(i, c, r)| Paso::Exit(i, c, r)),
            1 => i.clone().prop_map(Paso::Dismiss),
            1 => i.prop_map(Paso::Timeout),
        ]
    }

    const AJENAS: [&str; 4] = ["java", "modpack", "backup", "content"];

    proptest! {
        #![proptest_config(config(256))]

        /// (a) `begin` accepts if and only if it is not busy or in game; (b) an instance's progress
        /// comes from a task of its launch; (c) when the game closes, neither «Iniciando»
        /// ("Starting") nor a timer is left.
        #[test]
        fn el_estado_de_lanzamiento_es_coherente(pasos in proptest::collection::vec(paso(), 1..40)) {
            let mut l = Launches::default();
            let mut tareas: Vec<Tarea> = vec![];
            // Instances being prepared (Begin without Launched/Failed yet).
            let mut preparando: Vec<usize> = vec![];
            let mut partidas: [Option<u64>; 2] = [None; 2];
            let mut temporizadores = std::collections::HashSet::<String>::new();
            let (mut siguiente_tarea, mut siguiente_partida, mut hecho) = (1u64, 1u64, 0u64);
            // `done` of each Progress → real owner (each `done` is unique).
            let mut dueno_de: std::collections::HashMap<u64, Option<usize>> = Default::default();

            for p in pasos {
                let mut eventos: Vec<Event> = vec![];
                match p {
                    Paso::Begin(i) => {
                        let antes = l.state(IDS[i]);
                        let acepta = l.begin(IDS[i]);
                        prop_assert_eq!(acepta, !antes.busy() && antes.phase != Phase::Running, "begin desde {:?}", antes.phase);
                        if acepta { preparando.push(i); }
                    }
                    Paso::TareaDeLanzamiento(i, s) => {
                        // Only with one launch at a time: with two, who claims each task cannot be
                        // known from the events.
                        if preparando == [i] {
                            let stage = LAUNCH_STAGES[s];
                            tareas.push(Tarea { id: siguiente_tarea, dueno: Some(i), stage, terminada: false });
                            siguiente_tarea += 1;
                            eventos.push(progress(siguiente_tarea - 1, stage, { hecho += 1; hecho }, 1_000_000));
                            dueno_de.insert(hecho, Some(i));
                        }
                    }
                    Paso::TareaAjena(s) => {
                        tareas.push(Tarea { id: siguiente_tarea, dueno: None, stage: AJENAS[s], terminada: false });
                        // Settings › Java notifies before requesting the installation.
                        if AJENAS[s] == "java" {
                            l.foreign_task(siguiente_tarea);
                        }
                        siguiente_tarea += 1;
                        eventos.push(progress(siguiente_tarea - 1, AJENAS[s], { hecho += 1; hecho }, 1_000_000));
                        dueno_de.insert(hecho, None);
                    }
                    Paso::Progress(n) => {
                        let vivas: Vec<&Tarea> = tareas.iter().filter(|t| !t.terminada).collect();
                        if !vivas.is_empty() {
                            let t = vivas[n % vivas.len()];
                            // A launch task only advances while its instance is preparing.
                            if t.dueno.is_none_or(|d| preparando.contains(&d)) {
                                hecho += 1;
                                dueno_de.insert(hecho, t.dueno);
                                eventos.push(progress(t.id, t.stage, hecho, 1_000_000));
                            }
                        }
                    }
                    Paso::Finish(n) => {
                        let vivas: Vec<usize> = (0..tareas.len()).filter(|&k| !tareas[k].terminada).collect();
                        if !vivas.is_empty() {
                            let k = vivas[n % vivas.len()];
                            tareas[k].terminada = true;
                            eventos.push(Event::TaskFinished { task_id: tareas[k].id, ok: true, message: None });
                        }
                    }
                    Paso::Launched(i) => {
                        if let Some(k) = preparando.iter().position(|&x| x == i) {
                            preparando.remove(k);
                            for t in tareas.iter_mut().filter(|t| t.dueno == Some(i)) { t.terminada = true; }
                            partidas[i] = Some(siguiente_partida);
                            siguiente_partida += 1;
                            for t in l.launched(IDS[i], siguiente_partida - 1) {
                                match t {
                                    Timer::Start(id) => { temporizadores.insert(id); }
                                    Timer::Cancel(id) => { temporizadores.remove(&id); }
                                }
                            }
                        }
                    }
                    Paso::Failed(i) => {
                        if let Some(k) = preparando.iter().position(|&x| x == i) {
                            preparando.remove(k);
                            for t in tareas.iter_mut().filter(|t| t.dueno == Some(i)) { t.terminada = true; }
                            l.failed(IDS[i], Failure::Launch { kind: "io".into(), cause: None, message: String::new() });
                        }
                    }
                    Paso::Started(i) => {
                        if let Some(g) = partidas[i] {
                            eventos.push(Event::GameStarted { game_id: g, instance_id: IDS[i].into(), pid: None });
                        }
                    }
                    Paso::Ready(i) => {
                        if let Some(g) = partidas[i] {
                            eventos.push(Event::GameLog { game_id: g, stream: lcore::events::LogStream::Stdout, line: "Sound engine started".into() });
                        }
                    }
                    Paso::Exit(i, code, informe) => {
                        if let Some(g) = partidas[i].take() {
                            let id = IDS[i];
                            let mut ev = cierre(g, code, informe.then_some("crash.txt"), None);
                            for e in &mut ev {
                                match e {
                                    Event::GameCrashed { instance_id, .. } | Event::GameExited { instance_id, .. } => *instance_id = id.into(),
                                    _ => {}
                                }
                            }
                            eventos.extend(ev);
                        }
                    }
                    Paso::Dismiss(i) => l.dismiss(IDS[i]),
                    Paso::Timeout(i) => {
                        for t in l.running(IDS[i]) {
                            if let Timer::Cancel(id) = t { temporizadores.remove(&id); }
                        }
                    }
                }

                for e in &eventos {
                    let antes: Vec<State> = IDS.iter().map(|id| l.state(id)).collect();
                    for t in l.on_event(e) {
                        match t {
                            Timer::Start(id) => { temporizadores.insert(id); }
                            Timer::Cancel(id) => { temporizadores.remove(&id); }
                        }
                    }
                    if let Event::Progress { done, .. } = e {
                        // (b) A foreign task does not touch any instance's state.
                        if dueno_de[done].is_none() {
                            let despues: Vec<State> = IDS.iter().map(|id| l.state(id)).collect();
                            prop_assert_eq!(&antes, &despues, "progreso ajeno atribuido a un lanzamiento");
                        }
                    }
                    if let Event::GameExited { instance_id, .. } = e {
                        // (c) After the game closes: idle or with an error, without a timer.
                        prop_assert!(matches!(l.phase(instance_id), Phase::Idle | Phase::Error), "{:?}", l.phase(instance_id));
                        prop_assert!(!temporizadores.contains(instance_id));
                    }
                }

                for (j, id) in IDS.iter().enumerate() {
                    // (b) What it shows comes from a task of its launch.
                    if let Phase::Downloading { done, .. } = l.phase(id) {
                        prop_assert_eq!(dueno_de.get(&done), Some(&Some(j)), "{} muestra el progreso de otra tarea", id);
                    }
                    // The timer exists exactly while it is «Iniciando» ("Starting").
                    prop_assert_eq!(temporizadores.contains(*id), l.phase(id) == Phase::Starting, "{}: {:?}", id, l.phase(id));
                }
            }
        }
    }

    #[test]
    fn lineas_de_listo() {
        assert!(is_ready_line(
            "[Sound Library Loader/INFO]: Sound engine started"
        ));
        assert!(is_ready_line(
            "Created: 256x256x0 minecraft:textures/atlas/x"
        ));
        assert!(!is_ready_line("Created: axb"));
        assert!(!is_ready_line("Loading 34 mods"));
    }

    #[test]
    fn actividad_prefiere_lo_ocupado() {
        let mut l = Launches::default();
        l.restore("a", 1);
        l.begin("b");
        assert_eq!(l.active(["a", "b"]), Some(("b", Phase::Preparing)));
        let mut l = Launches::default();
        l.restore("a", 1);
        assert_eq!(l.active(["a", "b"]), Some(("a", Phase::Running)));
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn partida_de_otro_proceso_en_juego_hasta_que_muere() {
        let mut l = Launches::default();
        assert!(l.sync_external(&ids(&["a"])));
        assert_eq!(l.phase("a"), Phase::Running);
        assert!(!l.begin("a"), "no se puede jugar encima");
        assert!(
            !l.sync_external(&ids(&["a"])),
            "sin cambios no hay nada que repintar"
        );
        assert_eq!(l.phase("a"), Phase::Running);
        assert!(l.sync_external(&[]));
        assert_eq!(l.phase("a"), Phase::Idle);
        assert!(!l.sync_external(&[]));
        assert!(l.begin("a"));
    }

    #[test]
    fn parar_solo_lo_que_esta_en_marcha_y_una_vez() {
        let mut l = Launches::default();
        assert!(!l.begin_stop("a"), "no hay partida");
        l.begin("a");
        assert!(!l.begin_stop("a"), "preparando no hay proceso que cerrar");
        l.launched("a", 1);
        assert_eq!(l.phase("a"), Phase::Starting);
        assert!(!l.begin_stop("a"), "iniciando");
        l.running("a");
        assert!(!l.stopping("a"));
        assert!(l.begin_stop("a"));
        assert!(l.stopping("a") && !l.stopping("b"));
        assert!(!l.begin_stop("a"), "ya se le pidió");
        // Still the same phase: what depends on it stays locked.
        assert_eq!(l.phase("a"), Phase::Running);
        // It did not close: it can be asked again.
        l.end_stop("a");
        assert!(!l.stopping("a"));
        assert!(l.begin_stop("a"));
    }

    #[test]
    fn parando_se_acaba_con_la_partida() {
        for fin in [Phase::Idle, Phase::Error, Phase::Preparing] {
            let mut l = Launches::default();
            l.restore("a", 1);
            assert!(l.begin_stop("a"));
            l.force("a", fin, None);
            l.force("a", Phase::Running, None);
            assert!(!l.stopping("a"), "{fin:?}: la siguiente partida no hereda");
        }
        // Running again (the poll or `resync` repeat it) does not forget it.
        let mut l = Launches::default();
        l.restore("a", 1);
        assert!(l.begin_stop("a"));
        l.resync(&[("a".into(), 1)]);
        l.restore("a", 1);
        assert!(l.stopping("a"));
        l.on_event(&Event::GameExited {
            game_id: 1,
            instance_id: "a".into(),
            code: None,
            seconds_played: 1,
        });
        assert_eq!(l.phase("a"), Phase::Idle);
        assert!(!l.stopping("a"));
        // A game of another process: the poll is what sees it gone.
        assert!(l.sync_external(&ids(&["b"])));
        assert!(l.outside("b") && !l.outside("a"));
        assert!(l.begin_stop("b"));
        l.sync_external(&ids(&["b"]));
        assert!(l.stopping("b"));
        assert!(l.sync_external(&[]));
        assert!(!l.stopping("b") && !l.outside("b"));
    }

    #[test]
    fn la_sincronizacion_no_toca_lo_que_lanza_esta_sesion() {
        let mut l = Launches::default();
        // Preparing and playing from here: it neither overwrites nor closes it.
        l.begin("a");
        l.restore("b", 9);
        assert!(!l.sync_external(&ids(&["a"])));
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert!(!l.sync_external(&[]));
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert_eq!(l.phase("b"), Phase::Running);
        // A game from another process that this session took over along with its own stays up.
        assert!(l.sync_external(&ids(&["c"])));
        l.on_event(&Event::GameExited {
            game_id: 1,
            instance_id: "c".into(),
            code: Some(0),
            seconds_played: 1,
        });
        l.sync_external(&ids(&["c"]));
        assert_eq!(l.phase("c"), Phase::Running);
        l.force("c", Phase::Error, None);
        assert!(!l.sync_external(&[]));
        assert_eq!(
            l.phase("c"),
            Phase::Error,
            "un error de esta sesión no lo cierra la sincronización"
        );
    }

    #[test]
    fn el_vigilante_espera_un_ciclo_tras_ver_morir_una_partida() {
        let mut v = Vigilante::default();
        assert!(v.sondeo(&ids(&["a", "b"])).is_empty());
        // `a` dies: this cycle the watching CLI is closing it, it is not touched.
        assert!(v.sondeo(&ids(&["b"])).is_empty());
        // It had already been dead for one cycle: now yes.
        assert_eq!(v.sondeo(&ids(&["b"])), ids(&["a"]));
        // And it does not repeat.
        assert!(v.sondeo(&ids(&["b"])).is_empty());
        assert!(v.sondeo(&[]).is_empty());
        assert_eq!(v.sondeo(&[]), ids(&["b"]));
    }

    #[test]
    fn el_vigilante_no_reconcilia_lo_que_revive_ni_lo_que_nunca_vio_vivo() {
        let mut v = Vigilante::default();
        v.sondeo(&ids(&["a"]));
        v.sondeo(&[]);
        // It reopens before the next poll: it is still alive, it is not closed.
        assert!(v.sondeo(&ids(&["a"])).is_empty());
        assert!(v.sondeo(&ids(&["a"])).is_empty());
        // A dead one it never saw alive (from before the app was opened) is closed by `launch`.
        assert!(v.sondeo(&ids(&["a", "z"])).is_empty());
        // Two deaths in different cycles are each reconciled one cycle later.
        assert!(v.sondeo(&ids(&["z"])).is_empty());
        assert_eq!(v.sondeo(&[]), ids(&["a"]));
        assert_eq!(v.sondeo(&[]), ids(&["z"]));
    }
}
