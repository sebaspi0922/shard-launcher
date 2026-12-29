//! CurseForge, Modrinth App, Prism, PolyMC, MultiMC and ATLauncher as sources of the import
//! (`first_run.rs`): where they are, what each one would bring and the card of each folder. The
//! copy is the core's (`lcore::import`).

use std::path::{Path, PathBuf};

use lcore::Core;
use lcore::import::{PrismImport, PrismInfo, PrismReport, atlauncher, curseforge, modrinth, prism};

use crate::first_run::{Planned, RoxyPlan};

/// Which launcher a folder is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launcher {
    Prism,
    PolyMc,
    MultiMc,
    /// One of the three above: its folder does not say which.
    PrismLike,
    Atlauncher,
    Curseforge,
    ModrinthApp,
}

impl Launcher {
    /// Its own name, the same in every language.
    pub fn title(self) -> &'static str {
        match self {
            Self::Prism => "Prism Launcher",
            Self::PolyMc => "PolyMC",
            Self::MultiMc => "MultiMC",
            Self::PrismLike => "Prism / PolyMC / MultiMC",
            Self::Atlauncher => "ATLauncher",
            Self::Curseforge => "CurseForge",
            Self::ModrinthApp => "Modrinth App",
        }
    }
}

/// A folder to import from: the data of a launcher, its instances or a single one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherSource {
    pub launcher: Launcher,
    pub path: PathBuf,
}

impl OtherSource {
    /// What tells it from the other sources. It is also the path that is shown.
    pub fn key(&self) -> String {
        self.path.display().to_string()
    }
}

/// What one would bring, or brought.
impl From<PrismReport> for RoxyPlan {
    fn from(r: PrismReport) -> Self {
        let unread = r.failed.is_some();
        Self {
            warnings: r.warnings.into_iter().collect(),
            unread,
            shared_bytes: 0,
            instances: r
                .instances
                .into_iter()
                .map(|i| {
                    let (mc, loader) = i
                        .game
                        .map(|g| (g.mc, g.loader.as_str().to_owned()))
                        .unwrap_or_default();
                    Planned {
                        original_id: i.folder,
                        name: i.name,
                        mc,
                        loader,
                        bytes: i.bytes,
                        backups: 0,
                        skipped: i.skipped_notice,
                    }
                })
                .collect(),
        }
    }
}

/// Which of the Prism family `path` is from: a data folder, its instances or one of them. Their
/// settings file says it, and without it the name of the folder.
fn family(path: &Path) -> Launcher {
    let known = [
        ("prismlauncher", Launcher::Prism),
        ("polymc", Launcher::PolyMc),
        ("multimc", Launcher::MultiMc),
    ];
    let up = || path.ancestors().take(3);
    let by_settings = || {
        up().find_map(|dir| {
            let has = |name: &str| dir.join(format!("{name}.cfg")).is_file();
            known.iter().find(|(name, _)| has(name))
        })
    };
    let by_name = || {
        up().find_map(|dir| {
            let folder = dir.file_name()?.to_string_lossy().to_lowercase();
            known.iter().find(|(name, _)| folder == *name)
        })
    };
    by_settings()
        .or_else(by_name)
        .map_or(Launcher::PrismLike, |(_, launcher)| *launcher)
}

/// The launchers of this machine with something to import.
pub async fn detect() -> Vec<OtherSource> {
    let roots = tokio::task::spawn_blocking(|| {
        let of = |launcher, roots: Vec<PathBuf>| roots.into_iter().map(move |r| (launcher, r));
        let prism = prism::detect_roots();
        of(Launcher::Curseforge, curseforge::detect_roots())
            .chain(of(Launcher::ModrinthApp, modrinth::detect_roots()))
            .chain(prism.into_iter().map(|root| (family(&root), root)))
            .chain(of(Launcher::Atlauncher, atlauncher::detect_roots()))
            .collect()
    });
    with_instances(roots.await.unwrap_or_default()).await
}

async fn with_instances(roots: Vec<(Launcher, PathBuf)>) -> Vec<OtherSource> {
    let mut found = Vec::new();
    for (launcher, path) in roots {
        match inspect(launcher, &path).await {
            Ok(_) => found.push(OtherSource { launcher, path }),
            // Installed and without instances: nothing to offer.
            Err(lcore::Error::InvalidInput(_)) => {}
            // It is there and cannot be read: its card says why.
            Err(_) => found.push(OtherSource { launcher, path }),
        }
    }
    found
}

