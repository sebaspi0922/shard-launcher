//! «Actualizar a la nueva versión» (Upgrade): moves an instance to a newer Minecraft with its mods,
//! those of its modpack and those that the person added. First a plan that changes nothing
//! ([`Content::plan_upgrade`]) and then that plan, whole or not at all ([`Content::apply_upgrade`]).

mod origin;
mod plan;
pub(crate) mod record;
mod store;
pub(crate) mod swap;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::manage::follow_pack_choice;
use super::types::{ContentKind, Source, loader_names};
use super::{Content, INDEX_LOCK, is_compatible, load_index};
use crate::backup::BackupEntry;
use crate::doctor::SHADER_SETTINGS;
use crate::events::TaskGuard;
use crate::file_lock::{Turn, take_turn};
use crate::fsutil::{blocking, copy_whole, sync_tree, write_json_std};
use crate::install::next_task_id;
use crate::instance::{GameVersion, Instance, LoaderKind};
use crate::launcher::Core;
use crate::notice::Warnings;
use crate::{Error, Result};
use plan::{PutFrom, Work};
use record::{RECORD_FILE, UpgradeRecord};
use swap::Swap;

/// On a disk without locks, the time without changes after which an upgrade was cut for sure.
const CUT_AGE: Duration = Duration::from_secs(3600);

/// What an upgrade would do. It is applied as it is: if the instance changes, there has to be another
/// plan.
#[derive(Debug, Clone, Serialize)]
pub struct UpgradePlan {
    /// The same for the same changes: to apply the plan that was shown from another process.
    pub id: String,
    pub instance_id: String,
    pub from: GameVersion,
    pub to: GameVersion,
    /// `None`: it is not known to come from a modpack, and everything in it is the person's.
    pub pack: Option<PackUpgrade>,
    /// The mods, resource packs and shaders: first those of the pack and, in each group, first those
    /// without a version.
    pub items: Vec<UpgradeItem>,
    pub settings: SettingsUpgrade,
    #[serde(flatten)]
    pub warnings: Warnings,
    #[serde(skip)]
    work: Arc<Work>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackUpgrade {
    pub name: String,
    /// `None`: neither Modrinth nor CurseForge has the file that was installed.
    pub source: Option<Source>,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
    pub state: PackState,
    /// The instance did not say its pack: it was recognized by its files.
    pub detected: bool,
    /// If it has no version for that Minecraft, the newest one that it does have.
    pub newest_mc: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackState {
    /// It has a version for the new Minecraft.
    Ready,
    /// The installed version is the one for that Minecraft.
    Current,
    /// It has no version yet: its mods go one by one.
    NotYet,
    /// Nobody knows its page. Like `NotYet`.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UpgradeItem {
    pub kind: ContentKind,
    /// Its name now, without `.disabled`; for a new one, the one it will have.
    pub file: String,
    pub name: String,
    pub from_pack: bool,
    pub action: UpgradeAction,
    /// Whether the game loads it afterwards.
    pub enabled: bool,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
    pub new_file: Option<String>,
    pub reason: Option<UpgradeReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeAction {
    /// It has no version, or it would not let the game open: it stays, turned off.
    TurnOff,
    Update,
    Add,
    Remove,
    Keep,
}

/// Why a mod is turned off, added or removed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpgradeReason {
    NoVersion,
    /// There is one, less stable than the installed one.
    OnlyBeta,
    /// No site knows the file, and it asks for that Minecraft.
    OtherMinecraft {
        asks: String,
    },
    /// No site knows the file, and it does not say which Minecraft it is for.
    UndeclaredMinecraft,
    OtherLoader,
    LoaderTooOld,
    /// It does not open without another one that is turned off or not found.
    Needs {
        name: String,
    },
    /// It does not work with another one.
    Clash {
        name: String,
    },
    /// The pack brings the same mod.
    InPack {
        name: String,
    },
    /// The new version of the pack no longer has it.
    NotInPack,
    DependencyOf {
        name: String,
    },
}

/// The rest of the files of the pack, by what happens to them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SettingsUpgrade {
    pub updated: usize,
    pub added: usize,
    pub removed: usize,
    /// The person changed them and so did the pack: those of the person stay.
    pub kept: Vec<String>,
}

impl UpgradePlan {
    /// The mods that would be turned off.
    pub fn missing(&self) -> impl Iterator<Item = &UpgradeItem> {
        let off = |i: &&UpgradeItem| i.action == UpgradeAction::TurnOff;
        self.items.iter().filter(off)
    }

