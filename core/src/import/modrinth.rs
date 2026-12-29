//! Importer for the instances of Modrinth App (0.8 or newer): the game is in `profiles/<folder>`
//! and everything else in `app.db`, a SQLite database.
//!
//! Read-only on the origin, also with the app open. `app.db` holds the Minecraft and Modrinth
//! accounts too: only the tables named here are parsed (`super::sqlite`), and nothing of it is
//! copied. The copy and the plan are the Prism importer's (`super::prism`).
//!
//! Checked against the app's own code (<https://github.com/modrinth/code>, `packages/app-lib`):
//! until June 2026 the instances were in the table `profiles`, and since then in `instances` with
//! `instance_content_sets` and `instance_launch_overrides`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde_json::Value as Json;

use super::common::local_image;
use super::prism::{PrismImport, PrismInfo, PrismInstanceInfo, PrismReport, Source, folder_name};
use super::sqlite::{Db, Value, snapshot};
use crate::fsutil::blocking;
use crate::instance::{GameVersion, LoaderKind};
use crate::launcher::Core;
use crate::notice::{self, Notice, Warnings};
use crate::{Error, Result};

/// Value of `imported_from.kind` for instances that come from Modrinth App.
pub const IMPORT_KIND: &str = "modrinth-app";

const LAUNCHER: &str = "Modrinth App";
const DB: &str = "app.db";

const MODRINTH_APP: Source = Source {
    kind: IMPORT_KIND,
    inspect,
    skip: &[],
};

impl Core {
    /// Imports instances of Modrinth App (copies the game as is). It is idempotent: those already
    /// imported are skipped unless `force`.
    pub async fn import_modrinth_app(&self, opts: &PrismImport) -> Result<PrismReport> {
        self.import_instances(MODRINTH_APP, opts).await
    }
}

/// Examines the data folder of Modrinth App, the one the person moved the instances to, its
/// `profiles` or a single instance in it.
pub async fn inspect_modrinth_app(path: &Path) -> Result<PrismInfo> {
    let path = path.to_path_buf();
    blocking(move || inspect(&path)).await
}

/// Data folders of Modrinth App on this machine (native and, on Linux, Flatpak).
pub fn detect_roots() -> Vec<PathBuf> {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    let data = crate::paths::host_data_dir();
    detect_roots_in(home.as_deref(), data.as_deref())
}

fn detect_roots_in(home: Option<&Path>, data: Option<&Path>) -> Vec<PathBuf> {
    let flatpak = home
        .filter(|_| cfg!(target_os = "linux"))
        .map(|h| h.join(".var/app/com.modrinth.ModrinthApp/data"));
    data.map(Path::to_path_buf)
        .into_iter()
        .chain(flatpak)
        .map(|data| data.join("ModrinthApp"))
        .filter(|root| root.join(DB).is_file())
        .collect()
}

/// What is read of `app.db`.
#[derive(Debug, Default, PartialEq)]
struct Data {
    /// Where the instances are, if the person moved them.
    custom_dir: Option<PathBuf>,
    /// `None` if it has none of the tables known here.
    instances: Option<Vec<Row>>,
}

#[derive(Debug, Default, PartialEq)]
struct Row {
    /// Name of its folder in `profiles`.
    path: String,
    name: String,
    /// `installed`, or how far it got.
    stage: String,
    icon: Option<String>,
    mc: Option<String>,
    loader: Option<String>,
    loader_version: Option<String>,
    last_played: Option<i64>,
    playtime: u64,
    quarantined: bool,
    overrides: Overrides,
}

/// What the instance changes from the app's settings.
#[derive(Debug, Default, PartialEq)]
struct Overrides {
    memory_mb: Option<u32>,
    jvm_args: Option<Vec<String>>,
    size: Option<(u32, u32)>,
    fullscreen: bool,
    /// Environment variables or commands, which Shard does not have.
    others: bool,
}

fn text(v: &Value) -> Option<String> {
    v.text().map(str::to_owned)
}

