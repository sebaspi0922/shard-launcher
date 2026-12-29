//! Instance backups.
//!
//! Disk: `backups/<instancia>/backup-<epoch>.zip` + `backups.json`.
//! Content of a new backup: `instance.json`, `content.json` and `upgrade.json` (if they exist) and `game/**`,
//! without `game/logs/`, `game/crash-reports/` or `*.tmp`. Of the symbolic links, those
//! that go to folders outside the game are followed (e.g. `saves` linked to another disk),
//! and they enter as normal folders, and so are those to files inside the game; those to
//! files outside are omitted. Zips inherited from Roxy carry the whole instance directory
//! at the root (without `game/`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, MutexGuard};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::content::upgrade::record::RECORD_FILE;
use crate::events::{Event, EventBus, ProgressUnit, TaskGuard};
use crate::file_lock::{Busy, Turn, take_turn};
use crate::fsutil::{mtime_secs, now_secs, read_json, sync_tree, write_json};
use crate::install::next_task_id;
use crate::instance::{BackupSettings, GameVersion, Instance, JavaSettings, rename_waiting};
use crate::launcher::Core;
use crate::paths::{is_plain_relative, single_segment};
use crate::restos::{RestoreMarker, RestorePlan};
use crate::{Error, Result};

pub const BACKUP_SCHEMA: u32 = 1;
/// Automatic copies that are kept if the instance does not set `max_count`.
pub const DEFAULT_MAX_AUTOMATIC: u32 = 5;
/// Hours between automatic copies if the instance does not set `interval_hours`.
pub const DEFAULT_INTERVAL_HOURS: u32 = 24;

/// Serializes the read-modify cycles of all the `backups.json` files in this process (see
/// `Core::index_turn`).
static INDEX_LOCK: Mutex<()> = Mutex::const_new(());

/// How long to wait for another process to finish with a `backups.json`: it only takes a moment.
const INDEX_WAIT: Duration = Duration::from_secs(10);

/// How long a backup or a restore waits for another one of the same instance: a big world takes
/// minutes. Then it goes on without its turn, rather than never.
const COPY_WAIT: Duration = Duration::from_secs(15 * 60);

/// The start of each restore between its safety copy and the restore itself, which are two calls.
/// The key is the backups folder of the instance.
static RESTORING: StdMutex<BTreeMap<PathBuf, RestoreStart>> = StdMutex::new(BTreeMap::new());

/// What a restore takes when it starts, before the safety copy if there is one.
struct RestoreStart {
    /// The turn `restore-<id>`.
    turn: Option<Turn>,
    /// The last games opened by then: one opened later is in no backup.
    last_games: LastGames,
}

/// See `Core::last_games_in_worlds`.
pub(crate) type LastGames = BTreeMap<String, (i64, Option<u32>)>;

/// Directories and files that do not go into a backup (relative to `game/`).
const EXCLUDED_TOP_LEVEL: [&str; 2] = ["logs", "crash-reports"];

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Entrada de `backups/<id>/backups.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupEntry {
    /// `backup-<start epoch>`; the zip is `<id>.zip`.
    pub id: String,
    /// Unix seconds at which the copy finished.
    pub created_at: i64,
    pub size_bytes: u64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub automatic: bool,
}

/// `backups/<id>/backups.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupIndex {
    pub schema: u32,
    pub entries: Vec<BackupEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct BackupRequest {
    pub label: Option<String>,
    pub pinned: bool,
    pub automatic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    /// Replaces all of `game/`.
    Full,
    /// Replaces only `saves/`.
    WorldsOnly,
    /// Replaces in `game/` what the doctor can change (`mods/`, `config/` and the
    /// [`SETTINGS_FILES`]: `options.txt`, `servers.dat`, `optionsof.txt` and
    /// `optionsshaders.txt`), and applies `instance.json` and `content.json`. The rest of
    /// `game/` (worlds, screenshots…) is not touched. It is what the doctor's "Undo" uses.
    ModsAndSettings,
}

/// Files in the root of `game/` that the doctor can delete or rewrite: the same ones that
/// `DeleteInstanceFile` accepts and that `SetShaderPack` touches.
const SETTINGS_FILES: [&str; 4] = crate::doctor::REGENERABLE_FILES;

/// What [`RestoreMode::ModsAndSettings`] puts back in `game/`: the `mods/` and `config/`
/// folders and the [`SETTINGS_FILES`].
fn settings_entries() -> impl Iterator<Item = &'static str> {
    ["mods", "config"].into_iter().chain(SETTINGS_FILES)
}

/// Is it the same file name? On Windows and macOS the disk is usually case-insensitive
/// (`Mods` is `mods`, and Fabric and Forge load it), so a `Mods` folder counts as `mods`.
/// [`swap_in_settings`] picks what to move with this same rule, so whatever the disk really
/// does, only an entry this rule chose is ever set aside.
#[cfg(any(windows, target_os = "macos"))]
fn same_entry_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn same_entry_name(a: &str, b: &str) -> bool {
    a == b
}

/// Is the path (relative to `game/`) one of the [`settings_entries`] or inside one?
pub(crate) fn is_settings_entry(rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or("");
    settings_entries().any(|n| same_entry_name(n, top))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupLayout {
    /// `instance.json` + `content.json` + `game/**`.
    Current,
    /// Roxy instance directory at the root of the zip.
    LegacyRoxy,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreReport {
    pub backup_id: String,
    pub mode: RestoreMode,
    pub layout: BackupLayout,
    /// Extracted files.
    pub files: u64,
    /// The backup's `content.json` was applied.
    pub content_restored: bool,
    /// The backup carried `instance.json`: its Java settings are applied and, if it has them,
    /// the Minecraft version and the loader; the rest of the current settings are kept.
    pub instance_settings_kept: bool,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------------------
// API sobre `Core`
// ---------------------------------------------------------------------------

impl Core {
    /// Fails with `InstanceRunning` (exit code 7) if a game of that instance is running.
    pub(crate) async fn ensure_instance_stopped(&self, instance_id: &str) -> Result<()> {
        if self.is_instance_running(instance_id).await {
            Err(Error::InstanceRunning(instance_id.to_owned()))
        } else {
            Ok(())
        }
    }

    /// Like [`Core::ensure_instance_stopped`], and it also fails if the open game is of another
    /// instance that has, by a link, the same `saves/` or one of `worlds`: those of this instance
    /// that are going to be read, changed or moved.
    pub(crate) async fn ensure_worlds_free(
        &self,
        instance_id: &str,
        worlds: &[PathBuf],
    ) -> Result<()> {
        self.ensure_instance_stopped(instance_id).await?;
        let mut open = self.external_running_instances().await.unwrap_or_default();
        open.extend(self.ids_vigilados().await);
        match open
            .into_iter()
            .find(|id| self.same_worlds(instance_id, worlds, id))
        {
            Some(id) => Err(Error::InstanceRunning(id)),
            None => Ok(()),
        }
    }

    /// The `saves/` of both instances are the same folder, by a link, or the other one has one of
    /// `worlds`, which are of `instance_id`.
    fn same_worlds(&self, instance_id: &str, worlds: &[PathBuf], other: &str) -> bool {
        let real = |path: PathBuf| fs::canonicalize(path).ok();
        let saves = |id: &str| real(self.instance_game_dir(id).ok()?.join("saves"));
        let Some(theirs) = saves(other) else {
            return false;
        };
        if saves(instance_id).as_ref() == Some(&theirs) {
            return true;
        }
        let worlds: HashSet<_> = worlds.iter().cloned().filter_map(real).collect();
        !worlds.is_empty()
            && self
                .worlds_of(other, true)
                .into_iter()
                .filter_map(real)
                .any(|world| worlds.contains(&world))
    }

    /// The folders in its `saves/`. Without `linked`, not those that are a link: what moves the
    /// instance or copies it without following links leaves those worlds where they are.
    pub(crate) fn worlds_of(&self, instance_id: &str, linked: bool) -> Vec<PathBuf> {
        let saves = self.instance_game_dir(instance_id).map(|d| d.join("saves"));
        let entries = saves.ok().and_then(|s| fs::read_dir(s).ok());
        let paths = entries.into_iter().flatten().flatten().map(|e| e.path());
        paths.filter(|p| linked || !p.is_symlink()).collect()
    }

    /// The last game opened in the instance and in each one that has the same worlds (see
    /// [`Core::ensure_worlds_free`]).
    pub(crate) async fn last_games_in_worlds(
        &self,
        instance_id: &str,
        worlds: &[PathBuf],
    ) -> LastGames {
        let mut games = LastGames::new();
        for i in self.list_instances().await.unwrap_or_default() {
            if (i.id == instance_id || self.same_worlds(instance_id, worlds, &i.id))
                && let Some(game) = self.last_game_opened(&i.id).await
            {
                games.insert(i.id, game);
            }
        }
        games
    }

    /// Fails if any game was opened in those worlds after `before`, even if it already ended.
    pub(crate) async fn ensure_not_played_since(
        &self,
        instance_id: &str,
        worlds: &[PathBuf],
        before: &LastGames,
    ) -> Result<()> {
        let now = self.last_games_in_worlds(instance_id, worlds).await;
        match now
            .into_iter()
            .find(|(id, game)| before.get(id) != Some(game))
        {
            Some((id, _)) => Err(Error::InstanceRunning(id)),
            None => Ok(()),
        }
    }

    fn backups_dir_of(&self, instance_id: &str) -> Result<PathBuf> {
        Ok(self
            .paths()
            .backups_dir()
            .join(single_segment(instance_id)?))
    }

    /// Creates a backup. Fails if the instance has the game running.
    pub async fn create_backup(
        &self,
        instance_id: &str,
        request: BackupRequest,
    ) -> Result<BackupEntry> {
        self.create_backup_protegiendo(instance_id, request, None)
            .await
    }

    /// The copy of the current state that goes before restoring `backup_id`: the same one that
    /// [`Core::restore_backup`] makes, for whoever restores with
    /// [`Core::restore_backup_without_safety_copy`] (UI, MCP). It is automatic and unpinned
    /// (it counts toward retention), but pruning never touches `backup_id`, which is exactly
    /// the one about to be restored: until that restore ends, no other copy prunes in the
    /// instance.
    ///
    /// A restore in `mode` that could not start (an unsafe path, worlds only without `saves/`,
    /// a saved version that is no longer valid) fails here, before the copy: a manual copy
    /// does not rotate, and an automatic one could prune an older one.
    pub async fn create_backup_before_restore(
        &self,
        instance_id: &str,
        backup_id: &str,
        mode: RestoreMode,
        label: String,
    ) -> Result<BackupEntry> {
        let instance = self.get_instance(instance_id).await?;
        // Before looking for the zip: someone may be pruning now.
        let start = self.start_restore(&instance.id).await;
        self.ensure_worlds_disk(&instance.id, mode)?;
        let zip = self.existing_backup_zip(&instance.id, backup_id).await?;
        let path = zip.clone();
        blocking(move || check_restorable(&path, mode), &zip).await?;
        self.backup_game(&zip, mode, &instance.game).await?;
        let safety = self
            .create_backup_protegiendo(
                instance_id,
                BackupRequest {
                    label: Some(label),
                    pinned: false,
                    automatic: true,
                },
                Some(backup_id),
            )
            .await?;
        let dir = self.backups_dir_of(&instance.id)?;
        RESTORING.lock().unwrap().insert(dir, start);
        Ok(safety)
    }

    async fn start_restore(&self, instance_id: &str) -> RestoreStart {
        let turn = self.restore_turn(instance_id, COPY_WAIT).await;
        RestoreStart {
            turn: turn.ok().flatten(),
            last_games: self
                .last_games_in_worlds(instance_id, &self.worlds_of(instance_id, false))
                .await,
        }
    }

    /// The instance, with the turn to copy or replace its files: a backup made while another one is
    /// restored would mix two states. The turns of the index and of `instance.json` are taken after
    /// this one, never before; and the safety copy leaves it before its restore begins.
    pub(crate) async fn copy_turn(&self, instance_id: &str) -> Result<(Instance, Option<Turn>)> {
        let id = self.get_instance(instance_id).await?.id;
        let name = format!("backup-{id}");
        let turn = match take_turn(self.paths().root(), &name, Some(COPY_WAIT)).await {
            Ok(turn) => turn,
            Err(Busy) => {
                tracing::warn!(instance = %id, "another backup or restore does not finish; not waiting more");
                None
            }
        };
        // Read again: the restore that has just ended may have changed its version.
        Ok((self.get_instance(&id).await?, turn))
    }

    /// Restoring only the worlds with their disk away would leave a normal folder instead of the link,
    /// and the worlds of that disk out of the instance when it comes back.
    fn ensure_worlds_disk(&self, instance_id: &str, mode: RestoreMode) -> Result<()> {
        let game_dir = self.instance_game_dir(instance_id)?;
        if mode == RestoreMode::WorldsOnly && worlds_disk_is_away(&game_dir) {
            return Err(Error::InvalidInput(format!(
                "{} is a link to a folder that is not there: connect its disk first",
                game_dir.join("saves").display()
            )));
        }
        Ok(())
    }

    /// Whoever has this turn is restoring a backup of the instance, and nobody else prunes.
    async fn restore_turn(
        &self,
        instance_id: &str,
        wait: Duration,
    ) -> std::result::Result<Option<Turn>, Busy> {
        let name = format!("restore-{instance_id}");
        take_turn(self.paths().root(), &name, Some(wait)).await
    }

    /// Like [`Core::create_backup`]; retention does not prune `protegido`.
    async fn create_backup_protegiendo(
        &self,
        instance_id: &str,
        request: BackupRequest,
        protegido: Option<&str>,
    ) -> Result<BackupEntry> {
        let (instance, turn) = self.copy_turn(instance_id).await?;
        self.create_backup_in_turn(instance, turn, request, protegido)
            .await
    }

    /// `instance` and `turn` are those of [`Core::copy_turn`].
    async fn create_backup_in_turn(
        &self,
        instance: Instance,
        turn: Option<Turn>,
        request: BackupRequest,
        protegido: Option<&str>,
    ) -> Result<BackupEntry> {
        // The backup follows the links.
        self.ensure_worlds_free(&instance.id, &self.worlds_of(&instance.id, true))
            .await?;

        let dir = self.backups_dir_of(&instance.id)?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?;
        let id = reserve_id(&dir)?;
        let part = dir.join(format!("{id}.zip.part"));

        let job = ZipJob {
            instance_id: instance.id.clone(),
            instance_dir: self.instance_dir(&instance.id)?,
            game_dir: self.instance_game_dir(&instance.id)?,
            part: part.clone(),
            task_id: next_task_id(),
            events: self.inner.events.clone(),
        };
        let task = TaskGuard::new(&self.inner.events, job.task_id);
        let core = self.clone();
        let protegido = protegido.map(str::to_owned);
        // The entry goes in the same job as the zip: closing Shard drops whoever waits for the
        // backup, but not its thread, and a zip without an entry reads as a manual backup. For the
        // same reason that thread closes the task.
        let work = move || {
            let _turn = turn;
            let made = job.build().and_then(|()| {
                run_to_end(
                    &dir,
                    core.publish_backup(&instance, id, request, protegido.as_deref()),
                )
            });
            if made.is_err() {
                let _ = fs::remove_file(&job.part);
            }
            task.finish(&made);
            made
        };
        blocking(work, &part).await
    }

    /// Writes the entry of a finished `.part`, turns it into the zip and, if it is an automatic
    /// one, prunes the old ones.
    async fn publish_backup(
        &self,
        instance: &Instance,
        id: String,
        request: BackupRequest,
        protegido: Option<&str>,
    ) -> Result<BackupEntry> {
        let dir = self.backups_dir_of(&instance.id)?;
        let final_path = dir.join(format!("{id}.zip"));
        let part = dir.join(format!("{id}.zip.part"));
        let size_bytes = tokio::fs::metadata(&part)
            .await
            .map_err(|e| Error::io(&part, e))?
            .len();
        let entry = BackupEntry {
            id,
            created_at: now_secs(),
            size_bytes,
            pinned: request.pinned,
            label: clean_label(request.label),
            automatic: request.automatic,
        };
        let _turn = self.index_turn().await;
        let mut entries = self.load_entries(&instance.id).await?;
        entries.push(entry.clone());
        // Before the zip: an entry without one does not count, so a cut here leaves no trace.
        self.save_entries(&instance.id, entries.clone()).await?;
        tokio::fs::rename(&part, &final_path)
            .await
            .map_err(|e| Error::io(&final_path, e))?;
        // With a restore under way it is left for the next copy, or this one could delete the
        // backup being restored. The safety copy already protects it.
        let turn = match protegido {
            None if request.automatic => self.restore_turn(&instance.id, Duration::ZERO).await,
            _ => Ok(None),
        };
        if request.automatic && turn.is_ok() {
            // The limit of now: the person may have raised it while the copy was made.
            let saved = self.get_instance(&instance.id).await;
            let max = saved
                .as_ref()
                .unwrap_or(instance)
                .backups
                .max_count
                .unwrap_or(DEFAULT_MAX_AUTOMATIC)
                .max(1);
            // `now` is taken here, inside the lock: `entry.created_at` was set before waiting
            // for it and another copy may have come in meanwhile.
            let now = now_secs().max(entry.created_at);
            let mut keep = vec![entry.id.clone()];
            keep.extend(protegido.map(str::to_owned));
            let game_dir = self.instance_game_dir(&instance.id)?;
            // This copy has no worlds, so it does not replace the ones that do.
            if worlds_disk_is_away(&game_dir) {
                tracing::warn!(instance = %instance.id, "the disk of the worlds is not there: the backups that have them are kept");
                let with_worlds = entries.iter().filter(|e| {
                    e.automatic
                        && worlds_in(&dir.join(format!("{}.zip", e.id)))
                            .is_none_or(|worlds| !worlds.is_empty())
                });
                keep.extend(with_worlds.map(|e| e.id.clone()));
            }
            // Nor the last one of each world that is on a disk that is not there.
            let mut away = worlds_away(&game_dir);
            if !away.is_empty() {
                tracing::warn!(instance = %instance.id, ?away, "the disk of these worlds is not there: the last backup of each one is kept");
                let mut newest_first: Vec<&BackupEntry> = entries.iter().collect();
                newest_first.sort_by_key(|e| std::cmp::Reverse(e.created_at));
                for e in newest_first {
                    if away.is_empty() {
                        break;
                    }
                    let worlds = worlds_in(&dir.join(format!("{}.zip", e.id))).unwrap_or_default();
                    let before = away.len();
                    away.retain(|world| !worlds.contains(world));
                    if away.len() < before {
                        keep.push(e.id.clone());
                    }
                }
            }
            let keep: Vec<&str> = keep.iter().map(String::as_str).collect();
            apply_retention(&dir, &mut entries, max as usize, &keep, now).await;
            self.save_entries(&instance.id, entries).await?;
        }
        Ok(entry)
    }

    /// Backups of the instance, from newest to oldest. It includes, as manual and unpinned, the
    /// zips that are on disk but not in `backups.json`.
    pub async fn list_backups(&self, instance_id: &str) -> Result<Vec<BackupEntry>> {
        self.load_entries(instance_id).await
    }

    pub async fn delete_backup(&self, instance_id: &str, backup_id: &str) -> Result<()> {
        let dir = self.backups_dir_of(instance_id)?;
        let zip = backup_zip(&dir, backup_id)?;
        let _turn = self.index_turn().await;
        let mut entries = self.load_entries(instance_id).await?;
        let before = entries.len();
        entries.retain(|e| e.id != backup_id);
        if entries.len() == before {
            return Err(no_backup(backup_id));
        }
        match tokio::fs::remove_file(&zip).await {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&zip, e)),
        }
        self.save_entries(instance_id, entries).await
    }

    pub async fn set_backup_pinned(
        &self,
        instance_id: &str,
        backup_id: &str,
        pinned: bool,
    ) -> Result<BackupEntry> {
        self.modify_entry(instance_id, backup_id, |e| e.pinned = pinned)
            .await
    }

    /// Changes the label; `None` or empty removes it.
    pub async fn set_backup_label(
        &self,
        instance_id: &str,
        backup_id: &str,
        label: Option<String>,
    ) -> Result<BackupEntry> {
        let label = clean_label(label);
        self.modify_entry(instance_id, backup_id, move |e| e.label = label)
            .await
    }

    /// Saves the instance's automatic backup settings.
    pub async fn update_backup_settings(
        &self,
        instance_id: &str,
        settings: BackupSettings,
    ) -> Result<BackupSettings> {
        if settings.interval_hours == Some(0) {
            return Err(Error::InvalidInput(
                "the interval must be at least 1 hour".into(),
            ));
        }
        if settings.max_count == Some(0) {
            return Err(Error::InvalidInput(
                "at least 1 automatic backup must be kept".into(),
            ));
        }
        let instance = self
            .update_instance(instance_id, |i| {
                // The caller builds `settings` without the fields this version does not know: the
                // instance's stay.
                let extra = std::mem::take(&mut i.backups.extra);
                i.backups = BackupSettings { extra, ..settings };
            })
            .await?;
        Ok(instance.backups)
    }

    /// Restores a backup (new format or inherited from Roxy). Fails if the instance's game is
    /// running.
    ///
    /// Before that it saves the current state in another backup («antes de restaurar <id>»,
    /// automatic and unpinned: it counts toward retention, but does not prune the one being
    /// restored), so that restoring can always be undone; its id goes in the report's notes. It
    /// costs one more copy of `game/`: whoever already saved their own, or the user who waives
    /// it, uses [`Core::restore_backup_without_safety_copy`].
    pub async fn restore_backup(
        &self,
        instance_id: &str,
        backup_id: &str,
        mode: RestoreMode,
    ) -> Result<RestoreReport> {
        let instance = self.get_instance(instance_id).await?;
        self.ensure_worlds_free(&instance.id, &self.worlds_of(&instance.id, true))
            .await?;
        let safety = self
            .create_backup_before_restore(
                &instance.id,
                backup_id,
                mode,
                format!("antes de restaurar {backup_id}"),
            )
            .await?;
        let mut report = self
            .restore_backup_without_safety_copy(&instance.id, backup_id, mode)
            .await?;
        report.notes.push(format!(
            "the previous state was saved in backup {}",
            safety.id
        ));
        Ok(report)
    }

    /// Like [`Core::restore_backup`], but without saving the current state first: whatever is in
    /// `game/` (or in `saves/`) now is lost. Only for whoever already saved it on their own or
    /// because the user asked for it.
    pub async fn restore_backup_without_safety_copy(
        &self,
        instance_id: &str,
        backup_id: &str,
        mode: RestoreMode,
    ) -> Result<RestoreReport> {
        let id = self.get_instance(instance_id).await?.id;
        let started = RESTORING.lock().unwrap().remove(&self.backups_dir_of(&id)?);
        self.ensure_worlds_free(&id, &self.worlds_of(&id, false))
            .await?;
        // Before waiting for a copy under way, which would prune the backup being restored.
        let start = match started {
            Some(start) => start,
            None => self.start_restore(&id).await,
        };
        let (instance, copy) = self.copy_turn(&id).await?;
        self.ensure_worlds_free(&instance.id, &self.worlds_of(&instance.id, false))
            .await?;
        self.ensure_worlds_disk(&instance.id, mode)?;
        let zip = self.existing_backup_zip(&instance.id, backup_id).await?;
        let game = self.backup_game(&zip, mode, &instance.game).await?;
        let job = RestoreJob {
            core: self.clone(),
            instance_id: instance.id.clone(),
            backup_id: backup_id.to_owned(),
            archive: zip.clone(),
            instance_dir: self.instance_dir(&instance.id)?,
            game_dir: self.instance_game_dir(&instance.id)?,
            mode,
            game_before: instance.game,
            game,
            last_games: start.last_games,
            _turns: [copy, start.turn],
            task_id: next_task_id(),
            events: self.inner.events.clone(),
        };
        let task = TaskGuard::new(&self.inner.events, job.task_id);
        let core = self.clone();
        let dir = job.instance_dir.clone();
        // All on the thread: closing Shard drops whoever waits for the restore, but it goes on.
        let work = move || {
            let report = job.run();
            if report.is_err() {
                let _ = run_to_end(&dir, async {
                    core.forget_recreated(&instance.id).await;
                    Ok(())
                });
            }
            if report.is_ok() && mode != RestoreMode::WorldsOnly {
                let _ = run_to_end(&dir, async {
                    core.forget_applied_fixes(&instance.id).await;
                    Ok(())
                });
            }
            task.finish(&report);
            report
        };
        blocking(work, &zip).await
    }

    /// The Minecraft version and loader that the `instance.json` of a full backup holds, already
    /// checked against the loader (I14). `None` if it is not a full restore (worlds only, mods
    /// and settings), it is in Roxy format, the copy does not carry that data or it is the same
    /// one the `actual` instance already has (nothing changes, so it is not validated, as in
    /// `update_instance`).
    /// If the saved combination changes and is no longer valid, it fails before touching
    /// anything. In "mods and settings" it fails, also before touching anything, if the
    /// backup's Minecraft version or loader is not the instance's.
    async fn backup_game(
        &self,
        zip: &Path,
        mode: RestoreMode,
        actual: &GameVersion,
    ) -> Result<Option<GameVersion>> {
        // `ModsAndSettings` keeps the current version and loader: the doctor never changes
        // them, and the worlds stay as they are, so going back to an older Minecraft could
        // damage worlds already played on the newer one.
        if mode == RestoreMode::ModsAndSettings {
            // But if the instance changed version or loader since the backup, its mods are
            // for another game: putting them back would only make it crash.
            let path = zip.to_owned();
            if let Some(game) = blocking(move || read_backup_game(&path), zip).await?
                && (game.mc != actual.mc || game.loader != actual.loader)
            {
                return Err(Error::InvalidInput(format!(
                    "the instance is now on {} {:?} and the backup's mods are for {} {:?}: \
                     nothing was undone; to go back to that version, restore the whole backup",
                    actual.mc, actual.loader, game.mc, game.loader
                )));
            }
        }
        if mode != RestoreMode::Full {
            return Ok(None);
        }
        let path = zip.to_owned();
        let Some(game) = blocking(move || read_backup_game(&path), zip).await? else {
            return Ok(None);
        };
        if game == *actual {
            return Ok(None);
        }
        match self.validate_game(&game).await {
            Ok(()) => Ok(Some(game)),
            Err(Error::InvalidInput(e)) => Err(Error::InvalidInput(format!(
                "the version saved in the backup ({} {:?}) is no longer valid: {e}; nothing was restored",
                game.mc, game.loader
            ))),
            Err(e) => Err(e),
        }
    }

    /// The end of [`RestoreJob::run`], for a restore whose Shard was killed with its files already
    /// swapped. It can be repeated if it is cut too. The previous files stay set aside: this
    /// deletes nothing.
    pub(crate) async fn finish_restore(
        &self,
        instance_id: &str,
        epoch: i64,
        plan: RestorePlan,
    ) -> Result<()> {
        let dir = self.instance_dir(instance_id)?;
        // Only what is still as the restore saw it: anything else was changed later.
        if let Some((from, to)) = &plan.content {
            let _turn = self.save_turn("content").await;
            let path = dir.join("content.json");
            let now = fs::read(&path).ok();
            if now.as_deref().map(to_text) == *from {
                let bytes = if plan.mode == RestoreMode::ModsAndSettings {
                    with_mods_from(to.as_bytes(), now.as_deref())
                } else {
                    to.clone().into_bytes()
                };
                write_atomic_std(&path, &bytes)?;
            }
        }
        if let Some((from, to)) = &plan.upgrade {
            let path = dir.join(RECORD_FILE);
            if fs::read(&path).ok().as_deref().map(to_text) == *from {
                put_or_remove(&path, to.as_deref().map(str::as_bytes))?;
            }
        }
        if plan.game.is_some() || plan.java.is_some() {
            self.update_instance_checking(instance_id, false, |i| {
                if let Some((_, to)) = plan.game.filter(|(from, _)| *from == i.game) {
                    i.game = to;
                }
                if let Some((_, to)) = plan.java.filter(|(from, _)| *from == i.java) {
                    i.java = to;
                }
            })
            .await?;
        }
        let game = self.instance_game_dir(instance_id)?;
        let [target, _, old] = swap_paths(plan.mode, &dir, epoch);
        let root = if plan.mode == RestoreMode::WorldsOnly {
            game
        } else {
            old.clone()
        };
        let from = old.clone();
        let failed = blocking(
            move || {
                let omitted: Vec<_> = collect_game_items(&root, &mut Vec::new())?
                    .iter()
                    .filter(|p| **p != from)
                    .filter_map(|p| Some(target.join(p.strip_prefix(&from).ok()?)))
                    .collect();
                Ok(bring_back_omitted(&from, &target, &omitted))
            },
            &old,
        )
        .await?;
        for note in failed {
            tracing::warn!(instance = %instance_id, "{note}");
        }
        if plan.mode != RestoreMode::WorldsOnly {
            self.forget_applied_fixes(instance_id).await;
        }
        Ok(())
    }

    /// The zip of a backup, or `no_backup` if it is not on disk.
    async fn existing_backup_zip(&self, instance_id: &str, backup_id: &str) -> Result<PathBuf> {
        let zip = backup_zip(&self.backups_dir_of(instance_id)?, backup_id)?;
        if tokio::fs::try_exists(&zip).await.unwrap_or(false) {
            Ok(zip)
        } else {
            Err(no_backup(backup_id))
        }
    }

    /// The instance has automatic backups on and its last one is older than its interval.
    async fn backup_is_due(&self, instance: &Instance) -> Result<bool> {
        if !instance.backups.auto {
            return Ok(false);
        }
        let interval = instance
            .backups
            .interval_hours
            .unwrap_or(DEFAULT_INTERVAL_HOURS)
            .max(1) as i64
            * 3600;
        let list = self.list_backups(&instance.id).await?;
        // `now` is taken after listing: this way the `created_at <= now` filter does not
        // discard as "future" a copy that was already in the list.
        let now = now_secs();
        let newest = list
            .iter()
            // A future date (clock set ahead, imported index) does not count: it would block
            // copies until the clock reaches it.
            .filter(|b| b.automatic && !es_futura(b.created_at, now))
            .map(|b| b.created_at)
            .max();
        Ok(newest.is_none_or(|t| now - t >= interval))
    }

    /// One pass of the scheduler: creates an automatic backup in each instance with
    /// `backups.auto` whose last automatic one is older than its interval.
    /// Instances with the game running are skipped.
    pub async fn run_backup_scheduler_once(&self) -> Vec<(String, Result<BackupEntry>)> {
        let mut out = Vec::new();
        let instances = match self.list_instances().await {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!(error = %e, "backup scheduler: could not list");
                return out;
            }
        };
        // The worlds of Bedrock are the engine's: a copy of its folder has none of them, and
        // `backup auto` no longer turns this on there.
        let copied =
            |i: &Instance| i.backups.auto && i.game.loader != crate::instance::LoaderKind::Bedrock;
        for instance in instances.into_iter().filter(copied) {
            let worlds = self.worlds_of(&instance.id, true);
            if self
                .ensure_worlds_free(&instance.id, &worlds)
                .await
                .is_err()
            {
                continue;
            }
            // Looked at again with the turn: another Shard may have just made it, or the person
            // turned automatic backups off meanwhile.
            let made = async {
                if !self.backup_is_due(&instance).await? {
                    return Ok(None);
                }
                let (instance, turn) = self.copy_turn(&instance.id).await?;
                if !self.backup_is_due(&instance).await? {
                    return Ok(None);
                }
                let request = BackupRequest {
                    label: None,
                    pinned: false,
                    automatic: true,
                };
                let made = self.create_backup_in_turn(instance, turn, request, None);
                made.await.map(Some)
            };
            let Some(result) = made.await.transpose() else {
                continue;
            };
            out.push((instance.id.clone(), result));
        }
        out
    }

    /// Launches the scheduler in the background: one pass now and another every `every`.
    /// `failed` receives the instances of a pass whose backup could not be made, and why. To stop
    /// it, `abort()` on the handle.
    pub fn spawn_backup_scheduler(
        &self,
        every: Duration,
        failed: impl Fn(Vec<(String, Error)>) + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                let mut errors = Vec::new();
                for (id, result) in core.run_backup_scheduler_once().await {
                    match result {
                        Ok(entry) => {
                            tracing::info!(instance = %id, backup = %entry.id, "automatic backup")
                        }
                        Err(e) => {
                            tracing::warn!(instance = %id, error = %e, "automatic backup failed");
                            // Its game was opened, which skips it like at the start of the
                            // pass, or it was deleted: that is no failure to tell.
                            let deleted = matches!(
                                core.get_instance(&id).await,
                                Err(Error::InstanceNotFound(_))
                            );
                            if !deleted && !matches!(e, Error::InstanceRunning(_)) {
                                errors.push((id, e));
                            }
                        }
                    }
                }
                if !errors.is_empty() {
                    failed(errors);
                }
                tokio::time::sleep(every).await;
            }
        })
    }

    // -- index -----------------------------------------------------------

    /// To read and change a `backups.json` without anyone else doing it at the same time: first
    /// the tasks of this process and then the other ones.
    async fn index_turn(&self) -> (Option<Turn>, MutexGuard<'static, ()>) {
        let here = INDEX_LOCK.lock().await;
        let all = match take_turn(self.paths().root(), "backups", Some(INDEX_WAIT)).await {
            Ok(turn) => turn,
            Err(Busy) => {
                tracing::warn!("another Shard does not finish changing the list of backups");
                None
            }
        };
        (all, here)
    }

    /// `backups.json` combined with what is on disk, from newest to oldest.
    async fn load_entries(&self, instance_id: &str) -> Result<Vec<BackupEntry>> {
        let dir = self.backups_dir_of(instance_id)?;
        let index_path = dir.join("backups.json");
        let known = match read_json::<BackupIndex>(&index_path).await {
            Ok(index) => index.map(|i| i.entries).unwrap_or_default(),
            Err(Error::Json { .. }) => {
                // Corrupt index: it is set aside and rebuilt from the zips.
                let aside = dir.join(format!("backups.json.corrupto-{}", now_secs()));
                tracing::warn!(path = %index_path.display(), "unreadable backups.json; set aside");
                let _ = tokio::fs::rename(&index_path, &aside).await;
                Vec::new()
            }
            Err(e) => return Err(e),
        };
        let mut on_disk = Vec::new();
        match tokio::fs::read_dir(&dir).await {
            // A link whose disk is not there is not an empty folder.
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && dir
                        .ancestors()
                        .take(2)
                        .any(|d| d.is_symlink() && !d.exists()) =>
            {
                return Err(Error::io(&dir, e));
            }
            Ok(mut rd) => {
                while let Some(item) = rd.next_entry().await.map_err(|e| Error::io(&dir, e))? {
                    let path = item.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("zip") {
                        continue;
                    }
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    // What macOS writes next to each file on exFAT or a network disk.
                    if stem.starts_with("._") {
                        continue;
                    }
                    let Ok(meta) = item.metadata().await else {
                        continue;
                    };
                    if meta.is_file() {
                        on_disk.push((stem.to_owned(), meta));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&dir, e)),
        }
        let mut entries: Vec<BackupEntry> = Vec::new();
        for (stem, meta) in on_disk {
            if let Some(known) = known.iter().find(|e| e.id == stem) {
                entries.push(known.clone());
                continue;
            }
            let created_at = stem
                .strip_prefix("backup-")
                .and_then(|n| n.parse().ok())
                .or_else(|| mtime_secs(&meta))
                .unwrap_or(0);
            entries.push(BackupEntry {
                id: stem,
                created_at,
                size_bytes: meta.len(),
                pinned: false,
                label: None,
                automatic: false,
            });
        }
        entries.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(entries)
    }

    /// Adds to the backups of the instance those of the folder `from`, without replacing any: one
    /// with the same name stays there.
    pub(crate) async fn merge_backups(&self, instance_id: &str, from: &Path) -> Result<()> {
        let dir = self.backups_dir_of(instance_id)?;
        let _turn = self.index_turn().await;
        let index = from.join("backups.json");
        // Unreadable, the zips are found without it.
        let brought = read_json::<BackupIndex>(&index).await.ok().flatten();
        let mut entries = self.load_entries(instance_id).await?;
        for e in brought.map(|i| i.entries).unwrap_or_default() {
            if entries.iter().all(|x| x.id != e.id) {
                entries.push(e);
            }
        }
        // First the list: if it is cut here, the next start goes on.
        self.save_entries(instance_id, entries).await?;
        let mut clash = 0;
        for item in fs::read_dir(from).map_err(|e| Error::io(from, e))? {
            let path = item.map_err(|e| Error::io(from, e))?.path();
            let to = dir.join(path.file_name().unwrap_or_default());
            if path == index {
                continue;
            }
            if to.symlink_metadata().is_ok() {
                clash += 1;
                continue;
            }
            fs::rename(&path, &to).map_err(|e| Error::io(&path, e))?;
        }
        if clash > 0 {
            tracing::warn!(path = %from.display(), clash, "backups with the name of another one stay there");
            return Ok(());
        }
        fs::remove_dir_all(from).map_err(|e| Error::io(from, e))
    }

    async fn save_entries(&self, instance_id: &str, entries: Vec<BackupEntry>) -> Result<()> {
        let path = self.backups_dir_of(instance_id)?.join("backups.json");
        write_json(
            &path,
            &BackupIndex {
                schema: BACKUP_SCHEMA,
                entries,
            },
        )
        .await
    }

    async fn modify_entry(
        &self,
        instance_id: &str,
        backup_id: &str,
        f: impl FnOnce(&mut BackupEntry),
    ) -> Result<BackupEntry> {
        single_segment(backup_id)?;
        let _turn = self.index_turn().await;
        let mut entries = self.load_entries(instance_id).await?;
        let entry = entries
            .iter_mut()
            .find(|e| e.id == backup_id)
            .ok_or_else(|| no_backup(backup_id))?;
        f(entry);
        let updated = entry.clone();
        self.save_entries(instance_id, entries).await?;
        Ok(updated)
    }
}

