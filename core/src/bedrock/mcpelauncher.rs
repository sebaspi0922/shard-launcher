//! mcpelauncher (github.com/minecraft-linux, GPL-3.0): la versión de Android en Linux, y
//! mcpelauncher-swift (github.com/hugonote/mcpelauncher-swift, MIT) en macOS.
//!
//! Shard solo los detecta y abre la app que el usuario ya instaló: la descarga de la APK
//! (con su cuenta de Google), los módulos de compatibilidad y el inicio de sesión son cosa
//! de la app. Shard no llama a `mcpelauncher-client` ni toca la protección PairIP.

use std::path::{Path, PathBuf};

use super::host::Host;
use super::{Detected, Handoff, Launch, Via, blockintosh, bol};

/// La UI de Linux, que baja las versiones y lanza el cliente.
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

/// Flatpak de Flathub, la UI en el `PATH` o un AppImage suelto en `~/Applications`.
/// La UI no tiene `--version`: la versión solo se sabe con el Flatpak.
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

/// `Mcpelauncher-…x86_64.AppImage` y parecidos.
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
            name.contains("mcpelauncher") && name.ends_with(".appimage") && p.is_file()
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

/// Abre la app tal cual: ella elige la versión y pide la cuenta.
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

/// Carpeta de datos de mcpelauncher en Linux (la del Flatpak, si es el que se usa). En macOS
/// no se sabe.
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

/// Mundos en Linux: `<datos>/games/com.mojang/minecraftWorlds` (según la wiki del proyecto;
/// no verificado con el juego instalado). En macOS no se sabe.
pub fn worlds_dir(host: &Host, d: Option<&Detected>) -> Option<PathBuf> {
    Some(data_dir(host, d)?.join("games/com.mojang/minecraftWorlds"))
}
