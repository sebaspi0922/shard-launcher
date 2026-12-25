//! mcpelauncher (github.com/minecraft-linux, GPL-3.0): the Android version on Linux, and
//! mcpelauncher-swift (github.com/hugonote/mcpelauncher-swift, MIT) on macOS.
//!
//! Shard only detects them and opens the app the user already installed: downloading the APK
//! (with their Google account), the compatibility modules and the login are the app's
//! business. Shard does not call `mcpelauncher-client` or touch the PairIP protection.

use std::path::{Path, PathBuf};

use super::host::{Host, is_executable};
use super::{Detected, Handoff, Launch, Via, blockintosh, bol};

/// The Linux UI, which downloads the versions and launches the client.
pub const EXE: &str = "mcpelauncher-ui-qt";
pub const FLATPAK_ID: &str = "io.mrarm.mcpelauncher";
/// La app de mcpelauncher-swift (`Scripts/build-app-bundle.sh`).
pub const MAC_APP: &str = "Minecraft Bedrock Launcher.app";
pub const MAC_BUNDLE_ID: &str = "local.minecraft.bedrock.swiftlauncher";

pub async fn detect(host: &Host) -> Option<Detected> {
    match host.os {
        super::host::Os::Mac => detect_mac(host).await,
        _ => detect_linux(host).await,
    }
}

/// Flatpak from Flathub, the UI in the `PATH` or a loose AppImage in `~/Applications`.
/// The UI has no `--version`: the version is only known with the Flatpak.
async fn detect_linux(host: &Host) -> Option<Detected> {
    if let Some(flatpak) = host.which("flatpak")
        && let Some(info) = host.output(&flatpak, &["info", FLATPAK_ID]).await
    {
        return Some(Detected {
            path: PathBuf::from(FLATPAK_ID),
            version: bol::parse_flatpak_version(&info),
            via: Via::Flatpak,
            preview_version: None,
        });
    }
    if let Some(path) = host.which(EXE) {
        return Some(Detected {
            path,
            version: None,
            via: Via::Path,
            preview_version: None,
        });
    }
    let home = host.home.as_deref()?;
    [home.join("Applications"), home.join(".local/bin")]
        .iter()
        .find_map(|d| appimage_in(d))
        .map(|path| Detected {
            path,
            version: None,
            via: Via::AppImage,
            preview_version: None,
        })
}

/// The official one is `Minecraft_Bedrock_Launcher-…x86_64-v….AppImage`; also any other with
/// "mcpelauncher" in the name. One that cannot be run, as a browser leaves it, does not count.
fn appimage_in(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            (name.starts_with("minecraft_bedrock_launcher") || name.contains("mcpelauncher"))
                && name.ends_with(".appimage")
                && is_executable(p)
        })
        .collect();
    found.sort();
    found.pop()
}

async fn detect_mac(host: &Host) -> Option<Detected> {
    let path = host
        .applications
        .iter()
        .map(|d| d.join(MAC_APP))
        .find(|p| p.join("Contents/Info.plist").is_file())?;
    let version = blockintosh::version_of(host, &path).await;
    Some(Detected {
        path,
        version,
        via: Via::App,
        preview_version: None,
    })
}

/// Opens the app as it is: it chooses the version and asks for the account.
pub fn launch(host: &Host, d: &Detected) -> Launch {
    Launch::Handoff(match d.via {
        Via::Flatpak => Handoff::Program(
            host.which("flatpak").unwrap_or_else(|| "flatpak".into()),
            vec!["run".into(), FLATPAK_ID.into()],
        ),
        Via::App => Handoff::App(d.path.clone()),
        _ => Handoff::Program(d.path.clone(), Vec::new()),
    })
}

/// mcpelauncher data folder on Linux (the Flatpak's, if that is the one in use). On macOS it
/// is not known.
pub fn data_dir(host: &Host, d: Option<&Detected>) -> Option<PathBuf> {
    let home = host.home.as_deref()?;
    match (host.os, d.map(|d| d.via)) {
        (super::host::Os::Mac, _) => None,
        (_, Some(Via::Flatpak)) => Some(
            home.join(".var/app")
                .join(FLATPAK_ID)
                .join("data/mcpelauncher"),
        ),
        _ => Some(
            host.xdg_data_home
                .clone()
                .unwrap_or_else(|| home.join(".local/share"))
                .join("mcpelauncher"),
        ),
    }
}

/// Worlds on Linux: `<datos>/games/com.mojang/minecraftWorlds` (according to the project's
/// wiki; not verified with the game installed). On macOS it is not known.
pub fn worlds_dir(host: &Host, d: Option<&Detected>) -> Option<PathBuf> {
    Some(data_dir(host, d)?.join("games/com.mojang/minecraftWorlds"))
}