fn seconds(v: &Value) -> u64 {
    v.int().and_then(|n| u64::try_from(n).ok()).unwrap_or(0)
}

fn strings(v: &Json) -> Option<Vec<String>> {
    let all = v.as_array()?.iter();
    all.map(|s| s.as_str().map(str::to_owned)).collect()
}

/// The arguments, without the memory ones (memory sets those). None = the app's.
fn jvm_args(v: &Json) -> Option<Vec<String>> {
    let args = strings(v).filter(|args| !args.is_empty())?;
    let memory = |a: &String| a.starts_with("-Xmx") || a.starts_with("-Xms");
    Some(args.into_iter().filter(|a| !memory(a)).collect())
}

fn above_zero(v: Option<u64>) -> Option<u32> {
    v.and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0)
}

fn read(db: &mut Db) -> io::Result<Data> {
    let settings = db.table("settings", &["custom_dir"], &[])?;
    let custom_dir = settings
        .and_then(|rows| text(rows.first()?.first()?))
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from);
    let instances = match read_instances(db)? {
        Some(rows) => Some(rows),
        None => read_profiles(db)?,
    };
    Ok(Data {
        custom_dir,
        instances,
    })
}

/// The tables since June 2026.
fn read_instances(db: &mut Db) -> io::Result<Option<Vec<Row>>> {
    let Some(instances) = db.table(
        "instances",
        &[
            "id",
            "path",
            "name",
            "install_stage",
            "applied_content_set_id",
        ],
        &[
            "icon_path",
            "last_played",
            "submitted_time_played",
            "recent_time_played",
        ],
    )?
    else {
        return Ok(None);
    };
    let sets = db.table(
        "instance_content_sets",
        &["id", "game_version", "loader"],
        &["loader_version"],
    )?;
    let sets: HashMap<_, _> = sets
        .into_iter()
        .flatten()
        .filter_map(|row| Some((text(&row[0])?, row)))
        .collect();
    let overrides = db.table(
        "instance_launch_overrides",
        &["instance_id", "overrides"],
        &[],
    )?;
    let mut overrides: HashMap<_, _> = overrides
        .into_iter()
        .flatten()
        .filter_map(|row| Some((text(&row[0])?, overrides_of(&row[1].json()?))))
        .collect();
    let quarantined = db.table("instance_quarantines", &["instance_id"], &[])?;
    let quarantined: HashSet<_> = quarantined
        .into_iter()
        .flatten()
        .filter_map(|row| text(&row[0]))
        .collect();
    let rows = instances.iter().filter_map(|row| {
        let id = text(&row[0])?;
        let set = text(&row[4]).and_then(|set| sets.get(&set));
        Some(Row {
            path: text(&row[1])?,
            name: text(&row[2]).unwrap_or_default(),
            stage: text(&row[3]).unwrap_or_default(),
            icon: text(&row[5]),
            mc: set.and_then(|s| text(&s[1])),
            loader: set.and_then(|s| text(&s[2])),
            loader_version: set.and_then(|s| text(&s[3])),
            last_played: row[6].int(),
            playtime: seconds(&row[7]).saturating_add(seconds(&row[8])),
            quarantined: quarantined.contains(&id),
            overrides: overrides.remove(&id).unwrap_or_default(),
        })
    });
    Ok(Some(rows.collect()))
}

