//! Lo que cada motor hace con el sistema: detectarlo, listar versiones, armar el lanzamiento
//! y abrir una entrega. Todo pasa por [`Host`] (sistema, `PATH`, carpetas) para que los tests
//! lo simulen con carpetas temporales y programas falsos.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::content::ContentDirs;
use super::{
    Channel, Detected, EngineId, GameBuild, Handoff, InstallHint, LATEST, Launch, PREVIEW,
    blockintosh, bol, mcpelauncher, windows_store,
};
use crate::instance::Instance;
use crate::{Error, Result};

/// Lo que puede tardar un motor en contestar `--version` o similares (no arranca el juego).
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    Mac,
    Other,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Other
        }
    }
}

/// El sistema tal como lo ven los motores.
#[derive(Debug, Clone)]
pub struct Host {
    pub os: Os,
    /// `PATH` donde se buscan los ejecutables.
    pub path: Option<OsString>,
    pub home: Option<PathBuf>,
    /// `$XDG_DATA_HOME` (Linux); `None` = `~/.local/share`.
    pub xdg_data_home: Option<PathBuf>,
    /// Carpetas donde se buscan las apps de macOS (`/Applications`, `~/Applications`).
    pub applications: Vec<PathBuf>,
    /// `%APPDATA%` (Windows).
    pub appdata: Option<PathBuf>,
    /// `<datos de Shard>/bedrock`: lo que instala Shard.
    pub data: PathBuf,
}

