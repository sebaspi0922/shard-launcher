//! Importer for the instances of the CurseForge app: `Instances/<folder>/minecraftinstance.json`,
//! with the game in the instance folder itself.
//!
//! Read-only on the origin and without the CurseForge API: the mods are already on the disk. Of
//! `minecraftinstance.json` only the fields of [`RawInstance`] are read, and of the app's settings
//! (`storage.json`) only the folder it uses. The copy and the plan are the Prism importer's
//! (`super::prism`).
//!
//! The format has no version. The fields were checked in files the app wrote from 2016 (Curse)
//! to December 2026.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value as Json;

use super::common::{MAX_META_BYTES, local_image, read_capped, split_jvm_args};
use super::prism::{
    PrismImport, PrismInfo, PrismInstanceInfo, PrismReport, Source, folder_name, instance_folders,
    left_out, look_in, some_open,
};
use crate::content::modpack::{loader_part, parse_cf_loader};
use crate::fsutil::blocking;
use crate::instance::{GameVersion, LoaderKind};
use crate::launcher::Core;
use crate::notice::{self, Notice, Warnings};
use crate::{Error, Result};

/// Value of `imported_from.kind` for instances that come from the CurseForge app.
pub const IMPORT_KIND: &str = "curseforge";

const LAUNCHER: &str = "CurseForge";
const META: &str = "minecraftinstance.json";
/// Largest [`META`] that is read. It grows with each mod, and in the old ones a lot.
const MAX_INSTANCE_BYTES: u64 = 64 * 1024 * 1024;

const CURSEFORGE: Source = Source {
    kind: IMPORT_KIND,
    inspect,
    skip: &[META, ".curseclient"],
};

impl Core {
    /// Imports instances of the CurseForge app (copies the game as is). It is idempotent: those
    /// already imported are skipped unless `force`.
    pub async fn import_curseforge(&self, opts: &PrismImport) -> Result<PrismReport> {
        self.import_instances(CURSEFORGE, opts).await
    }
}

/// Examines a single instance (with `minecraftinstance.json`), the folder of the app (with
/// `Instances/`) or the one with the instances.
pub async fn inspect_curseforge(path: &Path) -> Result<PrismInfo> {
    let path = path.to_path_buf();
    blocking(move || inspect(&path)).await
}

/// Folders of the CurseForge app on this machine that hold instances: the one the person chose in
/// its settings and the default ones.
pub fn detect_roots() -> Vec<PathBuf> {
    let dirs = directories::UserDirs::new();
    let home = dirs.as_ref().map(|d| d.home_dir().to_path_buf());
    // Its name can be in another language.
    let documents = dirs.as_ref().and_then(|d| d.document_dir());
    detect_roots_in(chosen_root(), home.as_deref(), documents)
}

fn detect_roots_in(
    chosen: Option<PathBuf>,
    home: Option<&Path>,
    documents: Option<&Path>,
) -> Vec<PathBuf> {
    let default = Path::new("curseforge").join("minecraft");
    let candidates = chosen
        .into_iter()
        .chain(home.map(|h| h.join(&default)))
        .chain(home.map(|h| h.join("Documents").join(&default)))
        .chain(documents.map(|d| d.join(&default)));
    let mut seen = Vec::new();
    candidates
        .filter(|root| root.join("Instances").is_dir())
        .filter(|root| {
            let real = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            let new = !seen.contains(&real);
            seen.push(real);
            new
        })
        .collect()
}

/// The folder chosen in the app's settings. On Windows the app that comes with Overwolf says it in
/// the registry.
fn chosen_root() -> Option<PathBuf> {
    let settings = directories::BaseDirs::new()
        .map(|d| d.config_dir().join("CurseForge").join("storage.json"));
    #[cfg(windows)]
    let from_registry = registry_root();
    #[cfg(not(windows))]
    let from_registry = None;
    from_registry.or_else(|| {
        let bytes = read_capped(&settings?, MAX_META_BYTES).ok()?;
        minecraft_root(&bytes)
    })
}

/// `minecraftRoot` in a `storage.json`. Its `minecraft-settings` is JSON inside a text.
fn minecraft_root(storage: &[u8]) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Storage {
        #[serde(rename = "minecraft-settings")]
        minecraft: Json,
    }
    let settings = match serde_json::from_slice::<Storage>(storage).ok()?.minecraft {
        Json::String(text) => serde_json::from_str(&text).ok()?,
        other => other,
    };
    let root = PathBuf::from(settings.get("minecraftRoot")?.as_str()?.trim());
    root.is_absolute().then_some(root)
}

