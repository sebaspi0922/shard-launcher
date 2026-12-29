//! What an upgrade would do with each file, without changing anything.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::origin::Origin;
use super::record::{
    PackFile, PackRecord, TurnedOff, UpgradeRecord, checked_sha1, mod_ids, sha1_of,
};
use super::store::Store;
use super::{
    PackState, PackUpgrade, SettingsUpgrade, UpgradeAction, UpgradeItem, UpgradePlan, UpgradeReason,
};
use crate::content::install::{UpdateAvailable, validate_filename};
use crate::content::manage::{DISABLED_SUFFIX, InstalledContent, disk_path};
use crate::content::modpack::{PackContents, classify_path};
use crate::content::types::{ContentKind, ContentVersion, Source, loader_names};
use crate::content::{Content, ContentFile, is_compatible, pick_best};
use crate::doctor::metadata::{JarMeta, Target, check, override_dependencies_from, reader_for};
use crate::doctor::version::Version;
use crate::doctor::{Diagnosis, Severity};
use crate::download::{DownloadTask, Mirrors, Verify, download_all_with};
use crate::events::{Event, ProgressUnit};
use crate::fsutil::blocking;
use crate::instance::{GameVersion, Instance, LoaderKind};
use crate::notice::Warnings;
use crate::{Error, Result};

/// Levels of dependencies that are followed, as when a mod is installed.
const MAX_DEPTH: u32 = 3;
/// Project ids asked for at once.
const NAMES_AT_ONCE: usize = 100;
/// Where a pack for Fabric changes what its mods ask for.
const LOADER_OVERRIDES: &str = "config/fabric_loader_dependencies.json";

/// What `Content::apply_upgrade` does. All the paths are inside `game/`, with `/`.
#[derive(Debug, Default)]
pub(super) struct Work {
    /// [`Content::local_state`] of the instance that the plan was made for.
    pub state: String,
    /// The settings that count for `state`.
    pub watched: Vec<String>,
    pub puts: Vec<Put>,
    pub removes: Vec<String>,
    pub forget: Vec<(ContentKind, String)>,
    pub entries: Vec<ContentFile>,
    /// What is turned on or off: (type, name, on).
    pub switched: Vec<(ContentKind, String, bool)>,
    /// Resource packs and shaders that change name: (type, old, new).
    pub renamed: Vec<(ContentKind, String, String)>,
    pub record: UpgradeRecord,
}

#[derive(Debug, Clone)]
pub(super) struct Put {
    pub path: String,
    pub from: PutFrom,
}

#[derive(Debug, Clone)]
pub(super) enum PutFrom {
    Store(Box<NewFile>),
    /// Another path of the instance: a mod that is turned on or off.
    Disk(String),
}

/// A file that the instance does not have yet.
#[derive(Debug, Clone)]
pub(super) struct NewFile {
    /// Its name in the folder of its type.
    pub file: String,
    pub sha1: Option<String>,
    /// None: it was inside the pack, and it is already in the store.
    pub urls: Vec<String>,
    pub size: Option<u64>,
    pub entry: Option<ContentFile>,
    pub version: Option<ContentVersion>,
}

impl NewFile {
    /// Its name in the store.
    pub fn key(&self) -> String {
        match (&self.sha1, self.urls.first()) {
            (Some(sha1), _) => sha1.clone(),
            // A CurseForge file without a hash.
            (None, Some(url)) => format!("url-{}", sha1_of(url.as_bytes()).unwrap_or_default()),
            (None, None) => String::new(),
        }
    }
}

struct Item {
    c: InstalledContent,
    /// Empty for a folder.
    sha1: String,
    /// What Modrinth says it is.
    known: Option<ContentVersion>,
    projects: Vec<(String, String)>,
    meta: Option<JarMeta>,
    /// Its place in the files of the pack.
    in_pack: Option<usize>,
    /// An upgrade turned it off, not the person.
    ours_off: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Fate {
    Stay,
    Replace,
    Add,
    Remove,
    /// It has no version: it is left, turned off.
    Off,
}

struct Row {
    kind: ContentKind,
    item: Option<usize>,
    new: Option<NewFile>,
    fate: Fate,
    enabled: bool,
    from_pack: bool,
    /// The author of the pack put it together with the rest: it is not judged.
    vouched: bool,
    reason: Option<UpgradeReason>,
    depth: u32,
    projects: Vec<(String, String)>,
    meta: Option<JarMeta>,
}

impl Row {
    /// What the game loads.
    fn active(&self) -> bool {
        self.enabled && !matches!(self.fate, Fate::Remove | Fate::Off)
    }
}

struct Planner<'a> {
    content: &'a Content,
    task_id: u64,
    inst: Instance,
    /// The same instance once upgraded.
    after: Instance,
    game_dir: PathBuf,
    store: Store,
    items: Vec<Item>,
    /// The mods, resource packs and shaders among the files of the pack.
    pack_files: Vec<PackFile>,
    rows: Vec<Row>,
    asked: HashSet<(String, String)>,
    names: HashMap<String, String>,
}

/// A version of the pack to move to.
struct Next {
    contents: PackContents,
    version: ContentVersion,
}

fn target(inst: &Instance) -> Target<'_> {
    Target {
        mc: &inst.game.mc,
        loader: inst.game.loader,
        loader_version: inst.game.loader_version.as_deref(),
    }
}

fn mods_of(meta: &JarMeta) -> &[crate::doctor::metadata::ModMeta] {
    match meta {
        JarMeta::Mods { mods, .. } => mods,
        JarMeta::Corrupt { .. } => &[],
    }
}

fn has_mod(meta: Option<&JarMeta>, id: &str) -> bool {
    meta.is_some_and(|m| mods_of(m).iter().any(|m| m.id == id))
}

/// Type, name and whether it is turned on of a file that Shard lists. Datapacks belong to a world.
fn listed(path: &str) -> Option<(ContentKind, String, bool)> {
    classify_path(path).filter(|(kind, ..)| *kind != ContentKind::Datapack)
}

fn shares(a: &[(String, String)], b: &[(String, String)]) -> bool {
    a.iter().any(|p| b.contains(p))
}

/// The newer of two versions of Fabric or Quilt: both open the mods made for an older one.
fn newer_loader(current: Option<&str>, asked: String) -> String {
    match current.map(|v| (v, Version::parse(v), Version::parse(&asked))) {
        Some((v, Some(have), Some(want))) if have > want => v.to_owned(),
        _ => asked,
    }
}

/// Path in `game/` of a content file.
fn content_rel(kind: ContentKind, file: &str, enabled: bool) -> String {
    let folder = kind.folder().unwrap_or_default();
    let off = if enabled { "" } else { DISABLED_SUFFIX };
    format!("{folder}/{file}{off}")
}

impl Content {
    /// What moving the instance to Minecraft `mc` would do (by default, the newest stable one that
    /// its loader has). It downloads the new mods to a cache to read what they ask for, and changes
    /// nothing in the instance.
    pub async fn plan_upgrade(&self, instance: &str, mc: Option<&str>) -> Result<UpgradePlan> {
        let task_id = crate::install::next_task_id();
        let task = crate::events::TaskGuard::new(&self.core.inner.events, task_id);
        let plan = self.make_plan(instance, mc, task_id).await;
        task.finish(&plan);
        plan
    }