    /// Nothing to do: everything is already for that version.
    pub fn is_empty(&self) -> bool {
        self.from == self.to && self.work.puts.is_empty() && self.work.removes.is_empty()
    }
}

/// Of `Content::apply_upgrade`.
#[derive(Debug, Clone, Serialize)]
pub struct UpgradeReport {
    #[serde(flatten)]
    pub plan: UpgradePlan,
    /// To go back.
    pub backup: BackupEntry,
}

/// Only the Java loaders with mods. Vanilla has none, and Horizon and Bedrock have their own updates.
fn ensure_upgradable(inst: &Instance) -> Result<()> {
    if can_upgrade(inst.game.loader) {
        return Ok(());
    }
    Err(Error::InvalidInput(format!(
        "{} uses {}: only instances with Fabric, Quilt, Forge or NeoForge are upgraded with their mods",
        inst.id,
        inst.game.loader.as_str()
    )))
}

pub fn can_upgrade(loader: LoaderKind) -> bool {
    matches!(
        loader,
        LoaderKind::Fabric | LoaderKind::Quilt | LoaderKind::Forge | LoaderKind::NeoForge
    )
}

/// Tells the upgrade that nobody waits for it any more.
struct Waiting(Arc<AtomicBool>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
    }
}

impl Content {
    /// The Minecraft that the instance can be upgraded to, if there is something to upgrade: a newer
    /// Minecraft or, in the one it has, a newer version of its pack, one of a mod that an upgrade
    /// turned off, or mods that are still those of another Minecraft.
    pub async fn upgrade_available(&self, instance: &str) -> Result<Option<String>> {
        let inst = self.core.find_instance(instance).await?;
        if !can_upgrade(inst.game.loader) {
            return Ok(None);
        }
        let mc = self.upgrade_target(&inst, None).await?;
        if mc != inst.game.mc {
            return Ok(Some(mc));
        }
        let record = UpgradeRecord::load(&self.core.instance_dir(&inst.id)?).await;
        if let Some(pack) = &record.pack
            && let Some(origin) = self.pack_origin(pack).await?
            && let Some(version) = self.pack_version(&inst, &origin, &mc).await?
            && version.date_published > origin.installed.date_published
        {
            return Ok(Some(mc));
        }
        let mut mods = self.list_disk(&inst.id).await?;
        mods.retain(|c| c.kind == ContentKind::Mod);
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let hashes = self.core.sha1_de_contenido(&game_dir, &mods, false).await?;
        let known = self.modrinth.versions_by_hashes(&hashes).await?;
        let loaders: Vec<String> = loader_names(inst.game.loader, &mc)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut turned_off = Vec::new();
        for (mut c, sha1) in mods.into_iter().zip(&hashes) {
            let Some(version) = known.get(sha1) else {
                continue;
            };
            let fits = is_compatible(version, Some(&mc), &loaders);
            if c.enabled && !fits {
                return Ok(Some(mc));
            }
            let ours = (record.turned_off.iter()).any(|t| t.file == c.file && t.sha1 == *sha1);
            if ours && !c.enabled {
                if fits {
                    return Ok(Some(mc));
                }
                c.source = Source::Modrinth.as_str().into();
                turned_off.push(c);
            }
        }
        let updates = self.updates_for(&inst, turned_off).await?;
        Ok((!updates.is_empty()).then_some(mc))
    }

