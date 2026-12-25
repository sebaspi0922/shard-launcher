//! Minecraft for Windows from the Microsoft Store (GDK game). Shard only opens it, like a
//! click on its icon: no sideloading and no touching the exe (which is encrypted on disk).
//!
//! - Detect: the `Microsoft.MinecraftUWP` and `Microsoft.MinecraftWindowsBeta` (Preview)
//!   packages with a single `Get-AppxPackage`, which gives their version and their
//!   `InstallLocation`. A package without a folder (or with one that does not exist) counts
//!   as not installed. Each instance asks for its channel: `preview` opens Preview and the
//!   others, Minecraft.
//! - Open: `minecraft:` (`minecraft-preview:`) with `ShellExecuteW`; if Windows does not
//!   accept it, `shell:AppsFolder\<familia>!Game`.
//! - Version: whichever the Store has.

use std::path::{Path, PathBuf};

use super::host::Host;
use super::{
    Detected, Handoff, Launch, NOT_INSTALLED, PREVIEW, PREVIEW_STORE_PRODUCT_ID, STORE_PRODUCT_ID,
    Via,
};
use crate::instance::Instance;
use crate::notice::{self, Notice};
use crate::{Error, Result};

pub const PACKAGE: &str = "Microsoft.MinecraftUWP";
pub const FAMILY: &str = "Microsoft.MinecraftUWP_8wekyb3d8bbwe";
pub const PREVIEW_PACKAGE: &str = "Microsoft.MinecraftWindowsBeta";
pub const PREVIEW_FAMILY: &str = "Microsoft.MinecraftWindowsBeta_8wekyb3d8bbwe";

/// A Store package as Windows sees it. The order is used to keep the best of several
/// registrations of the same package.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Package {
    Missing,
    /// Registered, but without `InstallLocation` or with one that does not exist (broken
    /// installation or on a removed drive).
    Broken,
    /// The version is the package's, as it is (it is not interpreted).
    Installed(String),
}

impl Package {
    pub fn is_installed(&self) -> bool {
        matches!(self, Package::Installed(_))
    }

    fn version(&self) -> Option<String> {
        match self {
            Package::Installed(v) => Some(v.clone()),
            _ => None,
        }
    }
}

/// Both channels: Minecraft and Preview are installed separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packages {
    pub release: Package,
    pub preview: Package,
}

impl Packages {
    /// What was detected: Minecraft if it is there and, if not, Preview. `None` if there is
    /// neither.
    pub fn detected(&self) -> Option<Detected> {
        let family = if self.release.is_installed() {
            FAMILY
        } else if self.preview.is_installed() {
            PREVIEW_FAMILY
        } else {
            return None;
        };
        Some(Detected {
            path: PathBuf::from(family),
            version: self.release.version(),
            via: Via::Store,
            preview_version: self.preview.version(),
        })
    }

    /// Warning about registered packages whose files are missing.
    pub fn warning(&self) -> Option<Notice> {
        let roto = |p: &Package| *p == Package::Broken;
        match (roto(&self.release), roto(&self.preview)) {
            (true, true) => Some(notice::store_packages_broken()),
            (true, false) => Some(notice::store_package_broken("Minecraft")),
            (false, true) => Some(notice::store_package_broken("Minecraft Preview")),
            (false, false) => None,
        }
    }
}

/// `nombre|versión|carpeta` per package, as [`probe`] prints them.
pub(super) fn parse(out: &str) -> Packages {
    let mut found = Packages {
        release: Package::Missing,
        preview: Package::Missing,
    };
    // PowerShell 5 may open the output in UTF-8 with a BOM, which `trim` does not remove.
    for line in out.trim_start_matches('\u{feff}').lines() {
        let mut parts = line.trim().splitn(3, '|');
        let (Some(name), Some(version), Some(location)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let slot = match name.trim() {
            PACKAGE => &mut found.release,
            PREVIEW_PACKAGE => &mut found.preview,
            _ => continue,
        };
        let (version, location) = (version.trim(), location.trim());
        let package = if !version.is_empty() && !location.is_empty() && Path::new(location).is_dir()
        {
            Package::Installed(version.to_owned())
        } else {
            Package::Broken
        };
        *slot = std::mem::replace(slot, Package::Missing).max(package);
    }
    found
}

/// State of both packages with a single call to PowerShell. Without PowerShell, or if it
/// does not answer, there is none.
pub async fn probe(host: &Host) -> Packages {
    let missing = Packages {
        release: Package::Missing,
        preview: Package::Missing,
    };
    let Some(ps) = host.which("powershell").or_else(|| host.which("pwsh")) else {
        return missing;
    };
    // Explicit UTF-8: a path with accents must not pass for "broken".
    let script = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
         Get-AppxPackage -Name {PACKAGE},{PREVIEW_PACKAGE} | ForEach-Object \
         {{ \"$($_.Name)|$($_.Version)|$($_.InstallLocation)\" }}"
    );
    match host
        .output(
            &ps,
            &["-NoProfile", "-NonInteractive", "-Command", script.as_str()],
        )
        .await
    {
        Some(out) => parse(&out),
        None => missing,
    }
}

/// The game (or, if only Preview is there, Preview).
pub async fn detect(host: &Host) -> Option<Detected> {
    probe(host).await.detected()
}

/// Ficha de la Store de Minecraft o de Minecraft Preview.
pub fn store_uri(preview: bool) -> String {
    let id = if preview {
        PREVIEW_STORE_PRODUCT_ID
    } else {
        STORE_PRODUCT_ID
    };
    format!("ms-windows-store://pdp/?productid={id}")
}

/// What was detected, if the instance has its channel: `preview` asks for Preview and the
/// others for Minecraft. If it is missing, the error carries that channel's listing.
pub async fn detect_for(host: &Host, instance: &Instance) -> Result<Detected> {
    let preview = instance.game.mc == PREVIEW;
    let found = probe(host).await;
    let has = if preview {
        &found.preview
    } else {
        &found.release
    };
    match found.detected().filter(|_| has.is_installed()) {
        Some(d) => Ok(d),
        None => Err(Error::InvalidInput(format!(
            "{} {NOT_INSTALLED} or its files are missing. \
             Install or reinstall it from the Microsoft Store: {}",
            if preview {
                "Minecraft Preview"
            } else {
                "Minecraft"
            },
            store_uri(preview)
        ))),
    }
}

/// `minecraft:` and, if it does not accept it, the app by its AppId.
pub fn launch(instance: &Instance) -> Launch {
    let (uri, family) = if instance.game.mc == PREVIEW {
        ("minecraft-preview:", PREVIEW_FAMILY)
    } else {
        ("minecraft:", FAMILY)
    };
    Launch::Handoff(Handoff::Uri(vec![
        uri.to_owned(),
        format!("shell:AppsFolder\\{family}!Game"),
    ]))
}

/// `%APPDATA%\Minecraft Bedrock` (Preview: `Minecraft Bedrock Preview`). Only if it exists.
pub fn worlds_dir(host: &Host, instance: &Instance) -> Option<PathBuf> {
    let name = if instance.game.mc == PREVIEW {
        "Minecraft Bedrock Preview"
    } else {
        "Minecraft Bedrock"
    };
    let dir = host.appdata.as_ref()?.join(name);
    dir.is_dir().then_some(dir)
}
