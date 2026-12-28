//! Bisection: disables half of the mods, launches the game up to the menu with a time
//! limit and repeats until the culprit (or the pair that clashes) is isolated.
//!
//! Before touching anything a snapshot is saved in `instances/<id>/.doctor-bisect/`
//! (which mods were active, `options*.txt` and `config/`). When it finishes,
//! whatever happens, it is restored; if the process dies halfway, the next call to
//! `diagnose`, `launch` or to the bisection restores it first. While the process
//! that saved it is alive (its pid is in `state.json`), nobody else touches it:
//! playing or another bisection give an error. If the snapshot is older than
//! [`STALE_AFTER`], only the mods are re-enabled: the settings and `config/` may be
//! the user's later changes. Unless a restore was cut halfway: then the only whole `config/`
//! is the one of the snapshot.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::metadata::{JarMeta, ModMeta};
use super::resolve::read_mods_dir;
use super::{Category, Diagnosis, FixAction, Severity, list_mods};
use crate::content::disabled_path;
use crate::events::Event;
use crate::fsutil::{blocking, read_json, write_atomic, write_json};
use crate::launch::LaunchOptions;
use crate::launcher::Core;
use crate::{Error, Result};

pub(crate) const SNAPSHOT_DIR: &str = ".doctor-bisect";
const SNAPSHOT_FILES: [&str; 3] = ["options.txt", "optionsof.txt", "optionsshaders.txt"];
/// Log lines that only appear when the game is already at the menu (lowercase).
const MENU_MARKERS: [&str; 2] = ["sound engine started", "openal initialized"];
/// Lines of a mod loading error from Forge or NeoForge (lowercase): their error
/// screen appears after the sound engine.
const LOAD_ERROR_MARKERS: [&str; 2] = ["loadingerrorscreen", "failed to complete lifecycle event"];
/// After reaching the menu, this is waited in case it closes right away.
const GRACE: Duration = Duration::from_secs(8);
/// A snapshot older than this does not overwrite `config/` or `options*.txt`.
pub const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// What `restore_pending_bisect` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingBisect {
    /// There was no half-done bisection.
    None,
    /// Mods, settings and `config/` return to how they were.
    Restored,
    /// Old snapshot: only the mods were re-enabled.
    ModsOnly,
}