fn no_backup(id: &str) -> Error {
    Error::InvalidInput(format!("backup {id} does not exist"))
}

fn backup_zip(dir: &Path, backup_id: &str) -> Result<PathBuf> {
    Ok(dir.join(format!("{}.zip", single_segment(backup_id)?)))
}

fn clean_label(label: Option<String>) -> Option<String> {
    label.map(|l| l.trim().to_owned()).filter(|l| !l.is_empty())
}

/// The id of a new backup. Its `.part` is created here, so that no other process takes the same.
fn reserve_id(dir: &Path) -> Result<String> {
    loop {
        let id = format!("backup-{}", unique_epoch(dir));
        let part = dir.join(format!("{id}.zip.part"));
        match fs::File::create_new(&part).map(drop) {
            // Another process may have just turned its `.part` into the zip.
            Ok(()) if dir.join(format!("{id}.zip")).exists() => {
                let _ = fs::remove_file(&part);
            }
            Ok(()) => return Ok(id),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(Error::io(&part, e)),
        }
    }
}

/// Free start epoch in `dir`: it never repeats one already given in this process (even if
/// the backup was deleted) or that of an existing zip.
fn unique_epoch(dir: &Path) -> i64 {
    static LAST: AtomicI64 = AtomicI64::new(0);
    let mut n = now_secs().max(LAST.load(Ordering::Relaxed) + 1);
    while dir.join(format!("backup-{n}.zip")).exists()
        || dir.join(format!("backup-{n}.zip.part")).exists()
    {
        n += 1;
    }
    LAST.fetch_max(n, Ordering::Relaxed);
    n
}

/// Margin, in seconds, before treating a date as "future". It covers a race between two
/// processes (CLI and UI), two copies that cross a second or a clock jump (NTP) of a few
/// seconds: those copies are real and recent.
const TOLERANCIA_FUTURO_SECS: i64 = 300;

/// A date later than `now` plus the tolerance (clock set ahead, Roxy's `createdAt`) is not
/// reliable.
fn es_futura(created_at: i64, now: i64) -> bool {
    created_at > now.saturating_add(TOLERANCIA_FUTURO_SECS)
}

/// `game/` or `saves/` is a link to another disk that is not there now (unplugged, dead).
fn worlds_disk_is_away(game_dir: &Path) -> bool {
    [game_dir.to_owned(), game_dir.join("saves")]
        .iter()
        .any(|p| p.is_symlink() && !p.exists())
}

/// The worlds of `saves/` that are links to a disk that is not there now.
fn worlds_away(game_dir: &Path) -> BTreeSet<String> {
    let saves = fs::read_dir(game_dir.join("saves"));
    let worlds = saves.into_iter().flatten().flatten();
    worlds
        .filter(|e| e.path().is_symlink() && !e.path().exists())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

/// The folders of `saves/` in the zip of a backup. `None` if it cannot be read: it may have worlds.
fn worlds_in(path: &Path) -> Option<BTreeSet<String>> {
    let file = fs::File::open(path).ok()?;
    let zip = zip::ZipArchive::new(io::BufReader::new(file)).ok()?;
    let worlds = zip.file_names().filter_map(|n| {
        let n = n.ok()?;
        // Those of Roxy do not have `game/`.
        let in_saves = n
            .strip_prefix("game/")
            .unwrap_or(&n)
            .strip_prefix("saves/")?;
        let world = in_saves.split('/').next()?;
        (!world.is_empty()).then(|| world.to_owned())
    });
    Some(worlds.collect())
}

/// Leaves at most `max` unpinned automatic ones (the newest). Manual and pinned ones are
/// never touched, nor are those in `keep` (the copy just made and, if there is one, the
/// backup about to be restored, and those with worlds while their disk is not there). A
/// future date (see `es_futura`) counts as the oldest: this way it does not make the one
/// just made look old or take up one of the `max` slots forever. A zip it cannot delete stays
/// in `entries`, so the next copy tries again.
async fn apply_retention(
    dir: &Path,
    entries: &mut Vec<BackupEntry>,
    max: usize,
    keep: &[&str],
    now: i64,
) {
    let mut candidates: Vec<&BackupEntry> = entries
        .iter()
        .filter(|e| e.automatic && !e.pinned && !keep.contains(&e.id.as_str()))
        .collect();
    // Those in `keep` that count as unpinned automatic ones take slots out of the `max`.
    let keep_cuenta = entries
        .iter()
        .filter(|e| keep.contains(&e.id.as_str()) && e.automatic && !e.pinned)
        .count();
    let max = max.saturating_sub(keep_cuenta);
    if candidates.len() <= max {
        return;
    }
    let edad = |e: &BackupEntry| {
        if es_futura(e.created_at, now) {
            i64::MIN
        } else {
            e.created_at
        }
    };
    candidates.sort_by(|a, b| (edad(a), &a.id).cmp(&(edad(b), &b.id)));
    let doomed: Vec<String> = candidates[..candidates.len() - max]
        .iter()
        .map(|e| e.id.clone())
        .collect();
    let mut gone = Vec::with_capacity(doomed.len());
    for id in doomed {
        let path = dir.join(format!("{id}.zip"));
        match tokio::fs::remove_file(&path).await {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(error = %e, path = %path.display(), "could not delete an old backup; the next copy tries again");
            }
            _ => gone.push(id),
        }
    }
    entries.retain(|e| !gone.contains(&e.id));
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
    path: &Path,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::io(path, io::Error::other(format!("task interrupted: {e}"))))?
}

/// Runs `work` to its end on a blocking thread, with a runtime of its own: by then the one of the
/// app may be closing.
fn run_to_end<T>(dir: &Path, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|e| Error::io(dir, e))?
        .block_on(work)
}

fn zip_error(path: &Path, e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(e) => Error::io(path, e),
        other => Error::InvalidInput(format!("{}: {other}", path.display())),
    }
}

/// Emits `Progress` every 32 files and at the end.
struct Ticker {
    events: EventBus,
    task_id: u64,
    /// The instance, to tell apart the backups that are made at once.
    owner: Option<String>,
    stage: &'static str,
    total: u64,
    done: u64,
}

