//! Importer for ATLauncher instances: `instances/<folder>/instance.json`, with the game in the
//! instance folder itself.
//!
//! Read-only on the origin. Of `instance.json` only the Minecraft version (`id`) and
//! `launcher.{name,loaderVersion,maximumMemory,javaArguments}` are read; the rest (the account
//! it last used, among others) is discarded, and the file itself is not copied. The copy and
//! the plan are the Prism importer's (`super::prism`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::common::{MAX_META_BYTES, read_capped, split_jvm_args};
use super::prism::{PrismImport, PrismInfo, PrismInstanceInfo, PrismReport, Source, folder_name};
use crate::fsutil::blocking;
use crate::instance::{GameVersion, LoaderKind};
use crate::launcher::Core;
use crate::notice::{self, Warnings};
use crate::{Error, Result};

/// Value of `imported_from.kind` for instances that come from ATLauncher.
pub const IMPORT_KIND: &str = "atlauncher";

const ATLAUNCHER: Source = Source {
    kind: IMPORT_KIND,
    inspect,
    skip: &["instance.json"],
};

impl Core {
    /// Imports ATLauncher instances (copies the game as is). Idempotent like the Prism one:
    /// those already imported are skipped unless `force`.
    pub async fn import_atlauncher(&self, opts: &PrismImport) -> Result<PrismReport> {
        self.import_instances(ATLAUNCHER, opts).await
    }
}

/// Examines a single instance (with `instance.json`) or an ATLauncher root (with
/// `instances/`).
pub async fn inspect_atlauncher(path: &Path) -> Result<PrismInfo> {
    let path = path.to_path_buf();
    blocking(move || inspect(&path)).await
}

/// ATLauncher data folders found on this machine. The native launcher keeps its data next to
/// its jar, which cannot be guessed; the Flatpak one uses `~/.var/app/<id>/data` (unless
/// `CUSTOM_DIR` moves it).
pub fn detect_roots() -> Vec<PathBuf> {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    detect_roots_in(home.as_deref())
}

fn detect_roots_in(home: Option<&Path>) -> Vec<PathBuf> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    home.map(|h| h.join(".var/app/com.atlauncher.ATLauncher/data"))
        .filter(|root| root.join("instances").is_dir())
        .into_iter()
        .collect()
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
    if path.join("instance.json").is_file() {
        return Ok(PrismInfo {
            path: path.to_path_buf(),
            is_root: false,
            instances: vec![read_instance(path, &folder_name(path))],
            warnings,
        });
    }
    let list_dir = if path.join("instances").is_dir() {
        path.join("instances")
    } else {
        path.to_path_buf()
    };
    let mut names: Vec<String> = fs::read_dir(&list_dir)
        .map_err(|e| Error::io(&list_dir, e))?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    let mut instances = Vec::new();
    for name in names {
        let dir = list_dir.join(&name);
        if dir.join("instance.json").is_file() {
            instances.push(read_instance(&dir, &name));
        } else {
            warnings.push(notice::atlauncher_no_instance_json(&name));
        }
    }
    if instances.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{} is neither an ATLauncher instance nor its data folder (no instance.json or instances/)",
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

/// `instance.json`: only what is imported.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawInstance {
    id: Option<String>,
    launcher: RawLauncher,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawLauncher {
    name: Option<String>,
    loader_version: Option<RawLoader>,
    maximum_memory: Option<u32>,
    java_arguments: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawLoader {
    #[serde(rename = "type")]
    kind: String,
    version: Option<String>,
}

fn read_instance(dir: &Path, folder: &str) -> PrismInstanceInfo {
    let mut info = PrismInstanceInfo {
        dir: dir.to_path_buf(),
        folder: folder.to_owned(),
        name: folder.to_owned(),
        icon_key: None,
        game: None,
        // The game lives in the instance folder itself.
        game_dir: Some(dir.to_path_buf()),
        memory_mb: None,
        jvm_args: None,
        width: None,
        height: None,
        last_played: None,
        playtime_seconds: 0,
        unusable_reason: None,
    };
    let raw = match read_capped(&dir.join("instance.json"), MAX_META_BYTES) {
        Ok(bytes) => match serde_json::from_slice::<RawInstance>(&bytes) {
            Ok(raw) => raw,
            Err(e) => {
                info.unusable_reason = Some(format!("invalid instance.json: {e}"));
                return info;
            }
        },
        Err(e) => {
            info.unusable_reason = Some(format!("unreadable instance.json: {e}"));
            return info;
        }
    };
    if let Some(name) = raw.launcher.name.as_deref().map(str::trim)
        && !name.is_empty()
    {
        info.name = name.to_owned();
    }
    info.memory_mb = raw.launcher.maximum_memory.filter(|m| *m > 0);
    info.jvm_args = raw
        .launcher
        .java_arguments
        .as_deref()
        .and_then(split_jvm_args);
    match game(raw.id, raw.launcher.loader_version) {
        Ok(game) => info.game = Some(game),
        Err(reason) => info.unusable_reason = Some(reason),
    }
    info
}

/// Minecraft version and loader of an instance; the reason if Shard cannot run it.
fn game(id: Option<String>, loader: Option<RawLoader>) -> std::result::Result<GameVersion, String> {
    let mc = id
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or("instance.json has no Minecraft version")?;
    let (loader, loader_version) = match loader {
        None => (LoaderKind::Vanilla, None),
        Some(l) => {
            let kind = match l.kind.to_ascii_lowercase().as_str() {
                "fabric" => LoaderKind::Fabric,
                "quilt" => LoaderKind::Quilt,
                "forge" => LoaderKind::Forge,
                "neoforge" => LoaderKind::NeoForge,
                _ => return Err(format!("loader {:?} is not supported", l.kind)),
            };
            (kind, l.version.filter(|v| !v.trim().is_empty()))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn escribir(path: &Path, contenido: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contenido).unwrap();
    }

    #[test]
    fn el_flatpak_solo_cuenta_con_instancias() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        assert!(detect_roots_in(Some(home)).is_empty());
        let root = home.join(".var/app/com.atlauncher.ATLauncher/data");
        escribir(&root.join("instances/Uno/instance.json"), "{}");
        let found = detect_roots_in(Some(home));
        if cfg!(target_os = "linux") {
            assert_eq!(found, [root]);
        } else {
            assert!(found.is_empty());
        }
    }

    #[test]
    fn loaders_que_shard_no_lanza_no_se_importan() {
        let loader = |kind: &str, version: &str| {
            Some(RawLoader {
                kind: kind.into(),
                version: Some(version.into()),
            })
        };
        let g = game(Some("1.20.1".into()), loader("Forge", "47.2.0")).unwrap();
        assert_eq!(
            (g.loader, g.loader_version.as_deref()),
            (LoaderKind::Forge, Some("47.2.0"))
        );
        assert_eq!(
            game(Some("1.21.1".into()), None).unwrap().loader,
            LoaderKind::Vanilla
        );
        // NeoForge of another Minecraft: the newest one instead.
        let g = game(Some("1.21.4".into()), loader("NeoForge", "21.1.77")).unwrap();
        assert_eq!((g.loader, g.loader_version), (LoaderKind::NeoForge, None));
        for kind in ["LegacyFabric", "Paper", "Purpur"] {
            assert!(
                game(Some("1.20.1".into()), loader(kind, "1")).is_err(),
                "{kind}"
            );
        }
        assert!(game(None, None).is_err());
    }
}
