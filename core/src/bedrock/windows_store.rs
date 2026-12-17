//! Minecraft for Windows de la Microsoft Store (juego GDK). Shard solo lo abre, como un
//! clic en su icono: nada de sideload ni de tocar el exe (que va cifrado en disco).
//!
//! - Detectar: el paquete `Microsoft.MinecraftUWP` (Preview: `Microsoft.MinecraftWindowsBeta`)
//!   con `Get-AppxPackage`, que da también su versión.
//! - Abrir: `minecraft:` (`minecraft-preview:`) con `ShellExecuteW`; si Windows no lo
//!   acepta, `shell:AppsFolder\<familia>!Game`.
//! - Versión: la que tenga la Store.

use std::path::PathBuf;

use super::host::Host;
use super::{Detected, Handoff, Launch, PREVIEW, Via};
use crate::instance::Instance;

pub const PACKAGE: &str = "Microsoft.MinecraftUWP";
pub const FAMILY: &str = "Microsoft.MinecraftUWP_8wekyb3d8bbwe";
pub const PREVIEW_PACKAGE: &str = "Microsoft.MinecraftWindowsBeta";
pub const PREVIEW_FAMILY: &str = "Microsoft.MinecraftWindowsBeta_8wekyb3d8bbwe";

/// Versión del paquete instalado para el usuario, o `None` si no está.
async fn package_version(host: &Host, name: &str) -> Option<String> {
    let ps = host.which("powershell").or_else(|| host.which("pwsh"))?;
    let script = format!("(Get-AppxPackage -Name {name} | Select-Object -First 1).Version");
    let out = host
        .output(
            &ps,
            &["-NoProfile", "-NonInteractive", "-Command", script.as_str()],
        )
        .await?;
    let v = out.trim();
    (!v.is_empty()).then(|| v.to_owned())
}

/// El juego (o, si solo está Preview, Preview).
pub async fn detect(host: &Host) -> Option<Detected> {
    for (name, family) in [(PACKAGE, FAMILY), (PREVIEW_PACKAGE, PREVIEW_FAMILY)] {
        if let Some(version) = package_version(host, name).await {
            return Some(Detected {
                path: PathBuf::from(family),
                version: Some(version),
                via: Via::Store,
            });
        }
    }
    None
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