/// Warns in the log about what was restored from a half-done bisection.
pub(crate) fn warn_restored(instance_id: &str, r: PendingBisect) {
    match r {
        PendingBisect::None => {}
        PendingBisect::Restored => {
            tracing::warn!(instance = instance_id, "half-finished bisection restored");
        }
        PendingBisect::ModsOnly => tracing::warn!(
            instance = instance_id,
            "half-finished bisection from over an hour ago: the mods were re-enabled; \
             config/ and options*.txt are left as they are"
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum BisectOutcome {
    /// The mod (or the pair of mods) that makes startup fail.
    Culprits { files: Vec<String> },
    /// With all the mods the game reaches the menu: the failure is not reproduced.
    NotReproduced,
    /// With no mods it also fails: it is not a mods problem (Java, driver, environment).
    FailsWithoutMods,
    /// It could not be narrowed further (dependencies that force testing everything together).
    Inconclusive { suspects: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BisectStep {
    /// Mods active in this test.
    pub enabled: usize,
    pub disabled: Vec<String>,
    /// It reached the menu.
    pub started: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BisectReport {
    pub outcome: BisectOutcome,
    pub steps: Vec<BisectStep>,
    /// Diagnosis ready for the doctor's report.
    pub diagnosis: Option<Diagnosis>,
}

/// Mods that a mod needs active (by file), according to its metadata.
pub fn dependency_map(jars: &[JarMeta]) -> BTreeMap<String, Vec<String>> {
    let mods: Vec<&ModMeta> = jars
        .iter()
        .filter_map(|j| match j {
            JarMeta::Mods { mods, .. } => Some(mods),
            JarMeta::Corrupt { .. } => None,
        })
        .flatten()
        .filter(|m| m.enabled)
        .collect();
    let provider = |id: &str| -> Option<String> {
        mods.iter()
            .find(|m| m.id == id || m.provides.iter().any(|(p, _)| p == id))
            .map(|m| m.file.clone())
    };
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in &mods {
        for d in &m.depends {
            if let Some(f) = provider(&d.id)
                && f != m.file
            {
                let v = out.entry(m.file.clone()).or_default();
                if !v.contains(&f) {
                    v.push(f);
                }
            }
        }
    }
    out
}

struct Search<'a, P> {
    deps: &'a BTreeMap<String, Vec<String>>,
    all: &'a [String],
    probe: P,
    steps: Vec<BisectStep>,
}

impl<P: AsyncFnMut(&BTreeSet<String>) -> Result<bool>> Search<'_, P> {
    /// The set plus its (transitive) dependencies.
    fn closure(&self, set: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = set.clone();
        let mut queue: Vec<String> = set.iter().cloned().collect();
        while let Some(f) = queue.pop() {
            for d in self.deps.get(&f).into_iter().flatten() {
                if out.insert(d.clone()) {
                    queue.push(d.clone());
                }
            }
        }
        out
    }

    /// Launches with those mods active (plus their dependencies). `true` = reached the menu.
    async fn test(&mut self, enabled: &BTreeSet<String>) -> Result<(bool, BTreeSet<String>)> {
        let set = self.closure(enabled);
        let started = (self.probe)(&set).await?;
        self.steps.push(BisectStep {
            enabled: set.len(),
            disabled: self
                .all
                .iter()
                .filter(|f| !set.contains(*f))
                .cloned()
                .collect(),
            started,
        });
        Ok((started, set))
    }

    /// A culprit within `suspects` with `fixed` always active. If the failure needs mods
    /// from both halves, it looks for one in each.
    async fn find(
        &mut self,
        mut suspects: Vec<String>,
        fixed: BTreeSet<String>,
    ) -> Result<std::result::Result<Vec<String>, Vec<String>>> {
        while suspects.len() > 1 {
            let (a, b) = suspects.split_at(suspects.len() / 2);
            let (a, b) = (a.to_vec(), b.to_vec());
            let mut shrunk = false;
            let mut both_ok = true;
            // Halves that failed without being able to narrow down (they drag in dependencies
            // from the other).
            let mut failed: Vec<&Vec<String>> = Vec::new();
            let mut started_any = false;
            for half in [&a, &b] {
                let mut set = fixed.clone();
                set.extend(half.iter().cloned());
                let (started, tested) = self.test(&set).await?;
                if started {
                    started_any = true;
                    continue;
                }
                both_ok = false;
                failed.push(half);
                let next: Vec<String> = suspects
                    .iter()
                    .filter(|s| tested.contains(*s))
                    .cloned()
                    .collect();
                if next.len() < suspects.len() {
                    suspects = next;
                    shrunk = true;
                    break;
                }
            }
            if shrunk {
                continue;
            }
            if !both_ok {
                // One half fails (with its dependencies) and the other starts alone:
                // the culprit is in the one that fails, even if it drags in libraries.
                if let ([half], true) = (failed.as_slice(), started_any) {
                    suspects = (*half).clone();
                    continue;
                }
                // The dependencies drag in all of them: it cannot be split further.
                return Ok(Err(suspects));
            }
            // Each half starts alone: the failure is between the two.
            let mut with_b = fixed.clone();
            with_b.extend(b.iter().cloned());
            let first = match Box::pin(self.find(a, with_b)).await? {
                Ok(v) => v,
                Err(s) => return Ok(Err(s)),
            };
            let mut with_first = fixed.clone();
            with_first.extend(first.iter().cloned());
            let second = match Box::pin(self.find(b, with_first)).await? {
                Ok(v) => v,
                Err(s) => return Ok(Err(s)),
            };
            return Ok(Ok(first.into_iter().chain(second).collect()));
        }
        Ok(Ok(suspects))
    }
}

/// Pure algorithm: `probe` receives the active mods and says whether the game
/// reached the menu.
pub async fn bisect(
    mods: &[String],
    deps: &BTreeMap<String, Vec<String>>,
    probe: impl AsyncFnMut(&BTreeSet<String>) -> Result<bool>,
) -> Result<(BisectOutcome, Vec<BisectStep>)> {
    let mut s = Search {
        deps,
        all: mods,
        probe,
        steps: Vec::new(),
    };
    let all: BTreeSet<String> = mods.iter().cloned().collect();
    if s.test(&all).await?.0 {
        return Ok((BisectOutcome::NotReproduced, s.steps));
    }
    if !s.test(&BTreeSet::new()).await?.0 {
        return Ok((BisectOutcome::FailsWithoutMods, s.steps));
    }
    let outcome = match s.find(mods.to_vec(), BTreeSet::new()).await? {
        Ok(files) => BisectOutcome::Culprits { files },
        Err(suspects) => BisectOutcome::Inconclusive { suspects },
    };
    Ok((outcome, s.steps))
}

// --- snapshot and real execution ----------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    /// Mods active at the start (name without `.disabled`).
    enabled: Vec<String>,
    created_at: i64,
    /// Process that does the bisection: while it lives, nobody else restores it.
    #[serde(default)]
    pid: Option<u32>,
    /// What did not exist at the start (`options*.txt`, `config`): what the game creates
    /// during the tests is deleted on restore.
    #[serde(default)]
    absent: Vec<String>,
    /// A restore has begun to change `config/`: until it ends, the one in the instance is not
    /// whole nor the user's, however old the snapshot is.
    #[serde(default)]
    restoring: bool,
}

/// Marks an instance as "in bisection" in this process while it lives.
struct Activa {
    core: Core,
    instance_id: String,
}

impl Activa {
    fn marcar(core: &Core, instance_id: &str) -> Result<Self> {
        let nueva = core
            .inner
            .bisecting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(instance_id.to_owned());
        if !nueva {
            return Err(Error::InvalidInput(
                "a bisection is already running on this instance; wait for it to finish or cancel it"
                    .into(),
            ));
        }
        Ok(Self {
            core: core.clone(),
            instance_id: instance_id.to_owned(),
        })
    }
}

impl Drop for Activa {
    fn drop(&mut self) {
        self.core
            .inner
            .bisecting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.instance_id);
    }
}

/// `true` if the process that saved the snapshot is still alive (and is not another
/// one that inherited its pid: it must have started before the snapshot).
fn owner_alive(snap: &Snapshot) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let Some(pid) = snap.pid else { return false };
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(pid)
        .is_some_and(|p| p.start_time() as i64 <= snap.created_at)
}

/// Copies `from` over `to` without leaving `to` half-written: it writes to a
/// temporary file and renames it (like the rest of the settings the game reads on
/// startup).
async fn copy_atomic(from: &Path, to: &Path) -> Result<()> {
    let bytes = tokio::fs::read(from)
        .await
        .map_err(|e| Error::io(from, e))?;
    write_atomic(to, &bytes).await
}

async fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    blocking(move || copy_dir_sync(&from, &to)).await
}

