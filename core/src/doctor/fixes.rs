//! Fixes that Doctor can propose and apply to an instance.

use std::path::Component;

use serde::{Deserialize, Serialize};

use super::version::Version;
use crate::backup::BackupEntry;
use crate::content::{Content, disabled_path};
use crate::instance::LoaderKind;
use crate::launcher::Core;
use crate::loader::LoaderVersion;
use crate::paths::{safe_join, single_segment};
use crate::{Error, Result};

/// Files in the game root that can be deleted so that they are regenerated. The doctor's
/// "Undo" puts them back ([`crate::backup::RestoreMode::ModsAndSettings`]).
pub(crate) const REGENERABLE_FILES: [&str; 4] = [
    "options.txt",
    "servers.dat",
    "optionsof.txt",
    "optionsshaders.txt",
];

/// Minimum memory that `SetMemory` accepts.
const MIN_MEMORY_MB: u32 = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FixAction {
    /// Renombra `mods/<file_name>` a `<file_name>.disabled`.
    DisableMod {
        file_name: String,
    },
    SetMemory {
        mb: u32,
    },
    InstallJava {
        major: u32,
    },
    RemoveJvmArg {
        arg: String,
    },
    ClearJvmArgs,
    /// Deletes a regenerable file from the game directory.
    DeleteInstanceFile {
        relative_path: String,
    },
    ReinstallLoader,
    /// Moves the instance to a newer version of its loader.
    UpdateLoader {
        at_least: String,
    },
    /// Borra `saves/*/session.lock`.
    ClearWorldLocks,
    /// Adds a resource pack from `resourcepacks/` to the active ones in `options.txt`.
    SelectResourcePack {
        file: String,
    },
    /// Chooses another shader (Iris or OptiFine).
    SetShaderPack {
        file: String,
    },
    /// Installs from Modrinth the mod that is missing (by its mod id).
    InstallDependency {
        mod_id: String,
    },
    /// Swaps a mod for the newest Modrinth version that fits the rest of the mods and the
    /// instance (it may be older than the current one).
    UpdateMod {
        mod_id: String,
        /// File in `mods/`, if it is known which one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
    },
}

impl FixAction {
    /// Does it look for a version on Modrinth, which there may not be?
    pub(crate) fn needs_modrinth(&self) -> bool {
        matches!(
            self,
            FixAction::InstallDependency { .. } | FixAction::UpdateMod { .. }
        )
    }

    /// Short description to show the user before applying the fix.
    pub fn describe(&self) -> String {
        match self {
            FixAction::DisableMod { file_name } => format!("Disable the mod {file_name}"),
            FixAction::SetMemory { mb } => format!("Allocate {mb} MB of memory"),
            FixAction::InstallJava { major } => format!("Install Java {major}"),
            FixAction::RemoveJvmArg { arg } => format!("Remove the JVM argument {arg}"),
            FixAction::ClearJvmArgs => "Clear the custom JVM arguments".into(),
            FixAction::DeleteInstanceFile { relative_path } => {
                format!("Delete {relative_path} (regenerated on launch)")
            }
            FixAction::ReinstallLoader => "Reinstall the loader".into(),
            FixAction::UpdateLoader { at_least } => {
                format!("Update the loader to {at_least} or later")
            }
            FixAction::ClearWorldLocks => "Delete the world locks (session.lock)".into(),
            FixAction::InstallDependency { mod_id } => {
                format!("Install {mod_id} from Modrinth")
            }
            FixAction::SelectResourcePack { file } => format!("Enable the resource pack {file}"),
            FixAction::SetShaderPack { file } => format!("Select the shader {file}"),
            FixAction::UpdateMod { mod_id, file_name } => format!(
                "Replace {} with a compatible Modrinth version",
                file_name.as_deref().unwrap_or(mod_id)
            ),
        }
    }
}

