//! Minecraft for Windows de la Microsoft Store (juego GDK). Shard solo lo abre, como un
//! clic en su icono: nada de sideload ni de tocar el exe (que va cifrado en disco).
//!
//! - Detectar: los paquetes `Microsoft.MinecraftUWP` y `Microsoft.MinecraftWindowsBeta`
//!   (Preview) con un solo `Get-AppxPackage`, que da su versión y su `InstallLocation`. Un
//!   paquete sin carpeta (o con una que no existe) cuenta como no instalado. Cada instancia
//!   pide su canal: `preview` abre Preview y las demás, Minecraft.
//! - Abrir: `minecraft:` (`minecraft-preview:`) con `ShellExecuteW`; si Windows no lo
//!   acepta, `shell:AppsFolder\<familia>!Game`.
//! - Versión: la que tenga la Store.

use std::path::{Path, PathBuf};

use super::host::Host;
use super::{Detected, Handoff, Launch, PREVIEW, PREVIEW_STORE_PRODUCT_ID, STORE_PRODUCT_ID, Via};
use crate::instance::Instance;
use crate::notice::{self, Notice};
use crate::{Error, Result};

pub const PACKAGE: &str = "Microsoft.MinecraftUWP";
pub const FAMILY: &str = "Microsoft.MinecraftUWP_8wekyb3d8bbwe";
pub const PREVIEW_PACKAGE: &str = "Microsoft.MinecraftWindowsBeta";
pub const PREVIEW_FAMILY: &str = "Microsoft.MinecraftWindowsBeta_8wekyb3d8bbwe";

/// Un paquete de la Store tal como lo ve Windows. El orden sirve para quedarse con el
/// mejor de varios registros del mismo paquete.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Package {
    Missing,
    /// Registrado, pero sin `InstallLocation` o con una que no existe (instalación rota o
    /// en una unidad quitada).
    Broken,
    /// La versión es la del paquete, tal cual (no se interpreta).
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

/// Los dos canales: Minecraft y Preview se instalan por separado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packages {
    pub release: Package,
    pub preview: Package,
}

impl Packages {
    /// Lo detectado: Minecraft si está y, si no, Preview. `None` si no hay ninguno.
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

    /// Aviso de los paquetes registrados cuyos archivos faltan.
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

/// `nombre|versión|carpeta` por paquete, como los imprime [`probe`].
pub(super) fn parse(out: &str) -> Packages {
    let mut found = Packages {
        release: Package::Missing,
        preview: Package::Missing,
    };
    // PowerShell 5 puede abrir la salida en UTF-8 con un BOM, que `trim` no quita.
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

/// Estado de los dos paquetes con una sola llamada a PowerShell. Sin PowerShell, o si no
/// contesta, no hay ninguno.
pub async fn probe(host: &Host) -> Packages {
    let missing = Packages {
        release: Package::Missing,
        preview: Package::Missing,
    };
    let Some(ps) = host.which("powershell").or_else(|| host.which("pwsh")) else {
        return missing;
    };
    // UTF-8 explícito: una ruta con tildes no debe pasar por «rota».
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

/// El juego (o, si solo está Preview, Preview).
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

/// Lo detectado, si la instancia tiene su canal: `preview` pide Preview y las demás
/// Minecraft. Si falta, el error lleva la ficha de ese canal.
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
            "{} is not installed or its files are missing. \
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

/// `minecraft:` y, si no lo acepta, la app por su AppId.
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

/// `%APPDATA%\Minecraft Bedrock` (Preview: `Minecraft Bedrock Preview`). Solo si existe.
pub fn worlds_dir(host: &Host, instance: &Instance) -> Option<PathBuf> {
    let name = if instance.game.mc == PREVIEW {
        "Minecraft Bedrock Preview"
    } else {
        "Minecraft Bedrock"
    };
    let dir = host.appdata.as_ref()?.join(name);
    dir.is_dir().then_some(dir)
}