fn copy_dir_sync(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from, e))? {
        let entry = entry.map_err(|e| Error::io(from, e))?;
        let dest = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        if kind.is_dir() {
            copy_dir_sync(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest).map_err(|e| Error::io(&dest, e))?;
        } else if kind.is_symlink() {
            copy_symlink(&entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// Copies the link as is (not what it points to).
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    let target = std::fs::read_link(from).map_err(|e| Error::io(from, e))?;
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, to);
    #[cfg(windows)]
    let made = if from.is_dir() {
        std::os::windows::fs::symlink_dir(&target, to)
    } else {
        std::os::windows::fs::symlink_file(&target, to)
    };
    made.map_err(|e| Error::io(to, e))
}

async fn remove_dir_if_exists(dir: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(dir).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(dir, e)),
    }
}

/// Deletes the snapshot, beginning with its state: if it is cut halfway, what is left of its
/// `config/` is not taken for a whole one.
async fn remove_snapshot(dir: &Path) -> Result<()> {
    let state = dir.join("state.json");
    match tokio::fs::remove_file(&state).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io(&state, e)),
        _ => {}
    }
    remove_dir_if_exists(dir).await
}

/// Enables exactly the mods in `enabled` among those in `universe` (renames).
async fn set_enabled(
    mods_dir: &Path,
    universe: &[String],
    enabled: &BTreeSet<String>,
) -> Result<()> {
    for f in universe {
        let on = mods_dir.join(f);
        let off = disabled_path(&on);
        let (from, to) = if enabled.contains(f) {
            (&off, &on)
        } else {
            (&on, &off)
        };
        if tokio::fs::try_exists(from).await.unwrap_or(false)
            && !tokio::fs::try_exists(to).await.unwrap_or(false)
        {
            tokio::fs::rename(from, to)
                .await
                .map_err(|e| Error::io(from, e))?;
        }
    }
    Ok(())
}

