//! Record of the last game of each instance (`instances/<id>/.last_launch.json`).
//!
//! It serves two purposes: adding up the play time of games that ended without the
//! core seeing it (launcher closed during the game or `--detach`) and letting Doctor
//! look only at the crash reports of the last game.

use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::MutexGuard;

use crate::bedrock::host::Host;
use crate::bedrock::{EngineId, bol, engine_of, installed};
use crate::file_lock::{Busy, Turn, take_turn};
use crate::fsutil::{blocking, mtime_secs, now_secs, read_json, write_json};
use crate::instance::{GameVersion, Instance};
use crate::launch::{ask_to_close, kill_group};
use crate::launcher::Core;
use crate::{Error, Result};

pub(crate) const RECORD_FILE: &str = ".last_launch.json";

/// How long a game has to save and close before it is killed, like the user's own servers
/// (`hosting::process::DEFAULT_STOP_TIMEOUT`): a big modpack can take more than 20 s.
const SAVE_GRACE: Duration = Duration::from_secs(match (cfg!(test), cfg!(windows)) {
    (false, _) => 60,
    (true, false) => 1,
    // There `taskkill` asks, and it alone takes a good part of a second.
    (true, true) => 10,
});
/// How often it is asked again where that is harmless (Windows).
const ASK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 5000 });
/// How long BedrockOnLinux has to end after it was asked: its own limit is 20 s for the game
/// plus closing its Wine prefix (`HOLD_LIMIT_S`).
const BOL_GRACE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 45 });
/// How long to wait for another Shard that is deciding who asks (it writes one small file).
const LOCK_WAIT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 10_000 });
/// How long to wait for another Shard that is opening or closing a game, which takes
/// milliseconds. One that hangs does not stop the games of this one.
const TURN_WAIT: Duration = Duration::from_secs(10);
/// Longest game that is believed when only its dates are known: 30 days. Nobody plays that long
/// without closing it; what happens is that the clock was corrected meanwhile (a PC without a
/// battery starts in 1970), and there is no way to know how much of it was play time.
const MAX_ESTIMATE: u64 = 30 * 24 * 3600;
/// How long a killed game may take to disappear.
const KILL_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchRecord {
    pub started_at: i64,
    #[serde(default)]
    pub pid: Option<u32>,
    pub running: bool,
    #[serde(default)]
    pub ended_at: Option<i64>,
    /// Shard asked it to close (`stop_instance`, also from another process): the watcher that
    /// launched it does not report the signal as a failure, and nobody sends it a second one.
    #[serde(default)]
    pub stop_requested: bool,
    /// The Minecraft and the loader it was launched with. The records from before this field do
    /// not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameVersion>,
    /// How it ended, if whoever launched it saw it and Shard did not ask it to close, or if it was
    /// frozen. Without a crash report it is all the doctor has to know that the game did not close
    /// normally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<Ending>,
}

/// How the process of a game ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ending {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    /// The Unix signal that killed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    /// It did not respond: Shard asked it to close and had to kill it, or the player said so. The
    /// records from before this field do not say it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub froze: bool,
}

impl Ending {
    /// It closed by itself or something killed it, and not because the player left.
    pub fn is_failure(&self) -> bool {
        self.froze || self.signal.is_some() || self.code.is_some_and(|c| c != 0)
    }
}

/// What `stop_instance` did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoppedGame {
    pub instance_id: String,
    /// `false`: there was no running game that Shard could see (nothing was done).
    pub stopped: bool,
    pub pid: Option<u32>,
}

/// The game that `stop_instance` closes.
enum Partida {
    /// Watched by this process (its `game_id`): it is gone when its watcher removes it.
    Propia(u64),
    /// Opened by another process: it is gone when its process is. `inicio`: see [`inicio_de`].
    Ajena {
        game_dir: PathBuf,
        started_at: i64,
        inicio: Option<u64>,
    },
}

/// What a `stop_instance` has to do, among all those that stop the same game at once.
enum Turno {
    /// It asks the game to close. The lock is kept until the end if the record could not say so.
    Pide(Option<File>),
    /// Another one already asked, or the game just ended: it only waits.
    Espera,
    /// The record is no longer that open game: there is nothing to close.
    Terminada,
}

/// Locks the instance folder between processes, like `.run.lock` in `hosting`, but on the folder
/// itself: it needs no file, so it also works with a read-only or full disk. The system releases
/// it when the process ends, however it ends. Windows cannot lock a folder and does not need to:
/// there every stop repeats the request.
fn lock_instance(dir: &Path) -> std::result::Result<Option<File>, TryLockError> {
    if cfg!(windows) {
        return Ok(None);
    }
    let folder = File::open(dir).map_err(TryLockError::Error)?;
    folder.try_lock()?;
    Ok(Some(folder))
}