impl Ticker {
    fn tick(&mut self) {
        self.done += 1;
        if self.done.is_multiple_of(32) || self.done >= self.total {
            self.events.emit(Event::Progress {
                task_id: self.task_id,
                owner: self.owner.clone(),
                stage: self.stage.into(),
                done: self.done,
                total: self.total.max(self.done),
                unit: ProgressUnit::Files,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Creating the zip
// ---------------------------------------------------------------------------

struct ZipJob {
    instance_id: String,
    instance_dir: PathBuf,
    game_dir: PathBuf,
    part: PathBuf,
    task_id: u64,
    events: EventBus,
}

enum ItemKind {
    Dir,
    File { size: u64, mode: u32 },
}

struct Item {
    abs: PathBuf,
    /// Name inside the zip (with `/`).
    name: String,
    kind: ItemKind,
}

impl Item {
    /// Its path and its name in the zip once turned on or off: `<name>.disabled`, or
    /// `datapacks/.disabled/<name>` for a datapack (and what is in it, if it is a folder).
    fn switched(&self) -> (PathBuf, String) {
        if let ["game", "saves", _, "datapacks", pack] =
            self.name.splitn(5, '/').collect::<Vec<_>>()[..]
            // `<name>.disabled` is the old form of a disabled datapack.
            && (pack.contains('/') || !pack.ends_with(".disabled"))
            && let Some(packs) = self.abs.ancestors().nth(pack.split('/').count())
        {
            let to = match pack.strip_prefix(".disabled/") {
                Some(on) => on.to_owned(),
                None => format!(".disabled/{pack}"),
            };
            let prefix = &self.name[..self.name.len() - pack.len()];
            return (packs.join(&to), format!("{prefix}{to}"));
        }
        match self.name.strip_suffix(".disabled") {
            Some(name) => (self.abs.with_extension(""), name.to_owned()),
            None => {
                let mut abs = self.abs.clone().into_os_string();
                abs.push(".disabled");
                (abs.into(), format!("{}.disabled", self.name))
            }
        }
    }
}

impl ZipJob {
    /// Leaves the whole zip in `part`.
    fn build(&self) -> Result<()> {
        let mut items = Vec::new();
        // Metadatos de la instancia.
        for file in ["instance.json", "content.json", RECORD_FILE] {
            let abs = self.instance_dir.join(file);
            match fs::metadata(&abs) {
                Ok(meta) if meta.is_file() => items.push(Item {
                    abs,
                    name: file.to_owned(),
                    kind: ItemKind::File {
                        size: meta.len(),
                        mode: mode_of(&meta),
                    },
                }),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound && file != "instance.json" => {}
                Err(e) => return Err(Error::io(&abs, e)),
            }
        }
        items.push(Item {
            abs: self.game_dir.clone(),
            name: "game/".into(),
            kind: ItemKind::Dir,
        });
        collect_game_items(&self.game_dir, &mut items)?;
        #[cfg(test)]
        tests::pause(self.part.parent().unwrap());

        let file = fs::File::create(&self.part).map_err(|e| Error::io(&self.part, e))?;
        let mut zip = zip::ZipWriter::new(io::BufWriter::new(file));
        let mut ticker = Ticker {
            events: self.events.clone(),
            task_id: self.task_id,
            owner: Some(self.instance_id.clone()),
            stage: "backup",
            total: items.len() as u64,
            done: 0,
        };
        let base = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for item in &items {
            match item.kind {
                ItemKind::Dir => {
                    // A datapack turned on or off takes its folder along: an empty one with its
                    // name would come back as another datapack.
                    if item.name == "game/" || item.abs.exists() {
                        zip.add_directory(item.name.as_str(), base)
                            .map_err(|e| zip_error(&self.part, e))?;
                    }
                }
                ItemKind::File { size, mode } => {
                    let mut name = item.name.clone();
                    let mut src = match fs::File::open(&item.abs) {
                        Ok(f) => f,
                        // It disappeared between the listing and the copy, or was turned on or off.
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            let (abs, switched) = item.switched();
                            let Ok(f) = fs::File::open(abs) else { continue };
                            if items.iter().any(|i| i.name == switched) {
                                continue;
                            }
                            name = switched;
                            f
                        }
                        Err(e) => return Err(Error::io(&item.abs, e)),
                    };
                    let modified = src.metadata().ok().and_then(|m| mtime_secs(&m));
                    let opts = base
                        .unix_permissions(mode)
                        .large_file(size >= u64::from(u32::MAX))
                        .with_extended_timestamp(
                            modified.and_then(|t| t.try_into().ok()),
                            None,
                            None,
                        )
                        .map_err(|e| zip_error(&self.part, e))?;
                    zip.start_file(name.as_str(), opts)
                        .map_err(|e| zip_error(&self.part, e))?;
                    io::copy(&mut src, &mut zip).map_err(|e| Error::io(&item.abs, e))?;
                }
            }
            ticker.tick();
        }
        let mut writer = zip.finish().map_err(|e| zip_error(&self.part, e))?;
        writer.flush().map_err(|e| Error::io(&self.part, e))?;
        let file = writer
            .into_inner()
            .map_err(|e| Error::io(&self.part, e.into_error()))?;
        file.sync_all().map_err(|e| Error::io(&self.part, e))
    }
}

#[cfg(unix)]
fn mode_of(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o777
}

#[cfg(not(unix))]
fn mode_of(_meta: &fs::Metadata) -> u32 {
    0o644
}

/// Sorted list of what goes into the backup under `game/`. It returns what it leaves out
/// that is really under `game/` (not behind a link), with its path.
fn collect_game_items(game_dir: &Path, items: &mut Vec<Item>) -> Result<Vec<PathBuf>> {
    let root = match fs::canonicalize(game_dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(game_dir, e)),
    };
    let mut walk = Walk {
        root: &root,
        visited: HashSet::from([root.clone()]),
        items,
        omitted: Vec::new(),
    };
    walk.dir(game_dir, "", false)?;
    Ok(walk.omitted)
}

/// Whether the backup leaves out this entry of `game/` (with whatever is inside it).
/// It is the only criterion: the backup and the full restore both use it, and the restore
/// puts back in place what was omitted instead of deleting it. `visited` (canonical folders
/// already walked) gains the linked outside folders that get in, to avoid loops through
/// links that point to an ancestor.
fn omitted_by_backup(
    name: &OsStr,
    top_level: bool,
    path: &Path,
    meta: &fs::Metadata,
    root: &Path,
    visited: &mut HashSet<PathBuf>,
) -> bool {
    let Some(name) = name.to_str() else {
        tracing::warn!(path = %path.display(), "non-UTF-8 name: left out of the backup");
        return true;
    };
    // Linux and macOS allow it, but in a zip it reads as a folder separator: the file would come
    // back on top of another one, or as an unsafe path that stops the whole restore.
    if name.contains('\\') {
        tracing::warn!(path = %path.display(), "name with a backslash: left out of the backup");
        return true;
    }
    if (top_level && EXCLUDED_TOP_LEVEL.contains(&name)) || name.ends_with(".tmp") {
        return true;
    }
    if !meta.file_type().is_symlink() {
        // Pipes, sockets and devices are not included.
        return !meta.is_dir() && !meta.is_file();
    }
    // Enlace roto.
    let (Ok(target), Ok(tmeta)) = (fs::canonicalize(path), fs::metadata(path)) else {
        return true;
    };
    if tmeta.is_dir() {
        // Inside the game its content already enters through its real path.
        if target.starts_with(root) {
            return true;
        }
        if root.starts_with(&target) || !visited.insert(target) {
            tracing::warn!(path = %path.display(), "repeated or looping link: left out of the backup");
            return true;
        }
        false
    } else if tmeta.is_file() {
        if !target.starts_with(root) {
            tracing::warn!(path = %path.display(), "link to a file outside game/: left out of the backup");
            return true;
        }
        false
    } else {
        true
    }
}

struct Walk<'a> {
    root: &'a Path,
    visited: HashSet<PathBuf>,
    items: &'a mut Vec<Item>,
    omitted: Vec<PathBuf>,
}

impl Walk<'_> {
    /// `via_link`: `dir` was reached through a link to a folder outside; what is omitted in
    /// there does not belong to `game/` and is not recorded.
    fn dir(&mut self, dir: &Path, prefix: &str, via_link: bool) -> Result<()> {
        let mut children = fs::read_dir(dir)
            .map_err(|e| Error::io(dir, e))?
            .collect::<io::Result<Vec<_>>>()
            .map_err(|e| Error::io(dir, e))?;
        children.sort_by_key(|c| c.file_name());
        for child in children {
            let path = child.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(Error::io(&path, e)),
            };
            let file_name = child.file_name();
            if omitted_by_backup(
                &file_name,
                prefix.is_empty(),
                &path,
                &meta,
                self.root,
                &mut self.visited,
            ) {
                if !via_link {
                    self.omitted.push(path);
                }
                continue;
            }
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            let zip_name = format!("game/{rel}");
            let is_link = meta.file_type().is_symlink();
            let meta = if is_link {
                // What is on the other side; if it disappeared, nothing.
                match fs::metadata(&path) {
                    Ok(m) => m,
                    Err(_) => continue,
                }
            } else {
                meta
            };
            if meta.is_dir() {
                self.items.push(Item {
                    abs: path.clone(),
                    name: format!("{zip_name}/"),
                    kind: ItemKind::Dir,
                });
                self.dir(&path, &rel, via_link || is_link)?;
            } else if meta.is_file() {
                self.items.push(Item {
                    abs: path,
                    name: zip_name,
                    kind: ItemKind::File {
                        size: meta.len(),
                        mode: mode_of(&meta),
                    },
                });
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Restaurar
// ---------------------------------------------------------------------------

/// What a restore of `epoch` replaces, where it extracts and where it sets aside what was there.
pub(crate) fn swap_paths(mode: RestoreMode, instance_dir: &Path, epoch: i64) -> [PathBuf; 3] {
    let game = instance_dir.join("game");
    let target = match mode {
        RestoreMode::WorldsOnly => game.join("saves"),
        RestoreMode::Full | RestoreMode::ModsAndSettings => game,
    };
    let beside = |state: &str| {
        let mut path = target.clone().into_os_string();
        path.push(format!(".{state}-{epoch}"));
        PathBuf::from(path)
    };
    let (new, old) = (beside("new"), beside("old"));
    [target, new, old]
}

struct RestoreJob {
    core: Core,
    instance_id: String,
    backup_id: String,
    archive: PathBuf,
    instance_dir: PathBuf,
    game_dir: PathBuf,
    mode: RestoreMode,
    last_games: LastGames,
    /// The version and loader of the instance, those that the backup was compared with.
    game_before: GameVersion,
    /// The version and loader that come back, if they change (see `Core::backup_game`).
    game: Option<GameVersion>,
    /// Those of `Core::copy_turn` and `Core::restore_turn`: closing Shard drops whoever waits for
    /// the restore, but its thread goes on, and nobody else may copy or restore until it ends.
    _turns: [Option<Turn>; 2],
    task_id: u64,
    events: EventBus,
}

struct Extracted {
    files: u64,
    /// There was some entry under the prefix. The directory alone does not count.
    matched: bool,
}

impl RestoreJob {
    fn run(self) -> Result<RestoreReport> {
        let open = || -> Result<zip::ZipArchive<fs::File>> {
            let file = fs::File::open(&self.archive).map_err(|e| Error::io(&self.archive, e))?;
            zip::ZipArchive::new(file).map_err(|e| zip_error(&self.archive, e))
        };
        // Primera pasada: nombres seguros y formato.
        let mut zip = open()?;
        let mut layout = BackupLayout::LegacyRoxy;
        let mut has_instance_json = false;
        let mut has_content = false;
        let mut has_record = false;
        let mut total = 0u64;
        for i in 0..zip.len() {
            let entry = zip
                .by_index_raw(i)
                .map_err(|e| zip_error(&self.archive, e))?;
            let Some(rel) = entry_path(&entry) else {
                return Err(Error::InvalidInput(format!(
                    "the backup contains an unsafe path ({:?}); not restored",
                    String::from_utf8_lossy(entry.name_raw())
                )));
            };
            let rel = path_to_slash(&rel);
            if rel == "game" || rel.starts_with("game/") {
                layout = BackupLayout::Current;
            }
            has_instance_json |= rel == "instance.json";
            has_content |= rel == "content.json";
            has_record |= rel == RECORD_FILE;
            total += 1;
        }
        drop(zip);

        // Until this function returns, whoever opens Shard leaves the folders of this epoch alone.
        let marker = RestoreMarker::new(&self.instance_dir)?;
        let epoch = marker.epoch();
        let mut notes = Vec::new();
        let mut ticker = Ticker {
            events: self.events.clone(),
            task_id: self.task_id,
            owner: Some(self.instance_id.clone()),
            stage: "restore",
            total,
            done: 0,
        };
        let strip = match (layout, self.mode) {
            (BackupLayout::Current, RestoreMode::Full) => "game/",
            (BackupLayout::Current, RestoreMode::WorldsOnly) => "game/saves/",
            (BackupLayout::Current, RestoreMode::ModsAndSettings) => "game/",
            (BackupLayout::LegacyRoxy, RestoreMode::Full | RestoreMode::ModsAndSettings) => "",
            (BackupLayout::LegacyRoxy, RestoreMode::WorldsOnly) => "saves/",
        };
        let legacy_filter = layout == BackupLayout::LegacyRoxy && self.mode == RestoreMode::Full;

        // Where it is extracted and what is replaced.
        let (target, parent) = match self.mode {
            RestoreMode::Full | RestoreMode::ModsAndSettings => {
                (self.game_dir.clone(), self.instance_dir.clone())
            }
            RestoreMode::WorldsOnly => (self.game_dir.join("saves"), self.game_dir.clone()),
        };
        fs::create_dir_all(&parent).map_err(|e| Error::io(&parent, e))?;
        let target_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::InvalidPath(target.display().to_string()))?
            .to_owned();
        let staging = parent.join(format!("{target_name}.new-{epoch}"));
        remove_any(&staging)?;
        fs::create_dir_all(&staging).map_err(|e| Error::io(&staging, e))?;

        // What was extracted, plus the backup's `content.json`, `instance.json` and record of the
        // pack. That record goes with the mods: `Some(None)` is that the backup had none.
        type Bytes = Option<Vec<u8>>;
        type Extras = (Extracted, Bytes, Bytes, Option<Bytes>);
        let extracted = (|| -> Result<Extras> {
            let mut zip = open()?;
            let extracted = extract_filtered(
                &mut zip,
                &self.archive,
                &staging,
                strip,
                |rel| match self.mode {
                    // Only what the doctor can change; the selection is made here, so it also
                    // works with backups that saved the whole `game/`.
                    RestoreMode::ModsAndSettings => is_settings_entry(rel),
                    _ => !legacy_filter || !legacy_excluded(rel),
                },
                &mut ticker,
            )?;
            // `content.json` and `instance.json` only in new format, and not when restoring
            // only the worlds.
            let full = layout == BackupLayout::Current
                && matches!(self.mode, RestoreMode::Full | RestoreMode::ModsAndSettings);
            let mut read = |name: &str| -> Result<Vec<u8>> {
                let mut entry = zip.by_name(name).map_err(|e| zip_error(&self.archive, e))?;
                let mut buf = Vec::new();
                entry
                    .read_to_end(&mut buf)
                    .map_err(|e| Error::io(&self.archive, e))?;
                Ok(buf)
            };
            let content = if full && has_content {
                Some(read("content.json")?)
            } else {
                None
            };
            let instance = if full && has_instance_json {
                Some(read("instance.json")?)
            } else {
                None
            };
            let record = match (full, has_record) {
                (true, true) => Some(Some(read(RECORD_FILE)?)),
                (true, false) => Some(None),
                (false, _) => None,
            };
            Ok((extracted, content, instance, record))
        })();
        let (extracted, content, instance_json, record) = match extracted {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(e);
            }
        };
        if self.mode == RestoreMode::WorldsOnly && !extracted.matched {
            let _ = fs::remove_dir_all(&staging);
            return Err(Error::InvalidInput(
                "the backup contains no worlds (saves/)".into(),
            ));
        }
        // Before the previous ones are deleted: after a power cut there would be neither.
        sync_tree(&staging).inspect_err(|_| {
            let _ = fs::remove_dir_all(&staging);
        })?;

        // The doctor's fixes change `java` (memory, JVM arguments): the backup must be able to undo
        // them.
        let java = instance_json.map(|b| backup_java(&b));

        // What the backup never stores (logs, `*.tmp`, omitted links…) is looked at before the
        // swap, with the same criterion as the backup. If it cannot be seen, it is not restored:
        // a backup could not be made either.
        let mut omitted =
            collect_game_items(&self.game_dir, &mut Vec::new()).inspect_err(|_| {
                let _ = fs::remove_dir_all(&staging);
            })?;
        // Only what is omitted inside what gets replaced matters: the rest of `game/` does not
        // move.
        match self.mode {
            RestoreMode::Full => {}
            RestoreMode::WorldsOnly => omitted.retain(|p| p != &target && p.starts_with(&target)),
            RestoreMode::ModsAndSettings => omitted.retain(|p| {
                p.strip_prefix(&self.game_dir)
                    .is_ok_and(|rel| is_settings_entry(&path_to_slash(rel)))
            }),
        }

        // Extracting can take minutes: another window, the CLI or a shortcut may have opened the
        // game meanwhile, and its folder is not moved from under it. Nor if that game has already
        // ended: no backup has what was played. Or it may have deleted the instance, or changed its
        // version, which would stay with the files of the other one. The turn is kept until
        // everything is in place: no game opens in between.
        #[cfg(test)]
        tests::pause(&self.instance_dir);
        let core = &self.core;
        let turn = run_to_end(&self.instance_dir, async {
            let turn = core.sessions_turn().await;
            let now = core.get_instance(&self.instance_id).await?;
            let worlds = core.worlds_of(&self.instance_id, false);
            core.ensure_worlds_free(&self.instance_id, &worlds).await?;
            core.ensure_not_played_since(&self.instance_id, &worlds, &self.last_games)
                .await?;
            let before = &self.game_before;
            if (&now.game.mc, now.game.loader) != (&before.mc, before.loader) {
                return Err(Error::InvalidInput(
                    "the instance changed version or loader meanwhile: nothing was restored".into(),
                ));
            }
            // If Shard is killed with the files already swapped, the next start does the rest.
            marker.write_plan(&RestorePlan {
                mode: self.mode,
                set_aside: match self.mode {
                    RestoreMode::ModsAndSettings => settings_names_in(&target)?,
                    _ if fs::symlink_metadata(&target).is_ok() => vec![target_name.clone()],
                    _ => Vec::new(),
                },
                content: content.as_deref().map(|to| {
                    let from = fs::read(self.instance_dir.join("content.json")).ok();
                    (from.as_deref().map(to_text), to_text(to))
                }),
                upgrade: record.as_ref().map(|to| {
                    let from = fs::read(self.instance_dir.join(RECORD_FILE)).ok();
                    (from.as_deref().map(to_text), to.as_deref().map(to_text))
                }),
                game: self.game.clone().map(|to| (now.game, to)),
                java: match &java {
                    Some(Ok(to)) => Some((now.java, to.clone())),
                    _ => None,
                },
                last_game: self.last_games.get(&self.instance_id).copied(),
            })?;
            Ok(turn)
        })
        .inspect_err(|_| {
            let _ = fs::remove_dir_all(&staging);
        })?;

        // The updates under way stop here: they would change the files that are going in.
        {
            let mut restores = self.core.inner.restores.lock().unwrap();
            let count = restores.count.entry(self.instance_id.clone()).or_default();
            match self.mode {
                RestoreMode::WorldsOnly => count.worlds += 1,
                RestoreMode::Full | RestoreMode::ModsAndSettings => count.files += 1,
            }
        }

        // Swap: the current one is set aside, the restored one goes in and only then is the old one
        // deleted. In "mods and settings" only the settings entries are swapped.
        // If going back fails too, what was extracted stays: with it, the next start tries again.
        let discard_staging = || {
            // First: without the staging folder, a swap undone looks like one that ended.
            marker.forget_plan();
            let set_aside = parent.join(format!("{target_name}.old-{epoch}"));
            if fs::symlink_metadata(set_aside).is_err() {
                let _ = fs::remove_dir_all(&staging);
            }
        };
        let (old, moved) = if self.mode == RestoreMode::ModsAndSettings {
            swap_in_settings(&target, &staging, epoch)
        } else {
            swap_in(&target, &staging, epoch).map(|old| (old, SettingsSwap::default()))
        }
        .inspect_err(|_| discard_staging())?;
        let rollback = || {
            if self.mode == RestoreMode::ModsAndSettings {
                rollback_swap_settings(&target, old.as_deref(), &moved, &staging);
            } else {
                rollback_swap(&target, old.as_deref(), &staging);
            }
            discard_staging();
        };
        let mut content_restored = false;
        let content_json = self.instance_dir.join("content.json");
        #[cfg(test)]
        tests::pause(&content_json);
        // Another Shard may be adding to it what it has just installed.
        let content_turn = run_to_end(&self.instance_dir, async {
            Ok(core.save_turn("content").await)
        })
        .inspect_err(|_| rollback())?;
        let previous_content = fs::read(&content_json).ok();
        if let Some(bytes) = content {
            // Only `mods/` comes back: the rest of the records (packs, shaders, datapacks, the
            // modpack) stay as they are now, like their files.
            let bytes = if self.mode == RestoreMode::ModsAndSettings {
                with_mods_from(&bytes, previous_content.as_deref())
            } else {
                bytes
            };
            if let Err(e) = write_atomic_std(&content_json, &bytes) {
                rollback();
                return Err(e);
            }
            content_restored = true;
        }
        let record_json = self.instance_dir.join(RECORD_FILE);
        let previous_record = fs::read(&record_json).ok();
        let put_records_back = || {
            if content_restored {
                let _ = put_or_remove(&content_json, previous_content.as_deref());
            }
            let _ = put_or_remove(&record_json, previous_record.as_deref());
        };
        if let Some(record) = &record
            && let Err(e) = put_or_remove(&record_json, record.as_deref())
        {
            put_records_back();
            rollback();
            return Err(e);
        }
        drop(content_turn);
        // The version and the loader come back with the files: the copy's mods are no good on
        // another Minecraft. They are saved here, and before deleting the previous files, so that
        // closing Shard does not leave one without the other. The version, also if the Java
        // settings next to it cannot be read; `backup_game` already checked it.
        let java_restored = matches!(java, Some(Ok(_)));
        if java_restored || self.game.is_some() {
            let update = |i: &mut Instance| {
                if let Some(Ok(java)) = &java {
                    i.java = java.clone();
                }
                if let Some(g) = &self.game {
                    i.game = g.clone();
                }
            };
            #[cfg(test)]
            tests::pause(&self.instance_dir.join("instance.json"));
            let saved = run_to_end(
                &self.instance_dir,
                core.update_instance_checking(&self.instance_id, false, update),
            );
            if let Err(e) = saved {
                put_records_back();
                rollback();
                return Err(e);
            }
        }
        // What the backup never stores is kept. If something does not go back in its place, the
        // previous copy stays so as not to lose it.
        let failed = match &old {
            Some(old) => bring_back_omitted(old, &target, &omitted),
            None => Vec::new(),
        };
        marker.forget_plan();
        if let Some(old) = &old {
            // Deleting a big folder takes a while, and nothing uses it any more.
            drop(turn);
            if !failed.is_empty() {
                notes.extend(failed);
                notes.push(format!("the previous copy is kept at {}", old.display()));
            } else if let Err(e) = fs::remove_dir_all(old) {
                notes.push(format!(
                    "could not delete the previous copy {}: {e}",
                    old.display()
                ));
            }
        }

        let instance_settings_kept = layout == BackupLayout::Current && has_instance_json;
        if let Some(Err(e)) = java {
            notes.push(format!(
                "could not read the Java settings from the backup: {e}; keeping the current ones"
            ));
        }
        match (layout, self.mode) {
            (BackupLayout::Current, RestoreMode::Full | RestoreMode::ModsAndSettings) => {
                if java_restored {
                    notes.push(
                        "restoring the Java settings from the backup; the rest of the instance settings are kept"
                            .into(),
                    );
                }
                if !content_restored {
                    notes.push("the backup has no content.json: keeping the current one".into());
                }
                if self.mode == RestoreMode::ModsAndSettings {
                    notes.push(settings_only_note(java_restored));
                }
            }
            (BackupLayout::LegacyRoxy, RestoreMode::Full | RestoreMode::ModsAndSettings) => {
                notes.push(
                    "legacy Roxy backup: instance.json, .modrinth_sources.json and launch records are not applied"
                        .into(),
                );
                if self.mode == RestoreMode::ModsAndSettings {
                    notes.push(settings_only_note(false));
                }
            }
            (_, RestoreMode::WorldsOnly) => {
                notes
                    .push("only saves/ was restored; the rest of the instance is unchanged".into());
            }
        }
        if let Some(g) = &self.game {
            notes.push(format!(
                "restoring the Minecraft version and loader from the backup: {} {:?}",
                g.mc, g.loader
            ));
        }
        Ok(RestoreReport {
            backup_id: self.backup_id,
            mode: self.mode,
            layout,
            files: extracted.files,
            content_restored,
            instance_settings_kept,
            notes,
        })
    }
}

/// The note of a [`RestoreMode::ModsAndSettings`] restore: what came back and what did not.
/// `instance_settings`: the backup's instance settings were applied too (new format).
fn settings_only_note(instance_settings: bool) -> String {
    let mut entries: Vec<String> = settings_entries()
        .map(|n| match n {
            "mods" | "config" => format!("{n}/"),
            _ => n.to_owned(),
        })
        .collect();
    if instance_settings {
        entries.push("the instance settings".into());
    }
    let last = entries.pop().unwrap_or_default();
    format!(
        "only {} and {last} were restored; worlds and the other files are unchanged",
        entries.join(", ")
    )
}

/// Returns from `old` (the `game/` or `saves/` set aside) to `target` what the backup left
/// out: `omitted` are paths under `target`, seen before the swap.
/// It returns the failures: what does not go back stays in `old`.
fn bring_back_omitted(old: &Path, target: &Path, omitted: &[PathBuf]) -> Vec<String> {
    let mut failed = Vec::new();
    for path in omitted {
        if let Ok(rel) = path.strip_prefix(target) {
            bring_back(&old.join(rel), &target.join(rel), &mut failed);
        }
    }
    failed
}

/// Moves `src` to `dst` (creating the missing folders). If the backup already brings
/// something at `dst`, the restored one wins: two folders are merged, with whatever is
/// missing inside, and any other clash counts as a failure.
fn bring_back(src: &Path, dst: &Path, failed: &mut Vec<String>) {
    let Ok(src_meta) = fs::symlink_metadata(src) else {
        return;
    };
    let moved = match fs::symlink_metadata(dst) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => match dst.parent() {
            Some(parent) => fs::create_dir_all(parent).and_then(|()| fs::rename(src, dst)),
            None => Ok(()),
        },
        Err(e) => Err(e),
        Ok(dst_meta) if src_meta.is_dir() && dst_meta.is_dir() => fs::read_dir(src)
            .and_then(|d| d.collect::<io::Result<Vec<_>>>())
            .map(|children| {
                for child in children {
                    bring_back(&child.path(), &dst.join(child.file_name()), failed);
                }
            }),
        Ok(_) => {
            failed.push(format!(
                "{} was already in the backup: keeping the backup's",
                dst.display()
            ));
            Ok(())
        }
    };
    if let Err(e) = moved {
        failed.push(format!(
            "could not move {} back into place: {e}",
            dst.display()
        ));
    }
}

/// The `game` of the `instance.json` of a new-format backup; `None` if there is no
/// `instance.json`, it has no `game` or it cannot be read (the current one stays).
/// What [`RestoreJob::run`] refuses before touching anything, checked without extracting:
/// an unsafe path, and in a worlds-only restore a backup without worlds.
fn check_restorable(archive: &Path, mode: RestoreMode) -> Result<()> {
    let file = fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| zip_error(archive, e))?;
    let (mut current, mut game_saves, mut saves) = (false, false, false);
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|e| zip_error(archive, e))?;
        let Some(rel) = entry_path(&entry) else {
            return Err(Error::InvalidInput(format!(
                "the backup contains an unsafe path ({:?}); not restored",
                String::from_utf8_lossy(entry.name_raw())
            )));
        };
        let rel = path_to_slash(&rel);
        current |= rel == "game" || rel.starts_with("game/");
        // Not `saves/` alone: the game makes it when it opens, before there is any world.
        game_saves |= rel.starts_with("game/saves/");
        saves |= rel.starts_with("saves/");
    }
    // The same layout rule as the restore: with anything under `game/` it is the current one.
    let has_worlds = if current { game_saves } else { saves };
    if mode == RestoreMode::WorldsOnly && !has_worlds {
        return Err(Error::InvalidInput(
            "the backup contains no worlds (saves/)".into(),
        ));
    }
    Ok(())
}