impl Core {
    fn bisect_dir(&self, instance_id: &str) -> Result<PathBuf> {
        Ok(self.instance_dir(instance_id)?.join(SNAPSHOT_DIR))
    }

    /// `true` if the bisection that saved `snap` is still running. If this same process saved
    /// it, it is only in progress while its bisection lives: if it could not be restored (a
    /// locked jar, for example), the app, which is still alive, cannot be left unable to launch.
    fn bisect_owner_alive(&self, id: &str, snap: &Snapshot) -> bool {
        if snap.pid == Some(std::process::id()) {
            self.inner
                .bisecting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(id)
        } else {
            owner_alive(snap)
        }
    }

    /// `true` if a bisection is testing the instance now, in this process or in another: its
    /// running game is a test, not the user's.
    pub async fn bisect_running(&self, instance_id: &str) -> Result<bool> {
        let state = self.bisect_dir(instance_id)?.join("state.json");
        Ok(read_json::<Snapshot>(&state)
            .await?
            .is_some_and(|snap| self.bisect_owner_alive(instance_id, &snap)))
    }

    /// If a bisection was left half-done, leaves the instance as it was (only the mods if
    /// the snapshot is older than [`STALE_AFTER`]). If the bisection is still running
    /// (its process lives), it touches nothing and returns an error.
    pub async fn restore_pending_bisect(&self, instance_id: &str) -> Result<PendingBisect> {
        let dir = self.bisect_dir(instance_id)?;
        let Some(snap) = read_json::<Snapshot>(&dir.join("state.json")).await? else {
            return Ok(PendingBisect::None);
        };
        if self.bisect_owner_alive(instance_id, &snap) {
            return Err(Error::InvalidInput(format!(
                "a bisection is already running on this instance (process {}); wait for it to finish or cancel it",
                snap.pid.unwrap_or_default()
            )));
        }
        let age = crate::fsutil::now_secs().saturating_sub(snap.created_at);
        if age > STALE_AFTER.as_secs() as i64 && !snap.restoring {
            let mods_dir = self.instance_game_dir(instance_id)?.join("mods");
            let enabled: BTreeSet<String> = snap.enabled.iter().cloned().collect();
            set_enabled(&mods_dir, &snap.enabled, &enabled).await?;
            remove_snapshot(&dir).await?;
            return Ok(PendingBisect::ModsOnly);
        }
        self.restore_bisect_snapshot(instance_id, snap).await?;
        Ok(PendingBisect::Restored)
    }

    /// Restores the snapshot without looking at the lock (used by whoever saved it).
    async fn restore_own_bisect(&self, instance_id: &str) -> Result<bool> {
        let dir = self.bisect_dir(instance_id)?;
        match read_json::<Snapshot>(&dir.join("state.json")).await? {
            Some(snap) => self.restore_bisect_snapshot(instance_id, snap).await,
            None => Ok(false),
        }
    }