fn is_bol(inst: &Instance) -> bool {
    engine_of(&inst.game).ok() == Some(EngineId::BedrockOnLinux)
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

    /// The turn to change the game records, in this process and among those that share the data
    /// folder. Before `games` and `instances_lock`, never after. With `Busy` the caller decides
    /// whether to go on without the other processes.
    pub(crate) async fn sessions_turn(
        &self,
    ) -> (std::result::Result<Option<Turn>, Busy>, MutexGuard<'_, ()>) {
        let here = self.inner.sessions_lock.lock().await;
        let all = take_turn(self.paths().root(), "sessions", Some(TURN_WAIT)).await;
        if all.is_err() {
            tracing::warn!("another Shard does not finish changing the game records");
        }
        (all, here)
    }

    /// Saves how a watched game ended, in its own record: another process may have closed it
    /// already, or launched the instance again.
    pub(crate) async fn record_ending(
        &self,
        instance_id: &str,
        pid: Option<u32>,
        started_at: i64,
        ending: Ending,
    ) -> Result<()> {
        let _cierre = self.sessions_turn().await;
        self.record_ending_in_turn(instance_id, pid, started_at, ending)
            .await
    }

    /// `record_ending` for whoever already has the `sessions_turn`.
    async fn record_ending_in_turn(
        &self,
        instance_id: &str,
        pid: Option<u32>,
        started_at: i64,
        ending: Ending,
    ) -> Result<()> {
        match self.last_launch(instance_id).await? {
            Some(mut r) if r.pid == pid && r.started_at == started_at => {
                // What killed a frozen game may take a while: whoever sees it end then does not
                // know why.
                let froze = ending.froze || r.ending.is_some_and(|e| e.froze);
                r.ending = Some(Ending { froze, ..ending });
                self.write_launch_record(instance_id, &r).await
            }
            _ => Ok(()),
        }
    }

    /// The player says that the last game, the one of `started_at`, froze before it was closed:
    /// the doctor no longer counts it as played. It fails if the instance was opened again.
    pub async fn game_froze(&self, instance_id: &str, started_at: i64) -> Result<()> {
        let _cierre = self.sessions_turn().await;
        match self.last_launch(instance_id).await? {
            Some(mut r) if !r.running && r.started_at == started_at => {
                r.ending.get_or_insert_default().froze = true;
                self.write_launch_record(instance_id, &r).await
            }
            _ => Err(Error::InvalidInput(
                "the instance was opened again: that game is not its last one".into(),
            )),
        }
    }

    /// Closes the game that this process was watching and adds its time, only once.
    ///
    /// `started_at` and `pid` identify the game (they are those of its record) and
    /// `seconds` is what the watcher measured. While the logs were being flushed, another
    /// process may have seen it dead (`reconcile_sessions`): it closed it and added its
    /// estimate. If the record is still this game's, only what is missing to reach the
    /// measured value is added (with a missing log the estimate is 0 s). If that process
    /// already relaunched the instance, the record is the new game's and there is nothing
    /// to compare with: the estimate is taken as added.
    pub(crate) async fn end_watched_session(
        &self,
        instance_id: &str,
        pid: Option<u32>,
        started_at: i64,
        seconds: u64,
    ) {
        // With the lock held, `reconcile` still sees it in memory (it is removed afterwards)
        // or already finds the record closed. It also goes on without the turn: nobody else has
        // the measured time.
        let _cierre = self.sessions_turn().await;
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

    /// Marks the game as finished and returns the seconds left to add (`None`: everything
    /// is already added).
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
            // The record of this game never got written (there is an earlier one) or another
            // launch already replaced it, which can only happen after reconciling this one.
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
        // Closed by another process, which already added up to `ended_at`.
        let sumado = estimated_seconds(started_at, ended_at);
        Ok(Some(seconds.saturating_sub(sumado)).filter(|s| *s > 0))
    }

    /// Closes the running game of the instance, whether this process or another launched
    /// it (`launch --detach`, another CLI, the app). It asks the game to close, so it saves
    /// the world, and only kills its process group if it is still there after `SAVE_GRACE`:
    /// it can take a minute. BedrockOnLinux closes its own game, which may
    /// not save the last seconds of an open world, and is never killed. The
    /// game is marked as closed by Shard, so its watcher does not report it as a failure.
    ///
    /// It only closes a process that is the game of that instance (it carries its `game_dir` or,
    /// with BedrockOnLinux, started when the game did; the pid may have been reused). Without a game to see (or Bedrock opened
    /// by the Store, which leaves no pid) it returns `stopped: false`. If the game is still
    /// open at the end it fails with `instance_running`, and with `invalid_input` during a
    /// bisection: closing its test game would read as "this mod breaks the game".
    pub async fn stop_instance(&self, instance_id: &str) -> Result<StoppedGame> {
        self.stop_instance_on(&self.bedrock_host(), instance_id)
            .await
    }

    /// `stop_instance` with the system that the Bedrock engines see (the tests use a fake one).
    pub(crate) async fn stop_instance_on(
        &self,
        host: &Host,
        instance_id: &str,
    ) -> Result<StoppedGame> {
        let inst = self.get_instance(instance_id).await?;
        let id = inst.id.clone();
        if self.bisect_running(&id).await? {
            return Err(Error::InvalidInput(
                "a bisection is testing this instance: cancel it where it runs".into(),
            ));
        }
        let propia = self
            .inner
            .games
            .lock()
            .await
            .values()
            .find(|g| g.instance_id == id)
            .and_then(|g| Some((g.game_id, g.pid?, g.started_at)));
        if let Some((game_id, pid, started_at)) = propia {
            // Before asking: the watcher looks at the mark when it learns how it died.
            self.inner.stopped.lock().unwrap().insert(game_id);
            let partida = Partida::Propia(game_id);
            let turno = self.claim_stop(&id, &partida, pid, started_at).await?;
            let (asked, _lock) = match turno {
                Turno::Pide(lock) => (false, lock),
                Turno::Espera | Turno::Terminada => (true, None),
            };
            if self
                .close_game(host, &inst, &partida, (pid, started_at), asked)
                .await?
            {
                return Ok(StoppedGame {
                    instance_id: id,
                    stopped: true,
                    pid: Some(pid),
                });
            }
            // Without the mark, a later close of that game counts as its own. BoL keeps it:
            // `play` may end later because of what Shard asked, and it would show as a crash.
            if !is_bol(&inst) {
                self.inner.stopped.lock().unwrap().remove(&game_id);
                self.unmark_stop_requested(&id, pid, started_at).await;
            }
            return Err(Error::InstanceRunning(id));
        }
        let game_dir = self.instance_game_dir(&id)?;
        let viva = match self.last_launch(&id).await? {
            Some(r) if r.running => r
                .pid
                // The start goes first: if the pid changes hands in between, it is not that of the
                // other process.
                .map(|pid| (pid, inicio_de(pid)))
                .filter(|(pid, _)| record_alive(&r, *pid, &game_dir))
                .map(|(pid, inicio)| (r, pid, inicio)),
            _ => None,
        };
        let nada = || StoppedGame {
            instance_id: id.clone(),
            stopped: false,
            pid: None,
        };
        let Some((record, pid, inicio)) = viva else {
            return Ok(nada());
        };
        let partida = Partida::Ajena {
            game_dir,
            started_at: record.started_at,
            inicio,
        };
        let turno = self
            .claim_stop(&id, &partida, pid, record.started_at)
            .await?;
        let (asked, _lock) = match turno {
            Turno::Pide(lock) => (false, lock),
            Turno::Espera => (true, None),
            Turno::Terminada => return Ok(nada()),
        };
        // One that obeyed but whose process does not finish ending is not open: its watcher has to
        // find the mark when it does.
        let game = (pid, record.started_at);
        if !self.close_game(host, &inst, &partida, game, asked).await?
            && !self.game_gone(&partida, pid).await
        {
            // The signal did not arrive (no permission, or taskkill denied): without the mark, a
            // real close of that game will be reported as a failure.
            self.unmark_stop_requested(&id, pid, record.started_at)
                .await;
            return Err(Error::InstanceRunning(id));
        }
        // Its record is closed and its time added, as the watcher would do.
        if let Err(e) = self.reconcile_instances(std::slice::from_ref(&id)).await {
            tracing::warn!(error = %e, "could not close the record of the stopped game");
        }
        Ok(StoppedGame {
            instance_id: id,
            stopped: true,
            pid: Some(pid),
        })
    }

    /// Decides, also between processes, which `stop_instance` asks the game to close: the one
    /// that finds its record without the mark and writes it, with the instance folder locked.
    /// Whoever cannot write it (a read-only or full disk) asks as well and keeps the lock until
    /// the game closes: for the others, a lock that is not released is also "already asked".
    async fn claim_stop(
        &self,
        instance_id: &str,
        p: &Partida,
        pid: u32,
        started_at: i64,
    ) -> Result<Turno> {
        let dir = self.instance_dir(instance_id)?;
        let fin = tokio::time::Instant::now() + LOCK_WAIT;
        let lock = loop {
            let intento = lock_instance(&dir);
            // With the lock in hand too: another one may have closed it while this one waited.
            if self.game_gone(p, pid).await {
                return Ok(Turno::Espera);
            }
            match intento {
                Ok(lock) => break lock,
                Err(TryLockError::WouldBlock) => {
                    if tokio::time::Instant::now() >= fin {
                        return Ok(Turno::Espera);
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                // A file system without locks: the mark in the record is all there is.
                Err(TryLockError::Error(e)) => {
                    tracing::warn!(error = %e, "could not lock the instance to stop its game");
                    break None;
                }
            }
        };
        Ok(
            match self
                .mark_stop_requested(instance_id, pid, started_at, true)
                .await
            {
                Ok(Some(true)) => Turno::Espera,
                Ok(Some(false)) => Turno::Pide(None),
                // Its record could not be written when it was opened.
                Ok(None) if matches!(p, Partida::Propia(_)) => Turno::Pide(lock),
                Ok(None) => Turno::Terminada,
                Err(e) => {
                    tracing::warn!(error = %e, "could not mark the game as closed by Shard");
                    Turno::Pide(lock)
                }
            },
        )
    }

    /// Asks it to close (unless `asked`: somebody already did), waits, and only then kills.
    /// On Windows it asks in any case. `game`: its pid and when it started. `false` = still there.
    async fn close_game(
        &self,
        host: &Host,
        inst: &Instance,
        p: &Partida,
        game @ (pid, _): (u32, i64),
        asked: bool,
    ) -> Result<bool> {
        if is_bol(inst) {
            // It ignores `asked`: asking BoL twice is harmless and a retry needs it. SIGTERM
            // also reaches the game and closes it without saving, so it is the fallback: with
            // no window open yet, `play` ends at once. Never a kill: it would leave BoL's GPU
            // marker behind, and after a reboot BoL refuses to play.
            let cerrada = match installed(EngineId::BedrockOnLinux, host).await {
                Ok(d) => bol::close(&d).await,
                Err(_) => false,
            };
            if !cerrada {
                blocking(move || {
                    ask_to_close(pid);
                    Ok(())
                })
                .await?;
            }
            return Ok(self.wait_gone(p, pid, BOL_GRACE).await);
        }
        // Horizon takes a second SIGTERM as "now" and exits without saving. On Windows the
        // request is lost if the game has no window yet, and repeating it is harmless.
        if self.ask_and_wait(p, pid, !asked, cfg!(windows)).await? {
            return Ok(true);
        }
        self.kill_frozen(&inst.id, game).await?;
        Ok(self.wait_gone(p, pid, KILL_WAIT).await)
    }

    /// Kills the game that did not close, and saves that it was frozen. All of it in the same
    /// turn: whoever sees the game gone and closes its record already finds it there. One that
    /// ended by itself at the last moment was not frozen, even if its record is still open. Nor is
    /// one that the system does not let this process signal: nobody had asked it to close.
    async fn kill_frozen(&self, instance_id: &str, (pid, started_at): (u32, i64)) -> Result<()> {
        let game_dir = self.instance_game_dir(instance_id)?;
        let _cierre = self.sessions_turn().await;
        let froze = blocking(move || {
            let open = process_alive(pid, &game_dir, started_at) || game_in_group(pid, &game_dir);
            Ok(kill_group(pid) && open)
        })
        .await?;
        if froze {
            let ending = Ending {
                froze,
                ..Default::default()
            };
            self.record_ending_in_turn(instance_id, Some(pid), started_at, ending)
                .await
                .unwrap_or_else(|e| tracing::warn!(error = %e, "could not save that it froze"));
        }
        Ok(())
    }

    /// Waits up to `SAVE_GRACE` for the game to be gone, asking it to close first (`ask`) or
    /// first and every `ASK_EVERY` (`repeat`). `false` = still there.
    async fn ask_and_wait(&self, p: &Partida, pid: u32, ask: bool, repeat: bool) -> Result<bool> {
        let fin = tokio::time::Instant::now() + SAVE_GRACE;
        let mut ask = ask || repeat;
        loop {
            if ask {
                blocking(move || {
                    ask_to_close(pid);
                    Ok(())
                })
                .await?;
            }
            ask = repeat;
            let queda = fin.saturating_duration_since(tokio::time::Instant::now());
            if self.wait_gone(p, pid, queda.min(ASK_EVERY)).await {
                return Ok(true);
            }
            if tokio::time::Instant::now() >= fin {
                return Ok(false);
            }
        }
    }

    /// Waits up to `limit` for the game to be gone, also from the system. `false` = still there.
    async fn wait_gone(&self, p: &Partida, pid: u32, limit: Duration) -> bool {
        let fin = tokio::time::Instant::now() + limit;
        let acabando =
            || matches!(p, Partida::Ajena { inicio: Some(i), .. } if sigue_acabando(pid, *i));
        while !self.game_gone(p, pid).await || acabando() {
            if tokio::time::Instant::now() >= fin {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        true
    }

    async fn game_gone(&self, p: &Partida, pid: u32) -> bool {
        match p {
            Partida::Propia(game_id) => !self.inner.games.lock().await.contains_key(game_id),
            Partida::Ajena {
                game_dir,
                started_at,
                ..
            } => !process_alive(pid, game_dir, *started_at) && !game_in_group(pid, game_dir),
        }
    }

    /// Removes the mark of a game that could not be closed. If the record cannot be written, what
    /// matters is still that the game is open.
    async fn unmark_stop_requested(&self, instance_id: &str, pid: u32, started_at: i64) {
        if let Err(e) = self
            .mark_stop_requested(instance_id, pid, started_at, false)
            .await
        {
            tracing::warn!(error = %e, "could not remove the mark of the game that is still open");
        }
    }

    /// Sets or removes the requested-stop mark in the record of the game opened at
    /// `started_at` with `pid`. It rereads the record right before writing and does not
    /// touch it if it is no longer that open game: this way it does not reopen one that
    /// the watcher just closed. Returns the mark it had, or `None` if it did not touch it.
    async fn mark_stop_requested(
        &self,
        instance_id: &str,
        pid: u32,
        started_at: i64,
        value: bool,
    ) -> Result<Option<bool>> {
        let _cierre = self.sessions_turn().await;
        match self.last_launch(instance_id).await? {
            Some(mut r) if r.running && r.pid == Some(pid) && r.started_at == started_at => {
                let antes = std::mem::replace(&mut r.stop_requested, value);
                if antes != value {
                    self.write_launch_record(instance_id, &r).await?;
                }
                Ok(Some(antes))
            }
            _ => Ok(None),
        }
    }

    /// `true` if `stop_instance` closed this game from another process (the one with
    /// `pid` opened at `started_at`).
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

    /// `true` if there is an open game of the instance: launched by this process or,
    /// according to `.last_launch.json`, by another (`--detach`, another CLI, the app).
    pub async fn is_instance_running(&self, instance_id: &str) -> bool {
        self.watched_here(instance_id).await || self.recorded_running(instance_id).await
    }

    /// Instances with a live game that this process does not watch: those of another
    /// process or of an earlier app session. They do not arrive as events, so the UI
    /// queries them every few seconds: it only looks at folder names and their
    /// `.last_launch.json`, without reading or parsing the `instance.json` files (and
    /// without warning about broken ones).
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
                .is_some_and(|pid| record_alive(&record, pid, &game_dir))
            {
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// The open records (`running`) of all the folders in `instances/`, read in a single
    /// jump to the blocking pool: with hundreds of instances, one `tokio::fs` `await` per
    /// file costs more than reading it. An absent or unreadable record does not count as open.
    async fn registros_abiertos(&self) -> Result<Vec<(String, LaunchRecord)>> {
        let dir = self.paths().instances_dir();
        let leidos = blocking(move || leer_registros_de(&dir)).await?;
        Ok(leidos
            .into_iter()
            .filter_map(|(id, r)| Some((id, r.ok().flatten().filter(|r| r.running)?)))
            .collect())
    }

    /// Ids of the instances with a game watched by this process.
    pub(crate) async fn ids_vigilados(&self) -> std::collections::HashSet<String> {
        self.inner
            .games
            .lock()
            .await
            .values()
            .map(|g| g.instance_id.clone())
            .collect()
    }

    /// The `.last_launch.json` of several instances, in the order of `ids`, read in a
    /// single jump to the blocking pool. Each as `last_launch` would give it.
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

    /// `.last_launch.json` says it is still open and its process exists.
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
                .is_some_and(|pid| record_alive(&record, pid, &game_dir))
    }

    /// Adds the time of the games that were left open in the record and whose process no
    /// longer exists. The end is estimated from the last write of the game log. Returns
    /// how many were closed.
    pub async fn reconcile_sessions(&self) -> Result<usize> {
        self.reconcile(None).await
    }

    /// Like `reconcile_sessions`, but only for the given instances. The UI poll uses it
    /// to avoid touching a game that just died: its CLI watcher is closing it
    /// (`end_watched_session`) and adding at the same time would count the time twice.
    pub async fn reconcile_instances(&self, ids: &[String]) -> Result<usize> {
        self.reconcile(Some(ids)).await
    }

    async fn reconcile(&self, only: Option<&[String]>) -> Result<usize> {
        // Whole thing under the turn: another reconciliation or the watcher closing the same
        // game at the same time would add it twice, and the record of a game that another process
        // opens meanwhile would be lost. Each record is reread with the turn already held.
        let turn = self.sessions_turn().await;
        if turn.0.is_err() {
            // The records stay open: the next time closes them.
            return Ok(0);
        }
        self.reconcile_in_turn(only).await
    }

    /// `reconcile` for whoever already has the `sessions_turn`.
    pub(crate) async fn reconcile_in_turn(&self, only: Option<&[String]>) -> Result<usize> {
        // A single jump to the blocking pool to look at all the records; only the open ones
        // (few) go through the slow path below.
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
                // It only matters if it is a readable instance: the other folders (stray, half
                // imported, with a broken `instance.json`) do not count.
                Err(e) if self.get_instance(&id).await.is_ok() => return Err(e),
                Err(_) => continue,
            }
            let Ok(inst) = self.get_instance(&id).await else {
                continue;
            };
            // It may have changed since the read above (where there are no turns).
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
            // Those that this process watches are closed by its task when it finishes.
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
            // The `play` of BedrockOnLinux does not carry the game folder: it is known by its start.
            // Not when it is opened again: the new record would replace this one without counting it.
            if only.is_none()
                && is_bol(&inst)
                && record
                    .pid
                    .is_some_and(|pid| started_around(pid, record.started_at))
            {
                continue;
            }
            let game_dir = self.instance_game_dir(&id)?;
            if record
                .pid
                .is_some_and(|pid| record_alive(&record, pid, &game_dir))
            {
                continue;
            }
            let shards_log = self.instance_dir(&id)?.join("logs").join("latest.log");
            let ended_at = log_mtime(&game_dir.join("logs").join("latest.log"))
                .await
                .max(log_mtime(&shards_log).await)
                .filter(|t| *t >= record.started_at)
                .unwrap_or(record.started_at);
            let seconds = estimated_seconds(record.started_at, ended_at);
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

/// Play time between two dates of the system clock. 0 if it is longer than `MAX_ESTIMATE`.
fn estimated_seconds(started_at: i64, ended_at: i64) -> u64 {
    let seconds = ended_at.saturating_sub(started_at).max(0) as u64;
    if seconds > MAX_ESTIMATE { 0 } else { seconds }
}

/// `.last_launch.json` of a path, like `read_json` but blocking.
fn leer_registro(path: &Path) -> Result<Option<LaunchRecord>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| Error::json(path.display().to_string(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// The record of each folder in `instances/`, sorted by name. Without the folder, no
/// results; names that are not text are skipped.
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

/// What the system lets us see of a pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proceso {
    /// No existe o es un zombie.
    NoExiste,
    /// It exists and its arguments are read; `juego`: they carry the `game_dir` of the instance.
    ConArgumentos { juego: bool },
    /// It exists but its arguments do not say which game it is. On macOS the system denies
    /// them (EIO from `KERN_PROCARGS2`) while the process starts or forks, up to 58 ms
    /// after opening it (#184), and those of BedrockOnLinux are only `play`. `inicio`: when it
    /// started, in Unix seconds.
    SinArgumentos { inicio: i64 },
}

/// `true` if the process is the game of that instance that was opened at `started_at`
/// (the pid may have been reused).
fn process_alive(pid: u32, game_dir: &Path, started_at: i64) -> bool {
    match sondear(pid, game_dir) {
        Proceso::NoExiste => false,
        Proceso::ConArgumentos { juego } => juego,
        // Without arguments to look at, it is recognized by its start time: the record is
        // written right after opening the game, and another process reusing the pid started
        // later. From below a wide margin is enough, which discards an unknown `inicio` (0):
        // nothing with that pid could have started before the game and still be alive.
        Proceso::SinArgumentos { inicio } => {
            (started_at.saturating_sub(MARGEN_ARRANQUE)..=started_at).contains(&inicio)
        }
    }
}

/// The game of a record is open. Once Shard asked it to close, also while only the real Java that a
/// wrapper opened is left, saving.
fn record_alive(record: &LaunchRecord, pid: u32, game_dir: &Path) -> bool {
    process_alive(pid, game_dir, record.started_at)
        || (record.stop_requested && game_in_group(pid, game_dir))
}

/// `true` if the group that `pid` opened still holds a process of the game: the real Java that a
/// wrapper opened as its child.
#[cfg(unix)]
pub(crate) fn game_in_group(pid: u32, game_dir: &Path) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};
    let pid = pid as i32;
    if pid <= 1 || unsafe { libc::kill(-pid, 0) } != 0 {
        return false;
    }
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .without_tasks(),
    );
    sys.processes().iter().any(|(p, process)| {
        process.status() != ProcessStatus::Zombie
            && unsafe { libc::getpgid(p.as_u32() as i32) } == pid
            // macOS denies the arguments for a moment while a process forks (see `sondear`).
            && (has_game_dir(process.cmd(), game_dir)
                || cfg!(target_os = "macos") && process.cmd().is_empty())
    })
}

#[cfg(not(unix))]
pub(crate) fn game_in_group(_pid: u32, _game_dir: &Path) -> bool {
    false
}

/// Seconds that may pass between opening the game and stamping its record.
const MARGEN_ARRANQUE: i64 = 60;

/// `true` if the process lives and started around `at`, in Unix seconds: another one that got the
/// same pid did not. The clock may have been set since, so it is not exact.
fn started_around(pid: u32, at: i64) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(pid).is_some_and(|p| {
        p.status() != ProcessStatus::Zombie
            && at.abs_diff(p.start_time() as i64) <= MARGEN_ARRANQUE as u64
    })
}

#[cfg(test)]
thread_local! {
    /// Processes that the tests see instead of the system's (`None`: the real ones).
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
    // On Linux and Windows an empty line is that of a zombie, a kernel thread, a process of
    // another user or one that is ending (`sigue_acabando`): never an open game.
    let juego = has_game_dir(process.cmd(), game_dir);
    let bol = process.cmd().last().is_some_and(|arg| arg == "play");
    if cfg!(target_os = "macos") && process.cmd().is_empty() || bol && !juego {
        return Proceso::SinArgumentos {
            inicio: process.start_time() as i64,
        };
    }
    Proceso::ConArgumentos { juego }
}

/// `true` if an argument is `game_dir`, also when the Shard that opened the game reaches the data
/// folder through another path (a link, `/home` that is `/var/home`).
fn has_game_dir(args: &[OsString], game_dir: &Path) -> bool {
    if args.iter().any(|arg| arg == game_dir.as_os_str()) {
        return true;
    }
    // Only what can be that folder: the arguments of any program get here, if it reuses the pid.
    let mut others = args
        .iter()
        .map(Path::new)
        .filter(|arg| arg.is_absolute() && arg.file_name() == game_dir.file_name())
        .peekable();
    others.peek().is_some()
        && std::fs::canonicalize(game_dir)
            .is_ok_and(|real| others.any(|arg| std::fs::canonicalize(arg).is_ok_and(|a| a == real)))
}

/// State, threads and start of a process, from `/proc/<pid>/stat` (proc(5), fields 3, 20 and
/// 22). Only Linux has it: `None` elsewhere.
fn leer_stat(pid: u32) -> Option<(char, u64, u64)> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // Field 2 is the name of the program, in parentheses, and may contain anything.
    let mut campos = stat.rsplit_once(')')?.1.split_whitespace();
    let estado = campos.next()?.chars().next()?;
    let hilos = campos.nth(16)?.parse().ok()?;
    let inicio = campos.nth(1)?.parse().ok()?;
    Some((estado, hilos, inicio))
}

/// When the process started, in clock ticks since the system did: with its pid, it tells it
/// apart from any other. `None` where nobody needs it (see `leer_stat`).
fn inicio_de(pid: u32) -> Option<u64> {
    leer_stat(pid).map(|(_, _, inicio)| inicio)
}

/// `true` if the process that started at `inicio` is still ending. On Linux it loses its
/// arguments first, so `process_alive` no longer sees the game, and only then are its memory
/// and its files released, which takes a while with a big one. The main thread may already be
/// a zombie while the others go on; a zombie with no other thread has ended. Only for waiting
/// for a game already recognized: it says nothing about which program it is.
fn sigue_acabando(pid: u32, inicio: u64) -> bool {
    leer_stat(pid).is_some_and(|(estado, hilos, suyo)| {
        suyo == inicio && (hilos > 1 || !matches!(estado, 'Z' | 'X'))
    }) && std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| c.is_empty())
}