    async fn make_plan(
        &self,
        instance: &str,
        mc: Option<&str>,
        task_id: u64,
    ) -> Result<UpgradePlan> {
        let inst = self.core.find_instance(instance).await?;
        super::ensure_upgradable(&inst)?;
        self.recover_upgrade(&inst.id).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        ensure_own_folders(&self.core.instance_dir(&inst.id)?, &game_dir)?;
        let store = self.upgrade_store();
        {
            let store = store.clone();
            blocking(move || {
                store.prune();
                Ok(())
            })
            .await?;
        }
        let target_mc = self.upgrade_target(&inst, mc).await?;
        let record = UpgradeRecord::load(&self.core.instance_dir(&inst.id)?).await;
        let items = self.installed_items(&inst, &game_dir, &record).await?;

        let mut detected = false;
        let (pack, origin) = match record.pack.clone() {
            Some(pack) => {
                let origin = self.pack_origin(&pack).await?;
                (Some(pack), origin)
            }
            None => {
                let hashes = items.iter().filter(|i| !i.sha1.is_empty());
                let hashes = hashes.map(|i| i.sha1.clone()).collect();
                let known = items.iter().filter_map(|i| {
                    let known = i.known.clone()?;
                    Some((i.sha1.clone(), known))
                });
                match self.detect_pack(&inst, &hashes, &known.collect()).await? {
                    Some((pack, origin)) => {
                        detected = true;
                        (Some(pack), Some(origin))
                    }
                    None => (None, None),
                }
            }
        };
        let (state, next) = match (&pack, &origin) {
            (Some(_), Some(origin)) => self.pack_state(&inst, origin, &target_mc).await?,
            (Some(_), None) => (PackState::Unknown, None),
            _ => (PackState::NotYet, None),
        };
        let mut after = inst.clone();
        after.game = self
            .upgraded_game(&inst, &target_mc, next.as_ref().map(|n| &n.contents.game))
            .await?;

        let mut planner = Planner {
            content: self,
            task_id,
            inst,
            after,
            game_dir,
            store,
            items,
            pack_files: (pack.iter().flat_map(|p| &p.files))
                .filter(|f| listed(&f.path).is_some())
                .cloned()
                .collect(),
            rows: Vec::new(),
            asked: HashSet::new(),
            names: HashMap::new(),
        };
        planner.match_pack();
        match &next {
            Some(next) => planner.pack_rows(next).await?,
            None => planner.loose_rows(state == PackState::Current).await?,
        }
        planner.fetch_mods().await?;
        planner.find_names().await;
        planner.settle(next.as_ref()).await?;
        let settings = planner.settings(pack.as_ref(), next.as_ref()).await?;
        planner.find_names().await;

        let pack_upgrade = match &pack {
            Some(pack) => Some(PackUpgrade {
                name: origin.as_ref().map_or(&pack.name, |o| &o.title).clone(),
                source: origin.as_ref().map(|o| o.source),
                from_version: origin.as_ref().map(|o| o.installed.version_number.clone()),
                to_version: next.as_ref().map(|n| n.version.version_number.clone()),
                state,
                detected,
                newest_mc: match (&origin, state) {
                    (Some(o), PackState::NotYet) => {
                        self.newest_of_pack(&planner.inst, o, &target_mc).await?
                    }
                    _ => None,
                },
            }),
            None => None,
        };
        let warnings = next.map_or_else(
            || (Warnings::default(), None),
            |n| {
                let record = PackRecord::from_contents(&n.contents);
                (n.contents.warnings, Some(record))
            },
        );
        planner
            .finish(record, pack, warnings.1, pack_upgrade, settings, warnings.0)
            .await
    }