    async fn restore_bisect_snapshot(&self, instance_id: &str, mut snap: Snapshot) -> Result<bool> {
        let dir = self.bisect_dir(instance_id)?;
        let game_dir = self.instance_game_dir(instance_id)?;
        let enabled: BTreeSet<String> = snap.enabled.iter().cloned().collect();
        set_enabled(&game_dir.join("mods"), &snap.enabled, &enabled).await?;
        for f in SNAPSHOT_FILES {
            let saved = dir.join(f);
            if tokio::fs::try_exists(&saved).await.unwrap_or(false) {
                copy_atomic(&saved, &game_dir.join(f)).await?;
            }
        }
        let saved_config = dir.join("config");
        if tokio::fs::try_exists(&saved_config).await.unwrap_or(false) {
            snap.restoring = true;
            write_json(&dir.join("state.json"), &snap).await?;
            remove_dir_if_exists(&game_dir.join("config")).await?;
            copy_dir(&saved_config, &game_dir.join("config")).await?;
        }
        for f in &snap.absent {
            // Only the names that are saved: no paths of the state on disk.
            if f == "config" {
                remove_dir_if_exists(&game_dir.join("config")).await?;
            } else if SNAPSHOT_FILES.contains(&f.as_str()) {
                match tokio::fs::remove_file(game_dir.join(f)).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(Error::io(game_dir.join(f), e)),
                }
            }
        }
        remove_snapshot(&dir).await?;
        Ok(true)
    }

    async fn take_bisect_snapshot(&self, instance_id: &str, enabled: &[String]) -> Result<()> {
        let dir = self.bisect_dir(instance_id)?;
        let game_dir = self.instance_game_dir(instance_id)?;
        remove_dir_if_exists(&dir).await?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?;
        let mut absent = Vec::new();
        for f in SNAPSHOT_FILES {
            let src = game_dir.join(f);
            if tokio::fs::try_exists(&src).await.unwrap_or(false) {
                tokio::fs::copy(&src, dir.join(f))
                    .await
                    .map_err(|e| Error::io(&src, e))?;
            } else {
                absent.push(f.to_owned());
            }
        }
        let config = game_dir.join("config");
        if tokio::fs::try_exists(&config).await.unwrap_or(false) {
            copy_dir(&config, &dir.join("config")).await?;
        } else {
            absent.push("config".to_owned());
        }
        // The state is written last: if it exists, the snapshot is complete.
        write_json(
            &dir.join("state.json"),
            &Snapshot {
                enabled: enabled.to_vec(),
                created_at: crate::fsutil::now_secs(),
                pid: Some(std::process::id()),
                absent,
                restoring: false,
            },
        )
        .await
    }

    /// Bisection with a given probe (the tests use a fake one). The probe is called with
    /// the mods already enabled or disabled on disk.
    pub async fn bisect_with(
        &self,
        instance_id: &str,
        mut probe: impl AsyncFnMut(&BTreeSet<String>) -> Result<bool>,
    ) -> Result<BisectReport> {
        let inst = self.find_instance(instance_id).await?;
        self.restore_pending_bisect(&inst.id).await?;
        let game_dir = self.instance_game_dir(&inst.id)?;
        let mods_dir = game_dir.join("mods");
        let enabled: Vec<String> = list_mods(&mods_dir)
            .await?
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.file_name)
            .collect();
        if enabled.is_empty() {
            return Err(Error::InvalidInput(
                "the instance has no enabled mods to test".into(),
            ));
        }
        // If `x.jar.disabled` already exists, `x.jar` could not be disabled.
        let clashes: Vec<&String> = enabled
            .iter()
            .filter(|f| mods_dir.join(format!("{f}.disabled")).exists())
            .collect();
        if !clashes.is_empty() {
            return Err(Error::InvalidInput(format!(
                "these mods also have a .disabled copy and could not be disabled; delete one of the two: {}",
                clashes
                    .iter()
                    .map(|f| f.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let deps = dependency_map(&read_mods_dir(&mods_dir).await?);
        let _activa = Activa::marcar(self, &inst.id)?;
        self.take_bisect_snapshot(&inst.id, &enabled).await?;

        let snap_dir = self.bisect_dir(&inst.id)?;
        let result = bisect(&enabled, &deps, async |set: &BTreeSet<String>| {
            // Each test starts from the same settings (the game rewrites options.txt).
            for f in SNAPSHOT_FILES {
                let saved = snap_dir.join(f);
                if tokio::fs::try_exists(&saved).await.unwrap_or(false) {
                    copy_atomic(&saved, &game_dir.join(f)).await?;
                }
            }
            set_enabled(&mods_dir, &enabled, set).await?;
            probe(set).await
        })
        .await;
        // Whatever happens, the instance returns to how it was.
        let restored = self.restore_own_bisect(&inst.id).await;
        let (outcome, steps) = result?;
        restored?;
        let diagnosis = outcome_diagnosis(&outcome);
        Ok(BisectReport {
            outcome,
            steps,
            diagnosis,
        })
    }

    /// Real bisection: each test launches the game and waits for it to reach the menu
    /// (or close) with `timeout` at most.
    pub async fn bisect_mods(&self, instance_id: &str, timeout: Duration) -> Result<BisectReport> {
        let inst = self.find_instance(instance_id).await?;
        let id = inst.id.clone();
        self.bisect_with(&id, async |_set: &BTreeSet<String>| {
            self.probe_launch(&id, timeout).await
        })
        .await
    }

    /// Cuts off a bisection in progress: closes the test game and leaves the instance as
    /// it was.
    pub async fn abort_bisect(&self, instance_id: &str) -> Result<bool> {
        for game in self.running_games().await {
            if game.instance_id == instance_id {
                self.stop_game(game.game_id).await;
            }
        }
        // The game releases its files on exit.
        for _ in 0..40 {
            if !self.is_instance_running(instance_id).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        self.restore_own_bisect(instance_id).await
    }

    /// Launches, waits for the menu and closes the game. `true` if it reached the menu.
    async fn probe_launch(&self, instance_id: &str, timeout: Duration) -> Result<bool> {
        let mut events = self.subscribe();
        let info = self
            .launch_now(instance_id, LaunchOptions::default())
            .await?;
        let started = watch_probe(&mut events, info.game_id, timeout).await;
        self.stop_game(info.game_id).await;
        // Waits for it to exit completely before touching the files.
        let wait = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            match tokio::time::timeout_at(wait, events.recv()).await {
                Ok(Ok(Event::GameExited { game_id, .. })) if game_id == info.game_id => break,
                Ok(Ok(_)) | Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                _ => break,
            }
        }
        started
    }
}

/// Waits for game `game_id` to reach the menu (`true`) or close earlier (`false`),
/// with `timeout` at most.
async fn watch_probe(
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    game_id: u64,
    timeout: Duration,
) -> Result<bool> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut menu_at: Option<tokio::time::Instant> = None;
    let started = loop {
        let until = match menu_at {
            Some(t) => (t + GRACE).min(deadline),
            None => deadline,
        };
        match tokio::time::timeout_at(until, events.recv()).await {
            Err(_) if menu_at.is_some() => break true,
            // Being slow is not failing: a slow pack must not blame any mod.
            Err(_) => {
                return Err(Error::InvalidInput(format!(
                    "the game did not reach the menu in {} s; try a larger --timeout",
                    timeout.as_secs()
                )));
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) => break false,
            Ok(Ok(Event::GameLog {
                game_id: id, line, ..
            })) if id == game_id => {
                let l = line.to_lowercase();
                if LOAD_ERROR_MARKERS.iter().any(|m| l.contains(m)) {
                    break false;
                }
                if menu_at.is_none() && MENU_MARKERS.iter().any(|m| l.contains(m)) {
                    menu_at = Some(tokio::time::Instant::now());
                }
            }
            Ok(Ok(Event::GameExited { game_id: id, .. })) if id == game_id => {
                return Ok(false);
            }
            Ok(Ok(_)) => {}
        }
    };
    Ok(started)
}

fn outcome_diagnosis(outcome: &BisectOutcome) -> Option<Diagnosis> {
    match outcome {
        BisectOutcome::Culprits { files } => {
            let first = files.first()?;
            let (title, expl) = if files.len() == 1 {
                (
                    "The bisection found the mod that prevents startup",
                    format!(
                        "With {first} disabled the game reaches the menu; with it, it does not."
                    ),
                )
            } else {
                (
                    "The bisection found two mods that clash",
                    format!(
                        "Each starts on its own, but not together: {}.",
                        files.join(" and ")
                    ),
                )
            };
            Some(
                Diagnosis::new(
                    "bisect_culprit",
                    Category::ModConflict,
                    Severity::Critical,
                    95,
                    title,
                    expl,
                )
                .culprit(first.clone())
                .param("files", files.join(", "))
                .fix(FixAction::DisableMod {
                    file_name: first.clone(),
                }),
            )
        }
        BisectOutcome::FailsWithoutMods => Some(Diagnosis::new(
            "bisect_fails_without_mods",
            Category::System,
            Severity::Critical,
            90,
            "It also fails without mods",
            "The game does not reach the menu even with all mods disabled: the problem is Java, the graphics driver or the environment, not a mod.",
        )),
        BisectOutcome::Inconclusive { suspects } => Some(
            Diagnosis::new(
                "bisect_inconclusive",
                Category::ModConflict,
                Severity::Warning,
                50,
                "The bisection could not narrow it down further",
                format!(
                    "The failure is among these mods, which depend on each other: {}.",
                    suspects.join(", ")
                ),
            )
            .param("files", suspects.join(", ")),
        ),
        BisectOutcome::NotReproduced => None,
    }
}

#[cfg(test)]
mod ida_y_vuelta;
#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