/// Checks that `relative_path` is a file that Doctor can delete and returns its
/// normalized components. It rejects `..`, absolute paths, Windows prefixes and `\\`:
/// discarding them would make the path point to a different file than the one
/// requested.
fn allowed_instance_file(relative_path: &str) -> Result<Vec<String>> {
    let mut comps = Vec::new();
    let mut valid = !relative_path.contains('\\');
    for c in std::path::Path::new(relative_path).components() {
        match c {
            Component::Normal(c) => comps.push(c.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => valid = false,
        }
    }
    let allowed = valid
        && match comps.as_slice() {
            [one] => REGENERABLE_FILES.contains(&one.as_str()),
            [first, _, ..] => first == "config",
            [] => false,
        };
    if allowed {
        Ok(comps)
    } else {
        Err(Error::InvalidPath(format!(
            "Doctor cannot delete {relative_path:?}: only {} or paths inside config/",
            REGENERABLE_FILES.join(", ")
        )))
    }
}

/// Does this argument of the instance win over a memory of `mb`? Any `-Xmx` does, because it goes
/// after the one of Shard, and Java does not start if `-Xms` is larger than the maximum.
fn overrides_memory(arg: &str, mb: u32) -> bool {
    if arg.starts_with("-Xmx") {
        return true;
    }
    let Some(size) = arg.strip_prefix("-Xms").map(str::to_lowercase) else {
        return false;
    };
    let digits = size.trim_end_matches(['k', 'm', 'g', 't']);
    let bytes = digits
        .parse::<u64>()
        .unwrap_or(0)
        .saturating_mul(match size.chars().last() {
            Some('k') => 1 << 10,
            Some('m') => 1 << 20,
            Some('g') => 1 << 30,
            Some('t') => 1 << 40,
            _ => 1,
        });
    bytes > u64::from(mb) << 20
}

/// The newest loader that is `at_least` that version: a stable one, or a beta if no stable one is.
/// The list of Quilt does not come in order.
fn newest_loader<'a>(list: &'a [LoaderVersion], at_least: &str) -> Option<&'a str> {
    let needed = Version::parse(at_least)?;
    list.iter()
        .filter_map(|v| Some((v.stable, Version::parse(&v.version)?, v.version.as_str())))
        .filter(|(_, v, _)| *v >= needed)
        .max_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)))
        .map(|(_, _, name)| name)
}

/// Resolves the symbolic links of the folder that contains `path` and checks that it
/// is still inside `game_dir`: if `config/` were a link to somewhere else, something
/// outside the instance would be deleted. Returns the path with the folder already
/// resolved; the last component is not resolved (if it is a link, the link is
/// deleted, not what it points to).
async fn inside_game_dir(
    game_dir: &std::path::Path,
    path: &std::path::Path,
    relative_path: &str,
) -> Result<std::path::PathBuf> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Error::InvalidPath(format!(
            "unsafe path: {relative_path:?}"
        )));
    };
    let canon = |p: std::path::PathBuf| async move {
        match tokio::fs::canonicalize(&p).await {
            Ok(c) => Ok(c),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::InvalidInput(
                format!("{relative_path} does not exist"),
            )),
            Err(e) => Err(Error::io(&p, e)),
        }
    };
    let root = canon(game_dir.to_path_buf()).await?;
    let parent = canon(parent.to_path_buf()).await?;
    if !parent.starts_with(&root) {
        return Err(Error::InvalidPath(format!(
            "Doctor cannot delete {relative_path:?}: it is outside the instance"
        )));
    }
    Ok(parent.join(name))
}

/// The backup of a fix that touches game files. It is made with `before_touching`,
/// right before the first modification and with the fix's data already validated: an
/// invalid one or one that changes nothing leaves no copies.
struct PreBackup<'a> {
    content: &'a Content,
    instance_id: &'a str,
    made: &'a mut Option<BackupEntry>,
    /// This fix made the backup (it did not come already made).
    created: bool,
}

impl PreBackup<'_> {
    /// Makes the backup if there is not one yet; fails (without anything having been
    /// touched) if it cannot, e.g. with the game open. If one already came made, it only
    /// checks that the game is still closed.
    async fn before_touching(&mut self) -> Result<()> {
        let hecho = self.made.is_some();
        self.content
            .backup_once(self.instance_id, "antes del doctor", self.made)
            .await?;
        self.created |= !hecho;
        Ok(())
    }
}

impl Core {
    /// Applies a fix and returns a message for the user.
    pub async fn apply_fix(&self, instance_id: &str, fix: &FixAction) -> Result<String> {
        self.apply_fix_with_backup(instance_id, fix, &mut None)
            .await
    }

    /// Like [`Core::apply_fix`], but the backup made by the fixes that touch files
    /// ("antes del doctor", right before the first change and with the fix already
    /// validated) stays in `backup` even if the fix fails afterwards, so that it can say
    /// how to go back. If `backup` already carries one (autofix makes one for all), that
    /// one is used and another is not made. It fails without touching anything if it
    /// cannot be backed up, e.g. with the game open. Settings fixes do not make a backup.
    /// If this fix makes it, the message states its id.
    pub async fn apply_fix_with_backup(
        &self,
        instance_id: &str,
        fix: &FixAction,
        backup: &mut Option<BackupEntry>,
    ) -> Result<String> {
        self.apply_fix_with(&self.content(), instance_id, fix, backup)
            .await
    }