/// The table until June 2026.
fn read_profiles(db: &mut Db) -> io::Result<Option<Vec<Row>>> {
    let profiles = db.table(
        "profiles",
        &[
            "path",
            "name",
            "install_stage",
            "game_version",
            "mod_loader",
        ],
        &[
            "mod_loader_version",
            "icon_path",
            "last_played",
            "submitted_time_played",
            "recent_time_played",
            "override_extra_launch_args",
            "override_mc_memory_max",
            "override_mc_game_resolution_x",
            "override_mc_game_resolution_y",
            "override_mc_force_fullscreen",
            "override_custom_env_vars",
            "override_hook_pre_launch",
            "override_hook_wrapper",
            "override_hook_post_exit",
        ],
    )?;
    let number = |v: &Value| above_zero(v.int().and_then(|n| u64::try_from(n).ok()));
    let row = |row: Vec<Value>| {
        let filled = |v: &Value| v.text().is_some_and(|t| !t.is_empty());
        let variables = row[15].json().and_then(|v| Some(!v.as_array()?.is_empty()));
        Some(Row {
            path: text(&row[0])?,
            name: text(&row[1]).unwrap_or_default(),
            stage: text(&row[2]).unwrap_or_default(),
            mc: text(&row[3]),
            loader: text(&row[4]),
            loader_version: text(&row[5]),
            icon: text(&row[6]),
            last_played: row[7].int(),
            playtime: seconds(&row[8]).saturating_add(seconds(&row[9])),
            quarantined: false,
            overrides: Overrides {
                jvm_args: row[10].json().and_then(|v| jvm_args(&v)),
                memory_mb: number(&row[11]),
                size: number(&row[12]).zip(number(&row[13])),
                fullscreen: row[14].int() == Some(1),
                others: variables == Some(true) || row[16..].iter().any(filled),
            },
        })
    };
    Ok(profiles.map(|rows| rows.into_iter().filter_map(row).collect()))
}

fn overrides_of(json: &Json) -> Overrides {
    let hooks = json.get("hooks").and_then(Json::as_object);
    let variables = json.get("custom_env_vars").and_then(Json::as_array);
    let size = |n: usize| above_zero(json.get("game_resolution")?.get(n)?.as_u64());
    Overrides {
        memory_mb: above_zero(json.get("memory").and_then(|m| m.get("maximum")?.as_u64())),
        jvm_args: json.get("extra_launch_args").and_then(jvm_args),
        size: size(0).zip(size(1)),
        fullscreen: json.get("force_fullscreen") == Some(&Json::Bool(true)),
        others: variables.is_some_and(|v| !v.is_empty())
            || hooks.is_some_and(|h| {
                h.values()
                    .any(|command| command.as_str().is_some_and(|c| !c.is_empty()))
            }),
    }
}

/// What `path` is of Modrinth App.
struct Place {
    /// The folder with `app.db`.
    root: PathBuf,
    /// Only the instance in this folder of `profiles`.
    only: Option<String>,
}

/// `path` can be `<root>`, `<root>/profiles` or `<root>/profiles/<folder>`.
fn split(path: &Path) -> Vec<(&Path, Option<String>)> {
    let is_profiles = |p: &Path| p.file_name() == Some(OsStr::new("profiles"));
    let mut all = vec![(path, None)];
    if let Some(parent) = path.parent() {
        if is_profiles(path) {
            all.push((parent, None));
        } else if is_profiles(parent)
            && let Some(root) = parent.parent()
        {
            all.push((root, Some(folder_name(path))));
        }
    }
    all
}

/// `installed` are the data folders of this machine: one can say that its instances are in `path`.
fn locate(path: &Path, installed: &[PathBuf]) -> Option<Place> {
    let splits = split(path);
    if let Some((root, only)) = splits.iter().find(|(root, _)| root.join(DB).is_file()) {
        return Some(Place {
            root: root.to_path_buf(),
            only: only.clone(),
        });
    }
    installed.iter().find_map(|root| {
        let custom = snapshot(&root.join(DB), read).ok()?.custom_dir?;
        let custom = fs::canonicalize(custom).ok()?;
        let (_, only) = splits
            .iter()
            .find(|(dir, _)| fs::canonicalize(dir).is_ok_and(|dir| dir == custom))?;
        Some(Place {
            root: root.clone(),
            only: only.clone(),
        })
    })
}

fn inspect(path: &Path) -> Result<PrismInfo> {
    inspect_in(path, &detect_roots())
}