impl Host {
    pub fn current(data: PathBuf) -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        Self {
            os: Os::current(),
            path: std::env::var_os("PATH"),
            home: home.clone(),
            xdg_data_home: std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            appdata: std::env::var_os("APPDATA").map(PathBuf::from),
            applications: [
                Some(PathBuf::from("/Applications")),
                home.map(|h| h.join("Applications")),
            ]
            .into_iter()
            .flatten()
            .collect(),
            data,
        }
    }

    /// Ruta de un ejecutable del `PATH` (en Windows, también con `.exe`).
    pub fn which(&self, name: &str) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        std::env::split_paths(path).find_map(|dir| {
            let p = dir.join(name);
            if is_executable(&p) {
                return Some(p);
            }
            let exe = dir.join(format!("{name}.exe"));
            (self.os == Os::Windows && exe.is_file()).then_some(exe)
        })
    }

    /// Salida estándar de un programa que termina bien, con tiempo máximo. `None` si no
    /// existe, falla o tarda demasiado: para detectar, un motor que no contesta no está.
    pub async fn output(&self, program: &Path, args: &[&str]) -> Option<String> {
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(PROBE_TIMEOUT, cmd.output())
            .await
            .ok()?
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

fn is_executable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Busca el motor en el sistema.
pub(crate) async fn detect(engine: EngineId, host: &Host) -> Option<Detected> {
    match engine {
        EngineId::WindowsStore => windows_store::detect(host).await,
        EngineId::BedrockOnLinux => bol::detect(host).await,
        EngineId::Blockintosh => blockintosh::detect(host).await,
        EngineId::Mcpelauncher => mcpelauncher::detect(host).await,
    }
}

/// Versiones que el motor deja elegir.
pub(crate) async fn versions(
    engine: EngineId,
    host: &Host,
    detected: &Detected,
) -> Result<Vec<GameBuild>> {
    match engine {
        EngineId::BedrockOnLinux => bol::versions(host, detected).await,
        _ => Err(Error::InvalidInput(format!(
            "{engine} does not let Shard pick the version"
        ))),
    }
}

/// Cómo instalar el motor.
pub(crate) fn install_hint(engine: EngineId, host: &Host) -> InstallHint {
    match (engine, host.os) {
        (EngineId::Mcpelauncher, Os::Mac) => InstallHint::Page {
            url: "https://github.com/hugonote/mcpelauncher-swift#installation".into(),
        },
        _ => engine.install_hint(),
    }
}

/// Lanzamiento de la instancia con el motor ya detectado.
pub(crate) async fn launch(
    engine: EngineId,
    host: &Host,
    detected: &Detected,
    instance: &Instance,
) -> Result<Launch> {
    match engine {
        EngineId::WindowsStore => Ok(windows_store::launch(instance)),
        EngineId::BedrockOnLinux => {
            // Una build concreta: su canal sale de la lista del motor (release si no está).
            let mc = instance.game.mc.as_str();
            let channel = if mc == LATEST || mc == PREVIEW {
                Channel::Release
            } else {
                bol::versions(host, detected)
                    .await
                    .ok()
                    .and_then(|l| l.into_iter().find(|b| b.id == mc).map(|b| b.channel))
                    .unwrap_or(Channel::Release)
            };
            Ok(bol::launch(host, detected, instance, channel))
        }
        EngineId::Blockintosh => Ok(blockintosh::launch()),
        EngineId::Mcpelauncher => Ok(mcpelauncher::launch(host, detected)),
    }
}

/// Carpeta de los mundos, si se conoce.
pub(crate) fn worlds_dir(
    engine: EngineId,
    host: &Host,
    detected: Option<&Detected>,
    instance: &Instance,
) -> Option<PathBuf> {
    match engine {
        EngineId::WindowsStore => windows_store::worlds_dir(host, instance),
        EngineId::BedrockOnLinux => bol::worlds_dir(host, detected),
        EngineId::Mcpelauncher => mcpelauncher::worlds_dir(host, detected),
        EngineId::Blockintosh => None,
    }
}

/// Dónde guarda el motor el contenido (`behavior_packs/`, `minecraftWorlds/`…), o por qué
/// Shard no puede escribir ahí.
pub(crate) fn content_dirs(
    engine: EngineId,
    host: &Host,
    detected: Option<&Detected>,
    instance: &Instance,
) -> Result<ContentDirs> {
    let no_root = || {
        Error::InvalidInput(format!(
            "Could not find the data folder of {engine}. Open the game once and try again."
        ))
    };
    if !engine.installs_content(host.os) {
        return Err(Error::InvalidInput(match engine {
            // Blockintosh tiene varios perfiles, cada uno con su prefijo de Wine y su `Users/`;
            // Shard no sabe cuál usa la instancia (scripts/launcher_profiles.py de
            // multision/BedrockOnMacOS: `DATA/profiles/<id>/prefixes/<motor>`).
            EngineId::Blockintosh => {
                "Blockintosh keeps content per profile: import it from its app.".into()
            }
            _ => format!("Import it from the {engine} app."),
        }));
    }
    data_folder(engine, host, detected, instance).ok_or_else(no_root)
}

/// Las carpetas del contenido si la carpeta de datos del motor ya existe (no está hasta que el
/// juego se abre una vez). Blockintosh no tiene una que Shard conozca.
pub(crate) fn data_folder(
    engine: EngineId,
    host: &Host,
    detected: Option<&Detected>,
    instance: &Instance,
) -> Option<ContentDirs> {
    match engine {
        EngineId::WindowsStore => {
            windows_store::worlds_dir(host, instance).map(|root| ContentDirs::gdk(engine, root))
        }
        EngineId::BedrockOnLinux => {
            bol::worlds_dir(host, detected).map(|root| ContentDirs::gdk(engine, root))
        }
        EngineId::Mcpelauncher => mcpelauncher::data_dir(host, detected)
            .filter(|d| d.is_dir())
            .map(|data| ContentDirs::flat(engine, data.join("games/com.mojang"))),
        EngineId::Blockintosh => None,
    }
}

/// Abre una entrega y vuelve en cuanto el sistema la acepta.
pub(crate) async fn open(handoff: &Handoff) -> Result<()> {
    #[cfg(windows)]
    {
        match handoff {
            // El primero que Windows acepte; si ninguno, el error del primero.
            Handoff::Uri(list) => {
                let mut first = None;
                for u in list {
                    match shell_open(u) {
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            tracing::warn!(uri = %u, error = %e, "Windows did not open the URI");
                            first.get_or_insert(e);
                        }
                    }
                }
                Err(first.unwrap_or_else(|| Error::InvalidInput("nothing to open".into())))
            }
            Handoff::App(p) => shell_open(&p.to_string_lossy()),
            Handoff::Program(p, _) => Err(Error::InvalidInput(format!(
                "{} cannot be opened this way on Windows",
                p.display()
            ))),
            Handoff::Bundle(b) => Err(Error::InvalidInput(format!(
                "{b} is a macOS bundle: it cannot be opened on Windows"
            ))),
        }
    }
    #[cfg(not(windows))]
    {
        let (program, args): (&str, Vec<OsString>) = match handoff {
            Handoff::Uri(list) => {
                let u = list.first().cloned().unwrap_or_default();
                if cfg!(target_os = "macos") {
                    ("open", vec![u.into()])
                } else {
                    ("xdg-open", vec![u.into()])
                }
            }
            Handoff::Bundle(b) => ("open", vec!["-b".into(), b.into()]),
            Handoff::App(p) if cfg!(target_os = "macos") => {
                ("open", vec!["-a".into(), p.clone().into_os_string()])
            }
            Handoff::App(p) => return spawn_detached(p, &[]),
            Handoff::Program(p, args) => return spawn_detached(p, args),
        };
        let out = tokio::process::Command::new(program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .map_err(|e| Error::io(program, e))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(Error::InvalidInput(format!(
                "could not open {handoff}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }
}

/// Un programa que sigue solo (Linux): Shard no lo espera.
#[cfg(not(windows))]
fn spawn_detached(p: &Path, args: &[String]) -> Result<()> {
    std::process::Command::new(p)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| Error::io(p, e))
}

/// `ShellExecuteW("open", target)`: lo mismo que hacer clic en el icono.
#[cfg(windows)]
fn shell_open(target: &str) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(target));
    // SAFETY: cadenas UTF-16 terminadas en 0 que viven durante la llamada; sin ventana padre.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Según la documentación, un valor de 32 o menos es un código de error.
    if r as isize > 32 {
        Ok(())
    } else {
        Err(Error::InvalidInput(format!(
            "Windows could not open {target} (code {})",
            r as isize
        )))
    }
}
