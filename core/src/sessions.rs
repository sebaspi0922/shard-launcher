//! Registro de la última partida de cada instancia (`instances/<id>/.last_launch.json`).
//!
//! Sirve para dos cosas: sumar el tiempo de juego de partidas que terminaron sin
//! que el núcleo lo viera (launcher cerrado durante la partida o `--detach`) y
//! que Doctor mire solo los crash reports de la última partida.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{blocking, mtime_secs, now_secs, read_json, write_json};
use crate::launcher::Core;
use crate::{Error, Result};

pub(crate) const RECORD_FILE: &str = ".last_launch.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchRecord {
    pub started_at: i64,
    #[serde(default)]
    pub pid: Option<u32>,
    pub running: bool,
    #[serde(default)]
    pub ended_at: Option<i64>,
    /// La cerró Shard (`stop_instance` desde otro proceso): el vigilante que la lanzó no
    /// avisa de la señal como un fallo.
    #[serde(default)]
    pub stop_requested: bool,
}

/// Lo que hizo `stop_instance`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoppedGame {
    pub instance_id: String,
    /// `false`: no había partida en marcha que Shard pudiera ver (no se hizo nada).
    pub stopped: bool,
    pub pid: Option<u32>,
}

impl Core {
    pub async fn last_launch(&self, instance_id: &str) -> Result<Option<LaunchRecord>> {
        read_json(&self.instance_dir(instance_id)?.join(RECORD_FILE)).await
    }

    pub(crate) async fn write_launch_record(
        &self,
        instance_id: &str,
        record: &LaunchRecord,
    ) -> Result<()> {
        write_json(&self.instance_dir(instance_id)?.join(RECORD_FILE), record).await
    }