fn inspect_in(path: &Path, installed: &[PathBuf]) -> Result<PrismInfo> {
    let meta = fs::metadata(path).map_err(|e| Error::io(path, e))?;
    if !meta.is_dir() {
        return Err(Error::InvalidPath(format!(
            "{} is not a folder",
            path.display()
        )));
    }
    let Some(Place { root, only }) = locate(path, installed) else {
        return Err(Error::InvalidInput(format!(
            "{} is neither the data folder of {LAUNCHER} nor one of its instances (no {DB})",
            path.display()
        )));
    };
    let db = root.join(DB);
    let data = snapshot(&db, read).map_err(|e| Error::io(&db, e))?;
    let rows = data.instances.ok_or_else(|| {
        let why = "it is from a version of Modrinth App that Shard does not know";
        Error::io(&db, io::Error::new(io::ErrorKind::Unsupported, why))
    })?;
    // Next to `app.db`, or where the person moved them. In that order: a copy of the whole folder
    // still names the original one.
    let moved = data.custom_dir.filter(|dir| !same_folder(dir, &root));
    let bases: Vec<PathBuf> = [Some(root), moved].into_iter().flatten().collect();

    let mut warnings = Warnings::default();
    if only.is_none() {
        unlisted(&bases, &rows, &mut warnings);
    }
    let mut instances: Vec<_> = rows
        .into_iter()
        .filter(|row| only.as_ref().is_none_or(|o| *o == row.path))
        .map(|row| instance(row, &bases))
        .collect();
    instances.sort_by(|a, b| a.folder.cmp(&b.folder));
    if instances.is_empty() && warnings.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{LAUNCHER} has no instance in {}",
            path.display()
        )));
    }
    Ok(PrismInfo {
        path: path.to_path_buf(),
        is_root: only.is_none(),
        instances,
        warnings,
    })
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// Says which folders with something inside `app.db` does not know: they can hold worlds.
fn unlisted(bases: &[PathBuf], rows: &[Row], warnings: &mut Warnings) {
    let known: HashSet<&OsStr> = rows.iter().map(|r| OsStr::new(&r.path)).collect();
    for base in bases {
        let Ok(entries) = fs::read_dir(base.join("profiles")) else {
            continue;
        };
        let mut names: Vec<_> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| ["saves", "mods"].iter().any(|d| e.path().join(d).is_dir()))
            .map(|e| e.file_name())
            .filter(|name| !known.contains(&**name))
            .collect();
        names.sort();
        for name in names {
            warnings.push(notice::modrinth_app_unlisted(name.display()));
        }
    }
}

fn instance(row: Row, bases: &[PathBuf]) -> PrismInstanceInfo {
    // One folder in `profiles`, not a way out of it.
    let mut parts = Path::new(&row.path).components();
    let inside = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(name)), None) if name == OsStr::new(&row.path)
    );
    let mut folders = bases
        .iter()
        .map(|base| (base, base.join("profiles").join(&row.path)));
    let found = folders.clone().find_map(|(base, dir)| {
        let meta = fs::symlink_metadata(&dir).ok().filter(|_| inside)?;
        Some((base, dir, meta))
    });
    let dir = match &found {
        Some((_, dir, _)) => dir.clone(),
        None if inside => folders.next_back().map(|(_, dir)| dir).unwrap_or_default(),
        None => bases.first().cloned().unwrap_or_default(),
    };
    let mut info = PrismInstanceInfo::new(&dir, &row.path);
    if !row.name.trim().is_empty() {
        info.name = row.name.trim().to_owned();
    }
    match &found {
        _ if !inside => info.unusable(notice::invalid_name_skipped(&row.path)),
        None => info.unusable(notice::instance_folder_missing(dir.display())),
        Some((.., meta)) if meta.is_symlink() => {
            info.unusable(notice::symlink_skipped(dir.display()));
        }
        Some((base, ..)) => {
            info.game_dir = Some(dir);
            info.shared_files = Some(base.join("synced-options"));
        }
    }
    if row.quarantined {
        info.unusable(notice::instance_quarantined(LAUNCHER));
    }
    if row.stage != "installed" {
        info.unusable(notice::instance_not_finished(LAUNCHER));
    }
    match game(row.mc, row.loader, row.loader_version) {
        Ok(game) => info.game = Some(game),
        Err(why) => info.unusable(why),
    }
    info.last_played = row.last_played.filter(|t| *t > 0);
    info.playtime_seconds = row.playtime;
    info.memory_mb = row.overrides.memory_mb;
    info.jvm_args = row.overrides.jvm_args;
    (info.width, info.height) = row.overrides.size.unzip();
    info.fullscreen = row.overrides.fullscreen;
    if row.overrides.others {
        info.notes
            .push(notice::launch_commands_left_out(&info.name));
    }
    if let Some(icon) = row.icon.filter(|i| !i.is_empty()) {
        match find_icon(Path::new(&icon), bases) {
            Ok(path) => info.icon = Some(path),
            Err(e) => info.notes.push(notice::icon_copy_failed(&info.name, e)),
        }
    }
    info
}