    /// Does what `plan` says, with a backup first. All the files are downloaded and checked before
    /// that, and then they change place at once: if something fails, or if this is dropped before
    /// they do, the instance stays exactly as it was. `turn_off_missing`: the person chose to go on
    /// without the mods that have no version.
    pub async fn apply_upgrade(
        &self,
        plan: &UpgradePlan,
        turn_off_missing: bool,
        backup_label: Option<String>,
    ) -> Result<UpgradeReport> {
        if plan.is_empty() {
            return Err(Error::InvalidInput(format!(
                "{} has nothing to upgrade",
                plan.instance_id
            )));
        }
        let missing: Vec<&str> = plan.missing().map(|i| i.name.as_str()).collect();
        if !missing.is_empty() && !turn_off_missing {
            return Err(Error::InvalidInput(format!(
                "no version for Minecraft {} yet: {}. Wait for them, or go on with them turned off",
                plan.to.mc,
                missing.join(", ")
            )));
        }
        let task_id = next_task_id();
        let task = TaskGuard::new(&self.core.inner.events, task_id);
        let dropped = Arc::new(AtomicBool::new(false));
        let waiting = Waiting(dropped.clone());
        let ready = self.get_ready(plan, task_id).await;
        let done = match ready {
            Ok(turn) => {
                let label = backup_label
                    .unwrap_or_else(|| format!("antes de actualizar a Minecraft {}", plan.to.mc));
                let (content, plan) = (self.clone(), plan.clone());
                // In its own task: once the files start to change place, they all do.
                tokio::spawn(async move {
                    let _turn = turn;
                    content.change(&plan, &label, &dropped).await
                })
                .await
                .unwrap_or_else(|e| Err(Error::InvalidInput(format!("upgrade task: {e}"))))
            }
            Err(e) => Err(e),
        };
        drop(waiting);
        task.finish(&done);
        done.map(|backup| UpgradeReport {
            plan: plan.clone(),
            backup,
        })
    }

    /// Everything that can fail before the backup. The turn is that of the upgrade of the instance.
    async fn get_ready(&self, plan: &UpgradePlan, task_id: u64) -> Result<Option<Turn>> {
        let id = &plan.instance_id;
        self.recover_upgrade(id).await?;
        let turn = self.upgrade_turn(id).await?;
        self.core.ensure_instance_stopped(id).await?;
        // A search of the Doctor has mods turned off meanwhile.
        self.core.restore_pending_bisect(id).await?;
        self.ensure_same(plan).await?;
        let files: Vec<_> = (plan.work.puts.iter())
            .filter_map(|p| match &p.from {
                PutFrom::Store(f) => Some((**f).clone()),
                PutFrom::Disk(_) => None,
            })
            .collect();
        self.fetch_upgrade(task_id, id, &files).await?;
        Ok(turn)
    }

    async fn ensure_same(&self, plan: &UpgradePlan) -> Result<()> {
        let id = &plan.instance_id;
        let now = self.local_state(id, &plan.work.watched).await?;
        if now == plan.work.state {
            Ok(())
        } else {
            Err(Error::UpgradeChanged(id.clone()))
        }
    }

    async fn change(
        &self,
        plan: &UpgradePlan,
        label: &str,
        dropped: &AtomicBool,
    ) -> Result<BackupEntry> {
        let id = &plan.instance_id;
        let dir = self.core.instance_dir(id)?;
        let result = async {
            self.stage(plan, &dir).await.map_err(|e| (e, None))?;
            if dropped.load(SeqCst) {
                return Err((cancelled(), None));
            }
            let backup = (self.backup_before(id, label).await).map_err(|e| (e, None))?;
            self.swap(plan, &dir, dropped)
                .await
                .map_err(|e| (e, Some(backup.clone())))?;
            Ok(backup)
        }
        .await;
        match result {
            Ok(backup) => Ok(backup),
            Err((e, backup)) => {
                // A swap that could not go back keeps its plan for the next start, and the backup.
                let cleaned = {
                    let dir = dir.clone();
                    blocking(move || swap::recover(&dir)).await
                };
                if let (Ok(()), Some(made)) = (cleaned, backup)
                    && let Err(e) = self.core.delete_backup(id, &made.id).await
                {
                    tracing::warn!(backup = %made.id, error = %e, "could not delete an unused backup");
                }
                Err(e)
            }
        }
    }