#[cfg(test)]
pub(crate) mod tests {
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
                extra: Default::default(),
            },
        })
        .await
        .unwrap()
        .id
    }

    /// Pid that no system assigns in practice (Linux does not go past 2^22 and Windows
    /// uses small multiples of 4). `u32::MAX` does not work: sysinfo turns it into -1.
    const NO_EXISTE: u32 = i32::MAX as u32 - 3;

    fn abierta(started_at: i64, pid: Option<u32>) -> LaunchRecord {
        LaunchRecord {
            started_at,
            pid,
            running: true,
            ended_at: None,
            stop_requested: false,
            game: None,
            ending: None,
        }
    }

    /// Live process acting as the game of the instance: it carries its `game_dir` in the
    /// command line. It is killed when dropped, even if an assertion fails.
    #[cfg(unix)]
    pub(crate) struct Hijo(pub(crate) std::process::Child);

    #[cfg(unix)]
    impl Drop for Hijo {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(unix)]
    fn juego_vivo(game_dir: &Path) -> Hijo {
        juego_con(game_dir, "echo listo; read _")
    }

    /// Like `juego_vivo`, with the body of its `sh` script, which must say "listo".
    #[cfg(unix)]
    pub(crate) fn juego_con(game_dir: &Path, script: &str) -> Hijo {
        let mut sh = std::process::Command::new("sh");
        sh.args(["-c", script]);
        juego_de(game_dir, sh)
    }

    /// Opens `programa` as the game: with its `game_dir` last and once it says "listo".
    #[cfg(unix)]
    fn juego_de(game_dir: &Path, mut programa: std::process::Command) -> Hijo {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        // It says "ready" and keeps reading its input: no children or pending exec. On macOS,
        // while a process starts or forks, the kernel may deny its arguments (EIO) and
        // `process_alive` considers it dead; a foreground `sleep` triggered this at times,
        // even after having seen it alive.
        use std::os::unix::process::CommandExt;
        // In its own group, like the real game (`stop_instance` closes the group).
        let mut child = programa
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
            let mut lineas = BufReader::new(salida).lines().map_while(|l| l.ok());
            let _ = avisa.send(lineas.any(|l| l == "listo"));
        });
        let listo = listo.recv_timeout(std::time::Duration::from_secs(30));
        assert_eq!(listo, Ok(true), "el juego no arrancó");
        assert!(
            process_alive(hijo.0.id(), game_dir, now_secs()),
            "el juego listo se ve vivo"
        );
        hijo
    }

    /// Writes `logs/latest.log` with the given modification date.
    fn log_con_mtime(core: &Core, id: &str, secs: i64) {
        let logs = core.instance_game_dir(id).unwrap().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let file = std::fs::File::create(logs.join("latest.log")).unwrap();
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
        file.set_modified(t).unwrap();
    }

    /// `stop_instance` closes the game of another process (here, a process acting as the
    /// game that this core does not watch): it marks it as requested by Shard and closes
    /// its record. Without a running game it does nothing.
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

    /// The signal that ended the process.
    #[cfg(unix)]
    pub(crate) fn murio_por(hijo: &mut Hijo) -> Option<i32> {
        use std::os::unix::process::ExitStatusExt;
        hijo.0.wait().unwrap().signal()
    }

    /// A game that does not close when asked is given its time and only then killed.
    #[cfg(unix)]
    #[tokio::test]
    async fn stop_instance_mata_solo_despues_del_plazo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        let mut hijo = juego_con(&game_dir, "trap '' TERM; echo listo; read _");
        core.write_launch_record(&id, &abierta(now_secs(), Some(hijo.0.id())))
            .await
            .unwrap();

        let inicio = std::time::Instant::now();
        assert!(core.stop_instance(&id).await.unwrap().stopped);
        assert!(inicio.elapsed() >= SAVE_GRACE, "{:?}", inicio.elapsed());
        assert_eq!(murio_por(&mut hijo), Some(libc::SIGKILL));
        assert!(!core.stop_instance(&id).await.unwrap().stopped);
    }

    const FROZE: Ending = Ending {
        code: None,
        signal: None,
        froze: true,
    };

    /// Whoever sees that a frozen game is gone finds it said in its record: another Shard, or
    /// the watcher of this one, which closes the record as soon as the game dies.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_game_that_had_to_be_killed_froze() {
        for (script, watched, expected) in [
            ("trap '' TERM; echo listo; read _", false, Some(FROZE)),
            ("trap '' TERM; echo listo; read _", true, Some(FROZE)),
            ("echo listo; read _", false, None),
            ("echo listo; read _", true, None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let id = nueva_instancia(&core, "X").await;
            let mut hijo = juego_con(&core.instance_game_dir(&id).unwrap(), script);
            let pid = hijo.0.id();
            let open = abierta(now_secs(), Some(pid));
            core.write_launch_record(&id, &open).await.unwrap();
            let last = async || core.last_launch(&id).await.unwrap().unwrap();
            if watched {
                let info = GameInfo {
                    game_id: 7,
                    instance_id: id.clone(),
                    pid: Some(pid),
                    started_at: open.started_at,
                };
                core.inner.games.lock().await.insert(7, info);
            }
            let watcher = async {
                if watched {
                    while hijo.0.try_wait().unwrap().is_none() {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    core.end_watched_session(&id, Some(pid), open.started_at, 5)
                        .await;
                    assert_eq!(last().await.ending, expected, "{script}: already closed");
                    core.inner.games.lock().await.remove(&7);
                }
            };
            let (stopped, ()) = tokio::join!(core.stop_instance(&id), watcher);
            assert!(stopped.unwrap().stopped);
            let r = last().await;
            assert_eq!(r.ending, expected, "{script}, {watched}");
            assert!(!r.running && r.stop_requested, "{r:?}");
        }
    }

    /// Its time was up, but it had ended by itself: nobody had closed its record yet, or the
    /// system was still releasing its memory.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_game_that_ends_when_it_was_going_to_be_killed_did_not_freeze() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();

        let releasing = juego_por_partes(&game_dir, 0);
        core.write_launch_record(&id, &abierta(now_secs(), Some(releasing.0.id())))
            .await
            .unwrap();
        let start = std::time::Instant::now();
        assert!(core.stop_instance(&id).await.unwrap().stopped);
        assert!(start.elapsed() >= SAVE_GRACE, "{:?}", start.elapsed());
        assert_eq!(core.last_launch(&id).await.unwrap().unwrap().ending, None);

        // Its watcher still reads what it wrote.
        let game = juego_vivo(&game_dir);
        let open = abierta(now_secs(), Some(game.0.id()));
        core.write_launch_record(&id, &open).await.unwrap();
        let info = GameInfo {
            game_id: 7,
            instance_id: id.clone(),
            pid: open.pid,
            started_at: open.started_at,
        };
        core.inner.games.lock().await.insert(7, info);
        let watcher = async {
            tokio::time::sleep(SAVE_GRACE + Duration::from_millis(500)).await;
            core.inner.games.lock().await.remove(&7);
        };
        let (stopped, ()) = tokio::join!(core.stop_instance(&id), watcher);
        assert!(stopped.unwrap().stopped);
        assert_eq!(core.last_launch(&id).await.unwrap().unwrap().ending, None);
    }

    /// A game can take more than `KILL_WAIT` to die, and then Stop has already forgotten it.
    #[tokio::test]
    async fn who_sees_a_frozen_game_die_does_not_forget_that_it_froze() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let killed = Ending {
            signal: Some(9),
            ..Default::default()
        };
        for (before, froze) in [(Some(FROZE), true), (None, false)] {
            let r = LaunchRecord {
                ending: before,
                ..abierta(1000, Some(NO_EXISTE))
            };
            core.write_launch_record(&id, &r).await.unwrap();
            core.record_ending(&id, Some(NO_EXISTE), 1000, killed)
                .await
                .unwrap();
            let ending = core.last_launch(&id).await.unwrap().unwrap().ending;
            assert_eq!(ending, Some(Ending { froze, ..killed }));
        }
        // What was not killed did not die of it.
        assert!(!kill_group(NO_EXISTE) && !kill_group(1));
    }

    /// The record is of the instance, not of the game: the next one does not take what the player
    /// says of the one before.
    #[tokio::test]
    async fn the_player_says_that_the_last_game_froze() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let mut r = LaunchRecord {
            running: false,
            stop_requested: true,
            ..abierta(1000, Some(NO_EXISTE))
        };
        core.write_launch_record(&id, &r).await.unwrap();
        core.game_froze(&id, 1000).await.unwrap();
        r.ending = Some(FROZE);
        assert_eq!(core.last_launch(&id).await.unwrap(), Some(r));

        for next in [
            abierta(1000, Some(NO_EXISTE)),
            LaunchRecord {
                running: false,
                ..abierta(2000, Some(NO_EXISTE))
            },
        ] {
            core.write_launch_record(&id, &next).await.unwrap();
            let e = core.game_froze(&id, 1000).await.unwrap_err();
            assert!(matches!(e, Error::InvalidInput(_)), "{e:?}");
            assert_eq!(core.last_launch(&id).await.unwrap(), Some(next));
        }
    }

    #[test]
    fn an_old_record_does_not_say_that_it_froze() {
        let read = |ending: &str| {
            let text =
                format!(r#"{{"started_at": 1, "running": false, "stop_requested": true{ending}}}"#);
            serde_json::from_str::<LaunchRecord>(&text).unwrap().ending
        };
        assert_eq!(read(""), None);
        let old = read(r#", "ending": {"code": 0}"#).unwrap();
        assert!(!old.froze && !old.is_failure());
        // Nor do the new ones write it for the games that did not.
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"code":0}"#);
        assert_eq!(serde_json::to_string(&FROZE).unwrap(), r#"{"froze":true}"#);
        assert!(FROZE.is_failure());
    }

    /// Says that this test binary is the game of `window_game`, and whether its window answers.
    #[cfg(windows)]
    const WINDOW_GAME: &str = "SHARD_TEST_WINDOW_GAME";

    /// Not a test: a game with a real window. One answers and ends when its window is closed; the
    /// other never looks at its messages, like a game whose drawing thread is stuck.
    #[cfg(windows)]
    #[test]
    fn game_with_a_window() {
        use windows_sys::Win32::UI::WindowsAndMessaging as wm;
        let Ok(answers) = std::env::var(WINDOW_GAME) else {
            return;
        };
        // It also ends if the test that opened it does.
        std::thread::spawn(|| {
            use std::io::Read;
            let _ = std::io::stdin().read(&mut [0]);
            std::process::exit(9);
        });
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (class, title) = (wide("STATIC"), wide("game"));
        // SAFETY: both texts end in 0 and live until the end; no menu, parent or parameters. The
        // messages are read by the thread that opened the window.
        unsafe {
            let window = wm::CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                wm::WS_OVERLAPPEDWINDOW | wm::WS_VISIBLE,
                0,
                0,
                320,
                200,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!window.is_null(), "{}", std::io::Error::last_os_error());
            println!("\nlisto");
            if answers == "no" {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            let mut message = std::mem::zeroed();
            while wm::IsWindow(window) != 0 && wm::GetMessageW(&mut message, window, 0, 0) > 0 {
                wm::DispatchMessageW(&message);
            }
        }
        std::process::exit(0);
    }

    /// On Windows the request reaches the window: one that does not answer is the usual freeze.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_window_that_does_not_answer_froze() {
        use std::io::{BufRead, BufReader};
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        for (answers, expected) in [("yes", None), ("no", Some(FROZE))] {
            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let id = nueva_instancia(&core, "X").await;
            let game_dir = core.instance_game_dir(&id).unwrap();
            let mut game = Command::new(std::env::current_exe().unwrap())
                .env(WINDOW_GAME, answers)
                .args([
                    "--nocapture",
                    "--exact",
                    "sessions::tests::game_with_a_window",
                ])
                .arg(&game_dir)
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(game.stdout.take().unwrap()).lines();
            assert!(lines.any(|l| l.unwrap() == "listo"), "it did not open");
            core.write_launch_record(&id, &abierta(now_secs(), Some(game.id())))
                .await
                .unwrap();

            let start = std::time::Instant::now();
            assert!(core.stop_instance(&id).await.unwrap().stopped);
            let r = core.last_launch(&id).await.unwrap().unwrap();
            assert_eq!(r.ending, expected, "answers: {answers}");
            assert!(!r.running && r.stop_requested, "{r:?}");
            let code = game.wait().unwrap().code();
            assert_eq!(code == Some(0), expected.is_none(), "{code:?}");
            assert_eq!(start.elapsed() >= SAVE_GRACE, expected.is_some());
        }
    }

    /// Says that this test binary is the game of `juego_por_partes`, and how many
    /// microseconds it takes to end.
    #[cfg(target_os = "linux")]
    const CIERRA_POR_PARTES: &str = "SHARD_TEST_CIERRA_POR_PARTES";

    /// Not a test: the game of `juego_por_partes`, which closes like a JVM. On SIGTERM its main
    /// thread ends (from then on the system gives no arguments) and another one goes on, until
    /// the alarm that the main one left ends the process.
    #[cfg(target_os = "linux")]
    #[test]
    fn juego_que_cierra_por_partes() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicI64, Ordering};
        static TARDA: AtomicI64 = AtomicI64::new(0);
        extern "C" fn acaba_este_hilo(_: libc::c_int) {
            let cero = libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            };
            let alarma = libc::itimerval {
                it_interval: cero,
                it_value: libc::timeval {
                    tv_usec: TARDA.load(Ordering::Relaxed) as libc::suseconds_t,
                    ..cero
                },
            };
            // SAFETY: two system calls; the second one only ends the thread that gets the
            // signal: the main one.
            unsafe {
                libc::setitimer(libc::ITIMER_REAL, &alarma, std::ptr::null_mut());
                libc::syscall(libc::SYS_exit, 0);
            }
        }
        let Ok(tarda) = std::env::var(CIERRA_POR_PARTES) else {
            return;
        };
        TARDA.store(tarda.parse().unwrap(), Ordering::Relaxed);
        let handler: extern "C" fn(libc::c_int) = acaba_este_hilo;
        // SAFETY: the handler only makes system calls.
        unsafe { libc::signal(libc::SIGTERM, handler as libc::sighandler_t) };
        // The main thread is the one that has to get it: this one and the next leave it to it.
        // A thread that is just starting could take it instead.
        // SAFETY: `solo` is a set of signals of this function, filled before it is used.
        unsafe {
            let mut solo: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut solo);
            libc::sigaddset(&mut solo, libc::SIGTERM);
            libc::pthread_sigmask(libc::SIG_BLOCK, &solo, std::ptr::null_mut());
        }
        // It also ends if the test that opened it does.
        let otro = std::thread::spawn(|| std::io::stdin().read(&mut [0]));
        // In its own line: the test harness may have left one half written.
        std::io::stdout().write_all(b"\nlisto\n").unwrap();
        let _ = otro.join();
    }

    /// Opens a game that, once asked to close, loses its arguments and ends `tarda` µs later
    /// (0: it stays like that).
    #[cfg(target_os = "linux")]
    fn juego_por_partes(game_dir: &Path, tarda: u32) -> Hijo {
        let mut este = std::process::Command::new(std::env::current_exe().unwrap());
        este.env(CIERRA_POR_PARTES, tarda.to_string()).args([
            "--nocapture",
            "--exact",
            "sessions::tests::juego_que_cierra_por_partes",
        ]);
        juego_de(game_dir, este)
    }

    /// While a game ends, the system already gives no arguments but its threads, its memory and
    /// its files are still there: the stop waits until it is gone, without killing it.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn stop_instance_espera_a_que_el_proceso_acabe_del_todo() {
        use std::os::unix::process::ExitStatusExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        // Longer than the wait between two looks, and far from `SAVE_GRACE`.
        let mut hijo = juego_por_partes(&core.instance_game_dir(&id).unwrap(), 300_000);
        core.write_launch_record(&id, &abierta(now_secs(), Some(hijo.0.id())))
            .await
            .unwrap();

        assert!(core.stop_instance(&id).await.unwrap().stopped);
        // It ended by itself, before the stop returned.
        let estado = hijo.0.try_wait().unwrap().expect("sigue sin acabar");
        assert_eq!(estado.signal(), Some(libc::SIGALRM), "{estado}");
    }

    /// A game that closed when asked but whose process does not finish ending (stuck in the
    /// kernel) is no longer open: the stop does not wait forever and its mark stays, so the
    /// Shard that opened it does not report a crash. With BedrockOnLinux, which is never killed:
    /// no process of a test outlives a SIGKILL.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn stop_instance_no_olvida_que_pidio_el_cierre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        // Without BoL to ask: Shard sends the signal.
        let host = Host {
            path: None,
            ..core.bedrock_host()
        };
        let id = core
            .create_bedrock_instance("Roca", EngineId::BedrockOnLinux, None)
            .await
            .unwrap()
            .id;
        let mut hijo = juego_por_partes(&core.instance_game_dir(&id).unwrap(), 0);
        let pid = hijo.0.id();
        core.write_launch_record(&id, &abierta(now_secs(), Some(pid)))
            .await
            .unwrap();
        let inicio = inicio_de(pid).unwrap();

        let parada = core.stop_instance_on(&host, &id).await;
        assert!(sigue_acabando(pid, inicio));
        assert!(
            !sigue_acabando(pid, inicio + 1),
            "another process with its pid"
        );
        assert_eq!(hijo.0.try_wait().unwrap(), None);
        let registro = core.last_launch(&id).await.unwrap().unwrap();
        assert!(registro.stop_requested, "{registro:?}");
        assert!(!registro.running, "{registro:?}");
        assert_eq!(registro.ending, None, "it is never killed");
        assert!(parada.unwrap().stopped);
    }

    /// If another process already asked it to close, it gets no second SIGTERM (Horizon would
    /// exit without saving): this game dies from the first one, and here it only ends when
    /// its time is up.
    #[cfg(unix)]
    #[tokio::test]
    async fn stop_instance_no_pide_el_cierre_dos_veces() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let mut hijo = juego_vivo(&core.instance_game_dir(&id).unwrap());
        let mut registro = abierta(now_secs(), Some(hijo.0.id()));
        registro.stop_requested = true;
        core.write_launch_record(&id, &registro).await.unwrap();

        let inicio = std::time::Instant::now();
        assert!(core.stop_instance(&id).await.unwrap().stopped);
        assert!(inicio.elapsed() >= SAVE_GRACE, "{:?}", inicio.elapsed());
        assert_eq!(murio_por(&mut hijo), Some(libc::SIGKILL));
    }

    /// Several Shards stop the same game at once (each `Core` has its own locks in memory,
    /// like another process), one of them the one that opened it. Returns the SIGTERMs that
    /// the game got; it ignores them and ends when its time is up. With `solo_lectura`, the
    /// record cannot be written.
    #[cfg(unix)]
    async fn sigterm_de_varios_shard(solo_lectura: bool) -> usize {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut cores = Vec::new();
        for _ in 0..6 {
            cores.push(core(dir.path()).await);
        }
        let id = nueva_instancia(&cores[0], "X").await;
        let game_dir = cores[0].instance_game_dir(&id).unwrap();
        let cuenta = dir.path().join("sigterm");
        // Without children: see `juego_con`. The arguments of a process that forks may not
        // be readable.
        let script = format!(
            "trap 'echo x >> \"{}\"' TERM; echo listo; while :; do :; done",
            cuenta.display()
        );
        let hijo = juego_con(&game_dir, &script);
        let (pid, inicio) = (hijo.0.id(), now_secs());
        cores[0]
            .write_launch_record(&id, &abierta(inicio, Some(pid)))
            .await
            .unwrap();
        cores[0].inner.games.lock().await.insert(
            7,
            GameInfo {
                game_id: 7,
                instance_id: id.clone(),
                pid: Some(pid),
                started_at: inicio,
            },
        );
        let carpeta = cores[0].instance_dir(&id).unwrap();
        let permisos = |modo| {
            std::fs::set_permissions(&carpeta, std::fs::Permissions::from_mode(modo)).unwrap()
        };
        if solo_lectura {
            permisos(0o555);
        }

        let salida = Arc::new(tokio::sync::Barrier::new(cores.len()));
        let paradas: Vec<_> = cores
            .iter()
            .map(|core| {
                let (core, id, salida) = (core.clone(), id.clone(), salida.clone());
                tokio::spawn(async move {
                    salida.wait().await;
                    core.stop_instance(&id).await
                })
            })
            .collect();
        // The watcher of the Shard that opened it.
        while process_alive(pid, &game_dir, inicio) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cores[0].inner.games.lock().await.remove(&7);
        let mut resultados = Vec::new();
        for parada in paradas {
            resultados.push(parada.await.unwrap());
        }
        permisos(0o755);
        let ending = cores[0].last_launch(&id).await.unwrap().unwrap().ending;
        assert_eq!(ending, (!solo_lectura).then_some(FROZE));
        assert!(
            resultados
                .iter()
                .all(|r| r.as_ref().is_ok_and(|r| r.stopped)),
            "{resultados:?}"
        );
        std::fs::read_to_string(&cuenta).unwrap().lines().count()
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn varios_shard_a_la_vez_mandan_un_solo_sigterm() {
        assert_eq!(sigterm_de_varios_shard(false).await, 1);
    }

    /// With a read-only or full disk the game is closed all the same, also with one SIGTERM.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sin_poder_escribir_se_cierra_con_un_solo_sigterm() {
        assert_eq!(sigterm_de_varios_shard(true).await, 1);
    }

    /// Windows: the first request is lost if the game has no window yet, so it is repeated
    /// until the game closes by itself, also if an earlier stop was cut short. Here, a game
    /// that ignores the first SIGTERM.
    #[cfg(unix)]
    #[tokio::test]
    async fn donde_repetir_no_dania_se_pide_hasta_que_cierra() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        let mut hijo = juego_con(
            &game_dir,
            "n=0; trap 'n=$((n+1)); [ $n -lt 2 ] || exit 7' TERM; echo listo; while :; do sleep 0.02; done",
        );
        let pid = hijo.0.id();
        let partida = Partida::Ajena {
            game_dir,
            started_at: now_secs(),
            inicio: None,
        };
        assert!(core.ask_and_wait(&partida, pid, false, true).await.unwrap());
        assert_eq!(hijo.0.wait().unwrap().code(), Some(7));
    }

    /// While this process closes a game it watches, the record already says so: another CLI
    /// or the MCP does not ask it again.
    #[cfg(unix)]
    #[tokio::test]
    async fn la_partida_propia_que_se_cierra_queda_marcada_en_el_registro() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let mut hijo = juego_vivo(&core.instance_game_dir(&id).unwrap());
        let pid = hijo.0.id();
        let registro = abierta(now_secs(), Some(pid));
        core.write_launch_record(&id, &registro).await.unwrap();
        core.inner.games.lock().await.insert(
            7,
            GameInfo {
                game_id: 7,
                instance_id: id.clone(),
                pid: Some(pid),
                started_at: registro.started_at,
            },
        );

        let vigilante = async {
            while !core.last_launch(&id).await.unwrap().unwrap().stop_requested {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            core.inner.games.lock().await.remove(&7);
        };
        let (r, ()) = tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(core.stop_instance(&id), vigilante)
        })
        .await
        .expect("el registro nunca dijo que Shard pidió el cierre");
        assert!(r.unwrap().stopped);
        assert_eq!(murio_por(&mut hijo), Some(libc::SIGTERM));
    }

    /// The test game of a bisection is not closed: that would accuse a mod that is fine. A
    /// snapshot whose owner is dead does not count.
    #[cfg(unix)]
    #[tokio::test]
    async fn stop_instance_no_toca_la_partida_de_una_biseccion() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let mut hijo = juego_vivo(&core.instance_game_dir(&id).unwrap());
        let pid = hijo.0.id();
        core.write_launch_record(&id, &abierta(now_secs(), Some(pid)))
            .await
            .unwrap();
        let foto = core
            .instance_dir(&id)
            .unwrap()
            .join(crate::doctor::bisect::SNAPSHOT_DIR);
        std::fs::create_dir_all(&foto).unwrap();
        // The owner: any other live process, here the game itself.
        let estado = |dueno: u32| {
            let v = serde_json::json!({
                "enabled": [], "created_at": now_secs() + 60, "pid": dueno, "absent": [],
            });
            std::fs::write(foto.join("state.json"), v.to_string()).unwrap();
        };

        estado(pid);
        let e = core.stop_instance(&id).await.unwrap_err();
        assert!(matches!(e, Error::InvalidInput(_)), "{e:?}");
        assert!(hijo.0.try_wait().unwrap().is_none(), "sigue abierta");
        assert!(!core.last_launch(&id).await.unwrap().unwrap().stop_requested);

        estado(NO_EXISTE);
        assert!(core.stop_instance(&id).await.unwrap().stopped);
        assert_eq!(murio_por(&mut hijo), Some(libc::SIGTERM));
    }

    /// An open record whose pid is another process (not the game) is not closed: the pid
    /// may have been reused.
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
        // A pid that is not the game (this test's) does not count as alive.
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
        // Second pass: nothing to do.
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert_eq!(
            core.get_instance(&id).await.unwrap().playtime_seconds,
            after.playtime_seconds
        );
    }

    /// BedrockOnLinux writes nothing in the game folder and does not carry it in its arguments: the
    /// game that nobody watches is not closed while its `play` is alive, and its time comes from
    /// the log that Shard keeps.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_bedrock_on_linux_game_nobody_watches_counts_its_time() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = core
            .create_bedrock_instance("Roca", EngineId::BedrockOnLinux, None)
            .await
            .unwrap()
            .id;
        let mut play = Hijo(
            std::process::Command::new("sleep")
                .arg("600")
                .spawn()
                .unwrap(),
        );
        core.write_launch_record(&id, &abierta(now_secs(), Some(play.0.id())))
            .await
            .unwrap();
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert!(core.last_launch(&id).await.unwrap().unwrap().running);

        // The same pid, of a process that started long after that game.
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, Some(play.0.id())))
            .await
            .unwrap();
        let logs = core.instance_dir(&id).unwrap().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("latest.log"), "x").unwrap();
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        let played = core.get_instance(&id).await.unwrap().playtime_seconds;
        assert!((590..=700).contains(&played), "{played}");
        play.0.kill().unwrap();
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

        // Pid that does not exist and record without a pid.
        for pid in [Some(NO_EXISTE), None] {
            core.write_launch_record(&id, &abierta(now_secs() - 60, pid))
                .await
                .unwrap();
            assert!(!core.is_instance_running(&id).await, "{pid:?}");
        }
        // Querying does not close the record: only reconciliation does that.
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
        // It is closed by the task that watches it, not by reconciliation.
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
        // The log is from an earlier game: the game died before writing it.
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
        // A later game (e.g. from another app) already left last_played further on.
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
            game: None,
            ending: None,
        };
        core.write_launch_record(&cerrada, &terminada)
            .await
            .unwrap();
        log_con_mtime(&core, &cerrada, started + 900);

        assert_eq!(core.reconcile_sessions().await.unwrap(), 2);
        assert_eq!(core.get_instance(&a).await.unwrap().playtime_seconds, 100);
        assert_eq!(core.get_instance(&b).await.unwrap().playtime_seconds, 200);
        // The one that was already closed is not touched or added again.
        assert_eq!(
            core.get_instance(&cerrada).await.unwrap().playtime_seconds,
            0
        );
        assert_eq!(
            core.last_launch(&cerrada).await.unwrap().unwrap(),
            terminada
        );
    }

    /// A live process whose command line carries the instance's `--gameDir` counts as an
    /// open game, and stops counting when it ends. Unix only: it needs a process that
    /// waits with an arbitrary argument, and with `sh` that is trivial; on Windows
    /// `cmd /C` merges the arguments into a single line.
    #[cfg(unix)]
    #[tokio::test]
    async fn el_juego_vivo_bloquea_y_al_morir_se_reconcilia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        let child = juego_vivo(&game_dir);
        let started = now_secs() - 60;
        // An already closed record does not count even if its pid is still alive with the game_dir.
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

    // --- at most one live game per instance ----------------------------------------

    use crate::launch::{GameInfo, LaunchOptions};

    /// `kind()` of the launch error (in these tests it never gets to open the game:
    /// without an account or installed version it fails on preparing).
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

    /// What `shard launch --detach`, another CLI or an earlier app session leave: the
    /// game is still alive but this process does not watch it.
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
        // Neither is the first game's record overwritten nor is its time touched.
        assert_eq!(core.last_launch(&id).await.unwrap().unwrap(), registro);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
        // Another instance is not affected.
        let otra = nueva_instancia(&core, "Otra").await;
        assert_ne!(lanzar(&core, &otra).await, "instance_running");

        // With the game closed it can be played again (it fails later, on preparing).
        drop(hijo);
        assert_ne!(lanzar(&core, &id).await, "instance_running");
    }

    /// «Permitir varias partidas» (allow several games) is for different instances, not
    /// for opening the same one twice on the same `game/` folder.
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

        // Without the setting, any launch waits for the game to end.
        core.update_settings(|s| s.allow_multiple_games = false)
            .await
            .unwrap();
        assert_eq!(lanzar(&core, &b).await, "game_already_running");
    }

    /// The advice of `game_already_running` (allow several games) cannot open an instance that
    /// is already open: that one gets its own error, with the setting on or off.
    #[tokio::test]
    async fn an_open_instance_is_not_reported_as_another_game() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva_instancia(&core, "A").await;
        let b = nueva_instancia(&core, "B").await;
        assert!(!core.settings().await.allow_multiple_games);
        en_memoria(&core, 1, &a).await;

        assert_eq!(lanzar(&core, &b).await, "game_already_running");
        assert_eq!(lanzar(&core, &a).await, "instance_running");
    }

    #[derive(Debug, Clone)]
    enum Paso {
        /// La vigila este proceso.
        EnMemoria(usize),
        Termina(usize),
        /// Open record of a process that already died.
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

        /// With several games allowed, launching an instance fails with `instance_running` if
        /// and only if `is_instance_running` says it is open, whatever the history of games
        /// and records.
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

    // --- the time of each game is added only once -----------------------------------

    /// Another process on the same data (`shard` while the app is open).
    async fn otro_proceso(dir: &Path) -> Core {
        core(dir).await
    }

    /// The game ends and two processes see it: the one that watches it (`a`) and another
    /// that reconciles (`b`), in any order. The time is added only once.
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
                // `b` sees it dead before `a` finishes flushing the logs.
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

    /// Two reconciliations at once in this process (the UI poll and a launch) see the same
    /// dead game: its time is added only once.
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

    /// Test pause in `reconcile`, after reading the instance's open record and before
    /// checking whether its game is still in memory.
    struct Pausa {
        llego: tokio::sync::oneshot::Sender<()>,
        sigue: tokio::sync::oneshot::Receiver<()>,
    }

    /// Per instance folder: each test uses its own and does not hold up the others.
    static PAUSAS: std::sync::Mutex<Vec<(std::path::PathBuf, Pausa)>> =
        std::sync::Mutex::new(Vec::new());

    /// Same as `PAUSAS`, but before rereading the record with the lock held.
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

    pub(crate) async fn pausa(dir: &Path) {
        parar(&PAUSAS, dir).await;
    }

    /// Makes the next `pausa` with `dir` stop: the receiver says when it gets there and the sender
    /// lets it go on.
    pub(crate) fn pause_at(
        dir: &Path,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (llego, arrived) = tokio::sync::oneshot::channel();
        let (go_on, sigue) = tokio::sync::oneshot::channel();
        let pausa = Pausa { llego, sigue };
        PAUSAS.lock().unwrap().push((dir.to_path_buf(), pausa));
        (arrived, go_on)
    }

    pub(super) async fn pausa_antes_de_releer(dir: &Path) {
        parar(&PAUSAS_ANTES, dir).await;
    }

    /// Another process closes the game between the bulk read and the reread with the
    /// lock: reconciling does not add it again or overwrite its record.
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

    /// The watcher closes the game and removes it from memory right after a reconciliation
    /// reads its open record: the time is added only once.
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
        // If nothing holds it back, the watcher finishes here; if it waits for the
        // reconciliation, it finishes afterwards.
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

    /// Who closes the game in this process.
    #[derive(Debug, Clone, Copy)]
    enum Cierre {
        /// `reconcile_sessions` (arranque, lanzamiento).
        Todas,
        /// `reconcile_instances` (sondeo de la UI, lanzamiento).
        Instancia,
        /// The task that watches the game: closes and then removes it from memory.
        Vigilante,
    }

    /// From 2 to 6 closes; at most one watcher, since there is only one per game.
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

        /// Several tasks of this process close the same dead game at once: the play time goes
        /// up only once.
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

    /// Timestamps: the i64 extremes and any values.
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

    /// Modification date of a log that the three file systems represent (up to year
    /// 9999; `SystemTime` on Windows overflows before an i64). The i64 extremes already
    /// enter through the record's JSON.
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

    /// u64 play time with the extremes included.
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

        /// Adding a session to any counter (e.g. imported with `u64::MAX`) neither panics nor
        /// makes it go backwards.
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

        /// A `.last_launch.json` with extreme timestamps does not make `reconcile` or the
        /// watcher's close panic, and what is added never decreases.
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
                let registro = LaunchRecord { started_at: started, pid: None, running, ended_at: ended, stop_requested: false, game: None, ending: None };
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

    /// Without a record of the game (it could not be written at launch) and with that of
    /// an earlier one, the time of the game that was watched is not lost.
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

    /// Another process reconciles the game (dead pid) and relaunches the instance: the
    /// record is already the new game's. When the first one's watcher arrives, its time
    /// is already added and the new record is not touched.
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

    /// If the other process closed it with no log to measure (game without log4j, or one
    /// that crashed before writing it) it added 0 s: the watcher contributes what it measured.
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

    /// The UI poll (every few seconds, forever) does not depend on the `instance.json`
    /// files being readable: a broken file does not hold it back.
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

    /// A folder without `instance.json` (half imported, stray) is not an instance: its
    /// unreadable record does not hold back the others.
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

    /// Launching an instance does not close the orphan games of the others: that is done
    /// by the app startup, the poll and `instance list`, without making the launch wait.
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
        // Startup or the poll do close it, only once.
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert_eq!(
            core.get_instance(&otra).await.unwrap().playtime_seconds,
            100
        );
    }

    /// What the record of an instance looks like in the property tests.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Registro {
        Ausente,
        Ilegible,
        Cerrado,
        /// Open, without a pid.
        SinPid,
        /// Open, its process no longer exists.
        Muerto,
        /// Open, the pid is used by another program.
        PidReutilizado,
        /// Open and its game lives in another process.
        Vivo,
        /// Open and its game is watched by this process.
        Propio,
    }

    impl Registro {
        /// Open and without a game behind it: `reconcile` closes it.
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

    /// One instance per record, with simulated processes (valid on all systems). The
    /// orphans ended 100 s after starting.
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

        /// The UI poll gives exactly the instances with a live game that this process does not
        /// watch, whatever the state of the records (alive, dead, unreadable, absent...).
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

        /// Reconciling closes each orphan game only once and does not touch the live ones, the
        /// ones it owns or the closed ones. With an unreadable record `reconcile_sessions`
        /// fails (as always) and the others are closed by requesting them by id.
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
                // Nothing more to close, neither through all nor by id.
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

    // --- a just-launched game is not closed while it starts (#187) ------------------

    /// Simulated system processes while it lives: they replace the real ones.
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
        /// Process `p` (the app, another CLI or the MCP) launches the instance if it sees it
        /// free. The game opens without readable arguments and then the record is written.
        Lanza(usize),
        /// The live game now lets its arguments be read.
        Arranca,
        /// The live game forks: a moment without arguments.
        Bifurca,
        Muere,
        /// The watchers close the games they saw end.
        Vigila,
        Reconcilia(usize),
        /// One cycle of the UI poll in `p` (`ui::launch::Vigilante`).
        Sondea(usize),
        /// Another program occupies the pid of the last dead game; `legible`: with arguments
        /// that can be read. It started after that game.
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

        /// Two processes on the same data launch, reconcile and poll in any order while the
        /// game starts, lives and dies. At every moment there is at most one live game, its
        /// record stays open and each process sees it running if and only if it lives or that
        /// process watches it (I20, I26).
        #[test]
        fn la_partida_viva_no_se_cierra_ni_se_duplica(
            eventos in proptest::collection::vec(evento(), 0..16),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let mundo = Mundo::nuevo();
                let dir = tempfile::tempdir().unwrap();
                // With several games allowed, the only thing that blocks a launch is the instance
                // already running.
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
                            // A real `launch` up to preparing (it fails without an account);
                            // afterwards, what `launch_now` does when opening the game.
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

    /// Another process reconciles and launches right after the game opens, when macOS
    /// still does not give its arguments: it neither closes the record nor opens another
    /// game.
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

        // The same pid without arguments, but started later or without a start time, is
        // another program.
        for inicio in [started + 1, 0] {
            mundo.pon(4242, Proceso::SinArgumentos { inicio });
            assert!(!b.is_instance_running(&id).await, "inicio {inicio}");
        }
        assert_eq!(b.reconcile_sessions().await.unwrap(), 1);
    }

    /// With a process that gives no arguments (macOS), a record that starts at the i64
    /// minimum does not make the check panic: that pid is another program.
    #[tokio::test]
    async fn a_record_from_the_i64_minimum_is_not_the_process_without_arguments() {
        let mundo = Mundo::nuevo();
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        mundo.pon(4242, Proceso::SinArgumentos { inicio: 5 });
        let registro = abierta(i64::MIN, Some(4242));
        core.write_launch_record(&id, &registro).await.unwrap();

        assert!(!core.is_instance_running(&id).await);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
    }

    /// A game that ended and nobody reaped (zombie) does not count, even if it started at
    /// the time of its record.
    #[cfg(unix)]
    #[tokio::test]
    async fn el_juego_zombie_no_esta_en_marcha() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        // It ends right away and, without `wait`, stays a zombie until `hijo` is dropped.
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

    /// With real processes: the game opens and forks right away (on macOS, a while without
    /// readable arguments, #184) while another process reconciles and queries in a loop.
    /// It never closes the record or considers it finished.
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
        /// Kills the whole group (`sh` and its `sleep`) when dropped, even if an assertion fails.
        struct Grupo(Hijo);
        impl Drop for Grupo {
            fn drop(&mut self) {
                // The group is the one this test created.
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

    /// While `b` closes the record of a game that ended, `a` closes it too and opens another game:
    /// `b` does not write the old record over the new one nor adds the old time again.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn closing_an_old_game_does_not_overwrite_the_new_one_of_another_process() {
        let dir = tempfile::tempdir().unwrap();
        let a = core(dir.path()).await;
        let b = otro_proceso(dir.path()).await;
        let id = nueva_instancia(&a, "X").await;
        let started = now_secs() - 600;
        a.write_launch_record(&id, &abierta(started, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&a, &id, started + 100);
        let (llego, sigue) = pause_at(&b.instance_dir(&id).unwrap());
        let reconcilia = tokio::spawn({
            let b = b.clone();
            async move { b.reconcile_sessions().await.unwrap() }
        });
        llego.await.unwrap();

        // What a launch does in `a`: it closes the old record and writes that of its game.
        let game_dir = a.instance_game_dir(&id).unwrap();
        let hijo = juego_vivo(&game_dir);
        let nueva = abierta(now_secs(), Some(hijo.0.id()));
        let lanza = async {
            a.reconcile_instances(std::slice::from_ref(&id))
                .await
                .unwrap();
            a.write_launch_record(&id, &nueva).await.unwrap();
        };
        tokio::pin!(lanza);
        // If `b` holds the instance, `a` waits until it lets go.
        let acabo = tokio::time::timeout(std::time::Duration::from_millis(500), &mut lanza)
            .await
            .is_ok();
        sigue.send(()).unwrap();
        reconcilia.await.unwrap();
        if !acabo {
            lanza.await;
        }

        let jugado = a.get_instance(&id).await.unwrap().playtime_seconds;
        let registro = a.last_launch(&id).await.unwrap().unwrap();
        assert_eq!(
            (registro, b.is_instance_running(&id).await, jugado),
            (nueva.clone(), true, 100)
        );
    }

    /// Another Shard that hangs with the turn holds nobody up forever: what is reconciled is left
    /// for later and the time that the watcher measured is added.
    #[tokio::test(start_paused = true)]
    async fn a_shard_that_hangs_with_the_turn_does_not_stop_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        let registro = abierta(started, Some(NO_EXISTE));
        core.write_launch_record(&id, &registro).await.unwrap();
        log_con_mtime(&core, &id, started + 100);
        let _hung = take_turn(dir.path(), "sessions", None).await.unwrap();

        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert_eq!(core.last_launch(&id).await.unwrap().unwrap(), registro);
        core.end_watched_session(&id, Some(NO_EXISTE), started, 90)
            .await;
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 90);
    }

    /// The same data folder through another path (a link, `/home` that is `/var/home`): the game
    /// that the other process opened is still open.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_game_opened_through_another_path_of_the_folder_is_running() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let a = core(&real).await;
        let b = otro_proceso(&link).await;
        let id = nueva_instancia(&a, "X").await;
        let game = juego_vivo(&a.instance_game_dir(&id).unwrap());
        let record = abierta(now_secs(), Some(game.0.id()));
        a.write_launch_record(&id, &record).await.unwrap();
        assert!(a.is_instance_running(&id).await);

        let closed = b.reconcile_sessions().await.unwrap();
        assert_eq!(
            (closed, b.is_instance_running(&id).await),
            (0, true),
            "{:?}",
            a.last_launch(&id).await.unwrap()
        );
        assert!(a.is_instance_running(&id).await);
    }

    /// A game opened with the clock at 1970 (no battery, before the network sets it) does not add
    /// half a century of play time. Its watcher still adds what it measured.
    #[tokio::test]
    async fn a_clock_that_jumps_during_the_game_does_not_add_years() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        core.write_launch_record(&id, &abierta(30, Some(NO_EXISTE)))
            .await
            .unwrap();
        log_con_mtime(&core, &id, now_secs());

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
        core.end_watched_session(&id, Some(NO_EXISTE), 30, 100)
            .await;
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 100);
    }
}