#[cfg(windows)]
fn registry_root() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::w;
    let mut value = vec![0u16; 4096];
    let mut bytes = (value.len() * 2) as u32;
    // SAFETY: the names end in zero and `bytes` is the size of `value`.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Overwolf\CurseForge"),
            w!("minecraft_root"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let end = value.iter().position(|c| *c == 0)?;
    let root = PathBuf::from(String::from_utf16_lossy(&value[..end]).trim());
    (code == 0 && root.is_absolute()).then_some(root)
}

fn inspect(path: &Path) -> Result<PrismInfo> {
    let meta = fs::metadata(path).map_err(|e| Error::io(path, e))?;
    if !meta.is_dir() {
        return Err(Error::InvalidPath(format!(
            "{} is not a folder",
            path.display()
        )));
    }
    let mut warnings = Warnings::default();
    if path.join(META).is_file() {
        return Ok(PrismInfo {
            path: path.to_path_buf(),
            is_root: false,
            instances: vec![read_instance(path, &folder_name(path))],
            warnings,
        });
    }
    // The folder of the app, the one it is in (`curseforge/`) or the one with the instances.
    let list_dir = [path.join("Instances"), path.join("minecraft/Instances")]
        .into_iter()
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| path.to_path_buf());
    let names = instance_folders(&list_dir, META, b".", &mut warnings)?;
    let left_out = left_out(path, &list_dir, &warnings);
    let mut instances = Vec::new();
    for name in names {
        let dir = list_dir.join(&name);
        match look_in(&dir, &name, META, read_instance) {
            Some(info) => instances.push(info),
            None => warnings.push(notice::curseforge_no_instance_json(&name)),
        }
    }
    // With some left out, the report is what says which.
    if !left_out {
        some_open(&instances)?;
    }
    if instances.is_empty() && !left_out {
        return Err(Error::InvalidInput(format!(
            "{} is neither a CurseForge instance nor its folder (no {META} or Instances/)",
            path.display()
        )));
    }
    Ok(PrismInfo {
        path: path.to_path_buf(),
        is_root: true,
        instances,
        warnings,
    })
}

/// `minecraftinstance.json`: only what is imported.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawInstance {
    name: Option<String>,
    game_version: Option<String>,
    base_mod_loader: Option<RawLoader>,
    is_memory_override: bool,
    /// In MB. Without `isMemoryOverride` it is only a copy of the app's.
    allocated_memory: Option<f64>,
    java_args_override: Option<String>,
    /// Anywhere on the disk.
    profile_image_path: Option<String>,
    /// `0001-01-01T00:00:00` if it was never opened.
    last_played: Option<String>,
    /// In milliseconds. The files from before 2025 do not have it.
    time_played: Option<f64>,
    /// Only their number is looked at.
    installed_addons: Option<Vec<serde::de::IgnoredAny>>,
    manifest: Option<RawManifest>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawLoader {
    /// `forge-47.2.0`, `neoforge-21.1.206`, `fabric-0.18.4-1.19`. With a capital in Curse's.
    #[serde(alias = "Name")]
    name: Option<String>,
    #[serde(rename = "minecraftVersion", alias = "MinecraftVersion")]
    minecraft_version: Option<String>,
}

/// The modpack it was made from.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawManifest {
    files: Option<Vec<serde::de::IgnoredAny>>,
}

fn read_instance(dir: &Path, folder: &str) -> PrismInstanceInfo {
    let mut info = PrismInstanceInfo::new(dir, folder);
    // The game lives in the instance folder itself.
    info.game_dir = Some(dir.to_path_buf());
    let raw = match read_capped(&dir.join(META), MAX_INSTANCE_BYTES) {
        Ok(bytes) => {
            let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            match serde_json::from_slice::<RawInstance>(json) {
                Ok(raw) => raw,
                Err(e) => {
                    info.unusable(notice::instance_file_invalid(META, e));
                    return info;
                }
            }
        }
        Err(e) => {
            info.unreadable(notice::instance_file_unreadable(META, &e), &e);
            return info;
        }
    };
    apply(&mut info, raw);
    info
}

