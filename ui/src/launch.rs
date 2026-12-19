//! Estado del botón «Jugar» por instancia (`app/lib/core/launch.dart`):
//! Preparando → Descargando x/y → Iniciando → En juego → (inactivo | error).
//! Lógica pura: `backend` le pasa los eventos del núcleo y el resultado de
//! `Core::launch`, y ejecuta los temporizadores que pide.

use std::collections::{HashMap, HashSet};

use lcore::events::Event;

pub use crate::instances::Phase;

/// Etapas de progreso que emite la preparación de un lanzamiento. Las de
/// contenido, modpacks o backups no cuentan.
pub const LAUNCH_STAGES: [&str; 3] = ["libraries", "assets", "java"];

/// Tras este tiempo en «Iniciando» se da el juego por abierto.
pub const STARTING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Motivo de un fallo de lanzamiento o de partida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// El núcleo rechazó el lanzamiento (`Error::kind`, `cause` y `detail`).
    Launch {
        kind: String,
        cause: Option<String>,
        message: String,
    },
    /// El juego se cerró con un crash report, un código distinto de 0 o una
    /// señal de Unix que no pidió Shard.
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
            cause: e.cause().map(str::to_owned),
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

/// Lo que el que llama tiene que hacer tras un cambio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Timer {
    /// Arrancar (o reiniciar) el temporizador de «Iniciando» de la instancia.
    Start(String),
    Cancel(String),
}

/// ¿Esta línea dice que la ventana del juego ya está en pie?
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
    /// Lanzamientos esperando la respuesta de `Core::launch`, por orden. Una
    /// instancia puede salir dos veces: su partida cerró antes de la respuesta
    /// y ya hay otro «Jugar» preparándose.
    pending: Vec<String>,
    /// Tarea de progreso → instancia que la reclamó.
    task_owner: HashMap<u64, String>,
    /// Tareas que la UI abrió por su cuenta (Ajustes › Java): no son de
    /// ningún lanzamiento aunque su etapa sea de las de lanzamiento.
    foreign: HashSet<u64>,
    games: HashMap<u64, String>,
    /// Partidas ya cerradas (→ instancia) cuya respuesta de `launch` aún
    /// puede llegar. Se olvidan cuando la instancia no espera ninguna.
    closed: HashMap<u64, String>,
    /// Instancias que están «En juego» por una partida de otro proceso (sin evento de fin).
    external: HashSet<String>,
    /// Descargas que el núcleo avisó sin verificar (`Event::Notice`), por
    /// instancia y en orden de llegada, mientras se prepara su lanzamiento.
    unverified: HashMap<String, Vec<String>>,
}

impl Launches {
    pub fn state(&self, id: &str) -> State {
        self.states.get(id).cloned().unwrap_or_default()
    }

    pub fn phase(&self, id: &str) -> Phase {
        self.states.get(id).map(|s| s.phase).unwrap_or_default()
    }

    /// Descargas sin verificar de la preparación en curso de `id` (las URL, sin repetir).
    pub fn unverified(&self, id: &str) -> &[String] {
        self.unverified.get(id).map_or(&[], Vec::as_slice)
    }