    /// `apply_fix_with_backup` with the `Content` that downloads the files (the tests
    /// point it at a mock server).
    pub(crate) async fn apply_fix_with(
        &self,
        content: &Content,
        instance_id: &str,
        fix: &FixAction,
        backup: &mut Option<BackupEntry>,
    ) -> Result<String> {
        let mut pre = PreBackup {
            content,
            instance_id,
            made: backup,
            created: false,
        };
        let msg = match self.apply_fix_inner(&mut pre, instance_id, fix).await {
            Ok(msg) => msg,
            Err(e) => {
                // Without a network it can be retried; without a version that fits, it cannot.
                if fix.needs_modrinth() && e.kind() == "invalid_input" {
                    self.note_fix(instance_id, fix, true).await;
                }
                return Err(e);
            }
        };
        self.note_fix(instance_id, fix, false).await;
        Ok(match (pre.created, pre.made.as_ref()) {
            (true, Some(b)) => format!("{msg} Previous backup: {} (shard backup restore).", b.id),
            _ => msg,
        })
    }

    async fn apply_fix_inner(
        &self,
        pre: &mut PreBackup<'_>,
        instance_id: &str,
        fix: &FixAction,
    ) -> Result<String> {
        let instance = self.get_instance(instance_id).await?;
        let game_dir = self.instance_game_dir(instance_id)?;
        match fix {
            FixAction::DisableMod { file_name } => {
                let name = single_segment(file_name)?;
                if name.to_ascii_lowercase().ends_with(".disabled") {
                    return Err(Error::InvalidInput(format!("{name} is already disabled")));
                }
                let from = game_dir.join("mods").join(name);
                if !tokio::fs::try_exists(&from).await.unwrap_or(false) {
                    return Err(Error::InvalidInput(format!(
                        "mod {name} does not exist in this instance"
                    )));
                }
                let to = disabled_path(&from);
                if tokio::fs::try_exists(&to).await.unwrap_or(false) {
                    return Err(Error::AlreadyExists(format!(
                        "{name}.disabled already exists"
                    )));
                }
                pre.before_touching().await?;
                tokio::fs::rename(&from, &to)
                    .await
                    .map_err(|e| Error::io(&from, e))?;
                Ok(format!(
                    "Mod {name} disabled; you can re-enable it by removing '.disabled'."
                ))
            }
            FixAction::SetMemory { mb } => {
                if *mb < MIN_MEMORY_MB {
                    return Err(Error::InvalidInput(format!(
                        "the minimum memory is {MIN_MEMORY_MB} MB"
                    )));
                }
                let mb = *mb;
                let now = match &instance.java.jvm_args {
                    Some(a) => a.clone(),
                    None => self.settings().await.default_jvm_args,
                };
                let (gone, kept): (Vec<_>, Vec<_>) =
                    now.into_iter().partition(|a| overrides_memory(a, mb));
                self.update_instance(instance_id, |i| {
                    i.java.memory_mb = Some(mb);
                    if !gone.is_empty() {
                        i.java.jvm_args = Some(kept);
                    }
                })
                .await?;
                let mut msg = format!("Memory allocated to this instance: {mb} MB.");
                if !gone.is_empty() {
                    msg.push_str(&format!(
                        " Removed {}, which did not let it.",
                        gone.join(" ")
                    ));
                }
                Ok(msg)
            }
            FixAction::RemoveJvmArg { arg } => {
                let mut args = match &instance.java.jvm_args {
                    Some(a) => a.clone(),
                    None => self.settings().await.default_jvm_args,
                };
                let before = args.len();
                args.retain(|a| a != arg);
                if args.len() == before {
                    return Err(Error::InvalidInput(format!(
                        "the argument {arg:?} is not in the JVM arguments of this instance"
                    )));
                }
                // If they came from the global settings, the instance gets its own list.
                self.update_instance(instance_id, |i| i.java.jvm_args = Some(args))
                    .await?;
                Ok(format!(
                    "Removed {arg:?} from the JVM arguments of this instance."
                ))
            }
            FixAction::ClearJvmArgs => {
                self.update_instance(instance_id, |i| i.java.jvm_args = Some(Vec::new()))
                    .await?;
                Ok("Cleared the custom JVM arguments of this instance.".into())
            }
            FixAction::DeleteInstanceFile { relative_path } => {
                let comps = allowed_instance_file(relative_path)?;
                let path = safe_join(&game_dir, &comps.join("/"))?;
                let path = inside_game_dir(&game_dir, &path, relative_path).await?;
                let meta = match tokio::fs::symlink_metadata(&path).await {
                    Ok(m) => m,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Err(Error::InvalidInput(format!(
                            "{relative_path} does not exist"
                        )));
                    }
                    Err(e) => return Err(Error::io(&path, e)),
                };
                pre.before_touching().await?;
                if meta.is_dir() {
                    tokio::fs::remove_dir_all(&path).await
                } else {
                    tokio::fs::remove_file(&path).await
                }
                .map_err(|e| Error::io(&path, e))?;
                Ok(format!(
                    "Deleted {relative_path}; the game will regenerate it on launch."
                ))
            }
            FixAction::ClearWorldLocks => {
                // Without session.lock, Minecraft aborts saving the open world.
                self.ensure_instance_stopped(instance_id).await?;
                let saves = game_dir.join("saves");
                let mut entries = match tokio::fs::read_dir(&saves).await {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Ok("There are no worlds; no locks to delete.".into());
                    }
                    Err(e) => return Err(Error::io(&saves, e)),
                };
                let mut removed = 0usize;
                while let Some(entry) = entries
                    .next_entry()
                    .await
                    .map_err(|e| Error::io(&saves, e))?
                {
                    let Ok(kind) = entry.file_type().await else {
                        continue;
                    };
                    if !kind.is_dir() {
                        continue;
                    }
                    let lock = entry.path().join("session.lock");
                    match tokio::fs::remove_file(&lock).await {
                        Ok(()) => removed += 1,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(Error::io(&lock, e)),
                    }
                }
                Ok(format!("Deleted {removed} world lock file(s)."))
            }
            FixAction::InstallJava { major } => {
                let java = match self
                    .java_for_game(
                        instance.game.loader,
                        &instance.game.mc,
                        *major,
                        Some(instance_id),
                    )
                    .await
                {
                    // «You need Java N» is what is being fixed: say why it cannot be installed.
                    Err(Error::JavaRequired { .. }) => self.install_java(*major).await?,
                    // Nor is a newer one what was asked for: only Vanilla starts with any.
                    Ok(java)
                        if java.major != *major && instance.game.loader != LoaderKind::Vanilla =>
                    {
                        self.install_java(*major).await?
                    }
                    java => java?,
                };
                // Having it is not enough: the game opens with the one chosen by hand or, without
                // one, with the one its Minecraft asks for, and a mod may need a newer one.
                let of_the_game = self
                    .installed_version_json(&instance.game.mc)
                    .await
                    .ok()
                    .flatten()
                    .map_or(instance.java.path.is_none(), |v| v.java_major() == *major);
                let path = (!of_the_game).then(|| java.path.clone());
                let used = if path == instance.java.path {
                    ""
                } else {
                    self.update_instance(instance_id, |i| i.java.path = path)
                        .await?;
                    " This instance opens with it from now on."
                };
                Ok(format!(
                    "Java {} ready at {}.{used}",
                    java.major,
                    java.path.display()
                ))
            }
            FixAction::SelectResourcePack { file } => {
                let name = single_segment(file)?;
                if !tokio::fs::try_exists(game_dir.join("resourcepacks").join(name))
                    .await
                    .unwrap_or(false)
                {
                    return Err(Error::InvalidInput(format!(
                        "resourcepacks/{name} does not exist"
                    )));
                }
                let path = game_dir.join("options.txt");
                let text = tokio::fs::read_to_string(&path)
                    .await
                    .map_err(|e| Error::io(&path, e))?;
                let entry = format!("file/{name}");
                let mut found = false;
                let mut changes = false;
                let mut lines: Vec<String> = Vec::new();
                for line in text.lines() {
                    if let Some(list) = line.strip_prefix("resourcePacks:") {
                        found = true;
                        let mut packs: Vec<String> = serde_json::from_str(list).unwrap_or_default();
                        if !packs.contains(&entry) {
                            packs.push(entry.clone());
                            changes = true;
                        }
                        lines.push(format!(
                            "resourcePacks:{}",
                            serde_json::to_string(&packs).unwrap_or_default()
                        ));
                    } else {
                        lines.push(line.to_owned());
                    }
                }
                if !found {
                    lines.push(format!(
                        "resourcePacks:{}",
                        serde_json::to_string(&["vanilla", entry.as_str()]).unwrap_or_default()
                    ));
                }
                // Already enabled (an old diagnosis): there is nothing to back up.
                if changes || !found {
                    pre.before_touching().await?;
                    crate::fsutil::write_atomic(&path, (lines.join("\n") + "\n").as_bytes())
                        .await?;
                }
                Ok(format!("Resource pack {name} enabled in options.txt."))
            }
            FixAction::SetShaderPack { file } => {
                let name = single_segment(file)?;
                if !tokio::fs::try_exists(game_dir.join("shaderpacks").join(name))
                    .await
                    .unwrap_or(false)
                {
                    return Err(Error::InvalidInput(format!(
                        "shaderpacks/{name} does not exist"
                    )));
                }
                let mut changed = Vec::new();
                for rel in super::SHADER_SETTINGS {
                    let path = game_dir.join(rel);
                    let Ok(text) = tokio::fs::read_to_string(&path).await else {
                        continue;
                    };
                    if !text.lines().any(|l| l.trim().starts_with("shaderPack=")) {
                        continue;
                    }
                    let wanted = super::shader_line(name);
                    // Already chosen (an old diagnosis): there is nothing to back up.
                    if text
                        .lines()
                        .filter(|l| l.trim().starts_with("shaderPack="))
                        .any(|l| l.trim() != wanted)
                    {
                        let new: Vec<String> = text
                            .lines()
                            .map(|l| {
                                if l.trim().starts_with("shaderPack=") {
                                    wanted.clone()
                                } else {
                                    l.to_owned()
                                }
                            })
                            .collect();
                        pre.before_touching().await?;
                        crate::fsutil::write_atomic(&path, (new.join("\n") + "\n").as_bytes())
                            .await?;
                    }
                    changed.push(rel);
                }
                if changed.is_empty() {
                    return Err(Error::InvalidInput(format!(
                        "there is no shader configuration ({})",
                        super::SHADER_SETTINGS.join(", ")
                    )));
                }
                Ok(format!(
                    "Shader {name} selected in {}.",
                    changed.join(" and ")
                ))
            }
            FixAction::InstallDependency { .. } | FixAction::UpdateMod { .. } => {
                // With the game open it is not even worth querying the network.
                self.ensure_instance_stopped(instance_id).await?;
                let hecho = pre.made.is_some();
                let msg = pre
                    .content
                    .apply_content_fix_with_backup(instance_id, fix, &mut *pre.made)
                    .await;
                pre.created = !hecho && pre.made.is_some();
                msg
            }
            FixAction::UpdateLoader { at_least } => {
                self.ensure_instance_stopped(instance_id).await?;
                let list = self
                    .loader_versions(instance.game.loader, &instance.game.mc)
                    .await?;
                let Some(to) = newest_loader(&list, at_least).map(str::to_owned) else {
                    return Err(Error::InvalidInput(format!(
                        "there is no loader {at_least} or later for Minecraft {}",
                        instance.game.mc
                    )));
                };
                let new = to.clone();
                self.update_instance(instance_id, |i| i.game.loader_version = Some(new))
                    .await?;
                Ok(format!("The loader of this instance is now {to}."))
            }
            FixAction::ReinstallLoader => {
                // Deleting the loader that the game has loaded breaks it while running.
                self.ensure_instance_stopped(instance_id).await?;
                let removed = match self.installed_loader_id(&instance.game).await {
                    Some(id) => {
                        // `versions/<id>` is shared by every instance with the same loader.
                        for other in self.list_instances().await? {
                            if other.id != instance_id
                                && self.is_instance_running(&other.id).await
                                && self.installed_loader_id(&other.game).await.as_deref()
                                    == Some(id.as_str())
                            {
                                return Err(Error::InstanceRunning(other.id));
                            }
                        }
                        let dir = self
                            .paths()
                            .versions_dir()
                            .join(crate::paths::single_segment(&id)?);
                        match tokio::fs::remove_dir_all(&dir).await {
                            Ok(()) => true,
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                            Err(e) => return Err(Error::io(&dir, e)),
                        }
                    }
                    None => false,
                };
                Ok(if removed {
                    format!(
                        "Deleted the loader installation of '{}'; it will be reinstalled on launch. Mods, worlds and settings are untouched.",
                        instance.name
                    )
                } else {
                    format!(
                        "There was no loader installation to delete for '{}'; it will be checked on launch.",
                        instance.name
                    )
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The memory went down to 7680 MB and `-Xms64G` stayed: Java did not even start.
    #[tokio::test]
    async fn less_memory_takes_out_the_arguments_that_ask_for_more() {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core(dir.path()).await;
        let new = crate::instance::NewInstance {
            name: "Test".into(),
            game: crate::instance::GameVersion {
                mc: "1.21.1".into(),
                loader: crate::instance::LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        };
        let id = core.create_instance(new).await.unwrap().id;
        let args = ["-Xms64G", "-Dx=y", "-Xmx65536M", "-Xms512m"].map(String::from);
        core.update_instance(&id, |i| i.java.jvm_args = Some(args.into()))
            .await
            .unwrap();
        let fix = FixAction::SetMemory { mb: 7680 };
        let msg = core.apply_fix(&id, &fix).await.unwrap();
        assert!(msg.contains("-Xms64G -Xmx65536M"), "{msg}");
        let java = core.get_instance(&id).await.unwrap().java;
        assert_eq!(java.memory_mb, Some(7680));
        assert_eq!(java.jvm_args.unwrap(), ["-Dx=y", "-Xms512m"]);
    }

    #[test]
    fn a_beta_loader_only_if_no_stable_one_is_enough() {
        let list = [
            ("0.30.0-beta.7", false),
            ("0.29.0-beta.1", false),
            ("0.24.0", true),
            ("0.26.1", true),
            ("0.26.0", true),
        ]
        .map(|(v, stable)| LoaderVersion {
            version: v.into(),
            stable,
        });
        assert_eq!(newest_loader(&list, "0.25.0"), Some("0.26.1"));
        assert_eq!(newest_loader(&list, "0.27.0"), Some("0.30.0-beta.7"));
        assert_eq!(newest_loader(&list, "0.31.0"), None);
    }

    #[test]
    fn allowed_instance_file_rechaza_componentes_raros() {
        assert!(allowed_instance_file("options.txt").is_ok());
        assert!(allowed_instance_file("./config/foo/bar.toml").is_ok());
        for bad in [
            "../options.txt",
            "config/../options.txt",
            "config/../../options.txt",
            "/options.txt",
            "/config/x",
            "config/..",
            "C:\\options.txt",
            "C:options.txt",
            "\\\\servidor\\c\\config\\x",
            "config\\x",
        ] {
            assert!(allowed_instance_file(bad).is_err(), "{bad:?}");
        }
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use std::path::Path;

    use super::*;
    use crate::paths::is_plain_relative;
    use crate::proptest_util::{config, tricky_path};

    /// Paths made of the pieces that Doctor does accept and of those it does not.
    fn ruta_rara() -> impl Strategy<Value = String> {
        let trozo = prop_oneof![
            3 => Just("config".to_owned()),
            3 => prop::sample::select(&REGENERABLE_FILES[..]).prop_map(str::to_owned),
            3 => Just("..".to_owned()),
            1 => Just(".".to_owned()),
            1 => Just(String::new()),
            1 => Just("C:".to_owned()),
            1 => Just("\\".to_owned()),
            2 => "[a-z]{1,4}",
        ];
        (
            prop::sample::select(&["", "/", "./", "//", "C:/", "\\"][..]),
            prop::collection::vec(trozo, 0..5),
        )
            .prop_map(|(prefijo, trozos)| format!("{prefijo}{}", trozos.join("/")))
    }

    /// Almost-good paths: a file that Doctor can delete with a detail that leaves it
    /// equally valid (`./`, `//`, a lone `.`) or invalidates it (`C:`, `..`, empty, `\`).
    /// That way the "accepted" branch is really exercised.
    fn ruta_casi_valida() -> impl Strategy<Value = String> {
        let detalle = prop_oneof![
            3 => Just(".".to_owned()),
            3 => Just("C:".to_owned()),
            1 => Just("c:..".to_owned()),
            1 => Just("..".to_owned()),
            1 => Just(String::new()),
            1 => Just("a\\b".to_owned()),
        ];
        (
            ruta_valida(),
            prop::option::of((0usize..5, detalle)),
            prop::sample::select(&["", "./", ".//"][..]),
            prop::sample::select(&["/", "//", "/./"][..]),
        )
            .prop_map(|(mut comps, extra, prefijo, sep)| {
                if let Some((donde, d)) = extra {
                    let donde = donde.min(comps.len());
                    comps.insert(donde, d);
                }
                format!("{prefijo}{}", comps.join(sep))
            })
    }

    /// A file that Doctor can delete, as a list of components.
    fn ruta_valida() -> impl Strategy<Value = Vec<String>> {
        prop_oneof![
            prop::sample::select(&REGENERABLE_FILES[..]).prop_map(|f| vec![f.to_owned()]),
            prop::collection::vec("[a-z]{1,5}", 1..4).prop_map(|resto| {
                let mut v = vec!["config".to_owned()];
                v.extend(resto);
                v
            }),
        ]
    }

    proptest! {
        #![proptest_config(config(1024))]

        /// What is accepted is exactly what was requested, without discarding anything
        /// (`..`, the root, `\`): if something were discarded, the path would point to
        /// another file.
        #[test]
        fn solo_acepta_la_ruta_pedida(
            s in prop_oneof![
                2 => ruta_rara(),
                1 => tricky_path(),
                1 => "\\PC{0,30}",
                4 => ruta_casi_valida(),
            ],
        ) {
            if let Ok(comps) = allowed_instance_file(&s) {
                prop_assert!(!s.contains('\\'), "{s:?}");
                prop_assert!(!s.starts_with('/'), "{s:?}");
                let pedido: Vec<&str> =
                    s.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
                prop_assert_eq!(&comps, &pedido);
                // What `apply_fix` does afterwards: `safe_join` with those components. A `C:` in
                // the middle (a normal name on Linux, a drive on Windows) is rejected there; the
                // rest stays inside the base.
                let base = Path::new("base");
                let planos = comps.iter().all(|c| is_plain_relative(Path::new(c)));
                match safe_join(base, &comps.join("/")) {
                    Ok(out) => {
                        prop_assert!(planos, "{comps:?}");
                        let cola = out.strip_prefix(base).expect("dentro de la base");
                        let cola: Vec<_> = cola.components().collect();
                        prop_assert_eq!(cola.len(), comps.len());
                        prop_assert!(cola.iter().all(|c| matches!(c, Component::Normal(_))));
                    }
                    Err(_) => prop_assert!(!planos, "{comps:?}"),
                }
                match comps.as_slice() {
                    [uno] => prop_assert!(REGENERABLE_FILES.contains(&uno.as_str())),
                    [primero, ..] => prop_assert_eq!(primero, "config"),
                    [] => prop_assert!(false, "sin componentes"),
                }
            }
        }

        /// A valid path is accepted as is; with a `..` anywhere or with a leading `/`, it is
        /// rejected.
        #[test]
        fn un_punto_punto_o_la_raiz_la_invalidan(
            comps in ruta_valida(),
            donde in 0usize..5,
            con_punto in any::<bool>(),
        ) {
            let ok = if con_punto { format!("./{}", comps.join("/")) } else { comps.join("/") };
            prop_assert_eq!(allowed_instance_file(&ok).unwrap(), comps.clone());

            let mut con_padre = comps.clone();
            con_padre.insert(donde.min(comps.len()), "..".to_owned());
            let mala = con_padre.join("/");
            prop_assert!(allowed_instance_file(&mala).is_err(), "{mala:?}");
            let absoluta = format!("/{}", comps.join("/"));
            prop_assert!(allowed_instance_file(&absoluta).is_err(), "{absoluta:?}");
        }
    }

    /// A symbolic link in the path (or as the last component) never makes `apply_fix`
    /// touch anything outside the instance.
    #[cfg(unix)]
    mod enlaces {
        use std::collections::BTreeMap;
        use std::path::{Path, PathBuf};
        use std::sync::Arc;

        use super::*;
        use crate::Options;
        use crate::instance::{GameVersion, LoaderKind, NewInstance};
        use crate::secrets::MemoryStore;

        /// What each folder in the path before the file is like.
        #[derive(Clone, Copy, Debug)]
        enum Carpeta {
            Real,
            /// Link to a folder outside the instance.
            Fuera,
            /// Link to another folder inside the instance.
            Dentro,
        }

        #[derive(Clone, Copy, Debug)]
        enum Hoja {
            Archivo,
            /// Enlace a un archivo de fuera de la instancia.
            EnlaceFuera,
            Carpeta,
        }

        fn construir(
            base: &Path,
            comps: &[String],
            carpetas: &[Carpeta],
            hoja: Hoja,
            game: &Path,
            fuera: &Path,
            n: &mut usize,
        ) {
            std::fs::create_dir_all(base).unwrap();
            let (c, resto) = comps.split_first().unwrap();
            if resto.is_empty() {
                let p = base.join(c);
                match hoja {
                    Hoja::Archivo => std::fs::write(&p, "x").unwrap(),
                    Hoja::EnlaceFuera => {
                        let objetivo = fuera.join("objetivo.txt");
                        std::fs::write(&objetivo, "x").unwrap();
                        std::os::unix::fs::symlink(&objetivo, &p).unwrap();
                    }
                    Hoja::Carpeta => {
                        std::fs::create_dir_all(&p).unwrap();
                        std::fs::write(p.join("dentro.txt"), "x").unwrap();
                    }
                }
                return;
            }
            let (kind, kinds) = carpetas.split_first().unwrap();
            if let Carpeta::Real = kind {
                construir(&base.join(c), resto, kinds, hoja, game, fuera, n);
                return;
            }
            *n += 1;
            let real = match kind {
                Carpeta::Fuera => fuera.join(format!("o{n}")),
                _ => game.join(format!(".d{n}")),
            };
            construir(&real, resto, kinds, hoja, game, fuera, n);
            std::os::unix::fs::symlink(&real, base.join(c)).unwrap();
        }

        /// Files, links (with their target) and content of the whole tree.
        fn foto(dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                let t = std::fs::symlink_metadata(&p).unwrap().file_type();
                if t.is_symlink() {
                    out.insert(
                        p.clone(),
                        format!("l:{:?}", std::fs::read_link(&p).unwrap()),
                    );
                } else if t.is_dir() {
                    out.insert(p.clone(), "d".into());
                    foto(&p, out);
                } else {
                    out.insert(p.clone(), format!("f:{:?}", std::fs::read(&p).unwrap()));
                }
            }
        }

        fn ruta_y_carpetas() -> impl Strategy<Value = (Vec<String>, Vec<Carpeta>, Hoja)> {
            let carpeta = prop_oneof![
                Just(Carpeta::Real),
                Just(Carpeta::Fuera),
                Just(Carpeta::Dentro)
            ];
            let hoja = prop_oneof![
                Just(Hoja::Archivo),
                Just(Hoja::EnlaceFuera),
                Just(Hoja::Carpeta)
            ];
            // More weight on `config/…`: there the folders in the path do count.
            let comps = prop_oneof![
                1 => prop::sample::select(&REGENERABLE_FILES[..]).prop_map(|f| vec![f.to_owned()]),
                3 => (
                    prop::collection::vec("[a-z]{1,4}", 0..3),
                    "[a-z]{1,4}\\.toml"
                )
                    .prop_map(|(medio, hoja)| {
                        let mut v = vec!["config".to_owned()];
                        v.extend(medio);
                        v.push(hoja);
                        v
                    }),
            ];
            (comps, prop::collection::vec(carpeta, 3), hoja)
        }

        proptest! {
            #![proptest_config(config(80))]

            #[test]
            fn no_toca_nada_fuera_de_la_instancia(
                (comps, carpetas, hoja) in ruta_y_carpetas(),
            ) {
                let tmp = tempfile::tempdir().unwrap();
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let relativa = comps.join("/");
                // Decides the last link in the path: an `Fuera` followed by a `Dentro` returns to
                // the instance.
                let sale = comps.len() > 1
                    && matches!(
                        carpetas[..comps.len() - 1]
                            .iter()
                            .rev()
                            .find(|c| !matches!(c, Carpeta::Real)),
                        Some(Carpeta::Fuera)
                    );

                let (res, antes, despues, game) = rt.block_on(async {
                    let core = Core::open(Options {
                        data_dir: Some(tmp.path().join("datos")),
                        secrets: Some(Arc::new(MemoryStore::default())),
                        offline: true,
                        ..Options::default()
                    })
                    .await
                    .unwrap();
                    let inst = core
                        .create_instance(NewInstance {
                            name: "Enlaces".into(),
                            game: GameVersion {
                                mc: "1.20.4".into(),
                                loader: LoaderKind::Fabric,
                                loader_version: Some("0.15.7".into()),
                                extra: Default::default(),
                            },
                        })
                        .await
                        .unwrap();
                    let game = core.instance_game_dir(&inst.id).unwrap();
                    // Sibling of `game` with its name as a text prefix (`game-fuera`): a check by
                    // text prefix would consider it inside.
                    let fuera = PathBuf::from(format!("{}-fuera", game.display()));
                    std::fs::create_dir_all(&fuera).unwrap();
                    let mut n = 0;
                    construir(&game, &comps, &carpetas, hoja, &game, &fuera, &mut n);
                    let mut antes = BTreeMap::new();
                    foto(&fuera, &mut antes);
                    let res = core
                        .apply_fix(
                            &inst.id,
                            &FixAction::DeleteInstanceFile { relative_path: relativa.clone() },
                        )
                        .await;
                    let mut despues = BTreeMap::new();
                    foto(&fuera, &mut despues);
                    (res, antes, despues, game)
                });

                // Whatever happens, what is outside stays the same.
                prop_assert_eq!(&antes, &despues);
                match res {
                    Ok(_) => {
                        prop_assert!(!sale, "borró {relativa:?} con un enlace hacia fuera");
                        prop_assert!(
                            std::fs::symlink_metadata(game.join(&relativa)).is_err(),
                            "{relativa:?} sigue ahí"
                        );
                    }
                    Err(e) => {
                        prop_assert!(sale, "{relativa:?} debería poder borrarse: {e}");
                        prop_assert!(matches!(e, Error::InvalidPath(_)), "{e:?}");
                    }
                }
            }
        }
    }
}