fn apply(info: &mut PrismInstanceInfo, raw: RawInstance) {
    if let Some(name) = raw.name.as_deref().map(str::trim)
        && !name.is_empty()
    {
        info.name = name.to_owned();
    }
    // Out of range they become 0 or the largest one, never a wrong number.
    info.memory_mb = raw
        .allocated_memory
        .filter(|_| raw.is_memory_override)
        .map(|mb| mb as u32)
        .filter(|mb| *mb > 0);
    info.jvm_args = raw.java_args_override.as_deref().and_then(split_jvm_args);
    info.last_played = raw.last_played.as_deref().and_then(unix_seconds);
    info.playtime_seconds = raw.time_played.map_or(0, |ms| (ms / 1000.0) as u64);
    if let Some(icon) = raw.profile_image_path.filter(|p| !p.trim().is_empty()) {
        let icon = PathBuf::from(icon);
        match local_image(&icon) {
            Ok(()) => info.icon = Some(icon),
            Err(e) => info.notes.push(notice::icon_copy_failed(&info.name, e)),
        }
    }
    match game(raw.game_version, raw.base_mod_loader) {
        Ok(game) => info.game = Some(game),
        Err(reason) => info.unusable(reason),
    }
    // It lists the mods of the pack before it downloads them.
    let has = |list: Option<Vec<_>>| list.is_some_and(|l| !l.is_empty());
    if has(raw.manifest.and_then(|m| m.files))
        && !has(raw.installed_addons)
        && !has_files(&info.dir.join("mods"))
    {
        info.unusable(notice::instance_not_finished(LAUNCHER));
    }
}

