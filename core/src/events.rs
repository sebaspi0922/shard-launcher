//! Bus de eventos del núcleo (docs/arquitectura.md §3.3). La CLI los imprime
//! y las interfaces los reciben con `Core::subscribe` (el bridge antiguo de
//! flutter_rust_bridge, por un stream).

use serde::Serialize;
use tokio::sync::broadcast;

use crate::Result;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Progress {
        task_id: u64,
        /// Instancia a la que pertenece la tarea, si se sabe (p. ej. el
        /// lanzamiento que descarga librerías, assets o Java). Con dos
        /// lanzamientos a la vez permite repartir el progreso sin adivinar.
        /// Se omite del JSON cuando no hay.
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
    /// Algo que no impide terminar la tarea pero que el usuario debe saber
    /// (hoy, una descarga que no se pudo verificar). Va con la tarea y la
    /// etapa de las que sale, como `Progress`.
    Notice {
        task_id: u64,
        stage: String,
        kind: NoticeKind,
        /// Lo que lo causa: la URL de la descarga.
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
        /// Señal de Unix que mató al juego (11 = SIGSEGV), salvo que la pidiera
        /// Shard. El nombre sale de `lcore::launch::signal_name`.
        #[serde(skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
    },
    GameExited {
        game_id: u64,
        instance_id: String,
        code: Option<i32>,
        seconds_played: u64,
    },
    /// e4mc publicó el mundo abierto a LAN (`crate::lan`): el dominio que se comparte
    /// con los amigos. Sale del log y es un dato: nunca una URL que se abra sola.
    LanLink {
        game_id: u64,
        instance_id: String,
        domain: String,
    },
    /// El link de e4mc dejó de valer: se paró la publicación, se cerró el mundo o el
    /// juego (llega antes de `GameExited`).
    LanLinkEnded {
        game_id: u64,
        instance_id: String,
    },
}

/// Qué avisa un [`Event::Notice`].
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// Se bajó sin comprobar: ni la API ni el Maven (404 en `.sha1`) dan su SHA-1.
    UnverifiedDownload,
}

impl NoticeKind {
    /// El texto del aviso para la CLI.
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
    /// Fracción de 0 a 1000 (herramientas que solo dan porcentaje).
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

    /// Publica sin bloquear; si no hay suscriptores el evento se descarta.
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

/// Cierra una tarea con progreso: todo `task_id` que emitió `Progress` termina
/// con exactamente un `TaskFinished`, también si la operación falla o si se
/// suelta el future a medias (la interfaz cancela). Quien abre la tarea crea la
/// guardia y la cierra con [`TaskGuard::finish`]; si no llega a hacerlo, al
/// soltarse emite `TaskFinished { ok: false }`.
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

    /// Cierra la tarea con el resultado de la operación.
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
        // Lo que ya leían los consumidores: ni un campo más ni uno menos.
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
        // Quitado `owner`, es el mismo documento: quien no lo conoce lo ignora.
        con.as_object_mut().unwrap().remove("owner");
        assert_eq!(con, progreso(None));
    }

    #[test]
    fn la_guardia_sin_cerrar_emite_el_fallo_al_soltarse() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        drop(TaskGuard::new(&bus, 7));
        assert_eq!(cierres(&mut rx), vec![(7, false, None)]);
    }
}