/// Where an entry of a backup goes inside its destination; `None` if it would leave it.
fn entry_path<R: Read>(entry: &zip::read::ZipFile<'_, R>) -> Option<PathBuf> {
    if let Some(rel) = entry.enclosed_name() {
        return is_plain_relative(&rel).then_some(rel);
    }
    // `enclosed_name` reads names with the rules of Windows everywhere: `c:ores.json`, an ordinary
    // file on Linux and macOS, is a drive to it. The backup carries it, so it has to come back.
    if cfg!(windows) {
        return None;
    }
    let name = std::str::from_utf8(entry.name_raw()).ok()?;
    if name.contains('\0') {
        return None;
    }
    crate::paths::safe_join(Path::new(""), name).ok()
}

fn read_backup_game(archive: &Path) -> Result<Option<GameVersion>> {
    #[derive(Deserialize)]
    struct OnlyGame {
        #[serde(default)]
        game: Option<GameVersion>,
    }
    let file = fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| zip_error(archive, e))?;
    let mut nuevo = false;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|e| zip_error(archive, e))?;
        nuevo |=
            entry_path(&entry).is_some_and(|r| path_to_slash(&r).split('/').next() == Some("game"));
    }
    if !nuevo {
        return Ok(None);
    }
    let mut buf = Vec::new();
    match zip.by_name("instance.json") {
        Ok(mut entry) => {
            entry
                .read_to_end(&mut buf)
                .map_err(|e| Error::io(archive, e))?;
        }
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(zip_error(archive, e)),
    }
    Ok(serde_json::from_slice::<OnlyGame>(&buf)
        .ok()
        .and_then(|o| o.game))
}

/// The `java` block of an `instance.json`.
fn backup_java(bytes: &[u8]) -> serde_json::Result<JavaSettings> {
    #[derive(Deserialize)]
    struct OnlyJava {
        #[serde(default)]
        java: JavaSettings,
    }
    serde_json::from_slice::<OnlyJava>(bytes).map(|o| o.java)
}

/// What a zip inherited from Roxy carries that is not part of the game.
fn legacy_excluded(rel: &str) -> bool {
    if rel == "instance.json"
        || rel == ".modrinth_sources.json"
        || rel == "backups"
        || rel.starts_with("backups/")
    {
        return true;
    }
    rel.rsplit('/')
        .next()
        .is_some_and(|name| name.starts_with("latest_launch.log"))
}

fn path_to_slash(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Extracts into `dest` the entries under `strip` (without that prefix) that satisfy
/// `select`. An unsafe path aborts the whole extraction.
fn extract_filtered(
    zip: &mut zip::ZipArchive<fs::File>,
    archive: &Path,
    dest: &Path,
    strip: &str,
    select: impl Fn(&str) -> bool,
    ticker: &mut Ticker,
) -> Result<Extracted> {
    let mut out = Extracted {
        files: 0,
        matched: false,
    };
    let strip_dir = strip.trim_end_matches('/');
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| zip_error(archive, e))?;
        let Some(rel) = entry_path(&entry) else {
            return Err(Error::InvalidInput(
                "the backup contains an unsafe path; not restored".into(),
            ));
        };
        let rel = path_to_slash(&rel);
        ticker.tick();
        let rest = if strip.is_empty() {
            rel.as_str()
        } else if rel == strip_dir {
            continue;
        } else if let Some(rest) = rel.strip_prefix(strip) {
            rest
        } else {
            continue;
        };
        out.matched = true;
        if rest.is_empty() || !select(rest) {
            continue;
        }
        if entry.is_symlink() {
            tracing::warn!(entry = %rel, "symbolic link in the backup skipped");
            continue;
        }
        let target = dest.join(rest);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| Error::io(&target, e))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let mut file = fs::File::create(&target).map_err(|e| Error::io(&target, e))?;
        io::copy(&mut entry, &mut file).map_err(|e| Error::io(&target, e))?;
        // The screenshots show their date. The copies of earlier versions do not have it.
        let modified = entry.extra_data_fields().find_map(|x| match x {
            zip::ExtraField::ExtendedTimestamp(t) => t.mod_time(),
            _ => None,
        });
        if let Some(t) = modified {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(t.into()));
        }
        drop(file);
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                fs::set_permissions(&target, fs::Permissions::from_mode((mode & 0o777) | 0o600));
        }
        out.files += 1;
    }
    Ok(out)
}

/// Hook for `core/fuzz`: `extract_filtered` on a zip on disk, with no filter.
#[cfg(fuzzing)]
pub(crate) fn extraer_para_fuzz(archive: &Path, dest: &Path, strip: &str) {
    let Ok(file) = fs::File::open(archive) else {
        return;
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return;
    };
    let mut ticker = Ticker {
        events: EventBus::new(),
        task_id: 0,
        owner: None,
        stage: "restore",
        total: 0,
        done: 0,
    };
    let _ = extract_filtered(&mut zip, archive, dest, strip, |_| true, &mut ticker);
}