    /// Leaves all the new files in the staging folder, on the disk of the instance.
    async fn stage(&self, plan: &UpgradePlan, dir: &Path) -> Result<()> {
        let game_dir = self.core.instance_game_dir(&plan.instance_id)?;
        let (work, store) = (plan.work.clone(), self.upgrade_store());
        let (dir, id) = (dir.to_owned(), plan.instance_id.clone());
        let new_game = swap::new_path(&dir, "game");
        {
            let (game_dir, new_game) = (game_dir.clone(), new_game.clone());
            blocking(move || {
                std::fs::create_dir_all(&new_game).map_err(|e| Error::io(&new_game, e))?;
                for put in &work.puts {
                    let to = new_game.join(&put.path);
                    if let Some(parent) = to.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
                    }
                    let from = match &put.from {
                        PutFrom::Disk(path) => game_dir.join(path),
                        PutFrom::Store(f) => {
                            // Another Shard may have cleaned the cache: the plan is made again.
                            if f.urls.is_empty() && !store.has(&f.key()) {
                                return Err(Error::UpgradeChanged(id));
                            }
                            store.path(&f.key())
                        }
                    };
                    copy_whole(&from, &to).map_err(|e| Error::io(&to, e))?;
                }
                // The options of a shader are in a file with its name.
                for (kind, old, new) in &work.renamed {
                    let options = |name: &str| format!("shaderpacks/{name}.txt");
                    let from = game_dir.join(options(old));
                    if *kind == ContentKind::Shader
                        && from.is_file()
                        && !game_dir.join(options(new)).exists()
                    {
                        let to = new_game.join(options(new));
                        copy_whole(&from, &to).map_err(|e| Error::io(&to, e))?;
                    }
                }
                Ok(())
            })
            .await?;
        }
        // The settings choose the packs by name.
        for (kind, old, new) in &plan.work.renamed {
            for file in SHADER_SETTINGS.iter().chain(&["options.txt"]) {
                let (from, to) = (game_dir.join(file), new_game.join(file));
                let is_file = from.symlink_metadata().is_ok_and(|m| m.is_file());
                if is_file && !to.exists() {
                    if let Some(parent) = to.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
                    }
                    copy_whole(&from, &to).map_err(|e| Error::io(&to, e))?;
                }
            }
            follow_pack_choice(&new_game, *kind, old, new).await?;
        }
        blocking(move || sync_tree(&swap::staging(&dir))).await
    }

    /// Puts everything in its place, if the instance is still the one of the plan.
    async fn swap(&self, plan: &UpgradePlan, dir: &Path, dropped: &AtomicBool) -> Result<()> {
        let (id, work) = (&plan.instance_id, &plan.work);
        let drops_java = self.java_is_too_old(id, &plan.to.mc).await;
        // A game or a backup that begins now waits until the end.
        let (_, _copies) = self.core.copy_turn(id).await?;
        let _sessions = self.core.sessions_turn().await;
        self.core.ensure_instance_stopped(id).await?;
        self.ensure_same(plan).await?;
        let _index = INDEX_LOCK.lock().await;
        let _content = self.core.save_turn("content").await;
        let _here = self.core.inner.instances_lock.lock().await;
        let _instances = self.core.save_turn("instances").await;

        let mut index = load_index(&self.index_path(id)?).await?;
        for (kind, file) in &work.forget {
            index.remove(kind.as_str(), file);
        }
        for (kind, file, on) in &work.switched {
            let entry =
                (index.files.iter_mut()).find(|f| f.kind == kind.as_str() && f.file == *file);
            if let Some(entry) = entry {
                entry.enabled = *on;
            }
        }
        for entry in &work.entries {
            index.upsert(entry.clone());
        }
        let mut instance = self.core.get_instance(id).await?;
        instance.game = plan.to.clone();
        if drops_java {
            instance.java.path = None;
        }
        // The folder can be a link to that of another instance, with its own id.
        let saved: serde_json::Value = crate::fsutil::read_json(&dir.join("instance.json"))
            .await?
            .unwrap_or_default();
        if let Some(id) = saved["id"].as_str() {
            instance.id = id.to_owned();
        }
        write_json_std(&swap::new_path(dir, "content.json"), &index)?;
        write_json_std(&swap::new_path(dir, RECORD_FILE), &work.record)?;
        write_json_std(&swap::new_path(dir, "instance.json"), &instance)?;

        // What is in the staging folder that no `put` names: the settings that follow a pack.
        let mut paths: BTreeSet<String> = work.removes.iter().cloned().collect();
        let game_dir = self.core.instance_game_dir(id)?;
        for (kind, old, _) in &work.renamed {
            let options = format!("shaderpacks/{old}.txt");
            if *kind == ContentKind::Shader && game_dir.join(&options).is_file() {
                paths.insert(options);
            }
        }
        let new_game = swap::new_path(dir, "game");
        paths.extend(files_under(&new_game)?);
        let paths = paths.into_iter().map(|p| format!("game/{p}"));
        // `instance.json` last: until then the version is that of the files that go back.
        let records = ["content.json", RECORD_FILE, "instance.json"].map(str::to_owned);
        let swap = Swap::new(dir, paths.chain(records));

        if dropped.load(SeqCst) {
            return Err(cancelled());
        }
        // The updates under way stop here: they would change the files that are going in.
        {
            let mut restores = self.core.inner.restores.lock().unwrap();
            restores.count.entry(id.clone()).or_default().files += 1;
        }
        swap.run(dir)?;
        self.core.forget_applied_fixes(id).await;
        Ok(())
    }

    /// Whether the instance has a Java of Shard that is too old for Minecraft `mc`.
    async fn java_is_too_old(&self, id: &str, mc: &str) -> bool {
        let Ok(instance) = self.core.get_instance(id).await else {
            return false;
        };
        let Some(java) = &instance.java.path else {
            return false;
        };
        match (
            self.core.own_java_major(java).await,
            self.core.vanilla_version(mc).await,
        ) {
            (Some(have), Ok(version)) => have < version.java_major(),
            _ => false,
        }
    }

    /// The turn to upgrade the instance, in this process and in the others.
    async fn upgrade_turn(&self, id: &str) -> Result<Option<Turn>> {
        let root = self.core.paths().root();
        take_turn(root, &format!("upgrade-{id}"), Some(Duration::ZERO))
            .await
            .map_err(|_| Error::InvalidInput(format!("{id} is already being upgraded")))
    }

    /// Waits for an upgrade that was dropped.
    pub(crate) async fn upgrade_ends(&self, id: &str) {
        while self.upgrade_turn(id).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Whether `plan` was done, after dropping its [`Content::apply_upgrade`]: once the files start to
    /// change place, they all do. It waits until it stops.
    pub async fn upgrade_was_done(&self, plan: &UpgradePlan) -> Result<bool> {
        let id = &plan.instance_id;
        self.upgrade_ends(id).await;
        let game = self.core.get_instance(id).await?.game;
        let record = UpgradeRecord::load(&self.core.instance_dir(id)?).await;
        let new = game == plan.to && record == plan.work.record;
        Ok(new && self.ensure_same(plan).await.is_err())
    }

    /// Puts back what an upgrade whose Shard was killed left halfway.
    pub(crate) async fn recover_upgrade(&self, id: &str) -> Result<()> {
        let dir = self.core.instance_dir(id)?;
        let staging = swap::staging(&dir);
        if staging.symlink_metadata().is_err() {
            return Ok(());
        }
        let turn = self.upgrade_turn(id).await?;
        let age = std::fs::metadata(&staging).and_then(|m| m.modified());
        let is_new = age.is_ok_and(|t| {
            SystemTime::now()
                .duration_since(t)
                .is_ok_and(|a| a < CUT_AGE)
        });
        if turn.is_none() && is_new {
            return Err(Error::InvalidInput(format!(
                "{id} is already being upgraded"
            )));
        }
        self.core.ensure_instance_stopped(id).await?;
        blocking(move || swap::recover(&dir)).await
    }
}