    /// The Minecraft to go to. Going back to an older one is not an upgrade: its worlds would break.
    pub(super) async fn upgrade_target(
        &self,
        inst: &Instance,
        asked: Option<&str>,
    ) -> Result<String> {
        let manifest = self.core.version_manifest().await?;
        let place = |id: &str| manifest.versions.iter().position(|v| v.id == id);
        let current =
            place(&inst.game.mc).ok_or_else(|| Error::VersionNotFound(inst.game.mc.clone()))?;
        if let Some(mc) = asked {
            let to = place(mc).ok_or_else(|| Error::VersionNotFound(mc.to_owned()))?;
            if to > current {
                return Err(Error::InvalidInput(format!(
                    "Minecraft {mc} is older than {}: that is not an upgrade, and its worlds could break",
                    inst.game.mc
                )));
            }
            return Ok(mc.to_owned());
        }
        let newer = manifest.versions[..current].iter();
        for v in newer.filter(|v| v.kind == "release") {
            match self.core.loader_versions(inst.game.loader, &v.id).await {
                Ok(list) if !list.is_empty() => return Ok(v.id.clone()),
                // A Minecraft of a few hours ago: its loader comes later.
                Ok(_) | Err(Error::VersionNotFound(_) | Error::InvalidInput(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(inst.game.mc.clone())
    }

    async fn installed_items(
        &self,
        inst: &Instance,
        game_dir: &Path,
        record: &UpgradeRecord,
    ) -> Result<Vec<Item>> {
        let mut list = self.list_disk(&inst.id).await?;
        list.retain(|c| {
            let folder = c.kind.folder().map(|f| game_dir.join(f));
            c.kind != ContentKind::Datapack && folder.is_some_and(|f| !f.is_symlink())
        });
        let files: Vec<InstalledContent> = list.iter().filter(|c| !c.is_dir).cloned().collect();
        let hashes = self.core.sha1_de_contenido(game_dir, &files, false).await?;
        let known = self.modrinth.versions_by_hashes(&hashes).await?;
        let mut hashes = hashes.into_iter();
        let mut items = Vec::with_capacity(list.len());
        for c in list {
            let sha1 = if c.is_dir {
                String::new()
            } else {
                hashes.next().unwrap_or_default()
            };
            let known = known.get(&sha1).cloned();
            let mut projects = Vec::new();
            if let Some(v) = &known {
                projects.push(("modrinth".to_owned(), v.project_id.clone()));
            }
            if let Some(id) = &c.project_id {
                projects.push((c.source.clone(), id.clone()));
            }
            let ours_off = !c.enabled
                && c.kind == ContentKind::Mod
                && (record.turned_off.iter()).any(|t| t.file == c.file && t.sha1 == sha1);
            items.push(Item {
                c,
                sha1,
                known,
                projects,
                meta: None,
                in_pack: None,
                ours_off,
            });
        }
        let mods: Vec<(usize, PathBuf)> = items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.c.kind == ContentKind::Mod)
            .map(|(n, i)| Ok((n, disk_path(game_dir, i.c.kind, &i.c.file, i.c.enabled)?)))
            .collect::<Result<_>>()?;
        for (n, meta) in read_mods(inst, mods).await? {
            items[n].meta = Some(meta);
        }
        Ok(items)
    }

    async fn pack_state(
        &self,
        inst: &Instance,
        origin: &Origin,
        mc: &str,
    ) -> Result<(PackState, Option<Next>)> {
        let Some(version) = self.pack_version(inst, origin, mc).await? else {
            return Ok((PackState::NotYet, None));
        };
        let same = mc == inst.game.mc;
        let is_older = version.date_published <= origin.installed.date_published;
        if version.id == origin.installed.id
            || same && is_older && origin.installed.mc_versions.iter().any(|v| v == mc)
        {
            return Ok((PackState::Current, None));
        }
        let contents = self.read_pack(&version).await?;
        Ok((PackState::Ready, Some(Next { contents, version })))
    }

    async fn upgraded_game(
        &self,
        inst: &Instance,
        mc: &str,
        pack: Option<&GameVersion>,
    ) -> Result<GameVersion> {
        let now = &inst.game;
        let mut game = GameVersion {
            mc: mc.to_owned(),
            ..now.clone()
        };
        let light = |l| matches!(l, LoaderKind::Fabric | LoaderKind::Quilt);
        match pack {
            Some(pack) => {
                game.loader = pack.loader;
                // Its page can list more than one Minecraft, and an old Forge is only for its own.
                game.loader_version = if pack.mc == mc || light(pack.loader) {
                    pack.loader_version.clone()
                } else {
                    None
                };
            }
            None if mc != now.mc => game.loader_version = None,
            None => {}
        }
        if game.loader_version.is_none() && game.loader != LoaderKind::Vanilla {
            game.loader_version = Some(self.core.latest_loader(&game).await?.0);
        }
        if light(game.loader) && game.loader == now.loader {
            let asked = game.loader_version.take().unwrap_or_default();
            game.loader_version = Some(newer_loader(now.loader_version.as_deref(), asked));
        }
        self.core.validate_game(&game).await?;
        Ok(game)
    }

    /// The newest Minecraft between that of the instance and `mc` that the pack does have.
    async fn newest_of_pack(
        &self,
        inst: &Instance,
        origin: &Origin,
        mc: &str,
    ) -> Result<Option<String>> {
        let manifest = self.core.version_manifest().await?;
        let mut all = self
            .versions(origin.source, &origin.project_id, None, None)
            .await
            .unwrap_or_default();
        all.retain(|v| v.release.rank() >= origin.installed.release.rank());
        let between = (manifest.versions.iter())
            .skip_while(|v| v.id != mc)
            .take_while(|v| v.id != inst.game.mc)
            .find(|m| m.kind == "release" && all.iter().any(|v| v.mc_versions.contains(&m.id)));
        Ok(between.map(|m| m.id.clone()))
    }

    /// The version for `after` of a file from CurseForge, and whether the installed one is good.
    async fn curseforge_update(
        &self,
        after: &Instance,
        item: &InstalledContent,
        project: &str,
    ) -> Result<(Option<ContentVersion>, bool)> {
        let loader = item.kind.uses_loader().then_some(after.game.loader);
        let found = self
            .versions(Source::CurseForge, project, Some(&after.game.mc), loader)
            .await;
        let all = match found {
            Ok(all) => all,
            Err(Error::HttpStatus { status: 404, .. }) => Vec::new(),
            Err(e) => return Err(e),
        };
        let installed = item.version_id.as_deref();
        let fits = all.iter().any(|v| Some(v.id.as_str()) == installed);
        // Of a beta, the channel is only known if it is in the list: without it, only releases.
        let least = (all.iter())
            .find(|v| Some(v.id.as_str()) == installed)
            .map_or(2, |v| v.release.rank());
        let best = pick_best(
            all.into_iter()
                .filter(|v| v.release.rank() >= least)
                .collect(),
        );
        Ok((best.filter(|v| Some(v.id.as_str()) != installed), fits))
    }

    /// The instance's files as text that changes if any of them does.
    pub(super) async fn local_state(
        &self,
        instance_id: &str,
        watched: &[String],
    ) -> Result<String> {
        let inst = self.core.get_instance(instance_id).await?;
        let game_dir = self.core.instance_game_dir(instance_id)?;
        let list = self.list_disk(instance_id).await?;
        let files: Vec<InstalledContent> = (list.iter())
            .filter(|c| !c.is_dir && c.kind != ContentKind::Datapack)
            .cloned()
            .collect();
        let hashes = self
            .core
            .sha1_de_contenido(&game_dir, &files, false)
            .await?;
        let record = UpgradeRecord::load(&self.core.instance_dir(instance_id)?).await;
        let watched = watched.to_vec();
        blocking(move || {
            let mut text = format!("{:?}\n", (&inst.game, &inst.java.path));
            for c in &list {
                text += &format!("{:?}\n", (c.kind, &c.file, c.enabled, c.is_dir));
            }
            text += &hashes.join("\n");
            for path in &watched {
                let now = match file_state(&game_dir, path) {
                    OnDisk::File(sha1) => sha1,
                    OnDisk::Nothing => "-".into(),
                    OnDisk::Other => "?".into(),
                };
                text += &format!("\n{path}\t{now}");
            }
            text += &serde_json::to_string(&record).unwrap_or_default();
            Ok(sha1_of(text.as_bytes()).unwrap_or_default())
        })
        .await
    }
}

enum OnDisk {
    Nothing,
    File(String),
    /// A folder, something that cannot be read, or a path that goes through a link or a file.
    Other,
}

fn file_state(game_dir: &Path, path: &str) -> OnDisk {
    let mut at = game_dir.to_path_buf();
    let parts: Vec<&str> = path.split('/').collect();
    for (n, part) in parts.iter().enumerate() {
        at.push(part);
        let last = n + 1 == parts.len();
        match at.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return OnDisk::Nothing,
            Ok(m) if !last && m.is_dir() => {}
            Ok(m) if last && !m.is_dir() => break,
            _ => return OnDisk::Other,
        }
    }
    match std::fs::File::open(&at).and_then(sha1_of) {
        Ok(sha1) => OnDisk::File(sha1),
        Err(_) => OnDisk::Other,
    }
}

/// All of the instance has to be on one disk, where putting a file in its place is a single step.
fn ensure_own_folders(instance_dir: &Path, game_dir: &Path) -> Result<()> {
    for dir in [game_dir.to_owned(), game_dir.join("mods")] {
        if dir != *instance_dir && dir.is_symlink() {
            return Err(Error::InvalidInput(format!(
                "{} is a link to another folder: Shard cannot upgrade it without touching what else uses it",
                dir.display()
            )));
        }
    }
    Ok(())
}

/// Reads each jar as the loader of `inst` sees it. The name of the mods is its number.
async fn read_mods(inst: &Instance, jars: Vec<(usize, PathBuf)>) -> Result<Vec<(usize, JarMeta)>> {
    let read = reader_for(&target(inst));
    blocking(move || {
        Ok(jars
            .into_iter()
            .map(|(n, path)| (n, read(&path, &n.to_string(), true)))
            .collect())
    })
    .await
}

impl Planner<'_> {
    /// Which file of the pack each installed one is: the same one or, of those left, another version
    /// of the same project or mod.
    fn match_pack(&mut self) {
        let mut free: Vec<usize> = (0..self.pack_files.len()).collect();
        let kind_of = |f: &PackFile| listed(&f.path).map(|(kind, file, _)| (kind, file));
        type Same = fn(&Item, &PackFile, &str) -> bool;
        let rules: [Same; 4] = [
            |i, f, _| i.sha1 == f.sha1,
            |i, f, _| f.project.as_ref().is_some_and(|p| i.projects.contains(p)),
            |i, _, file| i.c.file == file,
            |i, f, _| f.mods.iter().any(|id| has_mod(i.meta.as_ref(), id)),
        ];
        for same in rules {
            for item in self.items.iter_mut().filter(|i| i.in_pack.is_none()) {
                let at = free.iter().position(|n| {
                    let f = &self.pack_files[*n];
                    kind_of(f)
                        .is_some_and(|(kind, file)| kind == item.c.kind && same(item, f, &file))
                });
                item.in_pack = at.map(|at| free.remove(at));
            }
        }
    }

    /// As the pack left it.
    fn untouched(&self, item: &Item) -> bool {
        item.in_pack
            .is_some_and(|n| self.pack_files[n].sha1 == item.sha1)
    }

    /// The files of the new version of the pack, and then those of the person.
    async fn pack_rows(&mut self, next: &Next) -> Result<()> {
        let hashes: Vec<String> = (next.contents.files.iter())
            .filter(|f| listed(&f.path).is_some())
            .filter_map(|f| f.sha1.clone())
            .collect();
        let known = self.content.modrinth.versions_by_hashes(&hashes).await?;
        let mut new = Vec::new();
        for f in &next.contents.files {
            let Some((kind, file, enabled)) = listed(&f.path) else {
                continue;
            };
            let folder = kind.folder().unwrap_or_default();
            if self.game_dir.join(folder).is_symlink() {
                continue;
            }
            let version = f.sha1.as_ref().and_then(|h| known.get(h)).cloned();
            let mut entry = f.entry.clone();
            if let (Some(entry), Some(v)) = (&mut entry, &version) {
                entry.version_number.get_or_insert(v.version_number.clone());
            }
            let mut projects = Vec::new();
            if let Some(e) = &f.entry
                && let Some(id) = &e.project_id
            {
                projects.push((e.source.clone(), id.clone()));
            }
            if let Some(v) = &version {
                projects.push(("modrinth".to_owned(), v.project_id.clone()));
            }
            new.push(Row {
                kind,
                item: None,
                new: Some(NewFile {
                    file,
                    sha1: f.sha1.clone(),
                    urls: f.urls.clone(),
                    size: f.size,
                    entry,
                    version,
                }),
                fate: Fate::Add,
                enabled,
                from_pack: true,
                vouched: true,
                reason: None,
                depth: 0,
                projects,
                meta: None,
            });
        }
        self.rows = new;
        // Their ids are needed to recognize the jars without a project.
        self.fetch_mods().await?;

        let mut free: Vec<usize> = (0..self.items.len()).collect();
        type Same = fn(&Item, &Row) -> bool;
        let file_of = |r: &Row| r.new.as_ref().map(|n| n.file.clone());
        let same_file = |i: &Item, r: &Row| file_of(r).as_ref() == Some(&i.c.file);
        let rules: [Same; 4] = [
            |i, r| {
                r.new
                    .as_ref()
                    .is_some_and(|n| n.sha1.as_ref() == Some(&i.sha1))
            },
            |i, r| shares(&i.projects, &r.projects),
            |_, _| false,
            |i, r| {
                let ids = r.meta.as_ref().map(mod_ids).unwrap_or_default();
                ids.iter().any(|id| has_mod(i.meta.as_ref(), id))
            },
        ];
        for (n, same) in rules.into_iter().enumerate() {
            for row in self.rows.iter_mut().filter(|r| r.item.is_none()) {
                // Of two copies, the one that the game loads.
                let mut there: Vec<usize> = (free.iter().copied())
                    .filter(|i| {
                        let i = &self.items[*i];
                        i.c.kind == row.kind && (same(i, row) || n == 2 && same_file(i, row))
                    })
                    .collect();
                there.sort_by_key(|i| !self.items[*i].c.enabled);
                if let Some(i) = there.first() {
                    row.item = Some(*i);
                    free.retain(|f| f != i);
                }
            }
        }
        let taken: HashSet<usize> = self.items.iter().filter_map(|i| i.in_pack).collect();
        let gone: Vec<PackFile> = (self.pack_files.iter().enumerate())
            .filter(|(n, _)| !taken.contains(n))
            .map(|(_, f)| f.clone())
            .collect();
        // The person removed it from the pack: it does not come back.
        let removed = |r: &Row| {
            let ids = r.meta.as_ref().map(mod_ids).unwrap_or_default();
            gone.iter().any(|f| {
                let same_file =
                    listed(&f.path).map(|(k, n, _)| (k, Some(n))) == Some((r.kind, file_of(r)));
                same_file
                    || f.project.as_ref().is_some_and(|p| r.projects.contains(p))
                    || f.mods.iter().any(|id| ids.contains(id))
            })
        };
        self.rows.retain(|r| r.item.is_some() || !removed(r));
        for n in 0..self.rows.len() {
            let Some(i) = self.rows[n].item else { continue };
            let item = &self.items[i];
            let was_off_in_pack = item
                .in_pack
                .and_then(|n| listed(&self.pack_files[n].path))
                .is_some_and(|(.., on)| !on);
            let changed = item.in_pack.is_some() && !self.untouched(item);
            let row = &self.rows[n];
            let brought = row.new.as_ref();
            let same = brought.is_some_and(|f| f.sha1.as_ref() == Some(&item.sha1));
            // The person updated it by hand and it is newer than what the pack brings.
            let loaders = loader_names(self.after.game.loader, &self.after.game.mc);
            let loaders: Vec<String> = loaders.into_iter().map(str::to_owned).collect();
            let is_newer = changed
                && item
                    .known
                    .as_ref()
                    .zip(brought.and_then(|f| f.version.as_ref()))
                    .is_some_and(|(have, new)| {
                        let loaders: &[String] = if row.kind.uses_loader() {
                            &loaders
                        } else {
                            &[]
                        };
                        have.project_id == new.project_id
                            && have.date_published > new.date_published
                            && is_compatible(have, Some(&self.after.game.mc), loaders)
                    });
            let enabled = if item.c.enabled || item.ours_off {
                true
            } else {
                was_off_in_pack && row.enabled
            };
            let row = &mut self.rows[n];
            row.enabled = enabled;
            row.fate = if same || is_newer {
                Fate::Stay
            } else {
                Fate::Replace
            };
            row.meta = if row.fate == Fate::Stay {
                self.items[i].meta.clone()
            } else {
                row.meta.take()
            };
        }
        let mut own = Vec::new();
        for i in free {
            let item = &self.items[i];
            if self.untouched(item) && (item.c.enabled || item.ours_off) {
                let mut row = self.stay(i, true);
                row.fate = Fate::Remove;
                row.reason = Some(UpgradeReason::NotInPack);
                self.rows.push(row);
            } else {
                own.push(i);
            }
        }
        self.own_rows(own, false).await
    }

    /// Without a new version of the pack: each file on its own. With `current` the pack already is for
    /// that Minecraft, and only what an upgrade turned off is looked at.
    async fn loose_rows(&mut self, current: bool) -> Result<()> {
        let (kept, own): (Vec<usize>, Vec<usize>) = (0..self.items.len())
            .partition(|i| current && self.items[*i].in_pack.is_some() && !self.items[*i].ours_off);
        for i in kept {
            let mut row = self.stay(i, true);
            row.vouched = true;
            self.rows.push(row);
        }
        self.own_rows(own, true).await
    }

    fn stay(&self, i: usize, from_pack: bool) -> Row {
        let item = &self.items[i];
        Row {
            kind: item.c.kind,
            item: Some(i),
            new: None,
            fate: Fate::Stay,
            enabled: item.c.enabled,
            from_pack: from_pack && item.in_pack.is_some(),
            vouched: false,
            reason: None,
            depth: 0,
            projects: item.projects.clone(),
            meta: item.meta.clone(),
        }
    }

    async fn own_rows(&mut self, own: Vec<usize>, from_pack: bool) -> Result<()> {
        let on_modrinth = own.iter().map(|i| &self.items[*i]);
        let on_modrinth = on_modrinth.filter(|i| i.known.is_some()).map(|i| {
            let mut c = i.c.clone();
            c.source = Source::Modrinth.as_str().into();
            c
        });
        let updates = self
            .content
            .updates_for(&self.after, on_modrinth.collect())
            .await?;
        let mut updates: HashMap<(ContentKind, String), UpdateAvailable> = updates
            .into_iter()
            .map(|u| ((u.kind, u.file.clone()), u))
            .collect();
        let has_key = self.content.core.has_curseforge_key().await?;
        for i in own {
            let mut row = self.stay(i, from_pack);
            let item = &self.items[i];
            let mut found = updates
                .remove(&(item.c.kind, item.c.file.clone()))
                .map(|u| u.latest);
            let loaders = loader_names(self.after.game.loader, &self.after.game.mc);
            let loaders: Vec<String> = loaders.into_iter().map(str::to_owned).collect();
            let mc = Some(self.after.game.mc.as_str());
            // `None`: no site says it.
            let mut fits = (item.known.as_ref()).map(|v| is_compatible(v, mc, &loaders));
            if let (true, Some(project)) = (
                has_key && item.c.source == Source::CurseForge.as_str(),
                &item.c.project_id,
            ) {
                let (version, serves) = self
                    .content
                    .curseforge_update(&self.after, &item.c, project)
                    .await?;
                found = version.or(found);
                fits = Some(serves || fits == Some(true));
            }
            let new = found.and_then(|v| self.new_file(row.kind, v, item.c.project_name.clone()));
            let wanted = item.c.enabled || item.ours_off;
            if let Some(new) = new {
                row.fate = Fate::Replace;
                row.enabled = wanted;
                row.new = Some(new);
                row.meta = None;
            } else if row.kind == ContentKind::Mod && wanted {
                let same_game = (&self.inst.game.mc, self.inst.game.loader)
                    == (&self.after.game.mc, self.after.game.loader);
                let why = match fits {
                    Some(true) => None,
                    Some(false) => Some(self.no_version(item).await?),
                    None => match self.declared(item) {
                        Some(UpgradeReason::UndeclaredMinecraft) if same_game && !item.ours_off => {
                            None
                        }
                        why => why,
                    },
                };
                row.enabled = true;
                if why.is_some() {
                    row.fate = Fate::Off;
                    row.reason = why;
                }
            }
            self.rows.push(row);
        }
        Ok(())
    }

    /// Modrinth knows the mod and has nothing for the new Minecraft, or nothing as stable.
    async fn no_version(&self, item: &Item) -> Result<UpgradeReason> {
        let Some(known) = &item.known else {
            return Ok(UpgradeReason::NoVersion);
        };
        let game = &self.after.game;
        let unstable = self
            .content
            .versions(
                Source::Modrinth,
                &known.project_id,
                Some(&game.mc),
                Some(game.loader),
            )
            .await;
        Ok(match unstable {
            Ok(all) if !all.is_empty() => UpgradeReason::OnlyBeta,
            _ => UpgradeReason::NoVersion,
        })
    }

    /// Why a mod that no site knows is no good for the new Minecraft, by what its jar says.
    fn declared(&self, item: &Item) -> Option<UpgradeReason> {
        let mods = item.meta.as_ref().map(mods_of).unwrap_or_default();
        let jar = item.meta.clone().into_iter().collect::<Vec<_>>();
        for d in check(&jar, &target(&self.after), &[]) {
            if d.kind == "wrong_loader_mod" {
                return Some(UpgradeReason::OtherLoader);
            }
            if d.params.get("dependency").is_some_and(|d| d == "minecraft") {
                let asks = d.params.get("expected").cloned().unwrap_or_default();
                return Some(UpgradeReason::OtherMinecraft { asks });
            }
        }
        let says = mods
            .iter()
            .any(|m| m.depends.iter().any(|d| d.id == "minecraft"));
        (!says).then_some(UpgradeReason::UndeclaredMinecraft)
    }

    /// The file of a version, if it can be downloaded and checked.
    fn new_file(
        &self,
        kind: ContentKind,
        version: ContentVersion,
        name: Option<String>,
    ) -> Option<NewFile> {
        let file = version.file_for(kind)?.clone();
        let sha1 = checked_sha1(file.sha1.as_ref()?)?;
        validate_filename(&file.filename).ok()?;
        self.content.check_origin(version.source, &file.url).ok()?;
        Some(NewFile {
            entry: Some(ContentFile {
                kind: kind.as_str().into(),
                file: file.filename.clone(),
                enabled: true,
                source: version.source.as_str().into(),
                project_id: Some(version.project_id.clone()),
                project_name: name,
                version_id: Some(version.id.clone()),
                version_number: Some(version.version_number.clone()),
                sha1: Some(sha1.clone()),
                url: Some(file.url.clone()),
                category: None,
            }),
            file: file.filename,
            sha1: Some(sha1),
            urls: vec![file.url],
            size: (file.size > 0).then_some(file.size),
            version: Some(version),
        })
    }

    /// Downloads the new mods that have not been read yet, and reads them.
    async fn fetch_mods(&mut self) -> Result<()> {
        let pending = |r: &&Row| r.kind == ContentKind::Mod && r.meta.is_none();
        let files: Vec<NewFile> = (self.rows.iter().filter(pending))
            .filter_map(|r| r.new.clone())
            .collect();
        self.content
            .fetch_upgrade(self.task_id, &self.inst.id, &files)
            .await?;
        let jars = (self.rows.iter().enumerate())
            .filter(|(_, r)| pending(r))
            .filter_map(|(n, r)| Some((n, self.store.path(&r.new.as_ref()?.key()))))
            .collect();
        for (n, meta) in read_mods(&self.after, jars).await? {
            self.rows[n].meta = Some(meta);
        }
        Ok(())
    }

    /// Looks at the mods as they would be, by the rules of the Doctor, until none is left without what
    /// it needs: brings the new dependencies and leaves off the mods that would not let the game open.
    /// What the pack brings goes together: between one of its mods and one of the person, the latter
    /// is the one that gives way.
    async fn settle(&mut self, next: Option<&Next>) -> Result<()> {
        let before: HashSet<(String, String)> = {
            let on = self.items.iter().filter(|i| i.c.enabled);
            let mut jars: Vec<JarMeta> = on.filter_map(|i| i.meta.clone()).collect();
            override_dependencies_from(&mut jars, &self.game_dir.join(LOADER_OVERRIDES));
            check(&jars, &target(&self.inst), &[])
                .iter()
                .filter_map(pair)
                .collect()
        };
        let overrides = match next
            .and_then(|n| (n.contents.files.iter()).find(|f| f.path == LOADER_OVERRIDES))
            .and_then(|f| f.sha1.as_ref())
        {
            Some(sha1) => self.store.path(sha1),
            None => self.game_dir.join(LOADER_OVERRIDES),
        };
        for n in 0..self.rows.len() {
            if self.rows[n].fate == Fate::Replace && !self.rows[n].vouched {
                self.bring_dependencies(n, true).await?;
            }
        }
        let mut newest_loader = false;
        loop {
            self.drop_copies();
            // The number of each row is the name of its mods.
            let mut jars = Vec::new();
            for (n, r) in self.rows.iter().enumerate().filter(|(_, r)| r.active()) {
                jars.extend(r.meta.clone().map(|m| renamed(m, &n.to_string())));
            }
            override_dependencies_from(&mut jars, &overrides);
            let found = check(&jars, &target(&self.after), &[]);
            let mut changed = false;
            for d in &found {
                if d.kind == "loader_too_old" && !newest_loader {
                    newest_loader = true;
                    if let LoaderKind::Fabric | LoaderKind::Quilt = self.after.game.loader {
                        let (latest, _) = self.content.core.latest_loader(&self.after.game).await?;
                        let now = self.after.game.loader_version.take();
                        self.after.game.loader_version = Some(newer_loader(now.as_deref(), latest));
                        changed = true;
                        break;
                    }
                }
                if self.solve(d, &before).await? {
                    changed = true;
                    break;
                }
            }
            if !changed {
                break;
            }
        }
        self.drop_same_name();
        Ok(())
    }

    /// Whether something changed because of `d`.
    async fn solve(&mut self, d: &Diagnosis, before: &HashSet<(String, String)>) -> Result<bool> {
        let param = |k: &str| d.params.get(k).cloned();
        let row = |file: Option<String>| file?.parse::<usize>().ok();
        let of_mod = |rows: &[Row], id: &str| {
            let mut on = rows.iter().enumerate().filter(|(_, r)| r.active());
            on.find(|(_, r)| has_mod(r.meta.as_ref(), id))
                .map(|(n, _)| n)
        };
        let known = pair(d).is_some_and(|p| before.contains(&p));
        let (by, other, why) = match (d.kind.as_str(), param("required_by")) {
            ("wrong_loader_mod", _) => (row(param("mod_file")), None, UpgradeReason::OtherLoader),
            ("loader_too_old", Some(name)) => {
                let named = |r: &Row| {
                    let mut mods = r.meta.iter().flat_map(mods_of);
                    mods.any(|m| m.name.as_ref().unwrap_or(&m.id) == &name)
                };
                let by = self.rows.iter().position(|r| r.active() && named(r));
                (by, None, UpgradeReason::LoaderTooOld)
            }
            ("dependency_version_mismatch", None) => {
                let asks = param("expected").unwrap_or_default();
                let why = match param("dependency").as_deref() {
                    Some("minecraft") => UpgradeReason::OtherMinecraft { asks },
                    _ => UpgradeReason::OtherLoader,
                };
                (row(d.culprit.clone()), None, why)
            }
            ("missing_dependency", Some(id)) => {
                let Some(by) = of_mod(&self.rows, &id).filter(|n| !self.rows[*n].vouched) else {
                    return Ok(false);
                };
                if self.bring_dependencies(by, false).await? {
                    return Ok(true);
                }
                if known {
                    return Ok(false);
                }
                let dependency = param("dependency").unwrap_or_default();
                let name = self.name_of_mod(&dependency);
                (Some(by), None, UpgradeReason::Needs { name })
            }
            ("dependency_version_mismatch", Some(id)) if !known => {
                let other = row(param("mod_file"));
                (of_mod(&self.rows, &id), other, UpgradeReason::NoVersion)
            }
            ("incompatible_mods", _) if d.severity == Severity::Critical && !known => (
                row(param("mod_file")),
                row(param("other_file")),
                UpgradeReason::NoVersion,
            ),
            _ => return Ok(false),
        };
        let own = |n: &usize| self.rows.get(*n).is_some_and(|r| !r.vouched);
        let Some(victim) = by.filter(own).or(other.filter(own)) else {
            return Ok(false);
        };
        let against = if Some(victim) == by { other } else { by };
        let why = match against {
            Some(n) => UpgradeReason::Clash {
                name: self.name(&self.rows[n]),
            },
            None => why,
        };
        self.turn_off(victim, why);
        Ok(true)
    }

    fn turn_off(&mut self, n: usize, why: UpgradeReason) {
        let row = &mut self.rows[n];
        match row.item {
            Some(_) => {
                row.fate = Fate::Off;
                row.new = None;
                row.reason = Some(why);
            }
            // A dependency that was going to be brought.
            None => row.fate = Fate::Remove,
        }
    }

    /// Adds what the version of the row needs and is not there. `only_new`: only what the installed
    /// version did not need. Returns whether something was added.
    async fn bring_dependencies(&mut self, n: usize, only_new: bool) -> Result<bool> {
        let row = &self.rows[n];
        let item = row.item.map(|i| &self.items[i]);
        let installed = item.and_then(|i| i.known.as_ref());
        let version = match &row.new {
            Some(new) => new.version.as_ref(),
            None => installed,
        };
        let (Some(version), true) = (version, row.active() && row.depth < MAX_DEPTH) else {
            return Ok(false);
        };
        let needed_before = |project: &str| {
            let mut deps = installed.iter().flat_map(|v| v.required_dependencies());
            only_new && deps.any(|d| d.project_id.as_deref() == Some(project))
        };
        let source = version.source;
        let (depth, parent) = (row.depth + 1, self.name(row));
        let mut projects = Vec::new();
        for d in version.required_dependencies() {
            match (&d.project_id, &d.version_id) {
                (Some(p), _) => projects.push(p.clone()),
                (None, Some(v)) => {
                    if let Ok(v) = self.content.version(source, "", v).await {
                        projects.push(v.project_id);
                    }
                }
                (None, None) => {}
            }
        }
        projects.retain(|p| !needed_before(p));
        let mut added = Vec::new();
        for project in projects {
            let id = (source.as_str().to_owned(), project.clone());
            let there = self.rows.iter().any(|r| r.projects.contains(&id));
            if there || !self.asked.insert(id.clone()) {
                continue;
            }
            let game = &self.after.game;
            let found = self
                .content
                .versions(source, &project, Some(&game.mc), Some(game.loader))
                .await;
            let found = match found {
                Ok(all) => pick_best(all),
                // Withdrawn, but the version that needs it still lists it.
                Err(Error::HttpStatus { status: 404, .. }) => None,
                Err(e) => return Err(e),
            };
            let Some(new) = found.and_then(|v| self.new_file(ContentKind::Mod, v, None)) else {
                continue;
            };
            added.push(self.rows.len());
            self.rows.push(Row {
                kind: ContentKind::Mod,
                item: None,
                new: Some(new),
                fate: Fate::Add,
                enabled: true,
                from_pack: false,
                vouched: false,
                reason: Some(UpgradeReason::DependencyOf {
                    name: parent.clone(),
                }),
                depth,
                projects: vec![id],
                meta: None,
            });
        }
        self.fetch_mods().await?;
        for n in &added {
            Box::pin(self.bring_dependencies(*n, false)).await?;
        }
        Ok(!added.is_empty())
    }

    /// Two jars of one mod do not open: the one of the pack stays, and a dependency that was there
    /// under another name is not brought.
    fn drop_copies(&mut self) {
        let mut by_id: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (n, r) in self.rows.iter().enumerate() {
            if !matches!(r.fate, Fate::Remove | Fate::Off) {
                for id in r.meta.iter().flat_map(mod_ids) {
                    by_id.entry(id).or_default().push(n);
                }
            }
        }
        for rows in by_id.into_values().filter(|r| r.len() > 1) {
            let pack = rows.iter().copied().find(|n| self.rows[*n].vouched);
            for n in rows {
                let r = &self.rows[n];
                if r.fate == Fate::Remove || r.vouched {
                    continue;
                }
                if r.item.is_none() {
                    // Brought as a dependency.
                    self.rows[n].fate = Fate::Remove;
                } else if let Some(p) = pack {
                    if !r.enabled {
                        if self.rows[p].fate != Fate::Add {
                            continue;
                        }
                        // The person has it turned off.
                        self.rows[p].enabled = false;
                    }
                    let name = self.name(&self.rows[p]);
                    self.rows[n].fate = Fate::Remove;
                    self.rows[n].reason = Some(UpgradeReason::InPack { name });
                }
            }
        }
    }

    /// One file per name: that of the pack or, without it, the first one.
    fn drop_same_name(&mut self) {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        order.sort_by_key(|n| !self.rows[*n].vouched);
        let mut seen: HashMap<(ContentKind, String), usize> = HashMap::new();
        for n in order {
            let row = &self.rows[n];
            if row.fate == Fate::Remove {
                continue;
            }
            let key = (row.kind, self.file_after(row).to_lowercase());
            if let Some(first) = seen.get(&key) {
                let name = self.name(&self.rows[*first]);
                self.rows[n].fate = Fate::Remove;
                self.rows[n].reason = Some(UpgradeReason::InPack { name });
            } else {
                seen.insert(key, n);
            }
        }
    }

    fn file_after<'r>(&'r self, row: &'r Row) -> &'r str {
        match (&row.new, row.item, row.fate) {
            (Some(new), _, Fate::Replace | Fate::Add) => &new.file,
            (_, Some(i), _) => &self.items[i].c.file,
            (Some(new), ..) => &new.file,
            _ => "",
        }
    }

    fn name(&self, row: &Row) -> String {
        let item = row.item.map(|i| &self.items[i]);
        let entry = row.new.as_ref().and_then(|n| n.entry.as_ref());
        let titled = row.projects.iter().find_map(|(_, id)| self.names.get(id));
        item.and_then(|i| i.c.project_name.clone())
            .or_else(|| entry.and_then(|e| e.project_name.clone()))
            .or_else(|| titled.cloned())
            .or_else(|| {
                let meta = row.meta.as_ref().or(item.and_then(|i| i.meta.as_ref()));
                let first = meta.and_then(|m| mods_of(m).first())?;
                Some(first.name.clone().unwrap_or_else(|| first.id.clone()))
            })
            .unwrap_or_else(|| self.file_after(row).to_owned())
    }

    /// The name of a mod that is not there, if some file that leaves had it.
    fn name_of_mod(&self, id: &str) -> String {
        let gives = |m: &JarMeta| {
            let mut mods = mods_of(m).iter();
            mods.any(|m| m.id == id || m.provides.iter().any(|(p, _)| p == id))
        };
        let item = self
            .items
            .iter()
            .position(|i| i.meta.as_ref().is_some_and(gives));
        let row = self
            .rows
            .iter()
            .find(|r| r.item.is_some() && r.item == item);
        row.map_or_else(|| id.to_owned(), |r| self.name(r))
    }

    /// The titles that are only in Modrinth. Without them, the names of the jars are used.
    async fn find_names(&mut self) {
        let nameless = self.rows.iter().filter(|r| {
            let named = r
                .item
                .is_some_and(|i| self.items[i].c.project_name.is_some());
            !named
        });
        let ids: BTreeSet<String> = nameless
            .flat_map(|r| &r.projects)
            .filter(|(source, _)| source == "modrinth")
            .map(|(_, id)| id.clone())
            .collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let found = self
            .content
            .modrinth
            .projects_en_trozos(&ids, NAMES_AT_ONCE)
            .await;
        for project in found.into_iter().flatten().flatten() {
            self.names.insert(project.id, project.title);
        }
    }

    /// The settings that the pack brings, compared with what it brought and with what there is now:
    /// only those that nobody has touched change.
    async fn settings(
        &self,
        pack: Option<&PackRecord>,
        next: Option<&Next>,
    ) -> Result<SettingsWork> {
        let Some(next) = next else {
            return Ok(SettingsWork::default());
        };
        let of = |path: &str| listed(path).is_none();
        let old: BTreeMap<String, String> = (pack.iter().flat_map(|p| &p.files))
            .filter(|f| of(&f.path))
            .map(|f| (f.path.clone(), f.sha1.clone()))
            .collect();
        let new: BTreeMap<String, NewFile> = (next.contents.files.iter())
            .filter(|f| of(&f.path))
            .map(|f| {
                let file = NewFile {
                    file: f.path.clone(),
                    sha1: f.sha1.clone(),
                    urls: f.urls.clone(),
                    size: f.size,
                    entry: None,
                    version: None,
                };
                (f.path.clone(), file)
            })
            .collect();
        let game_dir = self.game_dir.clone();
        blocking(move || {
            let mut out = SettingsWork::default();
            let paths: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
            for path in paths {
                let (was, brings) = (old.get(path), new.get(path));
                // A world is the person's from the moment that it is there, or that it was.
                if let Some((world, _)) = path
                    .strip_prefix("saves/")
                    .and_then(|rest| rest.split_once('/'))
                {
                    let known = format!("saves/{world}/");
                    let ours = game_dir.join(&known).symlink_metadata().is_ok()
                        || old.keys().any(|p| p.starts_with(&known));
                    if ours {
                        continue;
                    }
                }
                let now = file_state(&game_dir, path);
                out.watched.push(path.clone());
                let same = |sha1: Option<&String>| match &now {
                    OnDisk::File(now) => sha1 == Some(now),
                    _ => false,
                };
                match (brings, &now) {
                    (_, OnDisk::Other) => {}
                    (Some(_), OnDisk::File(_)) if same(brings.and_then(|f| f.sha1.as_ref())) => {}
                    (Some(new), OnDisk::File(_)) if same(was) => {
                        out.summary.updated += 1;
                        out.puts.push(new.clone());
                    }
                    (Some(new), OnDisk::File(_)) => {
                        // Changed by the person, and the new version changed it too.
                        if was != new.sha1.as_ref() {
                            out.summary.kept.push(path.clone());
                        }
                    }
                    (Some(new), OnDisk::Nothing) if was.is_none() => {
                        out.summary.added += 1;
                        out.puts.push(new.clone());
                    }
                    (None, OnDisk::File(_)) if same(was) && !is_personal(path) => {
                        out.summary.removed += 1;
                        out.removes.push(path.clone());
                    }
                    _ => {}
                }
            }
            Ok(out)
        })
        .await
    }

    async fn finish(
        self,
        old: UpgradeRecord,
        pack: Option<PackRecord>,
        new_pack: Option<PackRecord>,
        pack_upgrade: Option<PackUpgrade>,
        settings: SettingsWork,
        warnings: Warnings,
    ) -> Result<UpgradePlan> {
        let mut work = Work {
            watched: settings.watched,
            removes: settings.removes,
            ..Work::default()
        };
        work.puts.extend(settings.puts.into_iter().map(|f| Put {
            path: f.file.clone(),
            from: PutFrom::Store(f.into()),
        }));
        let mut record = UpgradeRecord {
            extra: old.extra.clone(),
            ..UpgradeRecord::new(new_pack.clone().or(pack))
        };
        let mut items = Vec::new();
        for row in &self.rows {
            let item = row.item.map(|i| &self.items[i]);
            if item.is_none() && row.fate != Fate::Add {
                continue;
            }
            let now = item.map(|i| content_rel(row.kind, &i.c.file, i.c.enabled));
            match row.fate {
                Fate::Stay | Fate::Off => {
                    let (Some(item), Some(now)) = (item, now) else {
                        continue;
                    };
                    let on = row.fate == Fate::Stay && row.enabled;
                    if on != item.c.enabled {
                        work.puts.push(Put {
                            path: content_rel(row.kind, &item.c.file, on),
                            from: PutFrom::Disk(now.clone()),
                        });
                        work.removes.push(now);
                        work.switched.push((row.kind, item.c.file.clone(), on));
                    }
                    if row.fate == Fate::Off {
                        record.turned_off.push(TurnedOff {
                            file: item.c.file.clone(),
                            sha1: item.sha1.clone(),
                        });
                    }
                }
                Fate::Remove => {
                    if let (Some(item), Some(now)) = (item, now) {
                        work.removes.push(now);
                        work.forget.push((row.kind, item.c.file.clone()));
                    }
                }
                Fate::Replace | Fate::Add => {
                    let Some(new) = &row.new else { continue };
                    let path = content_rel(row.kind, &new.file, row.enabled);
                    if let (Some(item), Some(now)) = (item, now) {
                        if now != path {
                            work.removes.push(now);
                        }
                        work.forget.push((row.kind, item.c.file.clone()));
                        if row.kind != ContentKind::Mod && item.c.file != new.file {
                            let names = (row.kind, item.c.file.clone(), new.file.clone());
                            work.renamed.push(names);
                        }
                        // What the upgrade changes in the pack is not a change of the person.
                        if new_pack.is_none()
                            && let Some(n) = item.in_pack
                            && self.untouched(item)
                            && let Some(pack) = &mut record.pack
                            && let Some(f) =
                                (pack.files.iter_mut()).find(|f| **f == self.pack_files[n])
                            && let Some(sha1) = &new.sha1
                        {
                            f.path = path.clone();
                            f.sha1 = sha1.clone();
                        }
                    }
                    if let Some(mut entry) = new.entry.clone() {
                        entry.enabled = row.enabled;
                        entry.project_name.get_or_insert_with(|| self.name(row));
                        work.entries.push(entry);
                    }
                    work.puts.push(Put {
                        path,
                        from: PutFrom::Store(new.clone().into()),
                    });
                }
            }
            items.push(self.describe(row));
        }
        // To recognize in the next upgrade the jars that only have a name.
        if let (Some(pack), true) = (&mut record.pack, new_pack.is_some()) {
            for row in self.rows.iter().filter(|r| r.vouched) {
                let file = row.new.as_ref().and_then(|n| n.sha1.as_ref());
                for f in pack.files.iter_mut() {
                    if f.project.is_none() && Some(&f.sha1) == file {
                        f.mods = row.meta.as_ref().map(mod_ids).unwrap_or_default();
                    }
                }
            }
        }
        work.record = record;
        items.sort_by_cached_key(|i| {
            let missing = i.action != UpgradeAction::TurnOff;
            (!i.from_pack, missing, i.action, i.name.to_lowercase())
        });
        work.state = self
            .content
            .local_state(&self.inst.id, &work.watched)
            .await?;
        let mut plan = UpgradePlan {
            id: String::new(),
            instance_id: self.inst.id.clone(),
            from: self.inst.game.clone(),
            to: self.after.game.clone(),
            pack: pack_upgrade,
            items,
            settings: settings.summary,
            warnings,
            work: work.into(),
        };
        let mut text = serde_json::to_string(&plan).map_err(|e| Error::json("upgrade plan", e))?;
        text += &plan.work.state;
        for put in &plan.work.puts {
            if let PutFrom::Store(f) = &put.from {
                text += &f.key();
            }
        }
        plan.id = sha1_of(text.as_bytes()).unwrap_or_default()[..12].to_owned();
        Ok(plan)
    }

    fn describe(&self, row: &Row) -> UpgradeItem {
        let item = row.item.map(|i| &self.items[i]);
        let changes = matches!(row.fate, Fate::Replace | Fate::Add);
        let new = row.new.as_ref().filter(|_| changes);
        let says = |meta: Option<&JarMeta>| {
            let first = meta.and_then(|m| mods_of(m).first());
            first.map(|m| m.version.clone())
        };
        UpgradeItem {
            kind: row.kind,
            file: item.map_or_else(|| self.file_after(row).to_owned(), |i| i.c.file.clone()),
            name: self.name(row),
            from_pack: row.from_pack,
            action: match row.fate {
                Fate::Stay => UpgradeAction::Keep,
                Fate::Replace => UpgradeAction::Update,
                Fate::Add => UpgradeAction::Add,
                Fate::Remove => UpgradeAction::Remove,
                Fate::Off => UpgradeAction::TurnOff,
            },
            enabled: row.active(),
            from_version: item.and_then(|i| {
                let known = i.known.as_ref().map(|v| v.version_number.clone());
                (i.c.version_number.clone())
                    .or(known)
                    .or_else(|| says(i.meta.as_ref()))
            }),
            to_version: new.and_then(|n| {
                let entry = n.entry.as_ref().and_then(|e| e.version_number.clone());
                let known = n.version.as_ref().map(|v| v.version_number.clone());
                entry.or(known).or_else(|| says(row.meta.as_ref()))
            }),
            new_file: new.map(|n| n.file.clone()),
            reason: row.reason.clone(),
        }
    }
}

#[derive(Default)]
struct SettingsWork {
    summary: SettingsUpgrade,
    watched: Vec<String>,
    puts: Vec<NewFile>,
    removes: Vec<String>,
}

/// What the game writes for the person: it never leaves, whatever the pack does.
fn is_personal(path: &str) -> bool {
    ["options.txt", "servers.dat"].contains(&path)
        || ["saves/", "screenshots/"]
            .iter()
            .any(|d| path.starts_with(d))
}

fn renamed(mut meta: JarMeta, name: &str) -> JarMeta {
    if let JarMeta::Mods { mods, .. } = &mut meta {
        let mut all: Vec<_> = mods.iter_mut().collect();
        while let Some(m) = all.pop() {
            m.file = name.to_owned();
            all.extend(m.nested.iter_mut());
        }
    }
    meta
}

/// The mod that complains and the one that it complains about.
fn pair(d: &Diagnosis) -> Option<(String, String)> {
    let param = |k: &str| d.params.get(k).cloned();
    match d.kind.as_str() {
        "missing_dependency" | "dependency_version_mismatch" => {
            Some((param("required_by")?, param("dependency")?))
        }
        "incompatible_mods" => Some((d.culprit.clone()?, param("other")?)),
        _ => None,
    }
}

impl Content {
    /// Downloads to the store what is not there. Their SHA-1 is checked.
    pub(super) async fn fetch_upgrade(
        &self,
        task_id: u64,
        instance_id: &str,
        files: &[NewFile],
    ) -> Result<()> {
        let store = self.upgrade_store();
        let mut mirrors = Mirrors::new();
        let mut tasks = Vec::new();
        for f in files.iter().filter(|f| !f.urls.is_empty()) {
            let dest = store.path(&f.key());
            if mirrors.insert(dest.clone(), f.urls[1..].to_vec()).is_some() {
                continue;
            }
            tasks.push(DownloadTask {
                url: f.urls[0].clone(),
                dest,
                sha1: f.sha1.clone(),
                size: f.size,
            });
        }
        if tasks.is_empty() {
            return Ok(());
        }
        let events = self.core.inner.events.clone();
        let owner = Some(instance_id.to_owned());
        let concurrency = self.core.settings().await.max_concurrent_downloads;
        // Some declare a wrong size with the right hash.
        let progress = move |done, total| {
            events.emit(Event::Progress {
                task_id,
                owner: owner.clone(),
                stage: "upgrade".into(),
                done,
                total,
                unit: ProgressUnit::Files,
            });
        };
        let http = self.core.http();
        download_all_with(http, tasks, mirrors, concurrency, Verify::Hash, progress).await?;
        Ok(())
    }
}