fn has_files(dir: &Path) -> bool {
    match fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// Minecraft version and loader of an instance; the reason if Shard cannot run it.
fn game(mc: Option<String>, loader: Option<RawLoader>) -> std::result::Result<GameVersion, Notice> {
    let filled = |v: Option<String>| {
        v.map(|v| v.trim().to_owned())
            .filter(|v: &String| !v.is_empty())
    };
    let loader = loader.unwrap_or_default();
    let mc = filled(mc)
        .or_else(|| filled(loader.minecraft_version))
        .ok_or_else(|| notice::instance_no_minecraft(META))?;
    let (loader, loader_version) = match filled(loader.name) {
        None => (LoaderKind::Vanilla, None),
        Some(name) => {
            let (kind, version) =
                parse_cf_loader(&name).ok_or_else(|| notice::unknown_loader(&name))?;
            (kind, filled(Some(without_minecraft(&mc, &version))))
        }
    };
    let mut game = GameVersion {
        mc,
        loader,
        loader_version,
        extra: Default::default(),
    };
    // A loader version that does not match this Minecraft is dropped: the newest one is used.
    if crate::loader::check_game(&game).is_err() {
        game.loader_version = None;
    }
    Ok(game)
}

/// A loader version without the Minecraft one, which Fabric's and Quilt's have at the end.
fn without_minecraft(mc: &str, version: &str) -> String {
    let version = loader_part(mc, version);
    let bare = version.strip_suffix(mc).and_then(|v| v.strip_suffix('-'));
    bare.unwrap_or(&version).to_owned()
}

/// Seconds since 1970 of `2026-12-13T01:49:05.866Z` or `2022-01-03T17:00:21.5-05:00`. `None` if it
/// is not a date, or is from before.
fn unix_seconds(date: &str) -> Option<i64> {
    let number = |at: std::ops::Range<usize>| {
        let digits = date.get(at)?;
        let all = digits.bytes().all(|b| b.is_ascii_digit());
        all.then(|| digits.parse::<i64>().ok()).flatten()
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let zone = date[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes() {
        [] | [b'Z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let at = date.len() - 5;
            let minutes = number(at..at + 2)? * 60 + number(at + 3..at + 5)?;
            if *sign == b'-' { -minutes } else { minutes }
        }
        _ => return None,
    };
    // Days since 1970, with the years starting in March.
    let year = if month > 2 { year } else { year - 1 };
    let days =
        365 * year + year / 4 - year / 100 + year / 400 + (153 * ((month + 9) % 12) + 2) / 5 + day
            - 1
            - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset * 60;
    (seconds > 0).then_some(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loader(name: &str) -> Option<RawLoader> {
        Some(RawLoader {
            name: Some(name.into()),
            minecraft_version: None,
        })
    }

    #[test]
    fn the_loader_is_in_its_name() {
        for (mc, name, kind, version) in [
            ("1.16.5", "forge-36.2.22", LoaderKind::Forge, "36.2.22"),
            (
                "1.7.10",
                "forge-10.13.4.1614",
                LoaderKind::Forge,
                "10.13.4.1614",
            ),
            (
                "1.21.1",
                "neoforge-21.1.206",
                LoaderKind::NeoForge,
                "21.1.206",
            ),
            (
                "1.20.1",
                "neoforge-1.20.1-47.1.106",
                LoaderKind::NeoForge,
                "47.1.106",
            ),
            ("1.19", "fabric-0.18.4-1.19", LoaderKind::Fabric, "0.18.4"),
            ("1.20.1", "quilt-0.26.0-1.20.1", LoaderKind::Quilt, "0.26.0"),
        ] {
            let g = game(Some(mc.into()), loader(name)).unwrap();
            assert_eq!(
                (g.loader, g.loader_version.as_deref()),
                (kind, Some(version)),
                "{name}"
            );
        }
        let vanilla = game(Some("1.21.1".into()), None).unwrap();
        assert_eq!(vanilla.loader, LoaderKind::Vanilla);
        // NeoForge of another Minecraft: the newest one instead.
        let g = game(Some("1.21.4".into()), loader("neoforge-21.1.77")).unwrap();
        assert_eq!((g.loader, g.loader_version), (LoaderKind::NeoForge, None));
        for unknown in ["liteloader-1.12.2", "forge"] {
            let why = game(Some("1.12.2".into()), loader(unknown)).unwrap_err();
            assert_eq!(why.kind, "unknown_loader");
        }
        let why = game(Some(" ".into()), None).unwrap_err();
        assert_eq!(why.kind, "instance_no_minecraft");
    }

    /// The app writes in it all it knows of each mod, and hundreds of them take many MB.
    #[test]
    fn the_file_of_a_large_pack_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let read = |scans: u64| {
            let mut json = br#"{"name":"Big","gameVersion":"1.12.2","cachedScans":[""#.to_vec();
            json.resize(json.len() + scans as usize, b'x');
            json.extend_from_slice(br#""]}"#);
            fs::write(tmp.path().join(META), json).unwrap();
            read_instance(tmp.path(), "big")
        };
        let info = read(MAX_META_BYTES);
        assert_eq!((&*info.name, info.unusable_reason), ("Big", None));
        let why = read(MAX_INSTANCE_BYTES).unusable_notice.unwrap();
        assert_eq!(why.kind, "instance_file_unreadable");
    }

    #[test]
    fn dates_of_the_app() {
        assert_eq!(unix_seconds("1970-01-02T00:00:00Z"), Some(86_400));
        assert_eq!(
            unix_seconds("2026-12-13T01:49:05.866Z"),
            Some(1_797_126_545)
        );
        assert_eq!(
            unix_seconds("2022-01-03T17:00:21.5415483-05:00"),
            unix_seconds("2022-01-03T22:00:21Z")
        );
        assert_eq!(unix_seconds("2024-02-29T00:00:00"), Some(1_709_164_800));
        for none in [
            "0001-01-01T00:00:00",
            "",
            "ayer",
            "2026-13-01T00:00:00Z",
            "2026-12-13T01:49:05 cet",
            "2026-12-13é01:49:05Z",
        ] {
            assert_eq!(unix_seconds(none), None, "{none}");
        }
    }

    #[test]
    fn the_folder_of_its_settings_goes_first_and_none_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let find = |chosen| detect_roots_in(chosen, Some(home), Some(&home.join("Documents")));
        assert!(find(None).is_empty());
        let default = home.join("curseforge/minecraft");
        let documents = home.join("Documents/curseforge/minecraft");
        let moved = home.join("games/cf");
        for root in [&default, &documents, &moved] {
            fs::create_dir_all(root.join("Instances")).unwrap();
        }
        assert_eq!(find(None), [default.clone(), documents.clone()]);
        let storage = serde_json::json!({
            "session": "SECRET",
            "minecraft-settings": serde_json::json!({"minecraftRoot": moved}).to_string(),
        });
        let chosen = minecraft_root(storage.to_string().as_bytes());
        assert_eq!(chosen.as_deref(), Some(&*moved));
        assert_eq!(find(chosen), [moved, default.clone(), documents.clone()]);
        assert_eq!(find(Some(default.clone())), [default, documents]);
        for none in ["", "{}", r#"{"minecraft-settings":"{"}"#] {
            assert_eq!(minecraft_root(none.as_bytes()), None);
        }
        let relative = br#"{"minecraft-settings":{"minecraftRoot":"cf"}}"#;
        assert_eq!(minecraft_root(relative), None);
    }
}