fn cancelled() -> Error {
    Error::InvalidInput("the upgrade was cancelled: nothing changed".into())
}

/// The files in `dir`, with their path from it.
fn files_under(dir: &Path) -> Result<Vec<String>> {
    let (mut files, mut dirs) = (Vec::new(), vec![String::new()]);
    while let Some(prefix) = dirs.pop() {
        let at = dir.join(&prefix);
        for entry in std::fs::read_dir(&at).map_err(|e| Error::io(&at, e))? {
            let entry = entry.map_err(|e| Error::io(&at, e))?;
            let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.path().is_dir() {
                dirs.push(format!("{path}/"));
            } else {
                files.push(path);
            }
        }
    }
    Ok(files)
}

// Facade with flat names for the CLI, the MCP and the UI.
impl Core {
    pub async fn upgrade_available(&self, instance: &str) -> Result<Option<String>> {
        self.content().upgrade_available(instance).await
    }

    pub async fn plan_upgrade(&self, instance: &str, mc: Option<&str>) -> Result<UpgradePlan> {
        self.content().plan_upgrade(instance, mc).await
    }

    pub async fn upgrade_was_done(&self, plan: &UpgradePlan) -> Result<bool> {
        self.content().upgrade_was_done(plan).await
    }

    pub async fn apply_upgrade(
        &self,
        plan: &UpgradePlan,
        turn_off_missing: bool,
        backup_label: Option<String>,
    ) -> Result<UpgradeReport> {
        self.content()
            .apply_upgrade(plan, turn_off_missing, backup_label)
            .await
    }
}
