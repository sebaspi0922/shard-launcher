//! Core event bus (docs/arquitectura.md §3.3). The CLI prints the events and the
//! interfaces receive them with `Core::subscribe` (the old flutter_rust_bridge bridge,
//! through a stream).

use serde::Serialize;
use tokio::sync::broadcast;

use crate::Result;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Progress {
        task_id: u64,
        /// Instance the task belongs to, if known (e.g. the launch that downloads libraries,
        /// assets or Java). With two launches at once it lets us split the progress without
        /// guessing. Omitted from the JSON when there is none.
        #[serde(skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
        stage: String,
        done: u64,
        total: u64,
        unit: ProgressUnit,
    },
    TaskFinished {
        task_id: u64,
        ok: bool,
        message: Option<String>,
    },
    /// Something that does not stop the task from finishing but that the user must know
    /// (today, a download that could not be verified). It carries the task and the stage
    /// it comes from, like `Progress`.
    Notice {
        task_id: u64,
        stage: String,
        kind: NoticeKind,
        /// What causes it: the download URL.
        target: String,
    },
    AccountsChanged,
    GameStarted {
        game_id: u64,
        instance_id: String,
        pid: Option<u32>,
    },
    GameLog {
        game_id: u64,
        stream: LogStream,
        line: String,
    },
    GameCrashed {
        game_id: u64,
        instance_id: String,
        crash_report: Option<std::path::PathBuf>,
        /// Unix signal that killed the game (11 = SIGSEGV), unless Shard asked for it. The name
        /// comes from `lcore::launch::signal_name`.
        #[serde(skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
    },
    GameExited {
        game_id: u64,
        instance_id: String,
        code: Option<i32>,
        seconds_played: u64,
    },
    /// e4mc published the world opened to LAN (`crate::lan`): the domain that is shared
    /// with friends. It comes from the log and is data: never a URL that opens by itself.
    LanLink {
        game_id: u64,
        instance_id: String,
        domain: String,
    },
    /// The e4mc link is no longer valid: the publication stopped, or the world or the game
    /// closed (it arrives before `GameExited`).
    LanLinkEnded {
        game_id: u64,
        instance_id: String,
    },
    /// BedrockOnLinux's `play` said whether Xbox Live is signed out
    /// (`bedrock::bol::account_line`). `needed`: the game plays offline (no Realms, servers,
    /// friends or Marketplace) until `shard bedrock login`. At most once per game; the state is
    /// the engine's, not the instance's.
    BedrockSignIn {
        game_id: u64,
        instance_id: String,
        needed: bool,
    },
}

/// What an [`Event::Notice`] reports.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// Downloaded without verifying: neither the API nor Maven (404 on `.sha1`) gives its
    /// SHA-1.
    UnverifiedDownload,
}

impl NoticeKind {
    /// The notice text for the CLI.
    pub fn message(self, target: &str) -> String {
        match self {
            NoticeKind::UnverifiedDownload => {
                format!("{target}: Maven does not publish its SHA-1; could not verify")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LogStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProgressUnit {
    Files,
    Bytes,
    /// Fraction from 0 to 1000 (tools that only give a percentage).
    Permille,
}

#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx }
    }

    /// Publishes without blocking; if there are no subscribers the event is dropped.
    pub fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

/// Closes a task with progress: every `task_id` that emitted `Progress` ends with
/// exactly one `TaskFinished`, also if the operation fails or if the future is dropped
/// halfway (the interface cancels). Whoever opens the task creates the guard and closes
/// it with [`TaskGuard::finish`]; if it never does, on drop it emits
/// `TaskFinished { ok: false }`.
pub(crate) struct TaskGuard {
    events: EventBus,
    task_id: u64,
    abierta: bool,
}

impl TaskGuard {
    pub(crate) fn new(events: &EventBus, task_id: u64) -> Self {
        Self {
            events: events.clone(),
            task_id,
            abierta: true,
        }
    }

    /// Closes the task with the result of the operation.
    pub(crate) fn finish<T>(mut self, result: &Result<T>) {
        self.abierta = false;
        self.events.emit(Event::TaskFinished {
            task_id: self.task_id,
            ok: result.is_ok(),
            message: result.as_ref().err().map(ToString::to_string),
        });
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        if self.abierta {
            self.events.emit(Event::TaskFinished {
                task_id: self.task_id,
                ok: false,
                message: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;

    fn cierres(rx: &mut broadcast::Receiver<Event>) -> Vec<(u64, bool, Option<String>)> {
        let mut v = Vec::new();
        while let Ok(Event::TaskFinished {
            task_id,
            ok,
            message,
        }) = rx.try_recv()
        {
            v.push((task_id, ok, message));
        }
        v
    }

    #[test]
    fn la_guardia_cierra_una_sola_vez_con_el_resultado() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        TaskGuard::new(&bus, 1).finish(&Ok(()));
        TaskGuard::new(&bus, 2).finish::<()>(&Err(Error::InvalidInput("roto".into())));
        let cerradas = cierres(&mut rx);
        assert_eq!(cerradas.len(), 2);
        assert_eq!(cerradas[0], (1, true, None));
        assert_eq!((cerradas[1].0, cerradas[1].1), (2, false));
        assert!(cerradas[1].2.as_deref().unwrap().contains("roto"));
    }

    fn progreso(owner: Option<&str>) -> serde_json::Value {
        serde_json::to_value(Event::Progress {
            task_id: 3,
            owner: owner.map(str::to_owned),
            stage: "assets".into(),
            done: 1,
            total: 4,
            unit: ProgressUnit::Files,
        })
        .unwrap()
    }

    #[test]
    fn el_json_del_progreso_sin_dueno_no_trae_el_campo() {
        // What the consumers already read: not one field more or less.
        assert_eq!(
            progreso(None),
            serde_json::json!({
                "type": "progress", "task_id": 3, "stage": "assets",
                "done": 1, "total": 4, "unit": "files"
            })
        );
    }

    #[test]
    fn el_json_del_progreso_con_dueno_solo_suma_owner() {
        let mut con = progreso(Some("survival"));
        assert_eq!(con["owner"], "survival");
        // With `owner` removed, it is the same document: whoever does not know it ignores it.
        con.as_object_mut().unwrap().remove("owner");
        assert_eq!(con, progreso(None));
    }

    #[test]
    fn el_json_del_aviso_de_xbox() {
        let e = Event::BedrockSignIn {
            game_id: 4,
            instance_id: "roca".into(),
            needed: true,
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            serde_json::json!({
                "type": "bedrock_sign_in", "game_id": 4, "instance_id": "roca", "needed": true
            })
        );
    }

    #[test]
    fn la_guardia_sin_cerrar_emite_el_fallo_al_soltarse() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        drop(TaskGuard::new(&bus, 7));
        assert_eq!(cierres(&mut rx), vec![(7, false, None)]);
    }
}