pub(crate) fn remove_any(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path).map_err(|e| Error::io(path, e)),
        Ok(_) => fs::remove_file(path).map_err(|e| Error::io(path, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// A `<current>.old-<epoch>` that does not exist yet.
fn free_old_path(current: &Path, epoch: i64) -> Result<PathBuf> {
    let name = current
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::InvalidPath(current.display().to_string()))?;
    let parent = current
        .parent()
        .ok_or_else(|| Error::InvalidPath(current.display().to_string()))?;
    let mut dest = parent.join(format!("{name}.old-{epoch}"));
    let mut n = 2;
    while fs::symlink_metadata(&dest).is_ok() {
        dest = parent.join(format!("{name}.old-{epoch}-{n}"));
        n += 1;
    }
    Ok(dest)
}

/// Sets `current` aside as `<current>.old-<epoch>` and puts `new` in its place.
/// Returns where the previous one ended up (if it existed). If it fails, it leaves
/// everything as it was.
fn swap_in(current: &Path, new: &Path, epoch: i64) -> Result<Option<PathBuf>> {
    let mut old = None;
    if fs::symlink_metadata(current).is_ok() {
        let dest = free_old_path(current, epoch)?;
        rename_waiting(current, &dest).map_err(|e| Error::io(current, e))?;
        old = Some(dest);
    }
    if let Err(e) = rename_waiting(new, current) {
        if let Some(old) = &old {
            let _ = rename_waiting(old, current);
        }
        return Err(Error::io(current, e));
    }
    Ok(old)
}

/// Leaves `path` with `bytes`, or without a file if there are none.
fn put_or_remove(path: &Path, bytes: Option<&[u8]>) -> Result<()> {
    match bytes {
        Some(bytes) => write_atomic_std(path, bytes),
        None => remove_any(path),
    }
}

/// The `content.json` for "mods and settings": the `mod` records of the backup's and every
/// other record of the `current` one, so that records and files match (only `mods/` comes
/// back). Without a current one, the backup's records of other types are dropped, since
/// their files did not come back either. If either is not a `content.json` this can read,
/// the backup's goes back whole, as in a full restore.
fn with_mods_from(backup: &[u8], current: Option<&[u8]>) -> Vec<u8> {
    use serde_json::Value;
    fn files(v: &Value) -> Option<&Vec<Value>> {
        v.get("files")?.as_array()
    }
    let is_mod = |f: &&Value| f.get("type").and_then(Value::as_str) == Some("mod");
    let Ok(from_backup) = serde_json::from_slice::<Value>(backup) else {
        return backup.to_vec();
    };
    let Some(backup_files) = files(&from_backup) else {
        return backup.to_vec();
    };
    let mut out = match current.map(serde_json::from_slice::<Value>) {
        None => from_backup.clone(),
        Some(Ok(v)) if files(&v).is_some() => v,
        Some(_) => return backup.to_vec(),
    };
    let others: Vec<Value> = match current {
        None => Vec::new(),
        Some(_) => files(&out)
            .into_iter()
            .flatten()
            .filter(|f| !is_mod(f))
            .cloned()
            .collect(),
    };
    let merged: Vec<Value> = backup_files
        .iter()
        .filter(is_mod)
        .cloned()
        .chain(others)
        .collect();
    out["files"] = Value::Array(merged);
    serde_json::to_vec_pretty(&out).unwrap_or_else(|_| backup.to_vec())
}

/// What [`swap_in_settings`] moved, by the names the entries have on disk.
#[derive(Debug, Default)]
struct SettingsSwap {
    /// Set aside from `game` to the `.old-<epoch>` folder.
    set_aside: Vec<String>,
    /// Put in `game` from `new`.
    placed: Vec<String>,
}

/// The names in `dir` that are [`settings_entries`] (by [`is_settings_entry`]), as they are
/// on disk. A missing `dir` has none.
fn settings_names_in(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        if let Some(name) = entry.file_name().to_str()
            && is_settings_entry(name)
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// Like [`swap_in`], but only with the [`settings_entries`] of `game`: what is there now is
/// set aside to `<game>.old-<epoch>/<name>` and what `new` brings goes in its place; an entry
/// the backup does not bring is only set aside. Nothing else in `game` moves.
///
/// The entries are taken from listing each folder, with the same rule that chose what to
/// extract, never by asking the disk for a name: on a case-insensitive disk where the rule
/// compares exactly (Linux on exFAT, for example) asking for `mods` would find `Mods` and set
/// it aside with nothing to put back. They keep their names on the way back.
///
/// Returns the folder with what was set aside (if anything was) and what moved. If it fails,
/// it leaves everything as it was (and `new` for the caller to delete); if it works, `new` is
/// deleted.
fn swap_in_settings(
    game: &Path,
    new: &Path,
    epoch: i64,
) -> Result<(Option<PathBuf>, SettingsSwap)> {
    fs::create_dir_all(game).map_err(|e| Error::io(game, e))?;
    let current = settings_names_in(game)?;
    let incoming = settings_names_in(new)?;
    let mut old: Option<PathBuf> = None;
    let mut moved = SettingsSwap::default();
    let result = (|| -> Result<()> {
        for name in current {
            let dir = match &old {
                Some(dir) => dir.clone(),
                None => {
                    let dir = free_old_path(game, epoch)?;
                    fs::create_dir(&dir).map_err(|e| Error::io(&dir, e))?;
                    old = Some(dir.clone());
                    dir
                }
            };
            let from = game.join(&name);
            rename_waiting(&from, &dir.join(&name)).map_err(|e| Error::io(&from, e))?;
            moved.set_aside.push(name);
        }
        #[cfg(test)]
        tests::pause(game);
        for name in incoming {
            let to = game.join(&name);
            rename_waiting(&new.join(&name), &to).map_err(|e| Error::io(&to, e))?;
            moved.placed.push(name);
        }
        Ok(())
    })();
    if let Err(e) = result {
        rollback_swap_settings(game, old.as_deref(), &moved, new);
        return Err(e);
    }
    let _ = fs::remove_dir_all(new);
    Ok((old, moved))
}

/// Undoes [`swap_in_settings`]: takes what was put in place back to `new`, for the caller to
/// delete, and brings back what was set aside, with its own name. While `new` has something, the
/// next start finishes this if it is cut (see `restos`).
fn rollback_swap_settings(game: &Path, old: Option<&Path>, moved: &SettingsSwap, new: &Path) {
    let _ = fs::create_dir_all(new);
    for name in &moved.placed {
        take_away(&game.join(name), &new.join(name));
    }
    #[cfg(test)]
    tests::pause(&game.join("mods"));
    if let Some(old) = old {
        for name in &moved.set_aside {
            let _ = rename_waiting(&old.join(name), &game.join(name));
        }
        let _ = fs::remove_dir(old);
    }
}

/// Undoes [`swap_in`] when something afterwards fails. What was restored goes back to `new`, for
/// the caller to delete.
fn rollback_swap(current: &Path, old: Option<&Path>, new: &Path) {
    take_away(current, new);
    if let Some(old) = old {
        let _ = rename_waiting(old, current);
    }
}

/// Moves `path` to `to`, in one step: deleting it takes a while and, cut there, half of it would
/// stay in the place of the previous one. It is only deleted if it cannot be moved.
fn take_away(path: &Path, to: &Path) {
    if rename_waiting(path, to).is_err() {
        let _ = remove_any(path);
    }
}

fn to_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn write_atomic_std(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
    let tmp = dir.join(format!(".content.{:08x}.tmp", fastrand::u32(..)));
    let result = (|| {
        let mut f = fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
        f.write_all(bytes).map_err(|e| Error::io(&tmp, e))?;
        f.sync_all().map_err(|e| Error::io(&tmp, e))?;
        fs::rename(&tmp, path).map_err(|e| Error::io(path, e))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

// ---------------------------------------------------------------------------
// Pruebas
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::instance::{GameVersion, LoaderKind, NewInstance};
    use crate::launch::GameInfo;
    use crate::testutil::{core, instance};
    use std::collections::BTreeMap;

    fn put(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// Content of a tree as a path → text map (`None` = directory).
    fn snapshot(dir: &Path) -> BTreeMap<String, Option<String>> {
        fn go(base: &Path, dir: &Path, out: &mut BTreeMap<String, Option<String>>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let rel = path_to_slash(p.strip_prefix(base).unwrap());
                if p.is_dir() {
                    out.insert(rel, None);
                    go(base, &p, out);
                } else {
                    out.insert(rel, Some(fs::read_to_string(&p).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        go(dir, dir, &mut out);
        out
    }

    fn fake_game(core: &Core, id: &str, instance_id: &str) {
        core.inner.games.try_lock().unwrap().insert(
            id.parse().unwrap(),
            GameInfo {
                game_id: id.parse().unwrap(),
                instance_id: instance_id.to_owned(),
                pid: None,
                started_at: 0,
            },
        );
    }

    /// Folders where [`pause`] stops, each with the way to say that it got there and to wait.
    type Pauses = Vec<(
        PathBuf,
        std::sync::mpsc::Sender<()>,
        std::sync::mpsc::Receiver<()>,
    )>;
    static PAUSES: std::sync::Mutex<Pauses> = std::sync::Mutex::new(Vec::new());

    /// The next [`pause`] in `dir` stops there. It returns what tells that it arrived
    /// and what lets it go on (also when dropped).
    pub(crate) fn pause_at(
        dir: &Path,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (arrived, wait_arrival) = std::sync::mpsc::channel();
        let (go_on, wait) = std::sync::mpsc::channel();
        PAUSES.lock().unwrap().push((dir.to_owned(), arrived, wait));
        (wait_arrival, go_on)
    }

    /// Test pause in the blocking part of a restore, or of a backup (`dir` is where its zip goes).
    pub(super) fn pause(dir: &Path) {
        let found = {
            let mut pauses = PAUSES.lock().unwrap();
            let i = pauses.iter().position(|(d, ..)| d == dir);
            i.map(|i| pauses.swap_remove(i))
        };
        if let Some((_, arrived, wait)) = found {
            let _ = arrived.send(());
            let _ = wait.recv();
        }
    }

    fn write_zip(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, body) in files {
            if name.ends_with('/') {
                zip.add_directory(*name, SimpleFileOptions::default())
                    .unwrap();
            } else {
                zip.start_file(*name, SimpleFileOptions::default()).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    fn zip_names(path: &Path) -> Vec<String> {
        let mut zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        (0..zip.len())
            .map(|i| zip.by_index_raw(i).unwrap().name().unwrap().into_owned())
            .collect()
    }

    #[tokio::test]
    async fn crear_excluye_logs_tmp_y_enlaces_externos() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("options.txt"), "fov:70");
        put(&game.join("saves/Mundo/level.dat"), "nbt");
        put(&game.join("logs/latest.log"), "log");
        put(&game.join("crash-reports/c.txt"), "crash");
        put(&game.join("config/x.tmp"), "tmp");
        put(&game.join("config/x.toml"), "ok");
        put(
            &game.join("saves/Mundo/logs/keep.txt"),
            "no es el logs raíz",
        );
        let outside = tmp.path().join("fuera.txt");
        fs::write(&outside, "secreto").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, game.join("enlace-fuera")).unwrap();
            std::os::unix::fs::symlink(game.join("options.txt"), game.join("enlace-dentro"))
                .unwrap();
            // Worlds folder elsewhere, with a link back to itself.
            let mundos = tmp.path().join("mundos-fuera");
            put(&mundos.join("Otro/level.dat"), "nbt");
            std::os::unix::fs::symlink(&mundos, mundos.join("bucle")).unwrap();
            std::os::unix::fs::symlink(&mundos, game.join("saves-externo")).unwrap();
            std::os::unix::fs::symlink(&game, game.join("raiz")).unwrap();
        }

        let mut rx = core.subscribe();
        let entry = core
            .create_backup(
                &id,
                BackupRequest {
                    label: Some("  antes de mods ".into()),
                    pinned: true,
                    automatic: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(entry.label.as_deref(), Some("antes de mods"));
        assert!(entry.pinned && !entry.automatic);
        let zip_path = core
            .paths()
            .backups_dir()
            .join(&id)
            .join(format!("{}.zip", entry.id));
        assert_eq!(entry.size_bytes, fs::metadata(&zip_path).unwrap().len());
        let names = zip_names(&zip_path);
        for expected in [
            "instance.json",
            "game/options.txt",
            "game/saves/Mundo/level.dat",
            "game/config/x.toml",
            "game/saves/Mundo/logs/keep.txt",
        ] {
            assert!(names.contains(&expected.to_owned()), "falta {expected}");
        }
        for bad in ["game/logs/latest.log", "game/crash-reports/c.txt"] {
            assert!(!names.contains(&bad.to_owned()), "sobra {bad}");
        }
        assert!(!names.iter().any(|n| n.ends_with(".tmp")));
        assert!(!names.iter().any(|n| n.contains("enlace-fuera")));
        #[cfg(unix)]
        {
            assert!(names.contains(&"game/enlace-dentro".to_owned()));
            assert!(names.contains(&"game/saves-externo/Otro/level.dat".to_owned()));
            assert!(
                !names
                    .iter()
                    .any(|n| n.contains("/bucle") || n.contains("game/raiz"))
            );
        }
        // No .part leftovers.
        let leftovers: Vec<_> = fs::read_dir(zip_path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty());
        // Eventos de progreso y fin.
        let mut progress = false;
        let mut finished = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                Event::Progress { stage, .. } if stage == "backup" => progress = true,
                Event::TaskFinished { ok: true, .. } => finished = true,
                _ => {}
            }
        }
        assert!(progress && finished);
        // It is listed.
        let list = core.list_backups(&id).await.unwrap();
        assert_eq!(list, vec![entry]);
    }

    #[tokio::test]
    async fn ida_y_vuelta_completa_y_solo_mundos() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("options.txt"), "v1");
        put(&game.join("mods/a.jar"), "jar-a");
        put(&game.join("saves/Uno/level.dat"), "uno");
        put(&game.join("saves/Uno/region/r.0.0.mca"), "region");
        put(
            &core.instance_dir(&id).unwrap().join("content.json"),
            "{\"v\":1}",
        );
        let before = snapshot(&game);
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();

        // Everything is modified.
        put(&game.join("options.txt"), "v2");
        fs::remove_file(game.join("mods/a.jar")).unwrap();
        put(&game.join("mods/b.jar"), "jar-b");
        put(&game.join("saves/Uno/level.dat"), "roto");
        put(&game.join("saves/Dos/level.dat"), "dos");
        put(&game.join("logs/latest.log"), "mi log");
        put(
            &core.instance_dir(&id).unwrap().join("content.json"),
            "{\"v\":2}",
        );
        let mut inst = core.get_instance(&id).await.unwrap();
        inst.name = "Renombrada".into();
        core.save_instance(&inst).await.unwrap();

        // Worlds only.
        let report = core
            .restore_backup(&id, &backup.id, RestoreMode::WorldsOnly)
            .await
            .unwrap();
        assert_eq!(report.layout, BackupLayout::Current);
        assert_eq!(fs::read_to_string(game.join("options.txt")).unwrap(), "v2");
        assert_eq!(
            fs::read_to_string(game.join("saves/Uno/level.dat")).unwrap(),
            "uno"
        );
        assert!(!game.join("saves/Dos").exists());
        assert!(game.join("mods/b.jar").exists());
        let leftovers: Vec<_> = fs::read_dir(&game)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".old-") || n.contains(".new-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // Completa.
        let report = core
            .restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap();
        assert!(report.content_restored && report.instance_settings_kept);
        let mut after = snapshot(&game);
        // The current logs are kept; apart from that, the tree is identical to the original.
        assert_eq!(
            after.remove("logs/latest.log"),
            Some(Some("mi log".to_owned()))
        );
        after.remove("logs");
        assert_eq!(after, before);
        let inst_dir = core.instance_dir(&id).unwrap();
        assert_eq!(
            fs::read_to_string(inst_dir.join("content.json")).unwrap(),
            "{\"v\":1}"
        );
        // The current settings are not touched.
        assert_eq!(core.get_instance(&id).await.unwrap().name, "Renombrada");
        let stray: Vec<_> = fs::read_dir(&inst_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".old-") || n.contains(".new-"))
            .collect();
        assert!(stray.is_empty(), "{stray:?}");
    }

    #[tokio::test]
    async fn restaurar_deshace_los_arreglos_de_ajustes_de_java() {
        use crate::doctor::FixAction;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        core.update_instance(&id, |i| {
            i.java.memory_mb = Some(3072);
            i.java.jvm_args = Some(vec!["-XX:+UseG1GC".into()]);
        })
        .await
        .unwrap();
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        core.apply_fix(&id, &FixAction::ClearJvmArgs).await.unwrap();
        core.apply_fix(&id, &FixAction::SetMemory { mb: 6144 })
            .await
            .unwrap();
        core.update_instance(&id, |i| i.name = "Renombrada".into())
            .await
            .unwrap();

        core.restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap();
        let inst = core.get_instance(&id).await.unwrap();
        assert_eq!(inst.java.jvm_args, Some(vec!["-XX:+UseG1GC".to_owned()]));
        assert_eq!(inst.java.memory_mb, Some(3072));
        // The rest of the settings stay as the current ones.
        assert_eq!(inst.name, "Renombrada");
    }

    fn game(mc: &str, loader: LoaderKind, lv: Option<&str>) -> GameVersion {
        GameVersion {
            mc: mc.into(),
            loader,
            loader_version: lv.map(str::to_owned),
            extra: Default::default(),
        }
    }

    #[tokio::test]
    async fn restaurar_devuelve_la_version_y_el_loader() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let vieja = game("1.20.1", LoaderKind::Fabric, Some("0.15.11"));
        let v = vieja.clone();
        core.update_instance(&id, move |i| i.game = v)
            .await
            .unwrap();
        let gamedir = core.instance_game_dir(&id).unwrap();
        put(&gamedir.join("mods/viejo.jar"), "jar");
        let backup = core
            .create_backup(
                &id,
                BackupRequest {
                    label: Some("Antes de cambiar desde 1.20.1 · Fabric".into()),
                    ..BackupRequest::default()
                },
            )
            .await
            .unwrap();
        core.update_instance(&id, |i| i.game = game("1.21.4", LoaderKind::Fabric, None))
            .await
            .unwrap();

        let rep = core
            .restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap();
        let inst = core.get_instance(&id).await.unwrap();
        assert_eq!(inst.game, vieja);
        assert!(gamedir.join("mods/viejo.jar").exists());
        assert!(
            rep.notes.iter().any(|n| n.contains("Minecraft version")),
            "el informe debe decir que volvió la versión: {:?}",
            rep.notes
        );
    }

    #[tokio::test]
    async fn restaurar_solo_mundos_no_toca_la_version() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        put(
            &core
                .instance_game_dir(&id)
                .unwrap()
                .join("saves/Mundo/level.dat"),
            "nbt",
        );
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let nueva = game("1.21.4", LoaderKind::Fabric, None);
        let n = nueva.clone();
        core.update_instance(&id, move |i| i.game = n)
            .await
            .unwrap();

        core.restore_backup(&id, &backup.id, RestoreMode::WorldsOnly)
            .await
            .unwrap();
        assert_eq!(core.get_instance(&id).await.unwrap().game, nueva);
    }

    #[tokio::test]
    async fn restaurar_una_copia_sin_version_deja_la_actual() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let nueva = game("1.21.4", LoaderKind::Fabric, None);
        let n = nueva.clone();
        core.update_instance(&id, move |i| i.game = n)
            .await
            .unwrap();
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[
                ("instance.json", r#"{"java":{"memory_mb":3072}}"#),
                ("game/", ""),
                ("game/options.txt", "fov:90"),
            ],
        );

        let rep = core
            .restore_backup(&id, "backup-1700000000", RestoreMode::Full)
            .await
            .unwrap();
        let inst = core.get_instance(&id).await.unwrap();
        assert_eq!(inst.game, nueva);
        assert_eq!(inst.java.memory_mb, Some(3072));
        // The version did not come back: the report cannot say it did.
        assert!(
            !rep.notes
                .iter()
                .any(|n| n.contains("version") || n.contains("loader")),
            "notas: {:?}",
            rep.notes
        );
        assert!(
            core.instance_game_dir(&id)
                .unwrap()
                .join("options.txt")
                .exists()
        );
    }

    #[tokio::test]
    async fn restaurar_una_combinacion_no_valida_falla_sin_tocar_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let gamedir = core.instance_game_dir(&id).unwrap();
        put(&gamedir.join("options.txt"), "actual");
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        // NeoForge 47.x no es de Minecraft 1.21.4.
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[
                (
                    "instance.json",
                    r#"{"game":{"mc":"1.21.4","loader":"neoforge","loader_version":"47.1.0"},"java":{"memory_mb":3072}}"#,
                ),
                ("game/", ""),
                ("game/options.txt", "de la copia"),
            ],
        );
        let antes = core.get_instance(&id).await.unwrap();

        for sin_copia in [false, true] {
            let r = if sin_copia {
                core.restore_backup_without_safety_copy(&id, "backup-1700000000", RestoreMode::Full)
                    .await
            } else {
                core.restore_backup(&id, "backup-1700000000", RestoreMode::Full)
                    .await
            };
            assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
        }
        assert_eq!(core.get_instance(&id).await.unwrap(), antes);
        assert_eq!(
            fs::read_to_string(gamedir.join("options.txt")).unwrap(),
            "actual"
        );
        // Not even the backup copy: it never started.
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);
    }

    /// A restore that cannot start makes no safety copy, whether the CLI restores
    /// (`restore_backup`) or the UI and MCP make the copy first
    /// (`create_backup_before_restore`): worlds only from a backup without `saves/` (#155), a
    /// saved version that is no longer valid (#412) or an unsafe path.
    #[tokio::test]
    async fn a_restore_that_cannot_start_makes_no_safety_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[("game/", ""), ("game/options.txt", "sin mundos")],
        );
        write_zip(
            &dir.join("backup-1700000001.zip"),
            &[
                (
                    "instance.json",
                    r#"{"game":{"mc":"1.21.4","loader":"neoforge","loader_version":"47.1.0"},"java":{"memory_mb":3072}}"#,
                ),
                ("game/", ""),
                ("game/options.txt", "no valida"),
            ],
        );
        write_zip(
            &dir.join("backup-1700000002.zip"),
            &[
                ("game/saves/m/level.dat", "x"),
                ("game/../../../escape.txt", "mal"),
            ],
        );
        // The game makes `saves/` when it opens, before there is any world.
        write_zip(
            &dir.join("backup-1700000003.zip"),
            &[("game/", ""), ("game/saves/", "")],
        );
        let world = core.instance_game_dir(&id).unwrap().join("saves/m");
        put(&world.join("level.dat"), "a world");
        let cases = [
            ("backup-1700000003", RestoreMode::WorldsOnly),
            ("backup-1700000000", RestoreMode::WorldsOnly),
            ("backup-1700000001", RestoreMode::Full),
            ("backup-1700000002", RestoreMode::Full),
            ("backup-1700000002", RestoreMode::WorldsOnly),
        ];
        for (backup, mode) in cases {
            let e = core
                .create_backup_before_restore(&id, backup, mode, "antes".into())
                .await
                .expect_err(backup);
            assert!(
                matches!(e, Error::InvalidInput(_)),
                "{backup} {mode:?}: {e:?}"
            );
            let e = core.restore_backup(&id, backup, mode).await.unwrap_err();
            assert!(
                matches!(e, Error::InvalidInput(_)),
                "{backup} {mode:?}: {e:?}"
            );
        }
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 4);
        for (backup, mode) in cases {
            let r = core.restore_backup_without_safety_copy(&id, backup, mode);
            assert!(r.await.is_err(), "{backup} {mode:?}");
        }
        assert!(world.join("level.dat").is_file());
    }

    #[tokio::test]
    async fn restaurar_la_misma_combinacion_no_valida_sigue_funcionando() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        // The instance was already in a combination that is not valid today (saved without
        // validating).
        let mut inst = core.get_instance(&id).await.unwrap();
        inst.game = GameVersion {
            mc: "1.21.4".into(),
            loader: LoaderKind::NeoForge,
            loader_version: Some("47.1.0".into()),
            extra: Default::default(),
        };
        core.save_instance(&inst).await.unwrap();
        let gamedir = core.instance_game_dir(&id).unwrap();
        put(&gamedir.join("options.txt"), "de la copia");
        let guardado = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        for sin_copia in [false, true] {
            put(&gamedir.join("options.txt"), "actual");
            let r = if sin_copia {
                core.restore_backup_without_safety_copy(&id, &guardado.id, RestoreMode::Full)
                    .await
            } else {
                core.restore_backup(&id, &guardado.id, RestoreMode::Full)
                    .await
            };
            let r = r.unwrap();
            // The version does not change, so there is no version note.
            assert!(
                !r.notes
                    .iter()
                    .any(|n| n.contains("restoring the Minecraft version")),
                "{:?}",
                r.notes
            );
            assert_eq!(core.get_instance(&id).await.unwrap().game, inst.game);
            assert_eq!(
                fs::read_to_string(gamedir.join("options.txt")).unwrap(),
                "de la copia"
            );
        }
    }

    /// A worlds-only restore replaces `saves/`, but what the backup never stores (here a world
    /// whose folder ends in `.tmp` and, on Linux, one with a non-UTF-8 name) is in no copy, not
    /// even in the safety one: it has to stay, as in a full restore.
    #[tokio::test]
    async fn a_worlds_only_restore_keeps_what_the_backup_leaves_out() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        let saves = game.join("saves");
        put(&saves.join("normal/level.dat"), "v1");
        let mut left_out = vec![saves.join("prueba.tmp")];
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            left_out.push(saves.join(OsStr::from_bytes(b"Caba\xf1a")));
        }
        for world in &left_out {
            put(&world.join("level.dat"), "hours of play");
        }
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        put(&saves.join("normal/level.dat"), "v2");

        let report = core
            .restore_backup(&id, &backup.id, RestoreMode::WorldsOnly)
            .await
            .unwrap();
        assert_eq!(leer(&saves.join("normal/level.dat")), "v1");
        let lost: Vec<_> = left_out
            .iter()
            .filter(|w| !w.join("level.dat").exists())
            .collect();
        assert!(lost.is_empty(), "worlds lost: {lost:?}; {:?}", report.notes);
        assert_eq!(nombres(&game, "saves"), ["saves"]);
    }

    /// On Linux and macOS a name can have a `\` (mods that build paths the Windows way). The
    /// backup does not take it for a file of that folder, nor for a way out of `game/`: each one
    /// stays with its own content and the backup can be restored.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_name_with_a_backslash_does_not_spoil_the_backup() {
        for odd in ["config\\m.cfg", "..\\..\\config\\m.cfg"] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let id = instance(&core, "Pruebas").await;
            let game = core.instance_game_dir(&id).unwrap();
            put(&game.join("config/m.cfg"), "the real one");
            put(&game.join(odd), "the odd one");
            put(&game.join("saves/m").join(odd), "the odd one of a world");
            let before = snapshot(&game);
            let backup = core
                .create_backup(&id, BackupRequest::default())
                .await
                .unwrap();
            for mode in [RestoreMode::Full, RestoreMode::WorldsOnly] {
                core.restore_backup(&id, &backup.id, mode).await.unwrap();
                assert_eq!(snapshot(&game), before, "{odd} {mode:?}");
            }
        }
    }

    /// Extracting takes minutes with big worlds. If the game opens meanwhile, its folder is not
    /// swapped nor deleted under it: the restore fails and changes nothing.
    #[tokio::test]
    async fn a_game_opened_while_restoring_keeps_its_folder() {
        for mode in [
            RestoreMode::Full,
            RestoreMode::WorldsOnly,
            RestoreMode::ModsAndSettings,
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let id = instance(&core, "Pruebas").await;
            let dir = core.instance_dir(&id).unwrap();
            put(&dir.join("game/saves/m/level.dat"), "old");
            put(&dir.join("game/options.txt"), "old");
            let backup = core
                .create_backup(&id, BackupRequest::default())
                .await
                .unwrap();
            put(&dir.join("game/saves/m/level.dat"), "being played");
            put(&dir.join("game/options.txt"), "being played");
            let before = snapshot(&dir);

            let (extracted, go_on) = pause_at(&dir);
            let restore = tokio::spawn({
                let (core, id) = (core.clone(), id.clone());
                async move {
                    core.restore_backup_without_safety_copy(&id, &backup.id, mode)
                        .await
                }
            });
            tokio::task::spawn_blocking(move || extracted.recv())
                .await
                .unwrap()
                .unwrap();
            fake_game(&core, "1", &id);
            go_on.send(()).unwrap();

            let r = restore.await.unwrap();
            assert_eq!(snapshot(&dir), before, "{mode:?}: {r:?}");
            assert!(matches!(r, Err(Error::InstanceRunning(_))), "{r:?}");
        }
    }

    /// A game that opened and ended during a restore: what was played is only in the folder that
    /// the restore would delete, since the safety copy was made before.
    #[tokio::test]
    async fn a_game_played_and_closed_while_restoring_is_not_lost() {
        for mode in [RestoreMode::Full, RestoreMode::WorldsOnly] {
            // With the files extracted, or between the safety copy and the restore.
            for extracting in [true, false] {
                let tmp = tempfile::tempdir().unwrap();
                let core = core(tmp.path()).await;
                let id = instance(&core, "Pruebas").await;
                let dir = core.instance_dir(&id).unwrap();
                let level = dir.join("game/saves/m/level.dat");
                put(&level, "old");
                let backup = core
                    .create_backup(&id, BackupRequest::default())
                    .await
                    .unwrap();
                put(&level, "before");
                let play = async || {
                    put(&level, "just played");
                    let record = crate::sessions::LaunchRecord {
                        started_at: now_secs(),
                        pid: None,
                        running: false,
                        ended_at: Some(now_secs()),
                        stop_requested: false,
                        game: None,
                        ending: None,
                    };
                    core.write_launch_record(&id, &record).await.unwrap();
                };
                let r = if extracting {
                    let (extracted, go_on) = pause_at(&dir);
                    let restore = tokio::spawn({
                        let (core, id, backup) = (core.clone(), id.clone(), backup.id.clone());
                        async move { core.restore_backup(&id, &backup, mode).await }
                    });
                    tokio::task::spawn_blocking(move || extracted.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    play().await;
                    go_on.send(()).unwrap();
                    restore.await.unwrap()
                } else {
                    core.create_backup_before_restore(&id, &backup.id, mode, "antes".into())
                        .await
                        .unwrap();
                    play().await;
                    core.restore_backup_without_safety_copy(&id, &backup.id, mode)
                        .await
                };
                let case = format!("{mode:?} extracting={extracting}: {r:?}");
                assert_eq!(fs::read_to_string(&level).unwrap(), "just played", "{case}");
                assert!(matches!(r, Err(Error::InstanceRunning(_))), "{case}");
            }
        }
    }

    /// An antivirus or the indexer opens a freshly extracted file for a moment: Windows does not
    /// let its folder be renamed meanwhile. The restore waits for it instead of giving up.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_restore_waits_for_who_has_a_new_file_open() {
        for mode in [RestoreMode::Full, RestoreMode::ModsAndSettings] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let id = instance(&core, "Pruebas").await;
            let dir = core.instance_dir(&id).unwrap();
            put(&dir.join("game/mods/m.jar"), "old");
            let backup = core
                .create_backup(&id, BackupRequest::default())
                .await
                .unwrap();
            put(&dir.join("game/mods/m.jar"), "current");

            let (extracted, go_on) = pause_at(&dir);
            let holder = std::thread::spawn({
                let dir = dir.clone();
                move || {
                    extracted.recv().unwrap();
                    let new = fs::read_dir(&dir)
                        .unwrap()
                        .map(|e| e.unwrap().path())
                        .find(|p| p.join("mods/m.jar").is_file() && !p.ends_with("game"))
                        .unwrap();
                    let held = fs::File::open(new.join("mods/m.jar")).unwrap();
                    go_on.send(()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    drop(held);
                }
            });
            let r = core
                .restore_backup_without_safety_copy(&id, &backup.id, mode)
                .await;
            holder.join().unwrap();

            assert!(r.is_ok(), "{mode:?}: {r:?}");
            assert_eq!(
                fs::read(dir.join("game/mods/m.jar")).unwrap(),
                b"old",
                "{mode:?}"
            );
        }
    }

    /// If the version cannot be saved, the files do not stay with the wrong one: everything goes
    /// back as it was.
    #[tokio::test]
    async fn a_restore_that_cannot_save_the_version_changes_nothing() {
        for previous_content in [Some(r#"{"files":[]}"#), None] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let id = instance(&core, "Pruebas").await;
            let dir = core.instance_dir(&id).unwrap();
            put(&dir.join("game/mods/m.jar"), "for 1.21");
            if let Some(content) = previous_content {
                put(&dir.join("content.json"), content);
            }
            let backups = core.paths().backups_dir().join(&id);
            fs::create_dir_all(&backups).unwrap();
            write_zip(
                &backups.join("backup-1700000000.zip"),
                &[
                    (
                        "instance.json",
                        r#"{"game":{"mc":"1.20.1","loader":"vanilla"}}"#,
                    ),
                    ("content.json", r#"{"files":[{"type":"mod"}]}"#),
                    ("game/mods/m.jar", "for 1.20.1"),
                ],
            );
            let mut before = snapshot(&dir);
            let (swapped, go_on) = pause_at(&dir.join("instance.json"));
            let restore = tokio::spawn({
                let (core, id) = (core.clone(), id.clone());
                async move {
                    core.restore_backup_without_safety_copy(
                        &id,
                        "backup-1700000000",
                        RestoreMode::Full,
                    )
                    .await
                }
            });
            tokio::task::spawn_blocking(move || swapped.recv())
                .await
                .unwrap()
                .unwrap();
            put(&dir.join("instance.json"), "broken");
            before.insert("instance.json".into(), Some("broken".into()));
            go_on.send(()).unwrap();

            let r = restore.await.unwrap();
            assert!(matches!(r, Err(Error::Json { .. })), "{r:?}");
            assert_eq!(snapshot(&dir), before);
        }
    }

    /// The doctor's undo, going back because the version could not be saved and killed when the
    /// restored mods are out and the previous ones are not in yet: the next start puts them back.
    #[tokio::test]
    async fn an_undo_cut_while_going_back_is_put_back_too() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_dir(&id).unwrap();
        put(&dir.join("game/mods/m.jar"), "old");
        let request = BackupRequest::default();
        let backup = core.create_backup(&id, request).await.unwrap();
        put(&dir.join("game/mods/m.jar"), "current");
        put(&dir.join("game/config/m.toml"), "current");
        let before = snapshot(&dir.join("game"));

        let (swapped, save) = pause_at(&dir.join("instance.json"));
        let (going_back, go_on) = pause_at(&dir.join("game/mods"));
        let undo = tokio::spawn({
            let (core, id) = (core.clone(), id.clone());
            let mode = RestoreMode::ModsAndSettings;
            async move {
                core.restore_backup_without_safety_copy(&id, &backup.id, mode)
                    .await
            }
        });
        let killed = tempfile::tempdir().unwrap();
        let killed_dir = killed.path().join("instances").join(&id);
        tokio::task::spawn_blocking({
            let (dir, killed_dir) = (dir.clone(), killed_dir.clone());
            move || {
                swapped.recv().unwrap();
                put(&dir.join("instance.json"), "broken");
                save.send(()).unwrap();
                going_back.recv().unwrap();
                copy_as_left(&dir, &killed_dir);
                go_on.send(()).unwrap();
            }
        })
        .await
        .unwrap();
        assert!(undo.await.unwrap().is_err());
        assert_eq!(snapshot(&dir.join("game")), before);

        crate::testutil::core(killed.path()).await;
        assert_eq!(snapshot(&killed_dir.join("game")), before);
        for left in ["game.", ".restoring-"] {
            assert_eq!(nombres(&dir, left), [""; 0]);
            assert_eq!(nombres(&killed_dir, left), [""; 0]);
        }
    }

    /// An instance whose backup has other files, content and settings (and, if `mode` brings it
    /// back, another version), with things in `game/` that no backup holds.
    async fn instance_to_restore(core: &Core, mode: RestoreMode) -> (String, PathBuf, String) {
        let id = instance(core, "Pruebas").await;
        let dir = core.instance_dir(&id).unwrap();
        let fill = |text: &str| {
            for path in ["saves/m/level.dat", "mods/m.jar", "options.txt"] {
                put(&dir.join("game").join(path), text);
            }
            let content = format!(r#"{{"files":[{{"type":"mod","file":"{text}"}}]}}"#);
            put(&dir.join("content.json"), &content);
        };
        core.update_instance(&id, |i| {
            i.java.memory_mb = Some(3000);
            if mode == RestoreMode::Full {
                i.game.mc = "1.20.1".into();
            }
        })
        .await
        .unwrap();
        fill("old");
        let request = BackupRequest::default();
        let backup = core.create_backup(&id, request).await.unwrap();
        core.update_instance(&id, |i| {
            i.java.memory_mb = Some(6000);
            i.game.mc = "1.21".into();
        })
        .await
        .unwrap();
        fill("current");
        put(&dir.join("game/logs/latest.log"), "log");
        put(&dir.join("game/saves/w.tmp/level.dat"), "in no backup");
        put(&dir.join("game/mods/mine.tmp"), "in no backup");
        (id, dir, backup.id)
    }

    /// Restores in `mode` and returns the data folder as a Shard killed right before writing `file`
    /// would leave it. The restore itself goes on, once `alive` has run, to its end.
    async fn killed_before_writing(
        core: &Core,
        (id, dir, backup): &(String, PathBuf, String),
        mode: RestoreMode,
        file: &str,
        alive: impl AsyncFnOnce(),
    ) -> (tempfile::TempDir, PathBuf) {
        let (swapped, go_on) = pause_at(&dir.join(file));
        let restore = tokio::spawn({
            let (core, id, backup) = (core.clone(), id.clone(), backup.clone());
            async move {
                core.restore_backup_without_safety_copy(&id, &backup, mode)
                    .await
            }
        });
        tokio::task::spawn_blocking(move || swapped.recv())
            .await
            .unwrap()
            .unwrap();
        let killed = tempfile::tempdir().unwrap();
        let killed_dir = killed.path().join("instances").join(id);
        copy_as_left(dir, &killed_dir);
        alive().await;
        go_on.send(()).unwrap();
        restore.await.unwrap().unwrap();
        (killed, killed_dir)
    }

    /// [`snapshot`] without what a restore sets aside.
    fn in_place(dir: &Path) -> BTreeMap<String, Option<String>> {
        let mut all = snapshot(dir);
        all.retain(|path, _| !path.contains(".old-"));
        all
    }

    /// The restored files are on the disk before the previous ones are deleted: after a power cut
    /// there would be neither.
    #[tokio::test]
    async fn the_restored_files_are_on_the_disk_before_the_previous_ones_are_deleted() {
        for mode in [
            RestoreMode::Full,
            RestoreMode::ModsAndSettings,
            RestoreMode::WorldsOnly,
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let made = instance_to_restore(&core, mode).await;
            let synced = async || {
                let synced = crate::fsutil::SYNCED.lock().unwrap();
                assert!(synced.iter().any(|d| d.starts_with(&made.1)), "{mode:?}");
            };
            killed_before_writing(&core, &made, mode, "content.json", synced).await;
        }
    }

    /// The files are swapped and Shard is killed before saving the version or the records: the next
    /// start leaves the same as a restore that ends, and the previous files are still there. Also
    /// if it is killed again meanwhile. Another Shard does not touch the restore while it is alive.
    #[tokio::test]
    async fn a_restore_killed_after_the_swap_is_finished_by_the_next_start() {
        for (mode, file) in [
            (RestoreMode::Full, "content.json"),
            (RestoreMode::Full, "instance.json"),
            (RestoreMode::ModsAndSettings, "content.json"),
            (RestoreMode::ModsAndSettings, "instance.json"),
            (RestoreMode::WorldsOnly, "content.json"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let made = instance_to_restore(&core, mode).await;
            let dir = &made.1;
            let another_opens = async || {
                let state = || {
                    let copy = tempfile::tempdir().unwrap();
                    copy_as_left(dir, copy.path());
                    snapshot(copy.path())
                };
                let halfway = state();
                crate::testutil::core(tmp.path()).await;
                assert_eq!(state(), halfway, "{mode:?}");
            };
            let (killed, killed_dir) =
                killed_before_writing(&core, &made, mode, file, another_opens).await;
            let restored = snapshot(dir);
            assert_eq!(restored, in_place(dir), "nothing is left behind");
            let plan = fs::read_dir(&killed_dir).unwrap().flatten();
            let plans: Vec<_> = plan
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .filter(|p| p.to_string_lossy().contains(".restoring-"))
                .map(|p| (fs::read_to_string(&p).unwrap(), p))
                .collect();

            crate::testutil::core(killed.path()).await;
            assert_eq!(in_place(&killed_dir), restored, "{mode:?}, {file}");
            let old = snapshot(&killed_dir);
            assert!(
                old.iter()
                    .any(|(p, text)| p.contains(".old-") && text.as_deref() == Some("current")),
                "{mode:?}: {old:?}"
            );

            // Killed again at the very end, before forgetting that restore.
            assert_eq!(plans.len(), 1);
            fs::write(&plans[0].1, &plans[0].0).unwrap();
            fs::write(plans[0].1.with_extension(""), "").unwrap();
            crate::testutil::core(killed.path()).await;
            assert_eq!(snapshot(&killed_dir), old, "{mode:?}, {file}");
        }
    }

    /// `saves` is a link to another disk and Shard is killed between the two renames of a restore of
    /// the worlds: the link that was set aside goes back.
    #[cfg(unix)]
    #[tokio::test]
    async fn linked_worlds_set_aside_by_a_cut_restore_go_back() {
        let (tmp, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let core = core(tmp.path()).await;
        let mode = RestoreMode::WorldsOnly;
        let made = instance_to_restore(&core, mode).await;
        let (saves, away) = (made.1.join("game/saves"), disk.path().join("saves"));
        fs::rename(&saves, &away).unwrap();
        std::os::unix::fs::symlink(&away, &saves).unwrap();
        let game = made.1.join("game");
        let check = async || {
            let old = game.join(nombres(&game, "saves.old-").remove(0));
            assert!(old.is_symlink(), "the restore sets the link itself aside");
        };
        let (killed, dir) = killed_before_writing(&core, &made, mode, "content.json", check).await;
        // The copy follows links; and one step back, before the second rename.
        let game = dir.join("game");
        let old = game.join(nombres(&game, "saves.old-").remove(0));
        fs::remove_dir_all(&old).unwrap();
        let disk = disk.path().join("killed");
        put(&disk.join("m/level.dat"), "hours of play");
        std::os::unix::fs::symlink(&disk, &old).unwrap();
        let new = old.to_string_lossy().replace(".old-", ".new-");
        fs::rename(game.join("saves"), new).unwrap();

        crate::testutil::core(killed.path()).await;
        let level = fs::read_to_string(game.join("saves/m/level.dat"));
        assert_eq!(
            level.ok().as_deref(),
            Some("hours of play"),
            "{:?}",
            nombres(&game, "saves")
        );
        assert!(game.join("saves").is_symlink());
    }

    /// The folder of the instance is on another disk, with a link in `instances/`: a restore works
    /// there, and one that was killed is finished by the next start as anywhere else.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_restore_killed_in_a_linked_instance_is_finished_too() {
        let mut wrong = Vec::new();
        for (mode, file) in [
            (RestoreMode::Full, "instance.json"),
            (RestoreMode::ModsAndSettings, "instance.json"),
            (RestoreMode::WorldsOnly, "content.json"),
        ] {
            let move_away = |dir: &Path, disk: &Path| {
                fs::rename(dir, disk).unwrap();
                std::os::unix::fs::symlink(disk, dir).unwrap();
            };
            let (tmp, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let core = core(tmp.path()).await;
            let made = instance_to_restore(&core, mode).await;
            move_away(&made.1, &disk.path().join("live"));
            let nothing = async || {};
            let (killed, dir) = killed_before_writing(&core, &made, mode, file, nothing).await;
            let restored = snapshot(&made.1);
            move_away(&dir, &disk.path().join("killed"));

            crate::testutil::core(killed.path()).await;
            if in_place(&dir) != restored {
                wrong.push((mode, nombres(&dir, ".restoring-")));
            }
        }
        // And between the two renames: `game/` is only in `game.old-`.
        let (tmp, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        put(&disk.path().join("game.old-1700000000/options.txt"), "mine");
        let dir = tmp.path().join("instances/linked");
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(disk.path(), &dir).unwrap();
        crate::testutil::core(tmp.path()).await;
        let back = dir.join("game/options.txt").exists();
        assert!(
            wrong.is_empty() && back,
            "not finished: {wrong:?}, game/ is back: {back}"
        );
    }

    /// Killed before the swap ends, everything goes back as it was: neither the version nor the
    /// records are those of the backup.
    #[tokio::test]
    async fn a_restore_killed_before_the_swap_ends_changes_nothing() {
        for (mode, target) in [
            (RestoreMode::Full, "game"),
            (RestoreMode::WorldsOnly, "game/saves"),
        ] {
            for set_aside in [true, false] {
                let tmp = tempfile::tempdir().unwrap();
                let core = core(tmp.path()).await;
                let made = instance_to_restore(&core, mode).await;
                let before = snapshot(&made.1);
                let nothing = async || {};
                let (killed, dir) =
                    killed_before_writing(&core, &made, mode, "content.json", nothing).await;
                // Back to an earlier step of the swap.
                let marker = nombres(&dir, ".restoring-").remove(0);
                let epoch = marker.trim_start_matches(".restoring-");
                let epoch = epoch.trim_end_matches(".json");
                let with = |state: &str| dir.join(format!("{target}.{state}-{epoch}"));
                fs::rename(dir.join(target), with("new")).unwrap();
                if !set_aside {
                    fs::rename(with("old"), dir.join(target)).unwrap();
                }
                crate::testutil::core(killed.path()).await;
                assert_eq!(snapshot(&dir), before, "{mode:?}, {set_aside}");
            }
        }
    }

    /// A cut restore is not finished while another Shard copies the instance, nor ever if the game
    /// was opened after it: its worlds are already those of the version that is saved.
    #[tokio::test]
    async fn a_cut_restore_is_not_finished_when_in_doubt() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let mode = RestoreMode::Full;
        let made = instance_to_restore(&core, mode).await;
        let nothing = async || {};
        let (killed, dir) =
            killed_before_writing(&core, &made, mode, "content.json", nothing).await;
        let left = snapshot(&dir);

        let name = format!("backup-{}", made.0);
        let copying = take_turn(killed.path(), &name, None).await.unwrap();
        crate::testutil::core(killed.path()).await;
        assert_eq!(snapshot(&dir), left);
        drop(copying);

        put(
            &dir.join(crate::sessions::RECORD_FILE),
            r#"{"started_at":1700000000,"pid":null,"running":false,"ended_at":1700000100}"#,
        );
        let mut played = snapshot(&dir);
        played.retain(|path, _| !path.starts_with(".restoring-"));
        crate::testutil::core(killed.path()).await;
        assert_eq!(snapshot(&dir), played);
    }

    /// Changing the version from another window while the backup is extracted: its files are not
    /// left with that other version.
    #[tokio::test]
    async fn a_version_changed_while_restoring_stops_the_restore() {
        for mode in [RestoreMode::Full, RestoreMode::ModsAndSettings] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let id = instance(&core, "Pruebas").await;
            let dir = core.instance_dir(&id).unwrap();
            put(&dir.join("game/mods/m.jar"), "old");
            let request = BackupRequest::default();
            let backup = core.create_backup(&id, request).await.unwrap();
            put(&dir.join("game/mods/m.jar"), "current");

            let (extracted, go_on) = pause_at(&dir);
            let restore = tokio::spawn({
                let (core, id) = (core.clone(), id.clone());
                async move {
                    core.restore_backup_without_safety_copy(&id, &backup.id, mode)
                        .await
                }
            });
            tokio::task::spawn_blocking(move || extracted.recv())
                .await
                .unwrap()
                .unwrap();
            core.update_instance(&id, |i| i.game.mc = "1.20.1".into())
                .await
                .unwrap();
            go_on.send(()).unwrap();
            let r = restore.await.unwrap();
            assert!(matches!(r, Err(Error::InvalidInput(_))), "{mode:?}: {r:?}");
            assert_eq!(leer(&dir.join("game/mods/m.jar")), "current", "{mode:?}");
            assert_eq!(core.get_instance(&id).await.unwrap().game.mc, "1.20.1");
            for left in ["game.", ".restoring-"] {
                assert_eq!(nombres(&dir, left), [""; 0]);
            }
        }
    }

    /// Another Shard is saving in `content.json` a shader it has just installed while the doctor's
    /// undo brings back the records of the mods: both stay.
    #[tokio::test]
    async fn an_undo_does_not_lose_what_another_shard_installs() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_dir(&id).unwrap();
        let content = dir.join("content.json");
        put(&dir.join("game/mods/m.jar"), "old");
        put(&content, r#"{"files":[{"type":"mod","file":"m.jar"}]}"#);
        let request = BackupRequest::default();
        let backup = core.create_backup(&id, request).await.unwrap();
        put(&content, r#"{"files":[]}"#);

        let other = core.save_turn("content").await;
        let undo = tokio::spawn({
            let (core, id) = (core.clone(), id.clone());
            let mode = RestoreMode::ModsAndSettings;
            async move {
                core.restore_backup_without_safety_copy(&id, &backup.id, mode)
                    .await
            }
        });
        // The current mods are set aside right before.
        while nombres(&dir, "game.old-").is_empty() && !undo.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        put(
            &content,
            r#"{"files":[{"type":"shader","file":"new.zip"}]}"#,
        );
        drop(other);
        undo.await.unwrap().unwrap();
        let saved = leer(&content);
        assert!(
            saved.contains("m.jar") && saved.contains("new.zip"),
            "{saved}"
        );
    }

    /// From the last check until the files and the version are in place, no Shard opens a game;
    /// and until the restore ends, even if whoever waited for it is gone, none copies the instance.
    #[tokio::test]
    async fn a_restore_keeps_its_turns_until_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_dir(&id).unwrap();
        put(&dir.join("game/saves/m/level.dat"), "old");
        let request = BackupRequest::default();
        let backup = core.create_backup(&id, request).await.unwrap();
        let mode = RestoreMode::Full;
        let safety = core.create_backup_before_restore(&id, &backup.id, mode, "s".into());
        safety.await.unwrap();

        let (swapped, go_on) = pause_at(&dir.join("instance.json"));
        let restore = tokio::spawn({
            let (core, id) = (core.clone(), id.clone());
            async move {
                core.restore_backup_without_safety_copy(&id, &backup.id, mode)
                    .await
            }
        });
        tokio::task::spawn_blocking(move || swapped.recv())
            .await
            .unwrap()
            .unwrap();
        restore.abort();
        assert!(restore.await.unwrap_err().is_cancelled());
        let names = [
            "sessions".to_owned(),
            format!("backup-{id}"),
            format!("restore-{id}"),
        ];
        for name in &names {
            let turn = take_turn(tmp.path(), name, Some(Duration::ZERO)).await;
            assert!(turn.is_err(), "{name} is free");
        }
        go_on.send(()).unwrap();
        for name in &names {
            let turn = take_turn(tmp.path(), name, Some(Duration::from_secs(30))).await;
            assert!(turn.is_ok(), "{name} is not released");
        }
    }

    /// The version is checked before touching anything and not again with the files half changed:
    /// for Forge that can ask the network, and without one it waits up to a minute.
    #[tokio::test]
    async fn the_version_is_not_checked_again_with_the_files_already_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_dir(&id).unwrap();
        put(&dir.join("game/mods/m.jar"), "for 1.21");
        let backups = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&backups).unwrap();
        write_zip(
            &backups.join("backup-1700000000.zip"),
            &[
                (
                    "instance.json",
                    r#"{"game":{"mc":"1.20.1","loader":"forge","loader_version":"47.4.10"}}"#,
                ),
                ("game/mods/m.jar", "for 1.20.1"),
            ],
        );
        let (extracted, go_on) = pause_at(&dir);
        let restore = tokio::spawn({
            let (core, id) = (core.clone(), id.clone());
            async move {
                core.restore_backup_without_safety_copy(&id, "backup-1700000000", RestoreMode::Full)
                    .await
            }
        });
        tokio::task::spawn_blocking(move || extracted.recv())
            .await
            .unwrap()
            .unwrap();
        // A second check would read this list, which does not have that version, and reject it.
        crate::loader::forge::sembrar_cache(&core, &["1.20.1-47.1.0"]).await;
        go_on.send(()).unwrap();

        restore.await.unwrap().unwrap();
        let game = core.get_instance(&id).await.unwrap().game;
        assert_eq!(game.loader_version.as_deref(), Some("47.4.10"));
        assert_eq!(leer(&dir.join("game/mods/m.jar")), "for 1.20.1");
    }

    /// A broken `java` block does not take the version with it: the mods of the backup would stay
    /// on another Minecraft.
    #[tokio::test]
    async fn the_version_comes_back_even_if_the_java_settings_cannot_be_read() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let java = core
            .update_instance(&id, |i| i.java.memory_mb = Some(3000))
            .await
            .unwrap()
            .java;
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[
                (
                    "instance.json",
                    r#"{"game":{"mc":"1.20.1","loader":"vanilla"},"java":"broken"}"#,
                ),
                ("game/mods/m.jar", "for 1.20.1"),
            ],
        );
        let report = core
            .restore_backup_without_safety_copy(&id, "backup-1700000000", RestoreMode::Full)
            .await
            .unwrap();
        let now = core.get_instance(&id).await.unwrap();
        assert_eq!(now.game.mc, "1.20.1", "{:?}", report.notes);
        assert_eq!(now.java, java);
        let notes = report.notes.join("\n");
        assert!(
            notes.contains("version and loader from the backup"),
            "{notes}"
        );
    }

    /// Copies an instance as a killed Shard would leave it on the disk: nobody holds its files.
    fn copy_as_left(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let dest = to.join(e.file_name());
            if e.path().is_dir() {
                copy_as_left(&e.path(), &dest);
            } else if e.metadata().unwrap().len() == 0 {
                // Windows does not let a locked file be read.
                fs::write(&dest, "").unwrap();
            } else {
                fs::copy(e.path(), &dest).unwrap();
            }
        }
    }

    /// The doctor's undo, stopped when the current mods are set aside and the restored ones are
    /// not in yet. If Shard is killed there, opening it again right away brings the mods back. If
    /// it is still alive, another Shard that opens leaves it alone and the undo ends well.
    #[tokio::test]
    async fn an_undo_cut_halfway_is_put_back_and_a_live_one_is_not_touched() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_dir(&id).unwrap();
        put(&dir.join("game/saves/m/level.dat"), "world");
        put(&dir.join("game/mods/m.jar"), "old");
        put(&dir.join("game/config/m.toml"), "old");
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        put(&dir.join("game/mods/m.jar"), "current");
        put(&dir.join("game/config/m.toml"), "current");
        let before = snapshot(&dir);

        let (set_aside, go_on) = pause_at(&dir.join("game"));
        let undo = tokio::spawn({
            let (core, id) = (core.clone(), id.clone());
            async move {
                core.restore_backup_without_safety_copy(
                    &id,
                    &backup.id,
                    RestoreMode::ModsAndSettings,
                )
                .await
            }
        });
        tokio::task::spawn_blocking(move || set_aside.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(!dir.join("game/mods").exists());

        // Killed there and opened again at once.
        let killed = tempfile::tempdir().unwrap();
        let killed_dir = killed.path().join("instances").join(&id);
        copy_as_left(&dir, &killed_dir);
        crate::testutil::core(killed.path()).await;
        assert_eq!(snapshot(&killed_dir), before);

        // Alive: another Shard opens.
        let state = || {
            let copy = tempfile::tempdir().unwrap();
            copy_as_left(&dir, copy.path());
            snapshot(copy.path())
        };
        let halfway = state();
        crate::testutil::core(tmp.path()).await;
        assert_eq!(state(), halfway);
        go_on.send(()).unwrap();
        undo.await.unwrap().unwrap();
        assert_eq!(leer(&dir.join("game/mods/m.jar")), "old");
        assert_eq!(leer(&dir.join("game/config/m.toml")), "old");
        assert_eq!(leer(&dir.join("game/saves/m/level.dat")), "world");
        for left in ["game.", ".restoring-"] {
            assert_eq!(nombres(&dir, left), [""; 0]);
        }
    }

    #[tokio::test]
    async fn restaura_formato_heredado_de_roxy() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("old.txt"), "viejo");
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[
                ("instance.json", "{\"token\":\"x\"}"),
                (".modrinth_sources.json", "{}"),
                ("latest_launch.log", "TOKEN"),
                ("logs/latest_launch.log.1", "TOKEN"),
                ("backups/backup-1.zip", "recursivo"),
                ("options.txt", "fov:90"),
                ("saves/", ""),
                ("saves/Mundo/level.dat", "nbt"),
                ("mods/m.jar", "jar"),
            ],
        );
        // No entry in backups.json: it shows up as manual.
        let list = core.list_backups(&id).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].created_at, 1_700_000_000);
        assert!(!list[0].automatic && !list[0].pinned);

        let report = core
            .restore_backup(&id, "backup-1700000000", RestoreMode::Full)
            .await
            .unwrap();
        assert_eq!(report.layout, BackupLayout::LegacyRoxy);
        assert!(!report.content_restored);
        assert!(game.join("options.txt").exists());
        assert!(game.join("saves/Mundo/level.dat").exists());
        assert!(game.join("mods/m.jar").exists());
        assert!(!game.join("old.txt").exists());
        for bad in [
            "instance.json",
            ".modrinth_sources.json",
            "latest_launch.log",
            "logs/latest_launch.log.1",
            "backups",
        ] {
            assert!(!game.join(bad).exists(), "{bad} no debería estar en game/");
        }

        // Worlds only from the inherited format.
        put(&game.join("saves/Mundo/level.dat"), "cambiado");
        core.restore_backup(&id, "backup-1700000000", RestoreMode::WorldsOnly)
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(game.join("saves/Mundo/level.dat")).unwrap(),
            "nbt"
        );
    }

    #[tokio::test]
    async fn rechaza_zip_slip_sin_tocar_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("intacto.txt"), "sigue");
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-5.zip"),
            &[("game/ok.txt", "x"), ("game/../../../escape.txt", "mal")],
        );
        for mode in [RestoreMode::Full, RestoreMode::WorldsOnly] {
            let err = core
                .restore_backup(&id, "backup-5", mode)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("unsafe"), "{err}");
        }
        assert_eq!(
            fs::read_to_string(game.join("intacto.txt")).unwrap(),
            "sigue"
        );
        assert!(!tmp.path().join("escape.txt").exists());
        assert!(!core.instance_dir(&id).unwrap().join("escape.txt").exists());
        assert!(
            core.restore_backup(&id, "../x", RestoreMode::Full)
                .await
                .is_err()
        );
    }

    /// `c:` is an ordinary name outside Windows. The backup carries it, so restoring has to give it
    /// back: refusing it left the worlds of the whole backup out of reach.
    #[cfg(not(windows))]
    #[tokio::test]
    async fn restores_names_that_look_like_a_drive() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("config/c:ores.json"), "ores");
        put(&game.join("C:/Users/foto.png"), "foto");
        put(&game.join("saves/M/a:b"), "mundo");
        let before = snapshot(&game);
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        for mode in [RestoreMode::Full, RestoreMode::WorldsOnly] {
            fs::remove_dir_all(game.join("saves/M")).unwrap();
            core.restore_backup(&id, &backup.id, mode).await.unwrap();
            assert_eq!(snapshot(&game), before, "{mode:?}");
        }
    }

    #[tokio::test]
    async fn se_niega_con_el_juego_en_marcha() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        fake_game(&core, "7", &id);
        // `instance_running` is exit code 7 of the CLI.
        let e = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "instance_running", "{e}");
        let e = core
            .restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "instance_running", "{e}");
        let e = core.delete_instance(&id).await.unwrap_err();
        assert_eq!(e.kind(), "instance_running", "{e}");
        // Another instance is not affected.
        let other = core
            .create_instance(NewInstance {
                name: "Otra".into(),
                game: GameVersion {
                    mc: "1.21".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        core.create_backup(&other.id, BackupRequest::default())
            .await
            .unwrap();
    }

    fn auto() -> BackupRequest {
        BackupRequest {
            automatic: true,
            ..BackupRequest::default()
        }
    }

    #[tokio::test]
    async fn retencion_solo_toca_automaticos_sin_fijar() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        core.update_backup_settings(
            &id,
            BackupSettings {
                auto: true,
                interval_hours: None,
                max_count: Some(2),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();
        let manual = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let fijado = core
            .create_backup(
                &id,
                BackupRequest {
                    pinned: true,
                    automatic: true,
                    ..BackupRequest::default()
                },
            )
            .await
            .unwrap();
        let mut autos = Vec::new();
        for n in 0..4 {
            let e = core.create_backup(&id, auto()).await.unwrap();
            // They are spaced out in time so that the order is deterministic.
            let _guard = INDEX_LOCK.lock().await;
            let mut entries = core.load_entries(&id).await.unwrap();
            entries
                .iter_mut()
                .find(|x| x.id == e.id)
                .unwrap()
                .created_at = 1_000 + n;
            core.save_entries(&id, entries).await.unwrap();
            autos.push(e.id);
        }
        let ids: Vec<String> = core
            .list_backups(&id)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert!(ids.contains(&manual.id) && ids.contains(&fijado.id));
        assert!(ids.contains(&autos[2]) && ids.contains(&autos[3]));
        assert!(!ids.contains(&autos[0]) && !ids.contains(&autos[1]));
        let dir = core.paths().backups_dir().join(&id);
        assert!(!dir.join(format!("{}.zip", autos[0])).exists());
        assert!(dir.join(format!("{}.zip", manual.id)).exists());
        assert_eq!(ids.len(), 4);
        // Pinning an automatic one saves it from the next prune.
        core.set_backup_pinned(&id, &autos[2], true).await.unwrap();
        core.create_backup(&id, auto()).await.unwrap();
        core.create_backup(&id, auto()).await.unwrap();
        let ids: Vec<String> = core
            .list_backups(&id)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert!(ids.contains(&autos[2]));
        assert!(!ids.contains(&autos[3]));
    }

    #[tokio::test]
    async fn etiquetas_fijado_y_borrado() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let b = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let b2 = core.set_backup_pinned(&id, &b.id, true).await.unwrap();
        assert!(b2.pinned);
        let b3 = core
            .set_backup_label(&id, &b.id, Some(" hito ".into()))
            .await
            .unwrap();
        assert_eq!(b3.label.as_deref(), Some("hito"));
        let b4 = core
            .set_backup_label(&id, &b.id, Some("  ".into()))
            .await
            .unwrap();
        assert_eq!(b4.label, None);
        assert!(core.set_backup_pinned(&id, "backup-0", true).await.is_err());
        core.delete_backup(&id, &b.id).await.unwrap();
        assert!(core.list_backups(&id).await.unwrap().is_empty());
        assert!(core.delete_backup(&id, &b.id).await.is_err());
        assert!(
            core.update_backup_settings(
                &id,
                BackupSettings {
                    auto: true,
                    interval_hours: Some(0),
                    max_count: None,
                    extra: Default::default(),
                }
            )
            .await
            .is_err()
        );
    }

    /// Another process (the CLI, the MCP) is changing the index: pinning waits for its turn and
    /// keeps what that process saved.
    #[tokio::test]
    async fn pinning_while_another_shard_saves_the_index_keeps_both_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let request = BackupRequest::default;
        let a = core.create_backup(&id, request()).await.unwrap();
        let b = core.create_backup(&id, request()).await.unwrap();

        let other = crate::file_lock::take_turn(tmp.path(), "backups", None);
        let other = other.await.unwrap();
        let mut entries = core.load_entries(&id).await.unwrap();
        let pin = {
            let (core, id, a) = (core.clone(), id.clone(), a.id.clone());
            tokio::spawn(async move { core.set_backup_pinned(&id, &a, true).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        entries.iter_mut().find(|e| e.id == b.id).unwrap().pinned = true;
        core.save_entries(&id, entries).await.unwrap();
        drop(other);
        pin.await.unwrap().unwrap();

        let list = core.list_backups(&id).await.unwrap();
        assert!(list.iter().all(|e| e.pinned), "a pin was lost: {list:#?}");
    }

    /// On exFAT and network disks, macOS keeps the attributes of `x.zip` in `._x.zip`.
    #[tokio::test]
    async fn the_companion_files_of_macos_are_not_backups() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let b = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let dir = core.paths().backups_dir().join(&id);
        fs::write(
            dir.join(format!("._{}.zip", b.id)),
            [0, 5, 0x16, 7, 0, 2, 0, 0],
        )
        .unwrap();
        let list = core.list_backups(&id).await.unwrap();
        let ids: Vec<_> = list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, [b.id.as_str()]);
    }

    #[tokio::test]
    async fn indice_corrupto_se_reconstruye() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let b = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let dir = core.paths().backups_dir().join(&id);
        fs::write(dir.join("backups.json"), "{no es json").unwrap();
        let list = core.list_backups(&id).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, b.id);
        assert!(fs::read_dir(&dir).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains("corrupto")
        }));
    }

    #[tokio::test]
    async fn planificador_respeta_intervalo_y_juego_en_marcha() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let a = instance(&core, "Pruebas").await;
        let b = core
            .create_instance(NewInstance {
                name: "Segunda".into(),
                game: GameVersion {
                    mc: "1.21".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap()
            .id;
        // Ninguna tiene backups activados.
        assert!(core.run_backup_scheduler_once().await.is_empty());
        for id in [&a, &b] {
            core.update_backup_settings(
                id,
                BackupSettings {
                    auto: true,
                    interval_hours: Some(6),
                    max_count: None,
                    extra: Default::default(),
                },
            )
            .await
            .unwrap();
        }
        // First pass: both without a previous copy.
        let first = core.run_backup_scheduler_once().await;
        assert_eq!(first.len(), 2);
        assert!(
            first
                .iter()
                .all(|(_, r)| r.as_ref().is_ok_and(|e| e.automatic))
        );
        // Immediately afterwards, nothing to do.
        assert!(core.run_backup_scheduler_once().await.is_empty());

        // The one of `a` is aged by 5 h (still within the interval) and that of `b` by 7 h.
        {
            let _g = INDEX_LOCK.lock().await;
            for (id, hours) in [(&a, 5), (&b, 7)] {
                let mut entries = core.load_entries(id).await.unwrap();
                entries[0].created_at = now_secs() - hours * 3600;
                core.save_entries(id, entries).await.unwrap();
            }
        }
        let second = core.run_backup_scheduler_once().await;
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].0, b);

        // With the game of `a` running it is skipped even if it is due.
        {
            let _g = INDEX_LOCK.lock().await;
            let mut entries = core.load_entries(&a).await.unwrap();
            entries[0].created_at = now_secs() - 48 * 3600;
            core.save_entries(&a, entries).await.unwrap();
        }
        fake_game(&core, "9", &a);
        assert!(core.run_backup_scheduler_once().await.is_empty());
    }

    /// An earlier Shard let automatic backups be turned on in Bedrock: they had no world inside.
    #[tokio::test]
    async fn a_bedrock_instance_gets_no_automatic_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        core.update_instance(&id, |i| {
            i.game.loader = LoaderKind::Bedrock;
            i.game.loader_version = Some("bedrock_on_linux".into());
            i.backups.auto = true;
        })
        .await
        .unwrap();
        assert!(core.run_backup_scheduler_once().await.is_empty());
        assert!(core.list_backups(&id).await.unwrap().is_empty());
    }

    /// The automatic backups of an instance are turned off, or made less often, while the pass is
    /// still copying another one: it gets no copy, and none of its own is deleted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_uses_the_settings_saved_while_it_copied_another_instance() {
        let settings = |auto, interval_hours| BackupSettings {
            auto,
            interval_hours: Some(interval_hours),
            max_count: Some(1),
            ..Default::default()
        };
        for changed in [settings(false, 6), settings(true, 48)] {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            for name in ["One", "Two"] {
                let id = instance(&core, name).await;
                let world = core.instance_game_dir(&id).unwrap().join("saves/m");
                put(&world.join("level.dat"), "world");
                core.update_backup_settings(&id, settings(true, 6))
                    .await
                    .unwrap();
                core.create_backup(&id, auto()).await.unwrap();
                let mut entries = core.load_entries(&id).await.unwrap();
                entries[0].created_at = now_secs() - 7 * 3600;
                core.save_entries(&id, entries).await.unwrap();
            }
            let order = core.list_instances().await.unwrap();
            let (first, second) = (&order[0].id, &order[1].id);
            let old = core.list_backups(second).await.unwrap();

            // The first copy cannot end while this is held.
            let index = INDEX_LOCK.lock().await;
            let mut events = core.subscribe();
            let pass = {
                let core = core.clone();
                tokio::spawn(async move { core.run_backup_scheduler_once().await })
            };
            while !matches!(events.recv().await.unwrap(), Event::Progress { .. }) {}
            core.update_backup_settings(second, changed.clone())
                .await
                .unwrap();
            drop(index);

            let made = pass.await.unwrap();
            let left = core.list_backups(second).await.unwrap();
            assert_eq!(ids(&left), ids(&old), "{changed:?}");
            assert_eq!(made.len(), 1, "{changed:?}");
            assert_eq!(&made[0].0, first);
        }
    }

    /// While a pass copies the first instance, the person deletes another one and opens the game of
    /// a third: nothing of that is a failure to tell, unlike a folder that cannot be written.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_only_tells_the_backups_that_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let mut made = Vec::new();
        for name in ["A copied", "B deleted", "C broken", "D played"] {
            let id = instance(&core, name).await;
            put(&core.instance_game_dir(&id).unwrap().join("a"), "a");
            let settings = BackupSettings {
                auto: true,
                ..Default::default()
            };
            core.update_backup_settings(&id, settings).await.unwrap();
            made.push(id);
        }
        let [_, deleted, broken, played] = &made[..] else {
            unreachable!()
        };
        put(&core.paths().backups_dir().join(broken), "not a folder");
        let turn = core.copy_turn(played).await.unwrap().1.unwrap();

        // The first copy cannot end while this is held.
        let index = INDEX_LOCK.lock().await;
        let mut events = core.subscribe();
        let (tx, mut told) = tokio::sync::mpsc::unbounded_channel();
        let handle = core.spawn_backup_scheduler(Duration::from_secs(3600), move |errors| {
            let _ = tx.send(errors);
        });
        while !matches!(events.recv().await.unwrap(), Event::Progress { .. }) {}
        core.delete_instance(deleted).await.unwrap();
        drop(index);
        // The pass now waits for the turn of the last one.
        tokio::time::sleep(Duration::from_millis(300)).await;
        fake_game(&core, "1", played);
        drop(turn);

        let told = tokio::time::timeout(Duration::from_secs(20), told.recv()).await;
        handle.abort();
        let told: Vec<_> = told.unwrap().unwrap();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(&told[0].0, broken);
    }

    #[tokio::test]
    async fn planificador_en_segundo_plano_se_puede_abortar() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        core.update_backup_settings(
            &id,
            BackupSettings {
                auto: true,
                ..BackupSettings::default()
            },
        )
        .await
        .unwrap();
        let handle = core.spawn_backup_scheduler(Duration::from_secs(3600), |_| {});
        for _ in 0..100 {
            if !core.list_backups(&id).await.unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        handle.abort();
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);
    }

    #[test]
    fn formato_del_indice_es_compatible() {
        let json = r#"{"schema":1,"entries":[{"id":"backup-1","created_at":2,"size_bytes":3,"pinned":false,"label":null,"automatic":true}]}"#;
        let idx: BackupIndex = serde_json::from_str(json).unwrap();
        assert_eq!(idx.entries[0].created_at, 2);
        assert!(idx.entries[0].automatic);
        assert!(legacy_excluded("latest_launch.log.2"));
        assert!(legacy_excluded("logs/latest_launch.log"));
        assert!(!legacy_excluded("saves/instance.json"));
    }

    // --- Restore and retention helpers ---

    fn leer(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    /// Folder `name` inside `base` with a `marca.txt` that says `contenido`.
    fn carpeta(base: &Path, name: &str, contenido: &str) -> PathBuf {
        let dir = base.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("marca.txt"), contenido).unwrap();
        dir
    }

    /// Names in `dir` that start with `prefijo`, sorted.
    fn nombres(dir: &Path, prefijo: &str) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(prefijo))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn swap_in_sin_actual_solo_mueve_lo_nuevo() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("game");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        assert_eq!(swap_in(&current, &new, 7).unwrap(), None);
        assert_eq!(leer(&current.join("marca.txt")), "nuevo");
        assert!(!new.exists());
        assert_eq!(nombres(tmp.path(), "game.old"), Vec::<String>::new());
    }

    #[test]
    fn swap_in_aparta_lo_actual() {
        let tmp = tempfile::tempdir().unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap().unwrap();
        assert_eq!(old, tmp.path().join("game.old-7"));
        assert_eq!(leer(&old.join("marca.txt")), "viejo");
        assert_eq!(leer(&current.join("marca.txt")), "nuevo");
        assert!(!new.exists());
    }

    #[test]
    fn swap_in_no_pisa_un_old_que_ya_existe() {
        let tmp = tempfile::tempdir().unwrap();
        carpeta(tmp.path(), "game.old-7", "previo");
        fs::write(tmp.path().join("game.old-7-2"), "archivo previo").unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap().unwrap();
        assert_eq!(old, tmp.path().join("game.old-7-3"));
        assert_eq!(leer(&old.join("marca.txt")), "viejo");
        assert_eq!(leer(&current.join("marca.txt")), "nuevo");
        // What was already set aside stays intact.
        assert_eq!(leer(&tmp.path().join("game.old-7/marca.txt")), "previo");
        assert_eq!(leer(&tmp.path().join("game.old-7-2")), "archivo previo");
    }

    #[test]
    fn swap_in_si_falla_lo_nuevo_devuelve_lo_actual() {
        let tmp = tempfile::tempdir().unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        // `new` does not exist: the second rename fails after setting `current` aside.
        let new = tmp.path().join("staging");
        assert!(swap_in(&current, &new, 7).is_err());
        assert_eq!(leer(&current.join("marca.txt")), "viejo");
        assert_eq!(nombres(tmp.path(), "game.old"), Vec::<String>::new());
    }

    #[test]
    fn swap_in_si_falla_sin_actual_no_crea_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("game");
        assert!(swap_in(&current, &tmp.path().join("staging"), 7).is_err());
        assert!(fs::symlink_metadata(&current).is_err());
        assert_eq!(nombres(tmp.path(), "game"), Vec::<String>::new());
    }

    #[test]
    fn rollback_swap_devuelve_lo_anterior() {
        let tmp = tempfile::tempdir().unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap();
        assert!(old.is_some());
        rollback_swap(&current, old.as_deref(), &new);
        assert_eq!(leer(&current.join("marca.txt")), "viejo");
        assert_eq!(nombres(tmp.path(), "game"), vec!["game".to_owned()]);
    }

    /// What was restored may take long to delete, or not be deletable at all (here a folder
    /// without write permission): the previous one goes back whole all the same.
    #[cfg(unix)]
    #[test]
    fn rollback_swap_does_not_depend_on_deleting_what_was_restored() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let current = carpeta(tmp.path(), "game", "old");
        let new = carpeta(tmp.path(), "staging", "restored");
        carpeta(&new, "locked", "restored");
        let mode = |dir: &Path, mode| {
            fs::set_permissions(dir.join("locked"), fs::Permissions::from_mode(mode)).unwrap()
        };
        mode(&new, 0o555);
        let old = swap_in(&current, &new, 7).unwrap();
        rollback_swap(&current, old.as_deref(), &new);
        let locked = if new.exists() { &new } else { &current };
        mode(locked, 0o755);
        assert_eq!(leer(&current.join("marca.txt")), "old");
        assert!(!current.join("locked").exists());
    }

    #[test]
    fn rollback_swap_sin_anterior_quita_lo_restaurado() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("game");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap();
        assert_eq!(old, None);
        rollback_swap(&current, None, &new);
        assert!(fs::symlink_metadata(&current).is_err());
        // Also with a loose file instead of a folder.
        fs::write(&current, "x").unwrap();
        rollback_swap(&current, None, &new);
        assert!(fs::symlink_metadata(&current).is_err());
    }

    /// The filter of what comes out of the backup uses the same name rule as the disk:
    /// case-insensitive on Windows and macOS, exact elsewhere.
    #[test]
    fn is_settings_entry_sigue_la_regla_de_nombres_del_disco() {
        assert!(is_settings_entry("mods/a.jar"));
        assert!(is_settings_entry("config"));
        assert!(is_settings_entry("options.txt"));
        assert!(is_settings_entry("servers.dat"));
        assert!(is_settings_entry("optionsof.txt"));
        assert!(is_settings_entry("optionsshaders.txt"));
        assert!(!is_settings_entry("mods-extra/x.txt"));
        assert!(!is_settings_entry("servers.dat.bak"));
        assert!(!is_settings_entry("saves/m/level.dat"));
        assert!(!is_settings_entry("saves/mods/x.txt"));
        assert_eq!(
            is_settings_entry("Mods/a.jar"),
            cfg!(any(windows, target_os = "macos"))
        );
        assert_eq!(
            is_settings_entry("OPTIONS.TXT"),
            cfg!(any(windows, target_os = "macos"))
        );
    }

    #[test]
    fn swap_in_settings_solo_mueve_lo_suyo() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        carpeta(&game, "mods", "viejo");
        carpeta(&game, "saves", "mundo");
        carpeta(&game, "config", "ajustes");
        let new = tmp.path().join("staging");
        carpeta(&new, "mods", "nuevo");

        let (old, moved) = swap_in_settings(&game, &new, 7).unwrap();

        let old = old.unwrap();
        assert_eq!(old, tmp.path().join("game.old-7"));
        assert_eq!(moved.placed, ["mods"]);
        assert_eq!(moved.set_aside, ["config", "mods"]);
        assert_eq!(leer(&game.join("mods/marca.txt")), "nuevo");
        assert_eq!(leer(&old.join("mods/marca.txt")), "viejo");
        // `config/` was not in the backup: it is set aside. `saves/` does not move.
        assert!(!game.join("config").exists());
        assert_eq!(leer(&old.join("config/marca.txt")), "ajustes");
        assert_eq!(leer(&game.join("saves/marca.txt")), "mundo");
        assert!(!old.join("saves").exists());
        assert!(!new.exists());
    }

    /// Only what the rule picks moves, and it keeps its name: on Linux `Mods` is another folder
    /// and stays where it is; on Windows and macOS it is `mods`, and a rollback brings it back
    /// as `Mods`.
    #[test]
    fn swap_in_settings_mueve_solo_lo_que_elige_la_regla() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        carpeta(&game, "Mods", "mayusculas");
        let new = tmp.path().join("staging");
        fs::create_dir_all(&new).unwrap();
        let (old, moved) = swap_in_settings(&game, &new, 7).unwrap();
        if cfg!(any(windows, target_os = "macos")) {
            assert_eq!(moved.set_aside, ["Mods"]);
            rollback_swap_settings(&game, old.as_deref(), &moved, &new);
        } else {
            assert!(moved.set_aside.is_empty() && old.is_none());
        }
        assert_eq!(leer(&game.join("Mods/marca.txt")), "mayusculas");
        let names: Vec<_> = fs::read_dir(&game)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["Mods"]);
    }

    /// Mod records come from the backup and the rest stay as they are now; what cannot be
    /// read goes back whole.
    #[test]
    fn content_json_solo_devuelve_los_mods() {
        let backup = br#"{"schema":1,"files":[
            {"type":"mod","file":"a-v1.jar"},
            {"type":"shader","file":"viejo.zip"}]}"#;
        let current = br#"{"schema":1,"extra":"x","files":[
            {"type":"mod","file":"a-v2.jar"},
            {"type":"shader","file":"nuevo.zip"},
            {"type":"datapack","file":"Mundo/dp.zip"}]}"#;
        let out: serde_json::Value =
            serde_json::from_slice(&with_mods_from(backup, Some(current))).unwrap();
        let files: Vec<&str> = out["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["file"].as_str().unwrap())
            .collect();
        assert_eq!(files, ["a-v1.jar", "nuevo.zip", "Mundo/dp.zip"]);
        assert_eq!(out["extra"], "x");

        let out: serde_json::Value = serde_json::from_slice(&with_mods_from(backup, None)).unwrap();
        assert_eq!(out["files"].as_array().unwrap().len(), 1);

        assert_eq!(with_mods_from(b"roto", Some(current)), b"roto");
        assert_eq!(with_mods_from(backup, Some(b"roto")), backup);
    }

    /// If putting the backup's entries in place fails partway (here `new` cannot be written,
    /// as with a locked file on Windows), what was set aside goes back and nothing is lost.
    #[cfg(unix)]
    #[test]
    fn swap_in_settings_si_falla_al_poner_devuelve_lo_apartado() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        carpeta(&game, "mods", "viejo");
        carpeta(&game, "config", "ajustes");
        carpeta(&game, "saves", "mundo");
        let new = tmp.path().join("staging");
        carpeta(&new, "mods", "nuevo");
        fs::set_permissions(&new, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::write(new.join("sonda"), "").is_ok() {
            // Root ignores the permissions: there is no way to make it fail here.
            return;
        }

        let result = swap_in_settings(&game, &new, 7);
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(result.is_err());
        assert_eq!(leer(&game.join("mods/marca.txt")), "viejo");
        assert_eq!(leer(&game.join("config/marca.txt")), "ajustes");
        assert_eq!(leer(&game.join("saves/marca.txt")), "mundo");
        assert!(!tmp.path().join("game.old-7").exists());
        assert_eq!(leer(&new.join("mods/marca.txt")), "nuevo");
    }

    #[test]
    fn rollback_swap_settings_devuelve_lo_anterior() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        carpeta(&game, "mods", "viejo");
        carpeta(&game, "config", "ajustes");
        carpeta(&game, "saves", "mundo");
        let new = tmp.path().join("staging");
        carpeta(&new, "mods", "nuevo");
        fs::write(new.join("options.txt"), "nuevas").unwrap();
        let (old, moved) = swap_in_settings(&game, &new, 7).unwrap();

        rollback_swap_settings(&game, old.as_deref(), &moved, &new);

        assert_eq!(leer(&game.join("mods/marca.txt")), "viejo");
        assert_eq!(leer(&game.join("config/marca.txt")), "ajustes");
        assert_eq!(leer(&game.join("saves/marca.txt")), "mundo");
        // `options.txt` came only from the backup: it goes away again.
        assert!(!game.join("options.txt").exists());
        assert!(!tmp.path().join("game.old-7").exists());
    }

    #[test]
    fn unique_epoch_salta_zips_y_parciales_ocupados() {
        let tmp = tempfile::tempdir().unwrap();
        let a = unique_epoch(tmp.path());
        fs::write(tmp.path().join(format!("backup-{}.zip", a + 1)), "").unwrap();
        fs::write(tmp.path().join(format!("backup-{}.zip.part", a + 2)), "").unwrap();
        let b = unique_epoch(tmp.path());
        // It never repeats (even if `a` was never used) or overwrites what is on disk.
        assert!(b >= a + 3, "a={a} b={b}");
        assert!(!tmp.path().join(format!("backup-{b}.zip")).exists());
        // A folder that does not exist does not leave the loop hanging.
        assert!(unique_epoch(&tmp.path().join("no-existe")) > b);
    }

    /// Closing Shard drops the backup at any point, but its thread finishes the zip. It has to be
    /// what it was: as a manual one without a name, nobody recognizes it and retention never
    /// deletes it.
    #[test]
    fn a_backup_that_ends_while_closing_keeps_its_entry() {
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        };
        let mut wrong = Vec::new();
        for k in 1..20 {
            let tmp = tempfile::tempdir().unwrap();
            let rt = runtime();
            let id = rt.block_on(async {
                let core = core(tmp.path()).await;
                let id = instance(&core, "Pruebas").await;
                let request = BackupRequest {
                    label: Some("Before Create".into()),
                    pinned: true,
                    automatic: true,
                };
                let backup = core.create_backup(&id, request);
                crate::testutil::hasta_k_consultas(backup, k).await;
                id
            });
            // As on exit: what the blocking pool had in hand finishes.
            drop(rt);
            let list = runtime().block_on(async { core(tmp.path()).await.list_backups(&id).await });
            for b in list.unwrap() {
                if b.label.as_deref() != Some("Before Create") || !b.pinned || !b.automatic {
                    wrong.push((k, b));
                }
            }
        }
        assert!(wrong.is_empty(), "dropped at poll k: {wrong:#?}");
    }

    /// `saves` linked to another disk that is not there now (unplugged, dead): the automatic
    /// copies made meanwhile have no worlds, and must not push out the last ones that do.
    #[cfg(unix)]
    #[tokio::test]
    async fn copies_without_the_worlds_disk_do_not_push_out_those_with_worlds() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(&tmp.path().join("datos")).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        let (disk, away) = (tmp.path().join("usb"), tmp.path().join("away"));
        put(&disk.join("saves/m/level.dat"), "hours of play");
        fs::create_dir_all(&game).unwrap();
        let _ = fs::remove_dir_all(game.join("saves"));
        std::os::unix::fs::symlink(disk.join("saves"), game.join("saves")).unwrap();
        let dir = core.paths().backups_dir().join(&id);
        let count = async || {
            let list = core.list_backups(&id).await.unwrap();
            let zips = list.iter().map(|b| dir.join(format!("{}.zip", b.id)));
            let with = zips.filter(|z| zip_names(z).iter().any(|n| n.ends_with("level.dat")));
            (with.count(), list.len())
        };
        let max = DEFAULT_MAX_AUTOMATIC as usize;
        for _ in 0..max {
            core.create_backup(&id, auto()).await.unwrap();
        }
        fs::rename(&disk, &away).unwrap();
        for _ in 0..max {
            core.create_backup(&id, auto()).await.unwrap();
        }
        // Those without worlds replace each other: they do not pile up either.
        assert_eq!(count().await, (max, max + 1), "(with worlds, all)");
        // The disk comes back: retention is the usual one.
        fs::rename(&away, &disk).unwrap();
        for _ in 0..max {
            core.create_backup(&id, auto()).await.unwrap();
        }
        assert_eq!(count().await, (max, max), "(with worlds, all)");
    }

    /// Restoring only the worlds meanwhile would take the link away: with the disk back, its worlds
    /// would no longer be those of the instance.
    #[cfg(unix)]
    #[tokio::test]
    async fn restoring_the_worlds_without_their_disk_keeps_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(&tmp.path().join("datos")).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        let (disk, away) = (tmp.path().join("usb"), tmp.path().join("away"));
        put(&disk.join("saves/m/level.dat"), "old");
        fs::create_dir_all(&game).unwrap();
        std::os::unix::fs::symlink(disk.join("saves"), game.join("saves")).unwrap();
        let backup = core.create_backup(&id, auto()).await.unwrap().id;
        put(&disk.join("saves/m/level.dat"), "hours of play");

        fs::rename(&disk, &away).unwrap();
        let mode = RestoreMode::WorldsOnly;
        let whole = core.restore_backup(&id, &backup, mode).await;
        let bare = core.restore_backup_without_safety_copy(&id, &backup, mode);
        let bare = bare.await;
        fs::rename(&away, &disk).unwrap();

        let level = fs::read_to_string(game.join("saves/m/level.dat")).unwrap();
        assert_eq!(level, "hours of play", "{whole:?} {bare:?}");
        assert!(whole.is_err() && bare.is_err());
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);
    }

    /// Two instances whose worlds are the same folder, by a link: with the game open in one, those
    /// worlds are not copied, changed or replaced from the other either.
    #[cfg(unix)]
    #[tokio::test]
    async fn worlds_shared_with_an_open_game_are_not_touched() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let (one, two) = (instance(&core, "One").await, instance(&core, "Two").await);
        let saves = core.instance_game_dir(&one).unwrap().join("saves");
        let link = core.instance_game_dir(&two).unwrap().join("saves");
        put(&saves.join("m/level.dat"), "a world");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&saves, &link).unwrap();
        for (open, other) in [(&one, &two), (&two, &one)] {
            let backup = core.create_backup(other, auto()).await.unwrap().id;
            fake_game(&core, "1", open);
            let mode = RestoreMode::WorldsOnly;
            let refused = [
                core.create_backup(other, auto()).await.err(),
                core.delete_world(other, "m").await.err(),
                core.restore_backup_without_safety_copy(other, &backup, mode)
                    .await
                    .err(),
            ];
            let refused = refused.map(|e| matches!(e, Some(Error::InstanceRunning(_))));
            assert_eq!(refused, [true; 3], "open in {open}");
            assert!(saves.join("m/level.dat").is_file());
            core.inner.games.lock().await.clear();
        }
        // Its own worlds, or none, are nobody else's.
        let three = instance(&core, "Three").await;
        fake_game(&core, "1", &one);
        core.create_backup(&three, auto()).await.unwrap();
    }

    /// The link is of one world, `shared`: `one` has it and `two` has the link, with the game of the
    /// other one open. Only what would read or move that world is refused.
    #[cfg(unix)]
    #[tokio::test]
    async fn one_world_shared_with_an_open_game_is_not_touched() {
        let refused = [
            ("one", "backup"),
            ("one", "restore"),
            ("one", "restore without a copy"),
            ("one", "restore all without a copy"),
            ("one", "rename shared"),
            ("one", "delete shared"),
            ("one", "delete the instance"),
            ("one", "duplicate"),
            // Its backups have the world on the other side of the link.
            ("two", "backup"),
            ("two", "restore"),
            ("two", "rename shared"),
        ];
        let allowed = [
            ("one", "rename own"),
            ("one", "delete own"),
            // Only the link goes.
            ("two", "restore without a copy"),
            ("two", "restore all without a copy"),
            ("two", "delete shared"),
            ("two", "delete the instance"),
            ("two", "duplicate"),
            ("two", "rename own"),
            ("two", "delete own"),
        ];
        let put_world = |dir: &Path| {
            fs::create_dir_all(dir).unwrap();
            let level = fastnbt::nbt!({ "Data": { "LevelName": "World" } });
            crate::world::write_level(&dir.join("level.dat"), &level).unwrap();
        };
        let mut wrong = Vec::new();
        for ((id, what), allowed) in refused
            .map(|case| (case, false))
            .into_iter()
            .chain(allowed.map(|case| (case, true)))
        {
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let saves = |id: &str| core.instance_game_dir(id).unwrap().join("saves");
            for id in ["one", "two"] {
                assert_eq!(instance(&core, id).await, id);
                put_world(&saves(id).join("own"));
            }
            let shared = saves("one").join("shared");
            put_world(&shared);
            std::os::unix::fs::symlink(&shared, saves("two").join("shared")).unwrap();
            let backup = core.create_backup(id, auto()).await.unwrap().id;
            let other = if id == "one" { "two" } else { "one" };
            fake_game(&core, "1", other);

            let worlds = RestoreMode::WorldsOnly;
            let bare = |mode| core.restore_backup_without_safety_copy(id, &backup, mode);
            let done = match what {
                "backup" => core.create_backup(id, auto()).await.map(drop),
                "restore" => core.restore_backup(id, &backup, worlds).await.map(drop),
                "restore without a copy" => bare(worlds).await.map(drop),
                "restore all without a copy" => bare(RestoreMode::Full).await.map(drop),
                "rename shared" => core.rename_world(id, "shared", "New").await.map(drop),
                "rename own" => core.rename_world(id, "own", "New").await.map(drop),
                "delete shared" => core.delete_world(id, "shared").await,
                "delete own" => core.delete_world(id, "own").await,
                "delete the instance" => core.delete_instance(id).await.map(drop),
                _ => core.duplicate_instance(id, None).await.map(drop),
            };
            let right = match &done {
                Ok(()) => allowed,
                Err(Error::InstanceRunning(open)) => !allowed && open == other,
                Err(_) => false,
            };
            if !right || !shared.join("level.dat").is_file() {
                wrong.push(format!("{id}, {what}: {done:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The other one plays and closes after the copy that goes before a restore: what it played is
    /// only in the worlds that the restore would delete.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_game_of_another_instance_with_the_same_worlds_is_not_lost() {
        for mode in [RestoreMode::Full, RestoreMode::WorldsOnly] {
            for (extracting, linked) in [(true, ""), (false, ""), (true, "m"), (false, "m")] {
                let tmp = tempfile::tempdir().unwrap();
                let core = core(tmp.path()).await;
                let (one, two) = (instance(&core, "One").await, instance(&core, "Two").await);
                // All the worlds, or only one.
                let saves = |id: &str| core.instance_game_dir(id).unwrap().join("saves");
                let link: PathBuf = saves(&two).join(linked).components().collect();
                let level = saves(&one).join("m/level.dat");
                put(&level, "old");
                fs::create_dir_all(link.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(saves(&one).join(linked), &link).unwrap();
                let backup = core.create_backup(&one, auto()).await.unwrap().id;
                let closed = |started_at| crate::sessions::LaunchRecord {
                    started_at,
                    pid: None,
                    running: false,
                    ended_at: Some(now_secs()),
                    stop_requested: false,
                    game: None,
                    ending: None,
                };
                // One of before does not matter.
                core.write_launch_record(&two, &closed(1)).await.unwrap();
                let play = async || {
                    put(&level, "just played");
                    core.write_launch_record(&two, &closed(now_secs()))
                        .await
                        .unwrap();
                };
                let dir = core.instance_dir(&one).unwrap();
                let r = if extracting {
                    let (extracted, go_on) = pause_at(&dir);
                    let restore = tokio::spawn({
                        let (core, one, backup) = (core.clone(), one.clone(), backup.clone());
                        async move { core.restore_backup(&one, &backup, mode).await }
                    });
                    tokio::task::spawn_blocking(move || extracted.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    play().await;
                    go_on.send(()).unwrap();
                    restore.await.unwrap()
                } else {
                    core.create_backup_before_restore(&one, &backup, mode, "antes".into())
                        .await
                        .unwrap();
                    play().await;
                    core.restore_backup_without_safety_copy(&one, &backup, mode)
                        .await
                };
                let case = format!("{mode:?} extracting={extracting} {linked:?}: {r:?}");
                assert_eq!(fs::read_to_string(&level).unwrap(), "just played", "{case}");
                assert!(
                    matches!(&r, Err(Error::InstanceRunning(id)) if *id == two),
                    "{case}"
                );
                // The next one has it in its copy.
                core.restore_backup(&one, &backup, mode).await.unwrap();
                assert_eq!(fs::read_to_string(&level).unwrap(), "old");
            }
        }
    }

    /// The worlds of an instance do not go to the trash while another one plays them, by a link. With
    /// only the link, they stay where they are and it can be deleted.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_owner_of_worlds_being_played_is_not_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let (one, two) = (instance(&core, "One").await, instance(&core, "Two").await);
        let saves = core.instance_game_dir(&one).unwrap().join("saves");
        let link = core.instance_game_dir(&two).unwrap().join("saves");
        put(&saves.join("m/level.dat"), "a world");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&saves, &link).unwrap();

        fake_game(&core, "1", &two);
        let deleted = core.delete_instance(&one).await.map(|t| t.trash_id);
        assert!(
            matches!(&deleted, Err(Error::InstanceRunning(id)) if *id == two),
            "{deleted:?}"
        );
        assert!(link.join("m/level.dat").is_file());

        core.inner.games.lock().await.clear();
        fake_game(&core, "1", &one);
        core.delete_instance(&two).await.unwrap();
        assert!(saves.join("m/level.dat").is_file());
    }

    /// The same with a single world linked to another disk, next to others in the usual folder.
    #[cfg(unix)]
    #[tokio::test]
    async fn copies_without_a_linked_world_do_not_push_out_those_that_have_it() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(&tmp.path().join("datos")).await;
        let id = instance(&core, "Pruebas").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        let disk = tmp.path().join("usb");
        put(&saves.join("home/level.dat"), "a small world");
        put(&disk.join("big/level.dat"), "hours of play");
        std::os::unix::fs::symlink(disk.join("big"), saves.join("big")).unwrap();
        let dir = core.paths().backups_dir().join(&id);
        let with_big = async || {
            let list = core.list_backups(&id).await.unwrap();
            let zips = list.iter().map(|b| dir.join(format!("{}.zip", b.id)));
            zips.filter(|z| zip_names(z).iter().any(|n| n == "game/saves/big/level.dat"))
                .count()
        };
        for _ in 0..DEFAULT_MAX_AUTOMATIC {
            core.create_backup(&id, auto()).await.unwrap();
        }
        assert_eq!(with_big().await, DEFAULT_MAX_AUTOMATIC as usize);
        fs::rename(&disk, tmp.path().join("away")).unwrap();
        for _ in 0..DEFAULT_MAX_AUTOMATIC {
            core.create_backup(&id, auto()).await.unwrap();
        }
        assert!(with_big().await > 0, "no backup has the linked world");
    }

    /// Between the safety copy and the restore, a scheduled copy that was already under way ends
    /// and prunes. The backup that the user chose is not the one it deletes.
    #[tokio::test]
    async fn another_automatic_copy_does_not_prune_the_backup_being_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let level = core
            .instance_game_dir(&id)
            .unwrap()
            .join("saves/m/level.dat");
        put(&level, "the good one");
        let chosen = core.create_backup(&id, auto()).await.unwrap();
        put(&level, "broken");
        for _ in 1..DEFAULT_MAX_AUTOMATIC {
            core.create_backup(&id, auto()).await.unwrap();
        }

        // What the UI and the MCP do, with the scheduler's copy ending in the middle.
        core.create_backup_before_restore(&id, &chosen.id, RestoreMode::Full, "antes".into())
            .await
            .unwrap();
        core.create_backup(&id, auto()).await.unwrap();
        core.restore_backup_without_safety_copy(&id, &chosen.id, RestoreMode::Full)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&level).unwrap(), "the good one");
        // Once restored, it counts for retention like the others.
        core.create_backup(&id, auto()).await.unwrap();
        let left = core.list_backups(&id).await.unwrap().len();
        assert_eq!(left, DEFAULT_MAX_AUTOMATIC as usize);
    }

    /// The window and the MCP restore two backups of the same instance at once, and the first one
    /// takes minutes. The safety copy of the second one does not delete the backup of the first.
    #[tokio::test(start_paused = true)]
    async fn a_second_restore_does_not_prune_the_backup_of_the_first() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let mut old = Vec::new();
        for _ in 0..DEFAULT_MAX_AUTOMATIC {
            old.push(core.create_backup(&id, auto()).await.unwrap().id);
        }

        // The safety copy of the first one deletes old[0], so old[1] is the next to go.
        core.create_backup_before_restore(&id, &old[1], RestoreMode::Full, "antes".into())
            .await
            .unwrap();
        let second = {
            let (core, id, last) = (core.clone(), id.clone(), old[4].clone());
            tokio::spawn(async move { core.restore_backup(&id, &last, RestoreMode::Full).await })
        };
        tokio::time::sleep(Duration::from_secs(60)).await;
        core.restore_backup_without_safety_copy(&id, &old[1], RestoreMode::Full)
            .await
            .unwrap();
        second.await.unwrap().unwrap();
    }

    /// `backups/` is a link to a disk that is not connected: that is not having no backups.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unplugged_backups_disk_is_not_an_empty_list() {
        let (tmp, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (mounted, away) = (disk.path().join("mounted"), disk.path().join("away"));
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let link = core.paths().backups_dir();
        let _ = fs::remove_dir(&link);
        fs::create_dir(&mounted).unwrap();
        std::os::unix::fs::symlink(&mounted, &link).unwrap();
        assert!(core.list_backups(&id).await.unwrap().is_empty());
        let made = core.create_backup(&id, auto()).await.unwrap();

        fs::rename(&mounted, &away).unwrap();
        core.list_backups(&id).await.unwrap_err();
        fs::rename(&away, &mounted).unwrap();
        assert_eq!(core.list_backups(&id).await.unwrap()[0].id, made.id);
    }

    /// A scheduled backup is under way when another one is restored: the zip has one state of the
    /// instance or the other, never half of each (a world made of two is a broken world).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_backup_made_during_a_restore_does_not_mix_two_states() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let region = core.instance_game_dir(&id).unwrap().join("saves/m/region");
        put(&region.join("a.mca"), "one");
        let one = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        // More than one progress notice, so the first one arrives halfway.
        for i in 0..2000 {
            put(&region.join(format!("r.{i}.mca")), "two");
        }
        let mut events = core.subscribe();
        let copy = {
            let (core, id) = (core.clone(), id.clone());
            tokio::spawn(async move { core.create_backup(&id, auto()).await })
        };
        while !matches!(events.recv().await.unwrap(), Event::Progress { .. }) {}
        core.restore_backup_without_safety_copy(&id, &one.id, RestoreMode::Full)
            .await
            .unwrap();
        let copy = copy.await.unwrap().unwrap();
        let dir = core.paths().backups_dir().join(&id);
        let names = zip_names(&dir.join(format!("{}.zip", copy.id)));
        let regions = names.iter().filter(|n| n.contains("/r.")).count();
        assert!(regions == 0 || regions == 2000, "{regions} regions of 2000");
    }

    /// An automatic copy is under way when somebody restores without the safety copy: while the
    /// restore waits for it, that copy does not prune the backup that was chosen.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_copy_under_way_does_not_prune_the_backup_waiting_to_be_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        let level = game.join("saves/m/level.dat");
        put(&level, "the good one");
        let chosen = core.create_backup(&id, auto()).await.unwrap();
        put(&level, "broken");
        for _ in 1..DEFAULT_MAX_AUTOMATIC {
            core.create_backup(&id, auto()).await.unwrap();
        }
        // More than one progress notice, so the first one arrives halfway.
        for i in 0..2000 {
            put(&game.join(format!("saves/m/region/r.{i}.mca")), "broken");
        }
        let mut events = core.subscribe();
        let copy = {
            let (core, id) = (core.clone(), id.clone());
            tokio::spawn(async move { core.create_backup(&id, auto()).await })
        };
        while !matches!(events.recv().await.unwrap(), Event::Progress { .. }) {}
        let restored = core
            .restore_backup_without_safety_copy(&id, &chosen.id, RestoreMode::Full)
            .await;
        copy.await.unwrap().unwrap();
        let left = ids(&core.list_backups(&id).await.unwrap()).join(" ");
        assert!(restored.is_ok(), "{restored:?}; left: {left}");
        assert_eq!(fs::read_to_string(&level).unwrap(), "the good one");
    }

    /// The limit is raised while an automatic copy is under way: it prunes with the new one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_copy_prunes_with_the_limit_saved_while_it_was_made() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        // More than one progress notice, so the first one arrives halfway.
        for i in 0..2000 {
            put(&game.join(format!("saves/m/region/r.{i}.mca")), "x");
        }
        let limit = |max_count| BackupSettings {
            max_count: Some(max_count),
            ..Default::default()
        };
        core.update_backup_settings(&id, limit(1)).await.unwrap();
        let old = core.create_backup(&id, auto()).await.unwrap();
        let mut events = core.subscribe();
        let copy = {
            let (core, id) = (core.clone(), id.clone());
            tokio::spawn(async move { core.create_backup(&id, auto()).await })
        };
        while !matches!(events.recv().await.unwrap(), Event::Progress { .. }) {}
        core.update_backup_settings(&id, limit(10)).await.unwrap();
        assert!(!copy.is_finished(), "the limit was saved too late");
        let new = copy.await.unwrap().unwrap();
        let left = core.list_backups(&id).await.unwrap();
        assert_eq!(ids(&left), [new.id.as_str(), old.id.as_str()]);
    }

    /// A world is deleted while a backup is under way: the backup has the whole world or nothing
    /// of it, never a piece that would be restored as good.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deleting_a_world_during_a_backup_does_not_leave_a_piece_of_it() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let world = core.instance_game_dir(&id).unwrap().join("saves/m");
        put(&world.join("level.dat"), "x");
        // More than one progress notice, so the first one arrives halfway.
        for i in 0..3000 {
            put(&world.join(format!("region/r.{i}.mca")), "x");
        }
        let mut events = core.subscribe();
        let copy = {
            let (core, id) = (core.clone(), id.clone());
            tokio::spawn(async move { core.create_backup(&id, auto()).await })
        };
        while !matches!(events.recv().await.unwrap(), Event::Progress { .. }) {}
        let deleted = core.delete_world(&id, "m").await;
        let copy = copy.await.unwrap().unwrap();
        let dir = core.paths().backups_dir().join(&id);
        let names = zip_names(&dir.join(format!("{}.zip", copy.id)));
        let regions = names.iter().filter(|n| n.contains("/r.")).count();
        assert_eq!(regions, 3000, "deleted: {deleted:?}");
    }

    /// An instance with enough files for a `Progress` before the last one.
    async fn instance_with_files(core: &Core) -> String {
        let id = instance(core, "Pruebas").await;
        let config = core.instance_game_dir(&id).unwrap().join("config");
        for i in 0..100 {
            put(&config.join(format!("{i}.txt")), "one");
        }
        id
    }

    /// Nobody waits for the backup any more, but its thread finishes it: the task says so.
    #[tokio::test]
    async fn a_dropped_backup_closes_its_task_with_what_its_thread_did() {
        use crate::testutil::{closes, drop_at_first_progress, vaciar};
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance_with_files(&core).await;

        let create = || core.create_backup(&id, BackupRequest::default());
        let events = drop_at_first_progress(&core, create()).await;
        assert_eq!(closes(&events), [(true, None)]);
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);

        let mut rx = core.subscribe();
        create().await.unwrap();
        assert_eq!(closes(&vaciar(&mut rx)), [(true, None)]);
    }

    /// The same with a restore, which also forgets the applied fixes before it says it ended.
    #[tokio::test]
    async fn a_dropped_restore_closes_its_task_with_what_its_thread_did() {
        use crate::testutil::{closes, drop_at_first_progress, vaciar};
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance_with_files(&core).await;
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let file = core.instance_game_dir(&id).unwrap().join("config/0.txt");
        put(&file, "two");
        let fixes = core.instance_dir(&id).unwrap().join("doctor-applied.json");
        put(&fixes, "[]");

        let restore = |mode| core.restore_backup_without_safety_copy(&id, &backup.id, mode);
        let events = drop_at_first_progress(&core, restore(RestoreMode::Full)).await;
        assert_eq!(closes(&events), [(true, None)]);
        assert_eq!(fs::read_to_string(&file).unwrap(), "one");
        assert!(!fixes.exists());

        let mut rx = core.subscribe();
        restore(RestoreMode::Full).await.unwrap();
        assert_eq!(closes(&vaciar(&mut rx)), [(true, None)]);
        // The backup has no worlds.
        let error = restore(RestoreMode::WorldsOnly).await.unwrap_err();
        assert_eq!(closes(&vaciar(&mut rx)), [(false, Some(error.to_string()))]);
    }

    fn entrada(id: &str, created_at: i64, automatic: bool, pinned: bool) -> BackupEntry {
        BackupEntry {
            id: id.into(),
            created_at,
            size_bytes: 0,
            pinned,
            label: None,
            automatic,
        }
    }

    fn ids(entries: &[BackupEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.id.as_str()).collect()
    }

    #[tokio::test]
    async fn retencion_con_empates_borra_el_de_id_menor() {
        let tmp = tempfile::tempdir().unwrap();
        let mut entries = vec![
            entrada("backup-1700000003", 50, true, false),
            entrada("backup-1700000001", 50, true, false),
            entrada("backup-1700000002", 50, true, false),
        ];
        for e in &entries {
            fs::write(tmp.path().join(format!("{}.zip", e.id)), "").unwrap();
        }
        apply_retention(tmp.path(), &mut entries, 1, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-1700000003"]);
        assert_eq!(nombres(tmp.path(), "backup-"), ["backup-1700000003.zip"]);
    }

    #[tokio::test]
    async fn retencion_con_zips_ya_borrados_limpia_el_indice() {
        let tmp = tempfile::tempdir().unwrap();
        let mut entries = vec![
            entrada("backup-1", 10, true, false),
            entrada("backup-2", 20, true, false),
            entrada("backup-3", 30, true, false),
        ];
        // Only the newest one is left on disk: the other two give NotFound when deleted.
        fs::write(tmp.path().join("backup-3.zip"), "").unwrap();
        apply_retention(tmp.path(), &mut entries, 1, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-3"]);
        assert!(tmp.path().join("backup-3.zip").exists());
    }

    /// A zip it cannot delete stays in the index, so the next copy tries again. Before, it
    /// left the index but not the disk, and the listing showed it as a manual copy that
    /// retention never touches.
    #[tokio::test]
    async fn retencion_que_no_puede_borrar_un_zip_lo_deja_en_el_indice() {
        let tmp = tempfile::tempdir().unwrap();
        let mut entries = vec![
            entrada("backup-1", 10, true, false),
            entrada("backup-2", 20, true, false),
            entrada("backup-3", 30, true, false),
        ];
        // `backup-1.zip` is a folder: deleting it as a file fails on every system.
        fs::create_dir(tmp.path().join("backup-1.zip")).unwrap();
        fs::write(tmp.path().join("backup-2.zip"), "").unwrap();
        fs::write(tmp.path().join("backup-3.zip"), "").unwrap();
        apply_retention(tmp.path(), &mut entries, 1, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-1", "backup-3"]);
        assert!(!tmp.path().join("backup-2.zip").exists());
    }

    #[tokio::test]
    async fn retencion_limite_cero_y_uno_respeta_manuales_y_fijados() {
        let tmp = tempfile::tempdir().unwrap();
        let base = vec![
            entrada("backup-1", 10, false, false),
            entrada("backup-2", 20, true, true),
            entrada("backup-3", 30, true, false),
            entrada("backup-4", 40, true, false),
        ];
        for e in &base {
            fs::write(tmp.path().join(format!("{}.zip", e.id)), "").unwrap();
        }
        let mut entries = base.clone();
        apply_retention(tmp.path(), &mut entries, 1, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-1", "backup-2", "backup-4"]);
        assert!(!tmp.path().join("backup-3.zip").exists());
        apply_retention(tmp.path(), &mut entries, 0, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-1", "backup-2"]);
        assert_eq!(
            nombres(tmp.path(), "backup-"),
            ["backup-1.zip", "backup-2.zip"]
        );
        // With plenty of room nothing is touched.
        let mut entries = base.clone();
        apply_retention(tmp.path(), &mut entries, 5, &[], i64::MAX).await;
        assert_eq!(entries, base);
    }
}

#[cfg(test)]
mod props {
    use std::io::Write;

    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, tricky_path};

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            out.push(e.path());
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), out);
            }
        }
    }

    /// Writes a backup with those entries (`true`: folder) and extracts it into `<tmp>/dest`.
    /// Returns the result, the temporary folder and the zip.
    fn extract(
        entries: &[(&str, bool)],
        strip: &str,
    ) -> (Result<Extracted>, tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("backup.zip");
        {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for (name, dir) in entries {
                if *dir {
                    let _ = zip.add_directory(*name, opts);
                } else if zip.start_file(*name, opts).is_ok() {
                    zip.write_all(b"x").unwrap();
                }
            }
            zip.finish().unwrap();
        }
        let dest = tmp.path().join("dest");
        fs::create_dir(&dest).unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
        let mut ticker = Ticker {
            events: EventBus::new(),
            task_id: 0,
            owner: None,
            stage: "restore",
            total: 0,
            done: 0,
        };
        let r = extract_filtered(&mut zip, &archive, &dest, strip, |_| true, &mut ticker);
        (r, tmp, archive)
    }

    /// On Windows, zip 9.0 gives `C:prueba` as the "safe" name for `a/C:/prueba`, and
    /// `dest.join` left it on the C: drive.
    #[cfg(windows)]
    #[test]
    fn restaurar_no_sigue_una_unidad_de_windows() {
        let outside = Path::new("C:shard-zip-slip-backup");
        let _ = fs::remove_file(outside);
        let (r, _tmp, _) = extract(&[("a/C:/shard-zip-slip-backup", false)], "");
        let escaped = outside.exists();
        let _ = fs::remove_file(outside);
        assert!(!escaped);
        assert!(r.is_err());
    }

    proptest! {
        #![proptest_config(config(64))]

        /// Zip-slip: restoring a backup with any entry name does not write anything outside the
        /// destination (or fails entirely).
        #[test]
        fn restaurar_no_sale_del_destino(
            names in prop::collection::btree_set(
                prop_oneof![
                    3 => tricky_path().prop_map(|p| format!("game/{p}")),
                    1 => tricky_path(),
                ],
                1..8,
            ),
            dirs in prop::collection::vec(any::<bool>(), 8),
            strip in prop_oneof![Just("game/".to_owned()), Just(String::new())],
        ) {
            let entries: Vec<(&str, bool)> =
                names.iter().map(String::as_str).zip(dirs.iter().copied()).collect();
            let (_, tmp, archive) = extract(&entries, &strip);
            let dest = tmp.path().join("dest");
            let mut all = Vec::new();
            walk(tmp.path(), &mut all);
            for p in all {
                prop_assert!(p == archive || p.starts_with(&dest), "fuera: {}", p.display());
            }
        }
    }
}

#[cfg(test)]
mod propiedades;