    /// Ids con algo que mostrar (no inactivos).
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.states
            .iter()
            .filter(|(_, s)| s.phase != Phase::Idle)
            .map(|(k, _)| k.as_str())
    }

    fn set(&mut self, id: &str, s: State) {
        // El aviso es un detalle de la preparación: no sobrevive a ella.
        if !matches!(s.phase, Phase::Preparing | Phase::Downloading { .. }) {
            self.unverified.remove(id);
        }
        if s.phase == Phase::Idle {
            self.states.remove(id);
        } else {
            self.states.insert(id.to_owned(), s);
        }
    }

    /// Solo para tests y escenas (`debugSet`).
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

    /// Partida abierta al arrancar la app.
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

    /// El núcleo dice qué partidas siguen vivas (`live`: instancia y partida):
    /// la UI las alcanza tras perder eventos (`Lagged`). Una viva sin fase de
    /// partida pasa a «Iniciando», como si llegara su `GameStarted`, y una
    /// instancia «Iniciando» o «En juego» por una partida que ya no está se
    /// da por terminada, como si llegara su `GameExited` con código 0 (sin
    /// `Failure::Crash`: el código de salida no se conoce). No toca lo que no
    /// depende de una partida (preparando, descargando, error, otro proceso).
    pub fn resync(&mut self, live: &[(String, u64)]) -> Vec<Timer> {
        let mut timers = Vec::new();
        for (id, game_id) in live {
            self.games.insert(*game_id, id.clone());
            let s = self.state(id);
            match (s.phase, s.game_id) {
                (Phase::Starting | Phase::Running, Some(g)) if g == *game_id => {}
                // Ya «En juego» (de otro proceso o por una partida anterior): sigue así, con esta partida.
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
            }
            self.set(&id, State::default());
            timers.push(Timer::Cancel(id));
        }
        timers
    }

    /// Partidas vivas que no lanzó esta sesión (otro proceso o una sesión anterior
    /// de la app), según el núcleo. Las pasa a «En juego» y, cuando una deja de
    /// estar viva, la devuelve a inactiva: de las que viven en otro proceso no
    /// llega ningún `GameExited`. Lo que esta sesión lanza o prepara no se toca.
    /// Devuelve `true` si cambió alguna fase (si no, no hay nada que repintar).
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

    /// Pide lanzar. `false` si ya está en marcha o preparándose.
    pub fn begin(&mut self, id: &str) -> bool {
        let s = self.state(id);
        if s.busy() || s.phase == Phase::Running {
            return false;
        }
        self.pending.push(id.to_owned());
        self.set(id, State::of(Phase::Preparing));
        true
    }

    /// `Core::launch` devolvió la partida.
    pub fn launched(&mut self, id: &str, game_id: u64) -> Vec<Timer> {
        // Los eventos del juego pueden llegar antes que esta respuesta:
        // GameStarted (ya en «Iniciando» o «En juego») o, si cerró muy
        // rápido, GameCrashed/GameExited, y tras el cierre quizá otro «Jugar».
        // Solo se avanza desde la preparación y con una partida que no cerró.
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

    /// `Core::launch` falló.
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

    /// Llegó una respuesta de `launch`: cierra uno de los lanzamientos
    /// pendientes de `id` (el otro, si lo hay, es el «Jugar» nuevo).
    fn finish_pending(&mut self, id: &str) {
        if let Some(k) = self.pending.iter().position(|p| p == id) {
            self.pending.remove(k);
        }
        if !self.pending.iter().any(|p| p == id) {
            self.closed.retain(|_, owner| owner != id);
        }
        // Sus tareas solo cuentan mientras se prepara.
        if !matches!(self.phase(id), Phase::Preparing | Phase::Downloading { .. }) {
            self.task_owner.retain(|_, owner| owner != id);
        }
    }

    /// La partida `game_id` de `id` terminó: si su respuesta de `launch` aún
    /// no llegó, se recuerda para no tomarla por la del «Jugar» siguiente.
    fn closed_game(&mut self, game_id: u64, id: &str) {
        if self.pending.iter().any(|p| p == id) {
            self.closed.insert(game_id, id.to_owned());
        }
    }

    /// Vuelve a inactivo (al cerrar el aviso de error).
    pub fn dismiss(&mut self, id: &str) {
        if self.phase(id) == Phase::Error {
            self.set(id, State::default());
        }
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

    /// Venció el temporizador de «Iniciando», o hubo una línea de «listo».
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

    /// La UI va a abrir la tarea `task_id` (con un id de
    /// `lcore::install::next_task_id`) y su progreso no es de un lanzamiento.
    pub fn foreign_task(&mut self, task_id: u64) {
        self.foreign.insert(task_id);
    }

    /// Esa tarea ya acabó (con o sin `TaskFinished`: un error temprano no lo emite).
    pub fn forget_foreign(&mut self, task_id: u64) {
        self.foreign.remove(&task_id);
    }

    /// Instancia a la que pertenece una tarea de progreso, si es de un
    /// lanzamiento. Si el evento trae `owner` (la instancia que lo pidió),
    /// esa es. Si no, una tarea nueva de las etapas de lanzamiento la reclama
    /// la primera instancia en preparación sin otra tarea activa; si todas
    /// tienen una, la más antigua.
    fn owner_of(&mut self, task_id: u64, stage: &str, owner: Option<&str>) -> Option<String> {
        if let Some(o) = self.task_owner.get(&task_id) {
            return Some(o.clone());
        }
        if self.foreign.contains(&task_id) || !LAUNCH_STAGES.contains(&stage) {
            return None;
        }
        if let Some(id) = owner {
            // Un dueño que ya no está preparando (cancelado o fallido) no
            // reclama nada ni se reparte a otra instancia.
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

    /// Un evento del núcleo. Devuelve los temporizadores a tocar.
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
                // El aviso no lleva `owner`: vale el dueño que su tarea ya
                // tenga por el progreso o, si aún no tiene, el reparto de siempre.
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
                // Al terminar una descarga se vuelve a «Preparando» hasta la siguiente.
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
                self.games.remove(game_id);
                self.closed_game(*game_id, instance_id);
                let report = crash_report
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned());
                // El código llega después, en `GameExited` de la misma partida.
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
                self.games.remove(game_id);
                self.closed_game(*game_id, instance_id);
                let failed = code.filter(|c| *c != 0);
                let s = self.state(instance_id);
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
                    // El `GameCrashed` de esta partida ya dejó el error: se le pone el código.
                    let failure = Some(Failure::Crash {
                        code: Some(code),
                        crash_report: crash_report.clone(),
                        signal: *signal,
                    });
                    self.set(instance_id, State { failure, ..s });
                }
                vec![Timer::Cancel(instance_id.clone())]
            }
            // El link de e4mc no cambia el estado del lanzamiento.
            Event::AccountsChanged | Event::LanLink { .. } | Event::LanLinkEnded { .. } => vec![],
        }
    }

    /// Lanzamiento más relevante (píldora de actividad): el primero ocupado
    /// o, si no hay, uno en juego. `order` = ids en orden «recientes».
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

