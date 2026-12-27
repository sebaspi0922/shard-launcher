//! What each engine does with the system: detecting it, listing versions, building the
//! launch and opening a handoff. Everything goes through [`Host`] (system, `PATH`, folders)
//! so that tests can simulate it with temporary folders and fake programs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::content::ContentDirs;
use super::{
    Detected, EngineId, GameBuild, Handoff, InstallHint, Launch, blockintosh, bol, mcpelauncher,
    windows_store,
};
use crate::instance::Instance;
use crate::launch::hide_console;
use crate::{Error, Result};

/// How long an engine may take to answer `--version` or similar (it does not start the
/// game).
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

/// The system as the engines see it.
#[derive(Debug, Clone)]
pub struct Host {
    pub os: Os,
    /// `PATH` where executables are looked up.
    pub path: Option<OsString>,
    pub home: Option<PathBuf>,
    /// `$XDG_DATA_HOME` (Linux); `None` = `~/.local/share`.
    pub xdg_data_home: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME` (Linux); `None` = `~/.config`.
    pub xdg_config_home: Option<PathBuf>,
    /// Folders where macOS apps are looked up (`/Applications`, `~/Applications`).
    pub applications: Vec<PathBuf>,
    /// `%APPDATA%` (Windows).
    pub appdata: Option<PathBuf>,
    /// `<datos de Shard>/bedrock`: what Shard installs.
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
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME")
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

    /// Path of an executable in the `PATH` (on Windows, also with `.exe`).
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

    /// Standard output of a program that ends well, with a time limit. `None` if it does not
    /// exist, fails or takes too long: for detection, an engine that does not answer is not
    /// there.
    pub async fn output(&self, program: &Path, args: &[&str]) -> Option<String> {
        let out = self.run(program, args).await.ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Like [`Self::output`], also with what a program that fails printed. `TimedOut` if it takes
    /// too long.
    pub(super) async fn run(
        &self,
        program: &Path,
        args: &[&str],
    ) -> std::io::Result<std::process::Output> {
        let mut cmd = tokio::process::Command::from(engine_command(program));
        hide_console(&mut cmd)
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(PROBE_TIMEOUT, cmd.output()).await?
    }
}

/// Command that runs an engine or a game, without the variables that the AppImage of Shard has in
/// its environment: BedrockOnLinux would take `APPIMAGE` for its own file and point its shortcuts
/// at Shard.
pub(crate) fn engine_command(program: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    for var in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        cmd.env_remove(var);
    }
    cmd
}

pub(super) fn is_executable(p: &Path) -> bool {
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

/// Looks for the engine on the system.
pub(crate) async fn detect(engine: EngineId, host: &Host) -> Option<Detected> {
    match engine {
        EngineId::WindowsStore => windows_store::detect(host).await,
        EngineId::BedrockOnLinux => bol::detect(host).await,
        EngineId::Blockintosh => blockintosh::detect(host).await,
        EngineId::Mcpelauncher => mcpelauncher::detect(host).await,
    }
}

/// Versions the engine lets you choose.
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

/// How to install the engine.
pub(crate) fn install_hint(engine: EngineId, host: &Host) -> InstallHint {
    match (engine, host.os) {
        (EngineId::Mcpelauncher, Os::Mac) => InstallHint::Page {
            url: "https://github.com/hugonote/mcpelauncher-swift#installation".into(),
        },
        _ => engine.install_hint(),
    }
}

/// Launch of the instance with the engine already detected.
pub(crate) async fn launch(
    engine: EngineId,
    host: &Host,
    detected: &Detected,
    instance: &Instance,
) -> Result<Launch> {
    match engine {
        EngineId::WindowsStore => Ok(windows_store::launch(instance)),
        EngineId::BedrockOnLinux => Ok(bol::launch(host, detected, instance).await),
        EngineId::Blockintosh => Ok(blockintosh::launch()),
        EngineId::Mcpelauncher => Ok(mcpelauncher::launch(host, detected)),
    }
}

/// Worlds folder, if known.
pub(crate) async fn worlds_dir(
    engine: EngineId,
    host: &Host,
    detected: Option<&Detected>,
    instance: &Instance,
) -> Option<PathBuf> {
    match engine {
        EngineId::WindowsStore => windows_store::worlds_dir(host, instance),
        EngineId::BedrockOnLinux => bol::worlds_dir(host, detected, instance).await,
        EngineId::Mcpelauncher => mcpelauncher::worlds_dir(host, detected),
        EngineId::Blockintosh => None,
    }
}

/// Where the engine stores content (`behavior_packs/`, `minecraftWorlds/`…), or why Shard
/// cannot write there.
pub(crate) async fn content_dirs(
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
            // Blockintosh has several profiles, each with its Wine prefix and its `Users/`; Shard
            // does not know which one the instance uses (scripts/launcher_profiles.py of
            // multision/BedrockOnMacOS: `DATA/profiles/<id>/prefixes/<motor>`).
            EngineId::Blockintosh => {
                "Blockintosh keeps content per profile: import it from its app.".into()
            }
            _ => format!("Import it from the {engine} app."),
        }));
    }
    data_folder(engine, host, detected, instance)
        .await
        .ok_or_else(no_root)
}

/// The content folders if the engine's data folder already exists (it is not there until the
/// game is opened once). Blockintosh has none that Shard knows of.
pub(crate) async fn data_folder(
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
            let root = bol::worlds_dir(host, detected, instance).await;
            root.map(|root| ContentDirs::gdk(engine, root))
        }
        EngineId::Mcpelauncher => mcpelauncher::data_dir(host, detected)
            .filter(|d| d.is_dir())
            .map(|data| ContentDirs::flat(engine, data.join("games/com.mojang"))),
        EngineId::Blockintosh => None,
    }
}

/// Opens a handoff and returns as soon as the system accepts it.
pub(crate) async fn open(handoff: &Handoff) -> Result<()> {
    #[cfg(windows)]
    {
        match handoff {
            // The first one that Windows accepts; if none, the error of the first.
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

/// A program that keeps going on its own (Linux): Shard does not wait for it, and closing Shard with
/// Ctrl+C does not close it (see `launch::detach`).
#[cfg(not(windows))]
fn spawn_detached(p: &Path, args: &[String]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    engine_command(p)
        .args(args)
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| Error::io(p, e))
}

/// `ShellExecuteW("open", target)`: the same as clicking the icon.
#[cfg(windows)]
fn shell_open(target: &str) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(target));
    // SAFETY: UTF-16 strings terminated in 0 that live during the call; no parent window.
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
    // According to the documentation, a value of 32 or less is an error code.
    if r as isize > 32 {
        Ok(())
    } else {
        Err(Error::InvalidInput(format!(
            "Windows could not open {target} (code {})",
            r as isize
        )))
    }
}