    /// Cierra la partida que vigilaba este proceso y suma su tiempo, una sola vez.
    ///
    /// `started_at` y `pid` identifican la partida (son los de su registro) y
    /// `seconds` es lo que midió el vigilante. Mientras se vaciaban los logs otro
    /// proceso pudo verla muerta (`reconcile_sessions`): la cerró y sumó su
    /// estimación. Si el registro sigue siendo el de esta partida solo se suma lo
    /// que falte para llegar a lo medido (con un log ausente la estimación es 0 s).
    /// Si ese proceso ya relanzó la instancia, el registro es de la partida nueva
    /// y no hay con qué comparar: se da por sumada la estimación.
    pub(crate) async fn end_watched_session(
        &self,
        instance_id: &str,
        pid: Option<u32>,
        started_at: i64,
        seconds: u64,
    ) {
        // Con el candado tomado `reconcile` aún la ve en memoria (se saca después)
        // o ya encuentra el registro cerrado.
        let _cierre = self.inner.sessions_lock.lock().await;
        let por_sumar = match self
            .close_launch_record(instance_id, pid, started_at, seconds)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "could not close the game record");
                Some(seconds)
            }
        };
        let Some(seconds) = por_sumar else {
            return;
        };
        if let Err(e) = self.record_play_session(instance_id, seconds).await {
            tracing::warn!(error = %e, "could not save the play time");
        }
    }

    /// Marca la partida como terminada y devuelve los segundos que quedan por
    /// sumar (`None`: ya está todo sumado).
    async fn close_launch_record(
        &self,
        instance_id: &str,
        pid: Option<u32>,
        started_at: i64,
        seconds: u64,
    ) -> Result<Option<u64>> {
        let Some(mut record) = self.last_launch(instance_id).await? else {
            return Ok(Some(seconds));
        };
        if record.pid != pid || record.started_at != started_at {
            // El registro de esta partida no llegó a escribirse (hay uno anterior)
            // o ya lo reemplazó otro lanzamiento, que solo puede ocurrir tras
            // reconciliar esta.
            return Ok((record.started_at < started_at).then_some(seconds));
        }
        let Some(ended_at) = record.ended_at.filter(|_| !record.running) else {
            if record.running {
                record.running = false;
                record.ended_at = Some(now_secs());
                self.write_launch_record(instance_id, &record).await?;
            }
            return Ok(Some(seconds));
        };
        // Cerrada por otro proceso, que ya sumó hasta `ended_at`.
        let sumado = ended_at.saturating_sub(started_at).max(0) as u64;
        Ok(Some(seconds.saturating_sub(sumado)).filter(|s| *s > 0))
    }

    /// Cierra la partida en marcha de la instancia, la haya lanzado este proceso o
    /// otro (`launch --detach`, otra CLI, la app), como `stop_game`: el grupo de
    /// procesos entero y marcada como pedida por Shard, para que su vigilante no la
    /// avise como un fallo. Solo cierra un proceso que es el juego de esa instancia
    /// (lleva su `game_dir`; el pid pudo reutilizarse). Sin partida que ver (o
    /// Bedrock abierto por la Store, que no deja pid) devuelve `stopped: false`. Si a
    /// los 5 s sigue viva (la señal no llegó), quita la marca y falla con
    /// `instance_running`.
    pub async fn stop_instance(&self, instance_id: &str) -> Result<StoppedGame> {
        let id = self.get_instance(instance_id).await?.id;
        let propia = self
            .inner
            .games
            .lock()
            .await
            .values()
            .find(|g| g.instance_id == id)
            .map(|g| (g.game_id, g.pid));
        if let Some((game_id, pid)) = propia
            && self.stop_game(game_id).await
        {
            return Ok(StoppedGame {
                instance_id: id,
                stopped: true,
                pid,
            });
        }
        let game_dir = self.instance_game_dir(&id)?;
        let viva = match self.last_launch(&id).await? {
            Some(r) if r.running => r
                .pid
                .filter(|pid| process_alive(*pid, &game_dir, r.started_at))
                .map(|pid| (r, pid)),
            _ => None,
        };
        let nada = || StoppedGame {
            instance_id: id.clone(),
            stopped: false,
            pid: None,
        };
        let Some((record, pid)) = viva else {
            return Ok(nada());
        };
        // Antes de la señal, como `stop_game`: el vigilante mira la marca al saber
        // cómo murió. Si entretanto terminó (su registro ya está cerrado), no hay nada
        // que cerrar.
        if !self
            .mark_stop_requested(&id, pid, record.started_at, true)
            .await?
        {
            return Ok(nada());
        }
        crate::launch::kill_group(pid);
        // SIGKILL no se puede ignorar: muere casi al instante. Después se cierra su
        // registro y se suma su tiempo, como haría el vigilante.
        let mut sigue = true;
        for _ in 0..50 {
            sigue = process_alive(pid, &game_dir, record.started_at);
            if !sigue {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        if sigue {
            // La señal no llegó (sin permiso, o taskkill denegado): sin la marca, un
            // cierre real de esa partida se avisará como un fallo.
            self.mark_stop_requested(&id, pid, record.started_at, false)
                .await?;
            return Err(Error::InstanceRunning(id));
        }
        if let Err(e) = self.reconcile_instances(std::slice::from_ref(&id)).await {
            tracing::warn!(error = %e, "could not close the record of the stopped game");
        }
        Ok(StoppedGame {
            instance_id: id,
            stopped: true,
            pid: Some(pid),
        })
    }

    /// Pone o quita la marca de parada pedida en el registro de la partida abierta en
    /// `started_at` con `pid`. Relee el registro justo antes de escribirlo y no lo toca si
    /// ya no es esa partida abierta: así no reabre uno que el vigilante acaba de cerrar
    /// (en otro proceso queda una ventana de una lectura y una escritura). `false` si no
    /// lo tocó.
    async fn mark_stop_requested(
        &self,
        instance_id: &str,
        pid: u32,
        started_at: i64,
        value: bool,
    ) -> Result<bool> {
        let _cierre = self.inner.sessions_lock.lock().await;
        match self.last_launch(instance_id).await? {
            Some(mut r) if r.running && r.pid == Some(pid) && r.started_at == started_at => {
                r.stop_requested = value;
                self.write_launch_record(instance_id, &r).await?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// `true` si `stop_instance` cerró desde otro proceso esta partida (la de `pid`
    /// abierta en `started_at`).
    pub(crate) async fn stop_requested(
        &self,
        instance_id: &str,
        pid: Option<u32>,
        started_at: i64,
    ) -> bool {
        matches!(
            self.last_launch(instance_id).await,
            Ok(Some(r)) if r.stop_requested && r.pid == pid && r.started_at == started_at
        )
    }

    /// `true` si hay una partida de la instancia abierta: lanzada por este proceso
    /// o, según `.last_launch.json`, por otro (`--detach`, otra CLI, la app).
    pub async fn is_instance_running(&self, instance_id: &str) -> bool {
        self.watched_here(instance_id).await || self.recorded_running(instance_id).await
    }

    /// Instancias con una partida viva que este proceso no vigila: las de otro
    /// proceso o de una sesión anterior de la app. No llegan como eventos, así
    /// que la UI las consulta cada pocos segundos: solo mira los nombres de las
    /// carpetas y su `.last_launch.json`, sin leer ni parsear los `instance.json`
    /// (y sin avisar de los que estén rotos).
    pub async fn external_running_instances(&self) -> Result<Vec<String>> {
        let abiertas = self.registros_abiertos().await?;
        if abiertas.is_empty() {
            return Ok(Vec::new());
        }
        let propias = self.ids_vigilados().await;
        let mut ids = Vec::new();
        for (id, record) in abiertas {
            if propias.contains(&id) {
                continue;
            }
            let Ok(game_dir) = self.instance_game_dir(&id) else {
                continue;
            };
            if record
                .pid
                .is_some_and(|pid| process_alive(pid, &game_dir, record.started_at))
            {
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// Los registros abiertos (`running`) de todas las carpetas de `instances/`,
    /// leídos en un solo salto al pool bloqueante: con cientos de instancias un
    /// `await` de `tokio::fs` por archivo cuesta más que leerlo. Un registro
    /// ausente o ilegible no cuenta como abierto.
    async fn registros_abiertos(&self) -> Result<Vec<(String, LaunchRecord)>> {
        let dir = self.paths().instances_dir();
        let leidos = blocking(move || leer_registros_de(&dir)).await?;
        Ok(leidos
            .into_iter()
            .filter_map(|(id, r)| Some((id, r.ok().flatten().filter(|r| r.running)?)))
            .collect())
    }

    /// Ids de las instancias con una partida vigilada por este proceso.
    async fn ids_vigilados(&self) -> std::collections::HashSet<String> {
        self.inner
            .games
            .lock()
            .await
            .values()
            .map(|g| g.instance_id.clone())
            .collect()
    }

    /// Los `.last_launch.json` de varias instancias, en el orden de `ids`, leídos
    /// en un solo salto al pool bloqueante. Cada uno como lo daría `last_launch`.
    pub(crate) async fn last_launch_all(
        &self,
        ids: &[String],
    ) -> Result<Vec<Result<Option<LaunchRecord>>>> {
        let rutas: Vec<Result<PathBuf>> = ids
            .iter()
            .map(|id| Ok(self.instance_dir(id)?.join(RECORD_FILE)))
            .collect();
        blocking(move || {
            Ok(rutas
                .into_iter()
                .map(|r| r.and_then(|ruta| leer_registro(&ruta)))
                .collect())
        })
        .await
    }

    async fn watched_here(&self, instance_id: &str) -> bool {
        self.inner
            .games
            .lock()
            .await
            .values()
            .any(|g| g.instance_id == instance_id)
    }

    /// `.last_launch.json` dice que sigue abierta y su proceso existe.
    async fn recorded_running(&self, instance_id: &str) -> bool {
        let Ok(Some(record)) = self.last_launch(instance_id).await else {
            return false;
        };
        let Ok(game_dir) = self.instance_game_dir(instance_id) else {
            return false;
        };
        record.running
            && record
                .pid
                .is_some_and(|pid| process_alive(pid, &game_dir, record.started_at))
    }

    /// Suma el tiempo de las partidas que quedaron abiertas en el registro y cuyo
    /// proceso ya no existe. El final se estima con la última escritura del log
    /// del juego. Devuelve cuántas se cerraron.
    pub async fn reconcile_sessions(&self) -> Result<usize> {
        self.reconcile(None).await
    }

    /// Como `reconcile_sessions`, pero solo de las instancias dadas. Lo usa el
    /// sondeo de la UI para no tocar una partida que acaba de morir: su CLI
    /// vigilante la está cerrando (`end_watched_session`) y sumar a la vez
    /// contaría el tiempo dos veces.
    pub async fn reconcile_instances(&self, ids: &[String]) -> Result<usize> {
        self.reconcile(Some(ids)).await
    }

    async fn reconcile(&self, only: Option<&[String]>) -> Result<usize> {
        // Entero bajo el candado: otra reconciliación o el vigilante que cierren
        // la misma partida a la vez la sumarían dos veces. Cada registro se vuelve
        // a leer ya con él tomado.
        let _cierre = self.inner.sessions_lock.lock().await;
        // Un solo salto al pool bloqueante para mirar todos los registros; solo los
        // abiertos (pocos) pasan por el camino lento de abajo.
        let lectura = match only {
            None => {
                let dir = self.paths().instances_dir();
                blocking(move || leer_registros_de(&dir)).await?
            }
            Some(ids) => {
                let mut ids = ids.to_vec();
                ids.sort();
                ids.dedup();
                let registros = self.last_launch_all(&ids).await?;
                ids.into_iter().zip(registros).collect()
            }
        };
        let mut closed = 0;
        for (id, leido) in lectura {
            match leido {
                Ok(Some(r)) if r.running => {}
                Ok(_) => continue,
                // Solo importa si es una instancia legible: las demás carpetas
                // (sueltas, a medio importar, con el `instance.json` roto) no cuentan.
                Err(e) if self.get_instance(&id).await.is_ok() => return Err(e),
                Err(_) => continue,
            }
            if self.get_instance(&id).await.is_err() {
                continue;
            }
            // Puede haber cambiado desde la lectura de arriba (un lanzamiento no
            // toma el candado).
            #[cfg(test)]
            tests::pausa_antes_de_releer(&self.instance_dir(&id)?).await;
            let Some(mut record) = self.last_launch(&id).await? else {
                continue;
            };
            if !record.running {
                continue;
            }
            #[cfg(test)]
            tests::pausa(&self.instance_dir(&id)?).await;
            // Las que vigila este proceso las cierra su tarea al terminar.
            if self
                .inner
                .games
                .lock()
                .await
                .values()
                .any(|g| g.instance_id == id)
            {
                continue;
            }
            let game_dir = self.instance_game_dir(&id)?;
            if record
                .pid
                .is_some_and(|pid| process_alive(pid, &game_dir, record.started_at))
            {
                continue;
            }
            let ended_at = log_mtime(&game_dir.join("logs").join("latest.log"))
                .await
                .filter(|t| *t >= record.started_at)
                .unwrap_or(record.started_at);
            let seconds = ended_at.saturating_sub(record.started_at).max(0) as u64;
            self.update_instance(&id, |i| {
                i.playtime_seconds = i.playtime_seconds.saturating_add(seconds);
                i.last_played = Some(ended_at.max(i.last_played.unwrap_or(0)));
            })
            .await?;
            record.running = false;
            record.ended_at = Some(ended_at);
            self.write_launch_record(&id, &record).await?;
            closed += 1;
        }
        Ok(closed)
    }
}

/// `.last_launch.json` de una ruta, como `read_json` pero bloqueante.
fn leer_registro(path: &Path) -> Result<Option<LaunchRecord>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| Error::json(path.display().to_string(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// El registro de cada carpeta de `instances/`, ordenado por nombre. Sin la
/// carpeta, sin resultados; los nombres que no son texto se saltan.
fn leer_registros_de(dir: &Path) -> Result<Vec<(String, Result<Option<LaunchRecord>>)>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        let registro = leer_registro(&entry.path().join(RECORD_FILE));
        out.push((id, registro));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

async fn log_mtime(path: &Path) -> Option<i64> {
    mtime_secs(&tokio::fs::metadata(path).await.ok()?)
}

/// Lo que el sistema deja ver de un pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proceso {
    /// No existe o es un zombie.
    NoExiste,
    /// Existe y se leen sus argumentos; `juego`: llevan el `game_dir` de la instancia.
    ConArgumentos { juego: bool },
    /// Existe pero el sistema no da sus argumentos. Solo en macOS: los niega
    /// (EIO de `KERN_PROCARGS2`) mientras el proceso arranca o hace fork, hasta
    /// 58 ms tras abrirlo (#184). `inicio`: cuándo arrancó, en segundos Unix.
    SinArgumentos { inicio: i64 },
}

/// `true` si el proceso es el juego de esa instancia que se abrió en
/// `started_at` (el pid pudo reutilizarse).
fn process_alive(pid: u32, game_dir: &Path, started_at: i64) -> bool {
    match sondear(pid, game_dir) {
        Proceso::NoExiste => false,
        Proceso::ConArgumentos { juego } => juego,
        // Sin argumentos que mirar se reconoce por la hora de arranque: el
        // registro se escribe justo después de abrir el juego, y otro proceso que
        // reutilice el pid arrancó después. Por abajo basta un margen holgado,
        // que descarta un `inicio` desconocido (0): nada con ese pid pudo
        // arrancar antes que el juego y seguir vivo.
        Proceso::SinArgumentos { inicio } => {
            (started_at - MARGEN_ARRANQUE..=started_at).contains(&inicio)
        }
    }
}

/// Segundos que pueden pasar entre abrir el juego y fechar su registro.
const MARGEN_ARRANQUE: i64 = 60;

#[cfg(test)]
thread_local! {
    /// Procesos que ven los tests en lugar de los del sistema (`None`: los reales).
    static SIMULADOS: std::cell::RefCell<Option<std::collections::HashMap<u32, Proceso>>> =
        const { std::cell::RefCell::new(None) };
}

fn sondear(pid: u32, game_dir: &Path) -> Proceso {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};
    #[cfg(test)]
    if let Some(p) = SIMULADOS.with(|s| s.borrow().as_ref().map(|m| m.get(&pid).copied())) {
        return p.unwrap_or(Proceso::NoExiste);
    }
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let Some(process) = sys.process(pid) else {
        return Proceso::NoExiste;
    };
    if process.status() == ProcessStatus::Zombie {
        return Proceso::NoExiste;
    }
    // En Linux y Windows una línea vacía es la de un zombie, un hilo del
    // kernel o un proceso de otro usuario: nunca el juego.
    if cfg!(target_os = "macos") && process.cmd().is_empty() {
        return Proceso::SinArgumentos {
            inicio: process.start_time() as i64,
        };
    }
    let needle = game_dir.as_os_str();
    Proceso::ConArgumentos {
        juego: process.cmd().iter().any(|arg| arg == needle),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::{GameVersion, LoaderKind, NewInstance};
    use crate::testutil::core;
    use std::sync::Arc;

    async fn nueva_instancia(core: &Core, name: &str) -> String {
        core.create_instance(NewInstance {
            name: name.into(),
            game: GameVersion {
                mc: "1.20.1".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
            },
        })
        .await
        .unwrap()
        .id
    }

    /// Pid que ningún sistema asigna en la práctica (Linux no pasa de 2^22 y Windows
    /// usa múltiplos de 4 pequeños). No vale `u32::MAX`: sysinfo lo convierte en -1.
    const NO_EXISTE: u32 = i32::MAX as u32 - 3;

    fn abierta(started_at: i64, pid: Option<u32>) -> LaunchRecord {
        LaunchRecord {
            started_at,
            pid,
            running: true,
            ended_at: None,
            stop_requested: false,
        }
    }

    /// Proceso vivo que hace de juego de la instancia: lleva su `game_dir` en la
    /// línea de comandos. Se mata al soltarlo, aunque falle una aserción.
    #[cfg(unix)]
    struct Hijo(std::process::Child);

    #[cfg(unix)]
    impl Drop for Hijo {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(unix)]
    fn juego_vivo(game_dir: &Path) -> Hijo {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        // Dice «listo» y se queda leyendo su entrada: sin hijos ni exec pendientes.
        // En macOS, mientras un proceso arranca o hace fork, el kernel puede negar
        // sus argumentos (EIO) y `process_alive` lo da por muerto; un `sleep` en
        // primer plano lo provocaba a ratos, incluso tras haberlo visto vivo.
        use std::os::unix::process::CommandExt;
        // En su propio grupo, como el juego de verdad (`stop_instance` cierra el grupo).
        let mut child = std::process::Command::new("sh")
            .args(["-c", "echo listo; read _"])
            .arg(game_dir)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let salida = child.stdout.take().unwrap();
        let hijo = Hijo(child);
        let (avisa, listo) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut linea = String::new();
            let _ = BufReader::new(salida).read_line(&mut linea);
            let _ = avisa.send(linea);
        });
        let linea = listo
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("el juego no arrancó");
        assert_eq!(linea.trim(), "listo");
        assert!(
            process_alive(hijo.0.id(), game_dir, now_secs()),
            "el juego listo se ve vivo"
        );
        hijo
    }

    /// Escribe `logs/latest.log` con la fecha de modificación indicada.
    fn log_con_mtime(core: &Core, id: &str, secs: i64) {
        let logs = core.instance_game_dir(id).unwrap().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let file = std::fs::File::create(logs.join("latest.log")).unwrap();
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
        file.set_modified(t).unwrap();
    }

    /// `stop_instance` cierra la partida de otro proceso (aquí, un proceso que hace de
    /// juego y que este núcleo no vigila): la marca como pedida por Shard y cierra su
    /// registro. Sin partida en marcha no hace nada.
    #[cfg(unix)]
    #[tokio::test]
    async fn stop_instance_cierra_la_partida_de_otro_proceso() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        let mut hijo = juego_vivo(&game_dir);
        let pid = hijo.0.id();
        core.write_launch_record(&id, &abierta(now_secs(), Some(pid)))
            .await
            .unwrap();
        assert!(core.is_instance_running(&id).await);

        let r = core.stop_instance("x").await.unwrap();
        assert_eq!(
            r,
            StoppedGame {
                instance_id: id.clone(),
                stopped: true,
                pid: Some(pid),
            }
        );
        let estado = hijo.0.wait().unwrap();
        assert!(!estado.success(), "murió por la señal: {estado}");
        assert!(!core.is_instance_running(&id).await);
        let registro = core.last_launch(&id).await.unwrap().unwrap();
        assert!(!registro.running, "{registro:?}");
        assert!(registro.stop_requested, "{registro:?}");

        let otra = core.stop_instance(&id).await.unwrap();
        assert!(!otra.stopped);
        assert_eq!(otra.pid, None);
    }

    /// Un registro abierto cuyo pid es otro proceso (no el juego) no se cierra: el pid
    /// pudo reutilizarse.
    #[tokio::test]
    async fn stop_instance_no_cierra_un_proceso_ajeno() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        core.write_launch_record(&id, &abierta(now_secs(), Some(std::process::id())))
            .await
            .unwrap();
        let r = core.stop_instance(&id).await.unwrap();
        assert!(!r.stopped, "{r:?}");
        assert!(!core.last_launch(&id).await.unwrap().unwrap().stop_requested);
    }

    #[tokio::test]
    async fn suma_partidas_huerfanas() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        // Un pid que no es el juego (el de este test) no cuenta como vivo.
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, Some(std::process::id())))
            .await
            .unwrap();
        let logs = core.instance_game_dir(&id).unwrap().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("latest.log"), "x").unwrap();

        assert!(!core.is_instance_running(&id).await);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        let after = core.get_instance(&id).await.unwrap();
        assert!(
            (590..=700).contains(&after.playtime_seconds),
            "{}",
            after.playtime_seconds
        );
        let record = core.last_launch(&id).await.unwrap().unwrap();
        assert!(!record.running);
        assert_eq!(record.pid, Some(std::process::id()), "el pid se conserva");
        assert_eq!(after.last_played, record.ended_at);
        // Segunda pasada: nada que hacer.
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert_eq!(
            core.get_instance(&id).await.unwrap().playtime_seconds,
            after.playtime_seconds
        );
    }

    #[tokio::test]
    async fn sin_registro_o_sin_proceso_no_esta_en_marcha() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        assert!(!core.is_instance_running(&id).await, "sin registro");
        assert!(
            !core.is_instance_running("no-existe").await,
            "instancia inexistente"
        );

        // Pid que no existe y registro sin pid.
        for pid in [Some(NO_EXISTE), None] {
            core.write_launch_record(&id, &abierta(now_secs() - 60, pid))
                .await
                .unwrap();
            assert!(!core.is_instance_running(&id).await, "{pid:?}");
        }
        // Consultar no cierra el registro: eso solo lo hace la reconciliación.
        assert!(core.last_launch(&id).await.unwrap().unwrap().running);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert!(!core.last_launch(&id).await.unwrap().unwrap().running);
    }

    #[tokio::test]
    async fn la_partida_vigilada_por_este_proceso_cuenta_y_no_se_reconcilia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        core.write_launch_record(&id, &abierta(now_secs() - 60, Some(NO_EXISTE)))
            .await
            .unwrap();
        core.inner.games.lock().await.insert(
            7,
            crate::launch::GameInfo {
                game_id: 7,
                instance_id: id.clone(),
                pid: Some(NO_EXISTE),
                started_at: 0,
            },
        );
        assert!(core.is_instance_running(&id).await);
        // La cierra la tarea que la vigila, no la reconciliación.
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert!(core.last_launch(&id).await.unwrap().unwrap().running);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
    }

    #[tokio::test]
    async fn log_anterior_al_inicio_cierra_sin_sumar_tiempo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, None))
            .await
            .unwrap();
        // El log es de una partida anterior: el juego murió antes de escribirlo.
        log_con_mtime(&core, &id, started - 3600);

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        let record = core.last_launch(&id).await.unwrap().unwrap();
        assert_eq!(record.ended_at, Some(started));
        let after = core.get_instance(&id).await.unwrap();
        assert_eq!(after.playtime_seconds, 0);
        assert_eq!(after.last_played, Some(started));
    }

    #[tokio::test]
    async fn sin_log_cierra_en_el_inicio() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, None))
            .await
            .unwrap();

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert_eq!(
            core.last_launch(&id).await.unwrap().unwrap().ended_at,
            Some(started)
        );
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
    }

    #[tokio::test]
    async fn last_played_no_retrocede_y_el_tiempo_se_acumula() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        // Una partida posterior (p. ej. desde otra app) ya dejó last_played más adelante.
        let later = now_secs() + 3600;
        core.update_instance(&id, |i| {
            i.playtime_seconds = 1000;
            i.last_played = Some(later);
        })
        .await
        .unwrap();
        core.write_launch_record(&id, &abierta(started, None))
            .await
            .unwrap();
        log_con_mtime(&core, &id, started + 300);

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        let after = core.get_instance(&id).await.unwrap();
        assert_eq!(after.playtime_seconds, 1300);
        assert_eq!(after.last_played, Some(later));
        assert_eq!(
            core.last_launch(&id).await.unwrap().unwrap().ended_at,
            Some(started + 300)
        );
    }

    #[tokio::test]
    async fn reconcilia_solo_las_instancias_pedidas() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva_instancia(&core, "A").await;
        let b = nueva_instancia(&core, "B").await;
        let started = now_secs() - 1000;
        for id in [&a, &b] {
            core.write_launch_record(id, &abierta(started, Some(NO_EXISTE)))
                .await
                .unwrap();
            log_con_mtime(&core, id, started + 100);
        }

        assert_eq!(
            core.reconcile_instances(std::slice::from_ref(&a))
                .await
                .unwrap(),
            1
        );
        assert_eq!(core.get_instance(&a).await.unwrap().playtime_seconds, 100);
        assert_eq!(core.get_instance(&b).await.unwrap().playtime_seconds, 0);
        assert!(
            core.last_launch(&b).await.unwrap().unwrap().running,
            "B queda para su turno"
        );
        assert_eq!(core.reconcile_instances(&[]).await.unwrap(), 0);
        assert_eq!(core.reconcile_instances(&[a, b.clone()]).await.unwrap(), 1);
        assert_eq!(core.get_instance(&b).await.unwrap().playtime_seconds, 100);
    }

    #[tokio::test]
    async fn reconcilia_varias_instancias_a_la_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva_instancia(&core, "A").await;
        let b = nueva_instancia(&core, "B").await;
        let cerrada = nueva_instancia(&core, "Cerrada").await;
        let _sin_registro = nueva_instancia(&core, "Sin registro").await;
        let started = now_secs() - 1000;
        core.write_launch_record(&a, &abierta(started, None))
            .await
            .unwrap();
        log_con_mtime(&core, &a, started + 100);
        core.write_launch_record(&b, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&core, &b, started + 200);
        let terminada = LaunchRecord {
            started_at: started,
            pid: None,
            running: false,
            ended_at: Some(started + 50),
            stop_requested: false,
        };
        core.write_launch_record(&cerrada, &terminada)
            .await
            .unwrap();
        log_con_mtime(&core, &cerrada, started + 900);

        assert_eq!(core.reconcile_sessions().await.unwrap(), 2);
        assert_eq!(core.get_instance(&a).await.unwrap().playtime_seconds, 100);
        assert_eq!(core.get_instance(&b).await.unwrap().playtime_seconds, 200);
        // La que ya estaba cerrada no se toca ni suma otra vez.
        assert_eq!(
            core.get_instance(&cerrada).await.unwrap().playtime_seconds,
            0
        );
        assert_eq!(
            core.last_launch(&cerrada).await.unwrap().unwrap(),
            terminada
        );
    }

    /// Un proceso vivo cuya línea de comandos lleva el `--gameDir` de la instancia
    /// cuenta como partida abierta, y deja de contar al terminar. Solo en Unix:
    /// hace falta un proceso que espere con un argumento arbitrario, y con `sh`
    /// es trivial; en Windows `cmd /C` mezcla los argumentos en una sola línea.
    #[cfg(unix)]
    #[tokio::test]
    async fn el_juego_vivo_bloquea_y_al_morir_se_reconcilia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        let child = juego_vivo(&game_dir);
        let started = now_secs() - 60;
        // Un registro ya cerrado no cuenta aunque su pid siga vivo con el game_dir.
        let cerrada = LaunchRecord {
            running: false,
            ended_at: Some(started + 1),
            ..abierta(started, Some(child.0.id()))
        };
        core.write_launch_record(&id, &cerrada).await.unwrap();
        assert!(
            !core.is_instance_running(&id).await,
            "un registro cerrado no está en marcha"
        );
        core.write_launch_record(&id, &abierta(started, Some(child.0.id())))
            .await
            .unwrap();

        let vivo = core.is_instance_running(&id).await;
        let cerradas = core.reconcile_sessions().await.unwrap();
        drop(child);
        assert!(vivo);
        assert_eq!(cerradas, 0, "no se cierra una partida en marcha");
        assert!(core.last_launch(&id).await.unwrap().unwrap().running);

        assert!(!core.is_instance_running(&id).await);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
    }

    // --- como mucho una partida viva por instancia ----------------------------------------

    use crate::launch::{GameInfo, LaunchOptions};

    /// `kind()` del error de lanzar (en estos tests nunca llega a abrir el juego:
    /// sin cuenta ni versión instalada falla al preparar).
    async fn lanzar(core: &Core, id: &str) -> String {
        match core.launch(id, LaunchOptions::default()).await {
            Err(e) => e.kind().to_owned(),
            Ok(g) => panic!("no debería lanzar: {g:?}"),
        }
    }

    async fn en_memoria(core: &Core, game_id: u64, instance_id: &str) {
        let info = GameInfo {
            game_id,
            instance_id: instance_id.into(),
            pid: None,
            started_at: 0,
        };
        core.inner.games.lock().await.insert(game_id, info);
    }

    /// Lo que dejan `shard launch --detach`, otra CLI o una sesión anterior de la
    /// app: la partida sigue viva pero este proceso no la vigila.
    #[cfg(unix)]
    #[tokio::test]
    async fn no_se_lanza_la_instancia_con_la_partida_viva_de_otro_proceso() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        let hijo = juego_vivo(&game_dir);
        let registro = abierta(now_secs() - 30, Some(hijo.0.id()));
        core.write_launch_record(&id, &registro).await.unwrap();

        assert_eq!(lanzar(&core, &id).await, "instance_running");
        // Ni se pisa el registro de la primera partida ni se le toca el tiempo.
        assert_eq!(core.last_launch(&id).await.unwrap().unwrap(), registro);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
        // Otra instancia no se ve afectada.
        let otra = nueva_instancia(&core, "Otra").await;
        assert_ne!(lanzar(&core, &otra).await, "instance_running");

        // Con el juego cerrado se puede volver a jugar (falla después, al preparar).
        drop(hijo);
        assert_ne!(lanzar(&core, &id).await, "instance_running");
    }

    /// «Permitir varias partidas» es para instancias distintas, no para abrir
    /// dos veces la misma sobre la misma carpeta `game/`.
    #[tokio::test]
    async fn varias_partidas_permitidas_no_incluye_la_misma_instancia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva_instancia(&core, "A").await;
        let b = nueva_instancia(&core, "B").await;
        core.update_settings(|s| s.allow_multiple_games = true)
            .await
            .unwrap();
        en_memoria(&core, 1, &a).await;

        assert_eq!(lanzar(&core, &a).await, "instance_running");
        assert_ne!(lanzar(&core, &b).await, "instance_running");

        // Sin el ajuste, cualquier lanzamiento espera a que acabe la partida.
        core.update_settings(|s| s.allow_multiple_games = false)
            .await
            .unwrap();
        assert_eq!(lanzar(&core, &b).await, "game_already_running");
    }

    #[derive(Debug, Clone)]
    enum Paso {
        /// La vigila este proceso.
        EnMemoria(usize),
        Termina(usize),
        /// Registro abierto de un proceso que ya murió.
        RegistroHuerfano(usize),
        RegistroCerrado(usize),
        Reconciliar,
    }

    fn paso() -> impl proptest::strategy::Strategy<Value = Paso> {
        use proptest::prelude::*;
        prop_oneof![
            (0..2usize).prop_map(Paso::EnMemoria),
            (0..2usize).prop_map(Paso::Termina),
            (0..2usize).prop_map(Paso::RegistroHuerfano),
            (0..2usize).prop_map(Paso::RegistroCerrado),
            Just(Paso::Reconciliar),
        ]
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(24))]

        /// Con varias partidas permitidas, lanzar una instancia falla con
        /// `instance_running` si y solo si `is_instance_running` dice que está
        /// abierta, sea cual sea la historia de partidas y registros.
        #[test]
        fn lanzar_falla_si_y_solo_si_la_instancia_esta_en_marcha(
            pasos in proptest::collection::vec(paso(), 0..12),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                core.update_settings(|s| s.allow_multiple_games = true).await.unwrap();
                let ids = [nueva_instancia(&core, "A").await, nueva_instancia(&core, "B").await];
                for (n, p) in pasos.iter().enumerate() {
                    match *p {
                        Paso::EnMemoria(i) => en_memoria(&core, n as u64, &ids[i]).await,
                        Paso::Termina(i) => {
                            core.inner.games.lock().await.retain(|_, g| g.instance_id != ids[i]);
                        }
                        Paso::RegistroHuerfano(i) => {
                            core.write_launch_record(&ids[i], &abierta(now_secs() - 5, Some(NO_EXISTE))).await.unwrap();
                        }
                        Paso::RegistroCerrado(i) => {
                            let r = LaunchRecord { running: false, ended_at: Some(now_secs()), ..abierta(now_secs() - 5, None) };
                            core.write_launch_record(&ids[i], &r).await.unwrap();
                        }
                        Paso::Reconciliar => {
                            core.reconcile_sessions().await.unwrap();
                        }
                    }
                    for id in &ids {
                        let abierta = core.is_instance_running(id).await;
                        let kind = lanzar(&core, id).await;
                        proptest::prop_assert_eq!(
                            kind == "instance_running",
                            abierta,
                            "{:?} tras {:?}: lanzar dio {}", id, &pasos[..=n], kind
                        );
                    }
                }
                Ok(())
            })?;
        }
    }

    // --- el tiempo de cada partida se suma una sola vez -----------------------------------

    /// Otro proceso sobre los mismos datos (`shard` mientras la app está abierta).
    async fn otro_proceso(dir: &Path) -> Core {
        core(dir).await
    }

    /// El juego termina y dos procesos lo ven: el que lo vigila (`a`) y otro que
    /// reconcilia (`b`), en cualquier orden. El tiempo entra una sola vez.
    #[tokio::test]
    async fn el_tiempo_de_una_partida_se_suma_una_sola_vez_en_cualquier_orden() {
        for vigilante_primero in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let a = core(dir.path()).await;
            let b = otro_proceso(dir.path()).await;
            let id = nueva_instancia(&a, "X").await;
            let started = now_secs() - 600;
            a.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
                .await
                .unwrap();
            log_con_mtime(&a, &id, started + 100);

            if vigilante_primero {
                a.end_watched_session(&id, Some(NO_EXISTE), started, 100)
                    .await;
                assert_eq!(
                    b.reconcile_sessions().await.unwrap(),
                    0,
                    "ya estaba cerrada"
                );
            } else {
                // `b` la ve muerta antes de que `a` termine de vaciar los logs.
                assert_eq!(b.reconcile_sessions().await.unwrap(), 1);
                a.end_watched_session(&id, Some(NO_EXISTE), started, 100)
                    .await;
            }
            let i = a.get_instance(&id).await.unwrap();
            assert_eq!(
                i.playtime_seconds, 100,
                "vigilante_primero={vigilante_primero}"
            );
            assert!(!a.last_launch(&id).await.unwrap().unwrap().running);
        }
    }

    /// Dos reconciliaciones a la vez en este proceso (el sondeo de la UI y un
    /// lanzamiento) ven la misma partida muerta: su tiempo entra una sola vez.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn dos_reconciliaciones_a_la_vez_suman_una_sola_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        for n in 0..50 {
            let id = nueva_instancia(&core, &format!("X{n}")).await;
            let started = now_secs() - 600;
            core.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
                .await
                .unwrap();
            log_con_mtime(&core, &id, started + 100);

            let ids = [id.clone()];
            let (a, b) = tokio::join!(core.reconcile_sessions(), core.reconcile_instances(&ids));
            assert_eq!(
                core.get_instance(&id).await.unwrap().playtime_seconds,
                100,
                "vuelta {n}"
            );
            assert_eq!(a.unwrap() + b.unwrap(), 1, "vuelta {n}: se cierra una vez");
        }
    }

    /// Parada de un test en `reconcile`, tras leer el registro abierto de la
    /// instancia y antes de mirar si su partida sigue en memoria.
    struct Pausa {
        llego: tokio::sync::oneshot::Sender<()>,
        sigue: tokio::sync::oneshot::Receiver<()>,
    }

    /// Por carpeta de instancia: cada test usa la suya y no frena a los demás.
    static PAUSAS: std::sync::Mutex<Vec<(std::path::PathBuf, Pausa)>> =
        std::sync::Mutex::new(Vec::new());

    /// Igual que `PAUSAS`, pero antes de volver a leer el registro con el candado tomado.
    static PAUSAS_ANTES: std::sync::Mutex<Vec<(std::path::PathBuf, Pausa)>> =
        std::sync::Mutex::new(Vec::new());

    async fn parar(pausas: &std::sync::Mutex<Vec<(std::path::PathBuf, Pausa)>>, dir: &Path) {
        let pausa = {
            let mut pausas = pausas.lock().unwrap();
            pausas
                .iter()
                .position(|(d, _)| d == dir)
                .map(|i| pausas.swap_remove(i).1)
        };
        if let Some(p) = pausa {
            let _ = p.llego.send(());
            let _ = p.sigue.await;
        }
    }

    pub(super) async fn pausa(dir: &Path) {
        parar(&PAUSAS, dir).await;
    }

    pub(super) async fn pausa_antes_de_releer(dir: &Path) {
        parar(&PAUSAS_ANTES, dir).await;
    }

    /// Otro proceso cierra la partida entre la lectura en bloque y la relectura con
    /// el candado: reconciliar no la suma otra vez ni pisa su registro.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn un_registro_cerrado_tras_la_lectura_en_bloque_no_se_suma_otra_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&core, &id, started + 100);
        let (llego, llego_rx) = tokio::sync::oneshot::channel();
        let (sigue_tx, sigue) = tokio::sync::oneshot::channel();
        PAUSAS_ANTES
            .lock()
            .unwrap()
            .push((core.instance_dir(&id).unwrap(), Pausa { llego, sigue }));

        let reconcilia = tokio::spawn({
            let core = core.clone();
            async move { core.reconcile_sessions().await.unwrap() }
        });
        llego_rx.await.unwrap();
        let mut cerrado = abierta(started, Some(NO_EXISTE));
        cerrado.running = false;
        cerrado.ended_at = Some(started + 50);
        core.write_launch_record(&id, &cerrado).await.unwrap();
        sigue_tx.send(()).unwrap();

        assert_eq!(reconcilia.await.unwrap(), 0);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
        assert_eq!(
            core.last_launch(&id).await.unwrap().unwrap().ended_at,
            Some(started + 50)
        );
    }

    /// El vigilante cierra la partida y la saca de memoria justo después de que
    /// una reconciliación lea su registro abierto: el tiempo entra una sola vez.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn el_vigilante_y_una_reconciliacion_a_la_vez_suman_una_sola_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&core, &id, started + 100);
        en_memoria(&core, 1, &id).await;
        let (llego, llego_rx) = tokio::sync::oneshot::channel();
        let (sigue_tx, sigue) = tokio::sync::oneshot::channel();
        PAUSAS
            .lock()
            .unwrap()
            .push((core.instance_dir(&id).unwrap(), Pausa { llego, sigue }));

        let reconcilia = tokio::spawn({
            let (core, ids) = (core.clone(), [id.clone()]);
            async move { core.reconcile_instances(&ids).await.unwrap() }
        });
        llego_rx.await.unwrap();
        let mut vigilante = tokio::spawn({
            let (core, id) = (core.clone(), id.clone());
            async move {
                core.end_watched_session(&id, Some(NO_EXISTE), started, 100)
                    .await;
                core.inner.games.lock().await.remove(&1);
            }
        });
        // Si nada lo frena, el vigilante termina aquí; si espera a la
        // reconciliación, termina después.
        let termino =
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut vigilante).await;
        sigue_tx.send(()).unwrap();
        reconcilia.await.unwrap();
        match termino {
            Ok(r) => r.unwrap(),
            Err(_) => vigilante.await.unwrap(),
        }
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 100);
        assert!(!core.last_launch(&id).await.unwrap().unwrap().running);
    }

    /// Quién cierra la partida en este proceso.
    #[derive(Debug, Clone, Copy)]
    enum Cierre {
        /// `reconcile_sessions` (arranque, lanzamiento).
        Todas,
        /// `reconcile_instances` (sondeo de la UI, lanzamiento).
        Instancia,
        /// La tarea que vigila el juego: cierra y luego lo saca de memoria.
        Vigilante,
    }

    /// De 2 a 6 cierres; como mucho un vigilante, que solo hay uno por partida.
    fn cierres() -> impl proptest::strategy::Strategy<Value = Vec<Cierre>> {
        use proptest::prelude::*;
        (
            proptest::collection::vec(any::<bool>(), 2..=6),
            proptest::option::of(0..6usize),
        )
            .prop_map(|(todas, vigilante)| {
                let mut v: Vec<_> = todas
                    .into_iter()
                    .map(|t| if t { Cierre::Todas } else { Cierre::Instancia })
                    .collect();
                if let Some(k) = vigilante {
                    let k = k % v.len();
                    v[k] = Cierre::Vigilante;
                }
                v
            })
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(32))]

        /// Varias tareas de este proceso cierran a la vez la misma partida
        /// muerta: el tiempo de juego sube una sola vez.
        #[test]
        fn cierres_a_la_vez_suman_una_sola_vez(cierres in cierres()) {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let id = nueva_instancia(&core, "X").await;
                let started = now_secs() - 600;
                core.write_launch_record(&id, &abierta(started, Some(NO_EXISTE))).await.unwrap();
                log_con_mtime(&core, &id, started + 100);
                if cierres.iter().any(|c| matches!(c, Cierre::Vigilante)) {
                    en_memoria(&core, 1, &id).await;
                }
                let salida = Arc::new(tokio::sync::Barrier::new(cierres.len()));
                let tareas: Vec<_> = cierres
                    .iter()
                    .map(|&c| {
                        let (core, id, salida) = (core.clone(), id.clone(), salida.clone());
                        tokio::spawn(async move {
                            salida.wait().await;
                            match c {
                                Cierre::Todas => {
                                    core.reconcile_sessions().await.unwrap();
                                }
                                Cierre::Instancia => {
                                    core.reconcile_instances(&[id]).await.unwrap();
                                }
                                Cierre::Vigilante => {
                                    core.end_watched_session(&id, Some(NO_EXISTE), started, 100).await;
                                    core.inner.games.lock().await.remove(&1);
                                }
                            }
                        })
                    })
                    .collect();
                for t in tareas {
                    t.await.unwrap();
                }
                proptest::prop_assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 100);
                proptest::prop_assert!(!core.last_launch(&id).await.unwrap().unwrap().running);
                Ok(())
            })?;
        }
    }

    /// Marcas de tiempo: los extremos de i64 y valores cualquiera.
    fn marca() -> impl proptest::strategy::Strategy<Value = i64> {
        use proptest::prelude::*;
        prop_oneof![
            Just(i64::MIN),
            Just(-1),
            Just(0),
            Just(1),
            Just(i64::MAX),
            any::<i64>(),
        ]
    }

    /// Fecha de modificación de un log que los tres sistemas de archivos
    /// representan (hasta el año 9999; `SystemTime` en Windows se desborda antes
    /// que un i64). Los extremos de i64 ya entran por el JSON del registro.
    fn marca_de_log() -> impl proptest::strategy::Strategy<Value = i64> {
        use proptest::prelude::*;
        prop_oneof![
            Just(-1),
            Just(0),
            Just(1),
            Just(253_402_300_799),
            -1i64..=253_402_300_799,
        ]
    }

    /// Tiempo de juego u64 con los extremos incluidos.
    fn segundos() -> impl proptest::strategy::Strategy<Value = u64> {
        use proptest::prelude::*;
        prop_oneof![
            Just(0),
            Just(1),
            Just(u64::MAX - 1),
            Just(u64::MAX),
            any::<u64>()
        ]
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(48))]

        /// Sumar una sesión a un contador cualquiera (p. ej. importado con
        /// `u64::MAX`) ni entra en pánico ni lo hace retroceder.
        #[test]
        fn sumar_una_sesion_no_desborda_ni_decrece(antes in segundos(), sumar in segundos()) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let id = nueva_instancia(&core, "X").await;
                core.update_instance(&id, |i| i.playtime_seconds = antes).await.unwrap();
                let despues = core.record_play_session(&id, sumar).await.unwrap().playtime_seconds;
                proptest::prop_assert!(despues >= antes);
                proptest::prop_assert_eq!(despues, antes.saturating_add(sumar));
                Ok(())
            })?;
        }

        /// Un `.last_launch.json` con marcas extremas no hace entrar en pánico a
        /// `reconcile` ni al cierre del vigilante, y lo sumado nunca decrece.
        #[test]
        fn marcas_extremas_no_desbordan_al_cerrar(
            started in marca(),
            ended in proptest::option::of(marca()),
            running in proptest::bool::ANY,
            antes in segundos(),
            segs in segundos(),
            log in marca_de_log(),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let id = nueva_instancia(&core, "X").await;
                core.update_instance(&id, |i| i.playtime_seconds = antes).await.unwrap();
                let registro = LaunchRecord { started_at: started, pid: None, running, ended_at: ended, stop_requested: false };
                core.write_launch_record(&id, &registro).await.unwrap();
                if log >= 0 {
                    log_con_mtime(&core, &id, log);
                }
                core.reconcile_sessions().await.unwrap();
                let tras_reconciliar = core.get_instance(&id).await.unwrap().playtime_seconds;
                proptest::prop_assert!(tras_reconciliar >= antes);
                core.end_watched_session(&id, None, started, segs).await;
                let tras_cerrar = core.get_instance(&id).await.unwrap().playtime_seconds;
                proptest::prop_assert!(tras_cerrar >= tras_reconciliar);
                Ok(())
            })?;
        }
    }

    #[tokio::test]
    async fn el_vigilante_suma_y_cierra_su_partida() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 120;
        core.write_launch_record(&id, &abierta(started, Some(7)))
            .await
            .unwrap();
        core.end_watched_session(&id, Some(7), started, 120).await;
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 120);
        let r = core.last_launch(&id).await.unwrap().unwrap();
        assert!(!r.running && r.ended_at.is_some());
    }

    /// Sin registro de la partida (no se pudo escribir al lanzar) y con el de una
    /// anterior, el tiempo de la que se vigiló no se pierde.
    #[tokio::test]
    async fn sin_registro_propio_el_vigilante_suma_igual() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 5;
        core.end_watched_session(&id, Some(7), started, 50).await;
        core.write_launch_record(&id, &abierta(started - 100, Some(8)))
            .await
            .unwrap();
        core.end_watched_session(&id, Some(7), started, 25).await;
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 75);
        assert!(
            core.last_launch(&id).await.unwrap().unwrap().running,
            "el registro ajeno no se toca"
        );
    }

    /// Otro proceso reconcilia la partida (pid muerto) y relanza la instancia:
    /// el registro ya es de la partida nueva. Cuando el vigilante de la primera
    /// llega, su tiempo ya está sumado y el registro nuevo no se toca.
    #[tokio::test]
    async fn si_otro_proceso_reconcilia_y_relanza_el_vigilante_no_suma_otra_vez() {
        let dir = tempfile::tempdir().unwrap();
        let a = core(dir.path()).await;
        let b = otro_proceso(dir.path()).await;
        let id = nueva_instancia(&a, "X").await;
        let started = now_secs() - 600;
        a.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&a, &id, started + 100);

        assert_eq!(b.reconcile_sessions().await.unwrap(), 1);
        let nueva = abierta(now_secs() - 10, Some(NO_EXISTE - 1));
        b.write_launch_record(&id, &nueva).await.unwrap();
        a.end_watched_session(&id, Some(NO_EXISTE), started, 100)
            .await;

        assert_eq!(a.get_instance(&id).await.unwrap().playtime_seconds, 100);
        assert_eq!(a.last_launch(&id).await.unwrap().unwrap(), nueva);
    }

    /// Si el otro proceso la cerró sin log que medir (juego sin log4j, o que
    /// cayó antes de escribirlo) sumó 0 s: el vigilante aporta lo que midió.
    #[tokio::test]
    async fn si_otro_proceso_la_cerro_sin_log_el_vigilante_suma_lo_medido() {
        let dir = tempfile::tempdir().unwrap();
        let a = core(dir.path()).await;
        let b = otro_proceso(dir.path()).await;
        let id = nueva_instancia(&a, "X").await;
        let started = now_secs() - 600;
        a.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();

        assert_eq!(b.reconcile_sessions().await.unwrap(), 1);
        assert_eq!(a.get_instance(&id).await.unwrap().playtime_seconds, 0);
        a.end_watched_session(&id, Some(NO_EXISTE), started, 100)
            .await;
        assert_eq!(a.get_instance(&id).await.unwrap().playtime_seconds, 100);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn lista_las_partidas_vivas_que_este_proceso_no_vigila() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let viva = nueva_instancia(&core, "Viva").await;
        let propia = nueva_instancia(&core, "Propia").await;
        let muerta = nueva_instancia(&core, "Muerta").await;
        let cerrada = nueva_instancia(&core, "Cerrada").await;
        let _sin_registro = nueva_instancia(&core, "Sin registro").await;
        let hijo = juego_vivo(&core.instance_game_dir(&viva).unwrap());
        let hijo_propio = juego_vivo(&core.instance_game_dir(&propia).unwrap());
        let started = now_secs() - 60;
        core.write_launch_record(&viva, &abierta(started, Some(hijo.0.id())))
            .await
            .unwrap();
        core.write_launch_record(&propia, &abierta(started, Some(hijo_propio.0.id())))
            .await
            .unwrap();
        en_memoria(&core, 1, &propia).await;
        core.write_launch_record(&muerta, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        let fin = LaunchRecord {
            running: false,
            ended_at: Some(started + 1),
            ..abierta(started, Some(hijo.0.id()))
        };
        core.write_launch_record(&cerrada, &fin).await.unwrap();

        assert_eq!(
            core.external_running_instances().await.unwrap(),
            std::slice::from_ref(&viva)
        );
        drop(hijo);
        assert!(core.external_running_instances().await.unwrap().is_empty());
    }

    /// El sondeo de la UI (cada pocos segundos, para siempre) no depende de que
    /// los `instance.json` se puedan leer: un archivo roto no lo frena.
    #[cfg(unix)]
    #[tokio::test]
    async fn el_sondeo_de_partidas_ajenas_ignora_archivos_rotos_y_sueltos() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let viva = nueva_instancia(&core, "Viva").await;
        let rota = nueva_instancia(&core, "Rota").await;
        let hijo = juego_vivo(&core.instance_game_dir(&viva).unwrap());
        core.write_launch_record(&viva, &abierta(now_secs() - 60, Some(hijo.0.id())))
            .await
            .unwrap();
        std::fs::write(
            core.instance_dir(&rota).unwrap().join("instance.json"),
            "{ esto no es json",
        )
        .unwrap();
        // Un archivo suelto en la carpeta de instancias tampoco cuenta.
        std::fs::write(core.paths().instances_dir().join("suelto.txt"), "x").unwrap();

        assert_eq!(core.external_running_instances().await.unwrap(), [viva]);
    }

    /// Una carpeta sin `instance.json` (a medio importar, suelta) no es una
    /// instancia: su registro ilegible no frena a las demás.
    #[tokio::test]
    async fn reconciliar_ignora_las_carpetas_que_no_son_instancias() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&core, &id, started + 100);
        let raiz = core.paths().instances_dir();
        std::fs::create_dir_all(raiz.join("huerfana")).unwrap();
        std::fs::write(raiz.join("huerfana/.last_launch.json"), "{ no es json").unwrap();
        std::fs::write(raiz.join("suelto.txt"), "x").unwrap();

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 100);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
    }

    /// Lanzar una instancia no cierra las partidas huérfanas de las demás: eso
    /// lo hacen el arranque de la app, el sondeo y `instance list`, sin hacer
    /// esperar el lanzamiento.
    #[tokio::test]
    async fn lanzar_no_reconcilia_las_otras_instancias() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let x = nueva_instancia(&core, "X").await;
        let otra = nueva_instancia(&core, "Otra").await;
        let started = now_secs() - 600;
        core.write_launch_record(&otra, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&core, &otra, started + 100);

        assert_ne!(lanzar(&core, &x).await, "instance_running");
        assert!(core.last_launch(&otra).await.unwrap().unwrap().running);
        assert_eq!(core.get_instance(&otra).await.unwrap().playtime_seconds, 0);
        // El arranque o el sondeo sí la cierran, una sola vez.
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert_eq!(
            core.get_instance(&otra).await.unwrap().playtime_seconds,
            100
        );
    }

    /// Cómo está el registro de una instancia en los tests de propiedades.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Registro {
        Ausente,
        Ilegible,
        Cerrado,
        /// Abierto, sin pid.
        SinPid,
        /// Abierto, su proceso ya no existe.
        Muerto,
        /// Abierto, el pid lo usa otro programa.
        PidReutilizado,
        /// Abierto y su juego vive en otro proceso.
        Vivo,
        /// Abierto y su juego lo vigila este proceso.
        Propio,
    }

    impl Registro {
        /// Abierto y sin juego detrás: `reconcile` lo cierra.
        fn huerfano(self) -> bool {
            matches!(
                self,
                Registro::SinPid | Registro::Muerto | Registro::PidReutilizado
            )
        }
    }

    fn registro() -> impl proptest::strategy::Strategy<Value = Registro> {
        use proptest::prelude::*;
        prop_oneof![
            Just(Registro::Ausente),
            Just(Registro::Ilegible),
            Just(Registro::Cerrado),
            Just(Registro::SinPid),
            Just(Registro::Muerto),
            Just(Registro::PidReutilizado),
            Just(Registro::Vivo),
            Just(Registro::Propio),
        ]
    }

    /// Una instancia por registro, con procesos simulados (valen en todos los
    /// sistemas). Los huérfanos terminaron 100 s después de empezar.
    async fn instancias_con_registros(
        core: &Core,
        mundo: &Mundo,
        registros: &[Registro],
    ) -> Vec<String> {
        let started = now_secs() - 600;
        let mut ids = Vec::new();
        for (n, r) in registros.iter().enumerate() {
            let id = nueva_instancia(core, &format!("I{n}")).await;
            let pid = 50_000 + n as u32;
            match r {
                Registro::Ausente => {}
                Registro::Ilegible => {
                    std::fs::write(
                        core.instance_dir(&id).unwrap().join(".last_launch.json"),
                        "{ no es json",
                    )
                    .unwrap();
                }
                Registro::Cerrado => {
                    let fin = LaunchRecord {
                        running: false,
                        ended_at: Some(started + 5),
                        ..abierta(started, Some(pid))
                    };
                    core.write_launch_record(&id, &fin).await.unwrap();
                }
                Registro::SinPid => core
                    .write_launch_record(&id, &abierta(started, None))
                    .await
                    .unwrap(),
                Registro::Muerto => core
                    .write_launch_record(&id, &abierta(started, Some(pid)))
                    .await
                    .unwrap(),
                Registro::PidReutilizado => {
                    mundo.pon(pid, Proceso::ConArgumentos { juego: false });
                    core.write_launch_record(&id, &abierta(started, Some(pid)))
                        .await
                        .unwrap();
                }
                Registro::Vivo | Registro::Propio => {
                    mundo.pon(pid, Proceso::ConArgumentos { juego: true });
                    core.write_launch_record(&id, &abierta(started, Some(pid)))
                        .await
                        .unwrap();
                    if *r == Registro::Propio {
                        en_memoria(core, n as u64, &id).await;
                    }
                }
            }
            if r.huerfano() {
                log_con_mtime(core, &id, started + 100);
            }
            ids.push(id);
        }
        ids
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(24))]

        /// El sondeo de la UI da exactamente las instancias con partida viva que
        /// este proceso no vigila, sea cual sea el estado de los registros
        /// (vivo, muerto, ilegible, ausente...).
        #[test]
        fn el_sondeo_devuelve_solo_las_partidas_vivas_ajenas(
            registros in proptest::collection::vec(registro(), 0..8),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let mundo = Mundo::nuevo();
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let ids = instancias_con_registros(&core, &mundo, &registros).await;
                let mut esperadas: Vec<String> = ids
                    .iter()
                    .zip(&registros)
                    .filter(|(_, r)| **r == Registro::Vivo)
                    .map(|(id, _)| id.clone())
                    .collect();
                esperadas.sort();
                assert_eq!(core.external_running_instances().await.unwrap(), esperadas);
            });
        }

        /// Reconciliar cierra cada partida huérfana una sola vez y no toca las
        /// vivas, las propias ni las cerradas. Con un registro ilegible
        /// `reconcile_sessions` falla (como siempre) y las demás se cierran
        /// pidiéndolas por su id.
        #[test]
        fn reconciliar_suma_cada_partida_huerfana_una_sola_vez(
            registros in proptest::collection::vec(registro(), 0..8),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let mundo = Mundo::nuevo();
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let ids = instancias_con_registros(&core, &mundo, &registros).await;
                let huerfanas = registros.iter().filter(|r| r.huerfano()).count();
                let legibles: Vec<String> = ids
                    .iter()
                    .zip(&registros)
                    .filter(|(_, r)| **r != Registro::Ilegible)
                    .map(|(id, _)| id.clone())
                    .collect();

                if registros.contains(&Registro::Ilegible) {
                    assert!(core.reconcile_sessions().await.is_err());
                    core.reconcile_instances(&legibles).await.unwrap();
                } else {
                    assert_eq!(core.reconcile_sessions().await.unwrap(), huerfanas);
                }
                // Nada más que cerrar, ni por todas ni por su id.
                assert_eq!(core.reconcile_instances(&legibles).await.unwrap(), 0);

                for (id, r) in ids.iter().zip(&registros) {
                    let jugado = core.get_instance(id).await.unwrap().playtime_seconds;
                    let abierta = core.last_launch(id).await.ok().flatten().is_some_and(|r| r.running);
                    let esperado = if r.huerfano() {
                        (100, false)
                    } else {
                        (0, matches!(r, Registro::Vivo | Registro::Propio))
                    };
                    assert_eq!((jugado, abierta), esperado, "{id}: {r:?}");
                }
            });
        }
    }

    // --- una partida recién lanzada no se cierra mientras arranca (#187) ------------------

    /// Procesos simulados del sistema mientras vive: sustituyen a los reales.
    struct Mundo;

    impl Mundo {
        fn nuevo() -> Self {
            SIMULADOS.with(|s| *s.borrow_mut() = Some(Default::default()));
            Mundo
        }

        fn pon(&self, pid: u32, p: Proceso) {
            SIMULADOS.with(|s| s.borrow_mut().as_mut().unwrap().insert(pid, p));
        }

        fn quita(&self, pid: u32) {
            SIMULADOS.with(|s| s.borrow_mut().as_mut().unwrap().remove(&pid));
        }
    }

    impl Drop for Mundo {
        fn drop(&mut self) {
            SIMULADOS.with(|s| *s.borrow_mut() = None);
        }
    }

    #[derive(Debug, Clone)]
    enum Evento {
        /// El proceso `p` (la app, otra CLI o el MCP) lanza la instancia si la ve
        /// libre. El juego abre sin argumentos legibles y después se escribe el registro.
        Lanza(usize),
        /// El juego vivo ya deja leer sus argumentos.
        Arranca,
        /// El juego vivo hace fork: un momento sin argumentos.
        Bifurca,
        Muere,
        /// Los vigilantes cierran las partidas que vieron terminar.
        Vigila,
        Reconcilia(usize),
        /// Un ciclo del sondeo de la UI en `p` (`ui::launch::Vigilante`).
        Sondea(usize),
        /// Otro programa ocupa el pid del último juego muerto; `legible`: con
        /// argumentos que se leen. Arrancó después que ese juego.
        Reutiliza(bool),
    }

    fn evento() -> impl proptest::strategy::Strategy<Value = Evento> {
        use proptest::prelude::*;
        prop_oneof![
            (0..2usize).prop_map(Evento::Lanza),
            Just(Evento::Arranca),
            Just(Evento::Bifurca),
            Just(Evento::Muere),
            Just(Evento::Vigila),
            (0..2usize).prop_map(Evento::Reconcilia),
            (0..2usize).prop_map(Evento::Sondea),
            any::<bool>().prop_map(Evento::Reutiliza),
        ]
    }

    struct Juego {
        pid: u32,
        started_at: i64,
        inicio: i64,
        de: usize,
        vivo: bool,
        cerrado: bool,
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(48))]

        /// Dos procesos sobre los mismos datos lanzan, reconcilian y sondean en
        /// cualquier orden mientras el juego arranca, vive y muere. En todo
        /// momento hay como mucho un juego vivo, su registro sigue abierto y cada
        /// proceso lo ve en marcha si y solo si vive o lo vigila él (I20, I26).
        #[test]
        fn la_partida_viva_no_se_cierra_ni_se_duplica(
            eventos in proptest::collection::vec(evento(), 0..16),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let mundo = Mundo::nuevo();
                let dir = tempfile::tempdir().unwrap();
                // Con varias partidas permitidas solo frena que la instancia esté en marcha.
                let a = core(dir.path()).await;
                a.update_settings(|s| s.allow_multiple_games = true).await.unwrap();
                let cores = [a, otro_proceso(dir.path()).await];
                let id = nueva_instancia(&cores[0], "X").await;
                let mut juegos: Vec<Juego> = Vec::new();
                let mut sondeos: [(Vec<String>, Vec<String>); 2] = Default::default();
                for (n, e) in eventos.iter().enumerate() {
                    let vivo = juegos.iter().position(|j| j.vivo);
                    match *e {
                        Evento::Lanza(p) => {
                            // `launch` de verdad hasta preparar (falla sin cuenta); después,
                            // lo que hace `launch_now` al abrir el juego.
                            if lanzar(&cores[p], &id).await != "instance_running" {
                                cores[p].reconcile_instances(std::slice::from_ref(&id)).await.unwrap();
                                let pid = 40_000 + n as u32;
                                let inicio = now_secs();
                                mundo.pon(pid, Proceso::SinArgumentos { inicio });
                                let started_at = now_secs();
                                let info = GameInfo { game_id: n as u64, instance_id: id.clone(), pid: Some(pid), started_at };
                                cores[p].inner.games.lock().await.insert(n as u64, info);
                                cores[p].write_launch_record(&id, &abierta(started_at, Some(pid))).await.unwrap();
                                juegos.push(Juego { pid, started_at, inicio, de: p, vivo: true, cerrado: false });
                            }
                        }
                        Evento::Arranca => {
                            if let Some(j) = vivo {
                                mundo.pon(juegos[j].pid, Proceso::ConArgumentos { juego: true });
                            }
                        }
                        Evento::Bifurca => {
                            if let Some(j) = vivo {
                                mundo.pon(juegos[j].pid, Proceso::SinArgumentos { inicio: juegos[j].inicio });
                            }
                        }
                        Evento::Muere => {
                            if let Some(j) = vivo {
                                mundo.quita(juegos[j].pid);
                                juegos[j].vivo = false;
                            }
                        }
                        Evento::Vigila => {
                            for j in juegos.iter_mut().filter(|j| !j.vivo && !j.cerrado) {
                                let core = &cores[j.de];
                                core.end_watched_session(&id, Some(j.pid), j.started_at, 1).await;
                                core.inner.games.lock().await.retain(|_, g| g.pid != Some(j.pid));
                                j.cerrado = true;
                            }
                        }
                        Evento::Reconcilia(p) => {
                            cores[p].reconcile_sessions().await.unwrap();
                        }
                        Evento::Sondea(p) => {
                            let ahora = cores[p].external_running_instances().await.unwrap();
                            let (vivas, muertas) = &mut sondeos[p];
                            let toca: Vec<String> = std::mem::take(muertas).into_iter().filter(|i| !ahora.contains(i)).collect();
                            *muertas = vivas.iter().filter(|i| !ahora.contains(i)).cloned().collect();
                            *vivas = ahora;
                            if !toca.is_empty() {
                                cores[p].reconcile_instances(&toca).await.unwrap();
                            }
                        }
                        Evento::Reutiliza(legible) => {
                            if let Some(j) = juegos.iter().rev().find(|j| !j.vivo) {
                                let otro = if legible {
                                    Proceso::ConArgumentos { juego: false }
                                } else {
                                    Proceso::SinArgumentos { inicio: j.started_at + 1 }
                                };
                                mundo.pon(j.pid, otro);
                            }
                        }
                    }
                    let vivos: Vec<&Juego> = juegos.iter().filter(|j| j.vivo).collect();
                    proptest::prop_assert!(vivos.len() <= 1, "dos juegos sobre la misma carpeta tras {:?}", &eventos[..=n]);
                    if let Some(j) = vivos.first() {
                        let r = cores[0].last_launch(&id).await.unwrap().unwrap();
                        proptest::prop_assert!(
                            r.running && r.pid == Some(j.pid),
                            "registro {:?} con el juego {} vivo tras {:?}", r, j.pid, &eventos[..=n]
                        );
                    }
                    for (p, core) in cores.iter().enumerate() {
                        let vigila = juegos.iter().any(|j| j.de == p && !j.cerrado);
                        proptest::prop_assert_eq!(
                            core.is_instance_running(&id).await,
                            !vivos.is_empty() || vigila,
                            "proceso {} tras {:?}", p, &eventos[..=n]
                        );
                    }
                }
                Ok(())
            })?;
        }
    }

    /// Otro proceso reconcilia y lanza justo después de abrirse el juego, cuando
    /// macOS aún no da sus argumentos: ni cierra el registro ni abre otro juego.
    #[tokio::test]
    async fn otro_proceso_no_cierra_ni_relanza_la_partida_que_arranca() {
        let mundo = Mundo::nuevo();
        let dir = tempfile::tempdir().unwrap();
        let a = core(dir.path()).await;
        let b = otro_proceso(dir.path()).await;
        let id = nueva_instancia(&a, "X").await;
        let started = now_secs();
        mundo.pon(4242, Proceso::SinArgumentos { inicio: started });
        let registro = abierta(started, Some(4242));
        a.write_launch_record(&id, &registro).await.unwrap();

        assert_eq!(
            b.reconcile_sessions().await.unwrap(),
            0,
            "cerró la partida que arranca"
        );
        assert_eq!(b.last_launch(&id).await.unwrap().unwrap(), registro);
        assert!(b.is_instance_running(&id).await);
        assert_eq!(
            b.external_running_instances().await.unwrap(),
            std::slice::from_ref(&id)
        );
        assert_eq!(lanzar(&b, &id).await, "instance_running");

        // El mismo pid sin argumentos, pero arrancado después o sin hora de
        // arranque, es otro programa.
        for inicio in [started + 1, 0] {
            mundo.pon(4242, Proceso::SinArgumentos { inicio });
            assert!(!b.is_instance_running(&id).await, "inicio {inicio}");
        }
        assert_eq!(b.reconcile_sessions().await.unwrap(), 1);
    }

    /// Un juego que terminó y nadie recogió (zombie) no cuenta, aunque arrancara
    /// a la hora de su registro.
    #[cfg(unix)]
    #[tokio::test]
    async fn el_juego_zombie_no_esta_en_marcha() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        // Termina enseguida y, sin `wait`, queda zombie hasta soltar `hijo`.
        let hijo = Hijo(
            std::process::Command::new("sh")
                .args(["-c", "exit 0"])
                .arg(&game_dir)
                .spawn()
                .unwrap(),
        );
        core.write_launch_record(&id, &abierta(now_secs(), Some(hijo.0.id())))
            .await
            .unwrap();

        let hasta = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while core.is_instance_running(&id).await {
            assert!(
                std::time::Instant::now() < hasta,
                "el zombie sigue contando como el juego"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        drop(hijo);
    }

    /// Con procesos de verdad: el juego abre y hace fork enseguida (en macOS, un
    /// rato sin argumentos legibles, #184) mientras otro proceso reconcilia y
    /// consulta en bucle. Nunca cierra el registro ni lo da por terminado.
    #[cfg(unix)]
    #[tokio::test]
    async fn el_juego_que_arranca_de_verdad_no_se_cierra() {
        use std::os::unix::process::CommandExt;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let a = core(dir.path()).await;
        let b = otro_proceso(dir.path()).await;
        let id = nueva_instancia(&a, "X").await;
        let game_dir = a.instance_game_dir(&id).unwrap();
        /// Mata el grupo entero (`sh` y su `sleep`) al soltarlo, aunque falle
        /// una aserción.
        struct Grupo(Hijo);
        impl Drop for Grupo {
            fn drop(&mut self) {
                // El grupo es el que creó este test.
                unsafe { libc::kill(-(self.0.0.id() as i32), libc::SIGKILL) };
            }
        }
        for vuelta in 0..5 {
            let hijo = Grupo(Hijo(
                std::process::Command::new("sh")
                    .args(["-c", "sleep 60; :"])
                    .arg(&game_dir)
                    .process_group(0)
                    .spawn()
                    .unwrap(),
            ));
            let registro = abierta(now_secs(), Some(hijo.0.0.id()));
            a.write_launch_record(&id, &registro).await.unwrap();

            let hasta = Instant::now() + Duration::from_millis(150);
            let mut consultas = 0;
            while Instant::now() < hasta {
                assert_eq!(
                    b.reconcile_sessions().await.unwrap(),
                    0,
                    "cerró la partida que arranca (vuelta {vuelta}, consulta {consultas})"
                );
                assert!(
                    b.is_instance_running(&id).await,
                    "la dio por terminada (vuelta {vuelta}, consulta {consultas})"
                );
                consultas += 1;
            }
            assert_eq!(b.last_launch(&id).await.unwrap().unwrap(), registro);
            drop(hijo);
        }
    }
}