/// Whose folder `path` is, or why nothing can be imported from it.
pub async fn identify(path: &Path) -> lcore::Result<OtherSource> {
    let mut without_instances = None;
    let mut failed: Option<lcore::Error> = None;
    for launcher in [
        family(path),
        Launcher::Atlauncher,
        Launcher::Curseforge,
        Launcher::ModrinthApp,
    ] {
        let source = OtherSource {
            launcher,
            path: path.to_path_buf(),
        };
        match inspect(launcher, path).await {
            Ok(info) if !info.instances.is_empty() => return Ok(source),
            // Only warnings, of links that could be anyone's: maybe it is another one's.
            Ok(_) => without_instances = without_instances.or(Some(source)),
            // One that is there and cannot be read says more than one that is not there.
            Err(e) => match &failed {
                Some(f) if !matches!(f, lcore::Error::InvalidInput(_)) => {}
                _ => failed = Some(e),
            },
        }
    }
    match (without_instances, failed) {
        (Some(source), _) => Ok(source),
        (None, Some(e)) => Err(e),
        (None, None) => unreachable!("each launcher gives one of the two"),
    }
}

async fn inspect(launcher: Launcher, path: &Path) -> lcore::Result<PrismInfo> {
    match launcher {
        Launcher::Atlauncher => atlauncher::inspect_atlauncher(path).await,
        Launcher::Curseforge => curseforge::inspect_curseforge(path).await,
        Launcher::ModrinthApp => modrinth::inspect_modrinth_app(path).await,
        Launcher::Prism | Launcher::PolyMc | Launcher::MultiMc | Launcher::PrismLike => {
            prism::inspect_prism(path).await
        }
    }
}

/// Imports everything in `source` that is not here yet, or only says what it would bring.
pub async fn import(
    core: &Core,
    source: &OtherSource,
    dry_run: bool,
) -> lcore::Result<PrismReport> {
    let opts = PrismImport {
        source: source.path.clone(),
        dry_run,
        ..Default::default()
    };
    match source.launcher {
        Launcher::Atlauncher => core.import_atlauncher(&opts).await,
        Launcher::Curseforge => core.import_curseforge(&opts).await,
        Launcher::ModrinthApp => core.import_modrinth_app(&opts).await,
        Launcher::Prism | Launcher::PolyMc | Launcher::MultiMc | Launcher::PrismLike => {
            core.import_prism(&opts).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A folder chosen by hand can be the data folder, the instances or one of them.
    #[tokio::test]
    async fn whose_folder_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |p: &str| tmp.path().join(p);
        write(&at("MultiMC/multimc.cfg"), "Language=es\n");
        write(&at("MultiMC/instances/Uno/instance.cfg"), "name=Uno\n");
        write(&at("PolyMC/instances/Uno/instance.cfg"), "name=Uno\n");
        write(&at("copia/Uno/instance.cfg"), "name=Uno\n");
        write(&at("at/instances/Uno/instance.json"), r#"{"id":"1.20.1"}"#);
        let cf = "cf/minecraft/Instances/Uno/minecraftinstance.json";
        write(&at(cf), r#"{"gameVersion":"1.20.1"}"#);
        write(&at("modrinth/app.db"), "not a database");
        write(&at("vacia/instances/nada.txt"), "");
        for (path, launcher) in [
            ("MultiMC", Launcher::MultiMc),
            ("MultiMC/instances", Launcher::MultiMc),
            ("MultiMC/instances/Uno", Launcher::MultiMc),
            ("PolyMC", Launcher::PolyMc),
            ("copia", Launcher::PrismLike),
            ("at", Launcher::Atlauncher),
            ("at/instances/Uno", Launcher::Atlauncher),
            ("cf", Launcher::Curseforge),
            ("cf/minecraft", Launcher::Curseforge),
            ("cf/minecraft/Instances", Launcher::Curseforge),
            ("cf/minecraft/Instances/Uno", Launcher::Curseforge),
        ] {
            assert_eq!(
                identify(&at(path)).await.unwrap().launcher,
                launcher,
                "{path}"
            );
        }
        for none in ["vacia", "no-existe"] {
            assert!(identify(&at(none)).await.is_err(), "{none}");
        }
        // Damaged: that is the reason, not that there is no launcher.
        let damaged = identify(&at("modrinth")).await.unwrap_err();
        assert!(matches!(damaged, lcore::Error::Io { .. }), "{damaged:?}");
    }

    /// One that is there and cannot be read keeps its launcher: with the permissions fixed, it is
    /// imported as what it is.
    #[cfg(unix)]
    #[tokio::test]
    async fn one_that_cannot_be_read_keeps_its_launcher() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let roots = ["PolyMC", "com.atlauncher.ATLauncher/data"].map(|p| tmp.path().join(p));
        let mode = |mode| {
            for root in &roots {
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(root.join("instances"), mode).unwrap();
            }
        };
        roots
            .iter()
            .for_each(|r| write(&r.join("instances/Uno/a.txt"), ""));
        mode(0);
        let shut = std::fs::read_dir(roots[0].join("instances")).is_err();
        let [prism, at] = roots.clone();
        let roots = vec![(family(&prism), prism), (Launcher::Atlauncher, at)];
        let found = with_instances(roots).await;
        mode(0o755);
        // Root reads everything.
        if shut {
            let launchers: Vec<_> = found.iter().map(|s| s.launcher).collect();
            assert_eq!(launchers, [Launcher::PolyMc, Launcher::Atlauncher]);
        }
    }
}