/// Qué cerrar en el registro de las partidas de otros procesos, sondeo a sondeo.
///
/// Cuando muere una partida, la CLI que la vigila (`shard launch X` sin `--detach`)
/// cierra su registro y suma el tiempo milisegundos después. Si el sondeo la
/// reconciliara en el mismo ciclo en que la ve morir, los dos sumarían. Por eso
/// se espera un ciclo: solo se reconcilian las que ya estaban muertas en el
/// sondeo anterior y siguen sin estar vivas.
#[derive(Debug, Default)]
pub struct Vigilante {
    vivas: Vec<String>,
    muertas: Vec<String>,
}

impl Vigilante {
    /// Con las partidas vivas de este sondeo, devuelve las instancias que toca
    /// reconciliar ahora.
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
        // Llega antes que el primer progreso de la tarea: la reclama la primera instancia.
        l.on_event(&aviso(7, "libraries", "https://m/x/a.jar"));
        l.on_event(&aviso(7, "libraries", "https://m/x/b.jar"));
        l.on_event(&aviso(7, "libraries", "https://m/x/a.jar"));
        l.on_event(&progress(7, "libraries", 1, 4));
        assert_eq!(
            l.unverified("a"),
            ["https://m/x/a.jar", "https://m/x/b.jar"]
        );
        assert!(l.unverified("b").is_empty());
        // Sigue mientras se prepara, también entre dos descargas.
        l.on_event(&Event::TaskFinished {
            task_id: 7,
            ok: true,
            message: None,
        });
        assert_eq!(l.unverified("a").len(), 2);
        // Al pasar a «Iniciando» ya no hay tarea de la que hablar.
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
        // Ni de una etapa que no es de lanzamiento.
        l.on_event(&aviso(10, "content", "https://m/x/b.jar"));
        assert!(l.unverified("a").is_empty());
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
        // La tarea de «b» avisa primero: sin dueño se la quedaría «a».
        l.on_event(&progress_de("b", 2, "libraries", 5, 10));
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert_eq!(l.phase("b"), Phase::Downloading { done: 5, total: 10 });
        l.on_event(&progress_de("a", 1, "assets", 3, 40));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 3, total: 40 });
        // Al acabar la de «b» solo «b» vuelve a «Preparando».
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
        // GameStarted antes de que vuelva `launch`: no retrocede.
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
        // Cierre normal antes de la respuesta: queda inactiva.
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
        // Llega tarde la respuesta del primer «Jugar»: su partida ya cerró.
        assert_eq!(l.launched("a", 1), vec![]);
        assert_eq!(l.state("a"), State::of(Phase::Preparing));
        // El segundo sigue pendiente: sus descargas y su respuesta cuentan.
        l.on_event(&progress(3, "assets", 1, 4));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 1, total: 4 });
        assert_eq!(l.launched("a", 2), vec![Timer::Start("a".into())]);
        assert_eq!(
            (l.phase("a"), l.state("a").game_id),
            (Phase::Starting, Some(2))
        );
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
        // Y el siguiente «Jugar» arranca limpio.
        l.dismiss("a");
        assert!(l.begin("a"));
        l.on_event(&progress(4, "libraries", 1, 2));
        assert_eq!(l.phase("a"), Phase::Downloading { done: 1, total: 2 });
        assert_eq!(l.launched("a", 3), vec![Timer::Start("a".into())]);
    }

    // --- La partida que termina, como la emite el núcleo -------------------
    // El núcleo emite `GameCrashed` (si hay informe, código ≠ 0 o señal) y después
    // `GameExited` con el código: la tarjeta y el aviso tienen que llevar el
    // código y la ruta del informe juntos.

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
        /// `Core::launch` responde y después llega `GameStarted`.
        Normal,
        /// Todo el ciclo llega antes de que responda `Core::launch`.
        EventosPrimero,
        /// Partida abierta al arrancar la app.
        Restaurada,
    }

    /// Eventos del final de la partida, en el orden de `core/src/launch.rs`.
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

        /// Al terminar una partida con código ≠ 0, con informe o por una señal,
        /// la tarjeta (`Launches`) y el aviso (`Crashes`) llevan el código, la
        /// ruta y la señal; si salió bien, no queda nada.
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

    // --- Máquina de estados: pasos intercalados de varias instancias --------

    const IDS: [&str; 2] = ["a", "b"];

    /// Tarea de progreso del modelo: quién la abrió de verdad.
    struct Tarea {
        id: u64,
        /// `Some(instancia)` si la abrió su lanzamiento; `None` si es ajena
        /// (Ajustes › Java, copias, modpacks…).
        dueno: Option<usize>,
        stage: &'static str,
        terminada: bool,
    }

    #[derive(Debug, Clone)]
    enum Paso {
        Begin(usize),
        /// Tarea de la preparación de esa instancia (`LAUNCH_STAGES`).
        TareaDeLanzamiento(usize, usize),
        /// Tarea ajena: etapa 0 = java, el resto no son de lanzamiento.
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

        /// (a) `begin` acepta si y solo si no está ocupada ni en juego; (b)
        /// el progreso de una instancia viene de una tarea de su
        /// lanzamiento; (c) al cerrarse la partida no queda «Iniciando» ni
        /// temporizador.
        #[test]
        fn el_estado_de_lanzamiento_es_coherente(pasos in proptest::collection::vec(paso(), 1..40)) {
            let mut l = Launches::default();
            let mut tareas: Vec<Tarea> = vec![];
            // Instancias preparándose (Begin sin Launched/Failed todavía).
            let mut preparando: Vec<usize> = vec![];
            let mut partidas: [Option<u64>; 2] = [None; 2];
            let mut temporizadores = std::collections::HashSet::<String>::new();
            let (mut siguiente_tarea, mut siguiente_partida, mut hecho) = (1u64, 1u64, 0u64);
            // `done` de cada Progress → dueño real (cada `done` es único).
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
                        // Solo con un lanzamiento a la vez: con dos, quién
                        // reclama cada tarea no se puede saber desde los eventos.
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
                        // Ajustes › Java avisa antes de pedir la instalación.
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
                            // Una tarea de lanzamiento solo avanza mientras su instancia prepara.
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
                        // (b) Una tarea ajena no toca el estado de ninguna instancia.
                        if dueno_de[done].is_none() {
                            let despues: Vec<State> = IDS.iter().map(|id| l.state(id)).collect();
                            prop_assert_eq!(&antes, &despues, "progreso ajeno atribuido a un lanzamiento");
                        }
                    }
                    if let Event::GameExited { instance_id, .. } = e {
                        // (c) Tras cerrarse la partida: inactiva o con error, sin temporizador.
                        prop_assert!(matches!(l.phase(instance_id), Phase::Idle | Phase::Error), "{:?}", l.phase(instance_id));
                        prop_assert!(!temporizadores.contains(instance_id));
                    }
                }

                for (j, id) in IDS.iter().enumerate() {
                    // (b) Lo que muestra viene de una tarea de su lanzamiento.
                    if let Phase::Downloading { done, .. } = l.phase(id) {
                        prop_assert_eq!(dueno_de.get(&done), Some(&Some(j)), "{} muestra el progreso de otra tarea", id);
                    }
                    // El temporizador existe justo mientras está «Iniciando».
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
    fn la_sincronizacion_no_toca_lo_que_lanza_esta_sesion() {
        let mut l = Launches::default();
        // Preparándose y jugando desde aquí: ni la pisa ni la cierra.
        l.begin("a");
        l.restore("b", 9);
        assert!(!l.sync_external(&ids(&["a"])));
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert!(!l.sync_external(&[]));
        assert_eq!(l.phase("a"), Phase::Preparing);
        assert_eq!(l.phase("b"), Phase::Running);
        // Una partida de otro proceso que esta sesión relevó con la suya sigue en pie.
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
        // `a` muere: este ciclo la CLI vigilante la está cerrando, no se toca.
        assert!(v.sondeo(&ids(&["b"])).is_empty());
        // Ya llevaba un ciclo muerta: ahora sí.
        assert_eq!(v.sondeo(&ids(&["b"])), ids(&["a"]));
        // Y no se repite.
        assert!(v.sondeo(&ids(&["b"])).is_empty());
        assert!(v.sondeo(&[]).is_empty());
        assert_eq!(v.sondeo(&[]), ids(&["b"]));
    }

    #[test]
    fn el_vigilante_no_reconcilia_lo_que_revive_ni_lo_que_nunca_vio_vivo() {
        let mut v = Vigilante::default();
        v.sondeo(&ids(&["a"]));
        v.sondeo(&[]);
        // Se vuelve a abrir antes del siguiente sondeo: sigue viva, no se cierra.
        assert!(v.sondeo(&ids(&["a"])).is_empty());
        assert!(v.sondeo(&ids(&["a"])).is_empty());
        // Una muerta que no vio vivo (de antes de abrir la app) la cierra `launch`.
        assert!(v.sondeo(&ids(&["a", "z"])).is_empty());
        // Dos muertes en ciclos distintos se reconcilian cada una un ciclo después.
        assert!(v.sondeo(&ids(&["z"])).is_empty());
        assert_eq!(v.sondeo(&[]), ids(&["a"]));
        assert_eq!(v.sondeo(&[]), ids(&["z"]));
    }
}