/// The icon the app keeps at `path`, also when its folder was copied to another place. Only from
/// its own folders.
fn find_icon(path: &Path, bases: &[PathBuf]) -> io::Result<PathBuf> {
    let name = path.file_name().unwrap_or_default();
    let kept = bases
        .iter()
        .flat_map(|base| ["caches/icons", "icons"].map(|dir| base.join(dir).join(name)));
    let inside = |p: &Path| {
        let real = fs::canonicalize(p)?;
        let ours = |base: &PathBuf| fs::canonicalize(base).is_ok_and(|b| real.starts_with(b));
        if bases.iter().any(ours) {
            local_image(&real).map(|()| real)
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    };
    let mut result = Err(io::ErrorKind::NotFound.into());
    // Before anything is opened: a path to another computer would already call it.
    let own = bases.iter().any(|base| path.starts_with(base));
    for candidate in own.then(|| path.to_path_buf()).into_iter().chain(kept) {
        result = inside(&candidate);
        if result.is_ok() {
            break;
        }
    }
    result
}

/// Minecraft version and loader of an instance; the reason if Shard cannot run it.
fn game(
    mc: Option<String>,
    loader: Option<String>,
    version: Option<String>,
) -> std::result::Result<GameVersion, Notice> {
    let mc = mc
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| notice::instance_no_minecraft(DB))?;
    let loader = match loader.as_deref().unwrap_or("vanilla") {
        "vanilla" => LoaderKind::Vanilla,
        "fabric" => LoaderKind::Fabric,
        "quilt" => LoaderKind::Quilt,
        "forge" => LoaderKind::Forge,
        "neoforge" => LoaderKind::NeoForge,
        other => return Err(notice::unknown_loader(other)),
    };
    let mut game = GameVersion {
        mc,
        loader,
        // `latest` and `stable` are the newest one, as here with none.
        loader_version: version.filter(|v| v.starts_with(|c: char| c.is_ascii_digit())),
        extra: Default::default(),
    };
    // A loader version that does not match this Minecraft is dropped: the newest one is used.
    if crate::loader::check_game(&game).is_err() {
        game.loader_version = None;
    }
    Ok(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_and_its_flatpak() {
        let dir = tempfile::tempdir().unwrap();
        let (home, data) = (dir.path(), dir.path().join(".local/share"));
        let detected = || detect_roots_in(Some(home), Some(&data));
        fs::create_dir_all(data.join("ModrinthApp")).unwrap();
        assert!(detected().is_empty(), "a folder without the database");
        let native = data.join("ModrinthApp");
        fs::write(native.join(DB), b"").unwrap();
        assert_eq!(detected(), std::slice::from_ref(&native));
        let flatpak = home.join(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp");
        fs::create_dir_all(&flatpak).unwrap();
        fs::write(flatpak.join(DB), b"").unwrap();
        let mut expected = vec![native];
        expected.extend(cfg!(target_os = "linux").then_some(flatpak));
        assert_eq!(detected(), expected);
    }
}
