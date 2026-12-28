//! Leftovers of an abrupt shutdown, cleaned up when the core opens: the `.part` files
//! of downloads and copies that nobody finished, and what a restore cut between its
//! renames left set aside in `game.old-N` (the whole `game/`, or its mods and settings),
//! and what one cut while extracting left in `game.new-N` or `saves.new-N`. A restore cut after its
//! renames is finished (see `RestorePlan`), and so is one from the trash that left the backups inside
//! the instance.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::backup::{RestoreMode, is_settings_entry, remove_any, swap_paths};
use crate::file_lock::take_turn;
use crate::fsutil::{now_secs, write_json_std};
use crate::horizon::release::version_of_download;
use crate::instance::{GameVersion, JavaSettings, TRASH_BACKUPS, colocar_backups};
use crate::launcher::Core;
use crate::paths::Paths;
use crate::{Error, Result};

/// A `.part` not written to during this time belongs to a dead process. With less, it
/// is left alone: it may be the download of another window or of the CLI.
const PART_EDAD_MIN: Duration = Duration::from_secs(3600);

/// The same for a folder where something is unpacked: its date does not change while its inner
/// folders fill up.
const STAGING_MIN_AGE: Duration = Duration::from_secs(24 * 3600);

/// `game/` folders that content is downloaded into (`.part` next to each file). Datapacks
/// go into `saves/<world>/datapacks`.
const CONTENIDO: [&str; 4] = ["mods", "horizon-mods", "resourcepacks", "shaderpacks"];

/// Prefix of the file that a restore has in the instance folder while it runs.
const RESTORE_MARKER: &str = ".restoring-";

/// `<instance>/.restoring-<epoch>`, the epoch of the `.new-` and `.old-` folders of a restore.
/// The restore keeps it locked and the system lets go of the lock if the process dies: this is
/// how whoever opens Shard tells a restore under way, not to be touched, from one that was cut,
/// even if it was a second ago. It is deleted when the restore ends, well or not.
pub(crate) struct RestoreMarker {
    epoch: i64,
    path: PathBuf,
    _lock: fs::File,
}

impl RestoreMarker {
    pub(crate) fn new(instance_dir: &Path) -> Result<Self> {
        let mut epoch = now_secs();
        loop {
            let path = marker_path(instance_dir, epoch);
            match fs::File::create_new(&path) {
                Ok(file) => {
                    let locked = file.try_lock();
                    // Another Shard that opens may take it for a dead one before it is locked.
                    let taken = matches!(locked, Err(fs::TryLockError::WouldBlock));
                    if !taken && path.exists() {
                        // On a disk without locks nobody else can take it either (see `Owner`).
                        if let Err(e) = locked {
                            tracing::warn!(error = %e, "could not lock the restore marker");
                        }
                        return Ok(Self {
                            epoch,
                            path,
                            _lock: file,
                        });
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Error::io(&path, e)),
            }
            epoch += 1;
        }
    }

    pub(crate) fn epoch(&self) -> i64 {
        self.epoch
    }

    /// Before swapping the files. The plans of earlier cut restores no longer hold: they are of
    /// files that this one replaces.
    pub(crate) fn write_plan(&self, plan: &RestorePlan) -> Result<()> {
        let dir = self.path.parent().unwrap_or(Path::new(""));
        for epoch in pending_plans(dir) {
            let _ = fs::remove_file(plan_path(dir, epoch));
        }
        write_json_std(&plan_path(dir, self.epoch), plan)
    }

    /// Everything is in its place, or back as it was.
    pub(crate) fn forget_plan(&self) {
        let dir = self.path.parent().unwrap_or(Path::new(""));
        let _ = fs::remove_file(plan_path(dir, self.epoch));
    }
}

impl Drop for RestoreMarker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn marker_path(instance_dir: &Path, epoch: i64) -> PathBuf {
    instance_dir.join(format!("{RESTORE_MARKER}{epoch}"))
}

/// `<instance>/.restoring-<epoch>.json`: what a restore does after swapping the files, written
/// before, so that the next start can do it if Shard is killed in between. The pairs are what
/// there was and what goes in its place.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RestorePlan {
    pub(crate) mode: RestoreMode,
    /// What the swap sets aside: `game`, `saves` or the entries of the mods and settings.
    pub(crate) set_aside: Vec<String>,
    pub(crate) content: Option<(Option<String>, String)>,
    /// The record of the pack (`upgrade.json`).
    #[serde(default)]
    pub(crate) upgrade: Option<(Option<String>, Option<String>)>,
    pub(crate) game: Option<(GameVersion, GameVersion)>,
    pub(crate) java: Option<(JavaSettings, JavaSettings)>,
    /// See `Core::last_game_opened`.
    pub(crate) last_game: Option<(i64, Option<u32>)>,
}

impl RestorePlan {
    /// Whether the files of the backup are all in place. If not, neither the version nor the
    /// records were saved, and what was set aside goes back.
    fn swapped(&self, instance_dir: &Path, epoch: i64) -> bool {
        let exists = |p: &Path| fs::symlink_metadata(p).is_ok();
        let [target, new, old] = swap_paths(self.mode, instance_dir, epoch);
        if self.mode == RestoreMode::ModsAndSettings {
            names_in(&new).is_empty() && self.set_aside.iter().all(|n| exists(&old.join(n)))
        } else {
            exists(&target) && !exists(&new) && (self.set_aside.is_empty() || exists(&old))
        }
    }
}

fn plan_path(instance_dir: &Path, epoch: i64) -> PathBuf {
    instance_dir.join(format!("{RESTORE_MARKER}{epoch}.json"))
}

/// The epochs of the plans in the folder of an instance.
fn pending_plans(instance_dir: &Path) -> Vec<i64> {
    names_in(instance_dir)
        .iter()
        .filter_map(|n| {
            let epoch = n.to_str()?.strip_prefix(RESTORE_MARKER)?;
            epoch.strip_suffix(".json")?.parse().ok()
        })
        .collect()
}

/// Whose are the `.new-<epoch>` and `.old-<epoch>` folders of an instance.
enum Owner {
    /// A restore that is running.
    Alive,
    /// A restore whose process died. While this is held, no other Shard deals with them.
    Dead(fs::File),
    /// There is no way to know: from a Shard without markers, or on a disk without locks.
    Unknown,
}

impl Owner {
    fn of(instance_dir: &Path, epoch: i64) -> Self {
        // For writing: NFS does not lock a file that is only open for reading.
        let marker = marker_path(instance_dir, epoch);
        let Ok(file) = fs::File::options().write(true).open(marker) else {
            return Owner::Unknown;
        };
        match file.try_lock() {
            Ok(()) => Owner::Dead(file),
            Err(fs::TryLockError::WouldBlock) => Owner::Alive,
            Err(fs::TryLockError::Error(_)) => Owner::Unknown,
        }
    }

    /// Whether the restore was cut for sure. Without a marker, as with the `.part` files: once
    /// it is old.
    fn is_gone(&self, epoch: i64) -> bool {
        match self {
            Owner::Alive => false,
            Owner::Dead(_) => true,
            Owner::Unknown => now_secs().saturating_sub(epoch) >= PART_EDAD_MIN.as_secs() as i64,
        }
    }
}

impl Core {
    /// Sweeps the old `.part` files and puts back in place what a cut restore set aside.
    /// It is best effort: a failure does not prevent opening.
    pub(crate) async fn barrer_restos(&self) {
        for dir in instance_dirs(self.paths()) {
            if let Some(id) = dir.file_name().and_then(|n| n.to_str())
                && let Err(e) = self.content().recover_upgrade(id).await
            {
                tracing::warn!(error = %e, instance = %id, "could not undo an interrupted upgrade");
            }
            for epoch in pending_plans(&dir) {
                let owner = Owner::of(&dir, epoch);
                if owner.is_gone(epoch)
                    && let Err(e) = self.finish_cut_restore(&dir, epoch).await
                {
                    tracing::warn!(error = %e, dir = %dir.display(), "could not finish an interrupted restore");
                }
            }
        }
        let paths = self.paths().clone();
        let _ = tokio::task::spawn_blocking(move || barrer(&paths)).await;
        for dir in instance_dirs(self.paths()) {
            if let Err(e) = self.take_out_backups(&dir).await {
                tracing::warn!(error = %e, "the backups are still inside the instance");
            }
        }
        self.sweep_horizon().await;
    }

    /// The archives of the Horizon builds, which are deleted once installed, and what was being
    /// unpacked. With the turn of whoever installs that version: a computer can sleep for days
    /// halfway through an install.
    async fn sweep_horizon(&self) {
        let root = self.paths().root();
        for sub in ["downloads", "builds"] {
            let dir = root.join("horizon").join(sub);
            for name in names_in(&dir) {
                let (path, name) = (dir.join(&name), name.to_string_lossy());
                let version = if sub == "downloads" {
                    version_of_download(&name)
                } else {
                    unpacked_version(&name)
                };
                let Some(version) = version.filter(|_| is_old_staging(&path)) else {
                    continue;
                };
                let turn = format!("horizon-{version}");
                // On a disk without locks nobody can tell, and it stays.
                if let Ok(Some(_turn)) = take_turn(root, &turn, Some(Duration::ZERO)).await
                    && is_old_staging(&path)
                {
                    let _ = tokio::task::spawn_blocking(move || remove_any(&path)).await;
                }
            }
        }
    }

    /// Shard was killed while it restored the instance from the trash, before taking its backups
    /// out: they go to where they are looked for, with those made since then.
    async fn take_out_backups(&self, instance: &Path) -> Result<()> {
        let inside = instance.join(TRASH_BACKUPS);
        let Some(id) = instance.file_name().and_then(|n| n.to_str()) else {
            return Ok(());
        };
        let backups = self.paths().backups_dir().join(id);
        if inside.is_dir() && backups.exists() {
            return self.merge_backups(id, &inside).await;
        }
        colocar_backups(&inside, &backups)
    }

    /// Finishes a restore whose Shard was killed after swapping the files, so that they do not stay
    /// with the version and the records of the previous ones. On an error, or if another Shard is
    /// busy with the instance, its plan stays for the next start.
    async fn finish_cut_restore(&self, dir: &Path, epoch: i64) -> Result<()> {
        let Some(id) = dir.file_name().and_then(|n| n.to_str()) else {
            return Ok(());
        };
        let name = format!("backup-{id}");
        let copy = take_turn(self.paths().root(), &name, Some(Duration::ZERO)).await;
        // With the turn: a restore of another Shard may have just thrown it away.
        let path = plan_path(dir, epoch);
        let Some(plan) = crate::fsutil::read_json::<RestorePlan>(&path).await? else {
            return Ok(());
        };
        if plan.swapped(dir, epoch) {
            let Ok(_copy) = copy else { return Ok(()) };
            let (Ok(_all), _here) = self.sessions_turn().await else {
                return Ok(());
            };
            // Whoever played after the cut did it with the version that is saved now: with the one
            // of the backup, the worlds could be damaged.
            if self.last_game_opened(id).await == plan.last_game
                && !self.is_instance_running(id).await
            {
                self.finish_restore(id, epoch, plan).await?;
                tracing::info!(instance = %id, "finished an interrupted restore");
            } else {
                tracing::warn!(instance = %id, "the game was opened after an interrupted restore: it is not finished");
            }
        }
        fs::remove_file(&path).map_err(|e| Error::io(&path, e))
    }
}

fn barrer(paths: &Paths) {
    // Core folders: the whole tree.
    for dir in [
        paths.versions_dir(),
        paths.libraries_dir(),
        paths.assets_dir(),
        paths.java_dir(),
        paths.installers_dir(),
    ] {
        barrer_part(&dir, true);
    }
    for sub in ["downloads", "server"] {
        barrer_part(&paths.root().join("horizon").join(sub), false);
    }
    crate::bedrock::content::sweep_imports(&paths.root().join("cache"));
    barrer_part(&paths.root().join("bedrock/engines/bol"), false);
    for server in read_dir_dirs(&paths.hosting_dir()) {
        barrer_part(&server.join("server"), false);
    }

    for e in read_dir_dirs(&paths.backups_dir()) {
        barrer_part(&e, false);
    }
    for instancia in instance_dirs(paths) {
        let game = instancia.join("game");
        devolver_apartada(&instancia, &instancia, "game");
        devolver_apartada(&instancia, &game, "saves");
        put_back_cut_undo(&instancia);
        remove_half_extracted(&instancia, &instancia, "game");
        remove_half_extracted(&instancia, &game, "saves");
        remove_dead_markers(&instancia);
        for carpeta in CONTENIDO {
            barrer_part(&game.join(carpeta), false);
        }
        // Datapacks go into each world; the rest of the world is not touched.
        for mundo in read_dir_dirs(&game.join("saves")) {
            barrer_part(&mundo.join("datapacks"), false);
        }
    }
}

/// The folders of the instances, also those on another disk with a link here, without the hidden
/// ones of a half-done import.
fn instance_dirs(paths: &Paths) -> Vec<PathBuf> {
    let instances = paths.instances_dir();
    let mut dirs = read_dir_dirs(&instances);
    // Not a link to another instance: what is in it is of the one with that id.
    let root = fs::canonicalize(&instances).unwrap_or_else(|_| instances.clone());
    dirs.extend(names_in(&instances).into_iter().filter_map(|name| {
        let link = instances.join(name);
        let elsewhere = |to: PathBuf| to.is_dir() && !to.starts_with(&root);
        (link.is_symlink() && fs::canonicalize(&link).is_ok_and(elsewhere)).then_some(link)
    }));
    dirs.retain(|d| {
        d.file_name()
            .is_some_and(|n| !n.to_string_lossy().starts_with('.'))
    });
    dirs
}

/// Subfolders (not links) of `dir`; empty if it cannot be read.
fn read_dir_dirs(dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entradas) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entradas
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect()
}

/// Deletes from `dir` (and from its subfolders if `recursivo`) the core's `.part`
/// files not written to for `PART_EDAD_MIN`. It does not follow links.
fn barrer_part(dir: &Path, recursivo: bool) {
    barrer_viejos(dir, recursivo, &es_part_del_nucleo);
}

/// Deletes from `dir`, the folder of the AppImage, what an app update that was killed left there:
/// `<name>` (0.2.0 and earlier) and the `.part` files of `<name>`, if they are old.
pub(crate) fn sweep_update(dir: &Path, name: &str) {
    barrer_viejos(dir, false, &|n| {
        n.strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || (rest.starts_with('.') && es_part_del_nucleo(n)))
    });
}

fn barrer_viejos(dir: &Path, recursivo: bool, es_resto: &dyn Fn(&str) -> bool) {
    let Ok(entradas) = fs::read_dir(dir) else {
        return;
    };
    for e in entradas.flatten() {
        let Ok(tipo) = e.file_type() else { continue };
        if tipo.is_dir() {
            if recursivo {
                barrer_viejos(&e.path(), true, es_resto);
            }
        } else if tipo.is_file()
            && es_resto(&e.file_name().to_string_lossy())
            && last_written(&e.path()).is_ok_and(es_viejo)
        {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Whether nobody has touched `path` for a day.
fn is_old_staging(path: &Path) -> bool {
    let old = |t: SystemTime| t.elapsed().is_ok_and(|age| age >= STAGING_MIN_AGE);
    last_written(path).is_ok_and(old)
}

/// The version of a folder where a Horizon build is unpacked (`.<version>.<hex>.tmp`).
fn unpacked_version(name: &str) -> Option<&str> {
    let (version, hex) = name
        .strip_prefix('.')?
        .strip_suffix(".tmp")?
        .rsplit_once('.')?;
    (is_random(hex) && !version.is_empty()).then_some(version)
}

/// Not `DirEntry::metadata`: on Windows it gives what the folder has noted, which does not change
/// while a file is still open for writing.
fn last_written(path: &Path) -> std::io::Result<SystemTime> {
    fs::symlink_metadata(path)?.modified()
}

fn es_viejo(modificado: SystemTime) -> bool {
    modificado.elapsed().is_ok_and(|edad| edad >= PART_EDAD_MIN)
}

/// The names that the core gives to what it downloads: `<file>.<8 hex>.part`
/// (downloads) and `backup-<n>.zip.part` (copies). Only those: a `.part` of another
/// program, in the mods folder for example, is not touched.
fn es_part_del_nucleo(nombre: &str) -> bool {
    let Some(base) = nombre.strip_suffix(".part") else {
        return false;
    };
    if let Some(n) = base
        .strip_prefix("backup-")
        .and_then(|r| r.strip_suffix(".zip"))
    {
        return !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    }
    base.rsplit_once('.')
        .is_some_and(|(antes, hex)| !antes.is_empty() && is_random(hex))
}

/// The eight hexadecimal digits that Shard puts in the names of its temporary files.
fn is_random(hex: &str) -> bool {
    hex.len() == 8 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// If `carpeta/nombre` is missing and there is any `carpeta/nombre.old-<epoch>[-<n>]`
/// (what `swap_in` sets aside before putting the new one in), it puts the most recent
/// back in place. If `carpeta/nombre` exists it touches nothing, not even the `.old-*`, and
/// neither if a restore of `instancia` is between its two renames right now.
fn devolver_apartada(instancia: &Path, carpeta: &Path, nombre: &str) {
    if fs::symlink_metadata(carpeta.join(nombre)).is_ok() {
        return;
    }
    let Ok(entradas) = fs::read_dir(carpeta) else {
        return;
    };
    let prefijo = format!("{nombre}.old-");
    let mejor = entradas
        .flatten()
        // Or a link to a folder on another disk, also while that disk is not there.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()))
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let sufijo = n.strip_prefix(&prefijo)?.to_owned();
            let (epoca, copia) = match sufijo.split_once('-') {
                Some((ep, n)) => (ep.parse::<i64>().ok()?, n.parse::<u32>().ok()?),
                None => (sufijo.parse::<i64>().ok()?, 1),
            };
            Some(((epoca, copia), e.path()))
        })
        .max_by_key(|(clave, _)| *clave);
    let Some(((epoca, _), apartada)) = mejor else {
        return;
    };
    let owner = Owner::of(instancia, epoca);
    if matches!(owner, Owner::Alive) {
        return;
    }
    let destino = carpeta.join(nombre);
    match fs::rename(&apartada, &destino) {
        Ok(()) => tracing::info!(
            desde = %apartada.display(),
            "moved back the folder that an interrupted restore had set aside"
        ),
        Err(e) => tracing::warn!(
            error = %e,
            desde = %apartada.display(),
            "could not move back the folder set aside by an interrupted restore"
        ),
    }
}

/// The `<name>.new-<epoch>` folders of `dir`, where a restore extracts.
fn staging_dirs(dir: &Path, name: &str) -> Vec<(i64, PathBuf)> {
    let prefix = format!("{name}.new-");
    read_dir_dirs(dir)
        .into_iter()
        .filter_map(|p| {
            let epoch = p.file_name()?.to_str()?.strip_prefix(&prefix)?.parse();
            Some((epoch.ok()?, p))
        })
        .collect()
}

/// The names in `dir`; empty if it cannot be read.
fn names_in(dir: &Path) -> Vec<std::ffi::OsString> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name())
        .collect()
}

/// A "mods and settings" restore (the doctor's undo) sets aside in `game.old-<epoch>` only the
/// entries it replaces, so when it is cut `game/` is there, but without its mods. While
/// `game.new-<epoch>` has something left to put in place, the swap did not end: what was set
/// aside goes back.
fn put_back_cut_undo(instance: &Path) {
    let game = instance.join("game");
    for (epoch, new) in staging_dirs(instance, "game") {
        // Before looking: another Shard that opens now may be putting it back.
        let owner = Owner::of(instance, epoch);
        if !owner.is_gone(epoch) {
            continue;
        }
        let old = instance.join(format!("game.old-{epoch}"));
        let (mut set_aside, pending) = (names_in(&old), names_in(&new));
        // Something else in `game.old-` is a whole `game/`.
        let only_settings = set_aside
            .iter()
            .all(|n| n.to_str().is_some_and(is_settings_entry));
        // Everything is set aside before the first one gets in, so a cut never leaves in `game/`
        // both something set aside and something pending. If both are there, one was made later
        // (the game was opened): nobody knows which one is good.
        let in_game = |n: &std::ffi::OsString| game.join(n).exists();
        let made_later = set_aside.iter().any(in_game) && pending.iter().any(in_game);
        if !old.exists() || pending.is_empty() || !only_settings || made_later {
            continue;
        }
        // First the ones already replaced: if this is cut too, the next start can go on.
        set_aside.sort_by_key(|n| !in_game(n));
        let back = set_aside.iter().try_for_each(|n| {
            let from = old.join(n);
            fs::symlink_metadata(&from).map_err(|e| Error::io(&from, e))?;
            // What is in its place came from the backup, which still has it.
            remove_any(&game.join(n))?;
            fs::rename(&from, game.join(n)).map_err(|e| Error::io(&from, e))
        });
        match back {
            Ok(()) => {
                let _ = fs::remove_dir(&old);
                let _ = fs::remove_dir_all(&new);
                tracing::info!(from = %old.display(), "moved back what an interrupted undo had set aside");
            }
            Err(e) => {
                tracing::warn!(error = %e, from = %old.display(), "could not move back what an interrupted undo had set aside");
            }
        }
    }
}

/// Deletes the `<dir>/<name>.new-<epoch>` of the cut restores of `instance`: a copy, often a
/// partial one, of what is still in the backup. If there is a `.old-` of that epoch, the restore
/// was cut later than that and nothing is touched.
fn remove_half_extracted(instance: &Path, dir: &Path, name: &str) {
    for (epoch, new) in staging_dirs(dir, name) {
        let owner = Owner::of(instance, epoch);
        if !owner.is_gone(epoch) || dir.join(format!("{name}.old-{epoch}")).exists() {
            continue;
        }
        match fs::remove_dir_all(&new) {
            Ok(()) => {
                tracing::info!(path = %new.display(), "deleted what an interrupted restore had extracted");
            }
            Err(e) => {
                tracing::warn!(error = %e, path = %new.display(), "could not delete what an interrupted restore had extracted");
            }
        }
    }
}

/// Deletes the markers of cut restores. One whose `.new-` folder or plan is still there stays: it
/// is what lets the next start deal with it, however recent it is.
fn remove_dead_markers(instance: &Path) {
    let mut staging = staging_dirs(instance, "game");
    staging.extend(staging_dirs(&instance.join("game"), "saves"));
    let plans = pending_plans(instance);
    for name in names_in(instance) {
        let Some(epoch) = name
            .to_str()
            .and_then(|n| n.strip_prefix(RESTORE_MARKER)?.parse::<i64>().ok())
        else {
            continue;
        };
        if staging.iter().all(|(e, _)| *e != epoch)
            && !plans.contains(&epoch)
            && let Owner::Dead(_lock) = Owner::of(instance, epoch)
        {
            let _ = fs::remove_file(marker_path(instance, epoch));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use super::*;
    use crate::testutil;

    fn escribir(path: &Path, texto: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, texto).unwrap();
    }

    /// A file that nobody has touched for `horas`.
    fn viejo(path: &Path, horas: u64) {
        escribir(path, "resto");
        let hace = SystemTime::now() - Duration::from_secs(horas * 3600);
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(hace)
            .unwrap();
    }

    fn carpeta(path: &Path, texto: &str) {
        escribir(&path.join("marca.txt"), texto);
    }

    fn leer(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[tokio::test]
    async fn los_part_viejos_desaparecen_al_abrir() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let restos = [
            r.join("libraries/org/x/x.jar.0badf00d.part"),
            r.join("assets/objects/ab/abcdef.12345678.part"),
            r.join("versions/1.21/1.21.json.deadbeef.part"),
            r.join("java/jdk-21/lib/modules.0a0b0c0d.part"),
            r.join("installers/forge.jar.00000001.part"),
            r.join("horizon/downloads/b-linux.tar.gz.00000002.part"),
            r.join("horizon/server/26.1.jar.00000003.part"),
            r.join("backups/mi/backup-1700000000.zip.part"),
            r.join("instances/mi/game/mods/m.jar.cafebabe.part"),
            r.join("instances/mi/game/resourcepacks/p.zip.cafebabe.part"),
            r.join("instances/mi/game/shaderpacks/s.zip.cafebabe.part"),
            r.join("instances/mi/game/horizon-mods/.m.hmod.0a0b0c0d.download.cafebabe.part"),
            r.join("instances/mi/game/saves/m/datapacks/d.zip.cafebabe.part"),
        ];
        for p in &restos {
            viejo(p, 2);
        }
        testutil::core(r).await;
        for p in &restos {
            assert!(!p.exists(), "sigue ahí: {}", p.display());
        }
    }

    /// The other downloads of the core: the Bedrock engine and the server.jar of an own server.
    #[tokio::test]
    async fn the_old_parts_of_the_bedrock_engine_and_of_own_servers_go_too() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let host = testutil::core(r).await.bedrock_host();
        let left = [
            crate::download::part_path(&host.data.join(crate::bedrock::bol::APPIMAGE)),
            crate::download::part_path(&r.join("hosting/mi/server/server.jar")),
        ];
        for p in &left {
            viejo(p, 2);
        }
        testutil::core(r).await;
        let still: Vec<_> = left.iter().filter(|p| p.exists()).collect();
        assert!(still.is_empty(), "{still:?}");
    }

    /// A backup or a download that takes more than an hour, and another Shard opens meanwhile.
    #[tokio::test]
    async fn a_part_that_is_still_being_written_stays() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("backups/mi/backup-1700000000.zip.part");
        viejo(&part, 2);
        let mut writing = fs::File::options().append(true).open(&part).unwrap();
        writing.write_all(b"more").unwrap();
        testutil::core(tmp.path()).await;
        assert!(part.exists());
    }

    #[tokio::test]
    async fn solo_se_barren_los_part_del_nucleo_y_los_viejos() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let quedan = [
            // Recent: it may be a download from another window or from the CLI.
            r.join("libraries/x.jar.0badf00d.part"),
            r.join("backups/mi/backup-1700000000.zip.part"),
            // Names that the core does not give.
            r.join("instances/mi/game/mods/otro.part"),
            r.join("instances/mi/game/mods/m.jar.NOHEX123.part"),
            r.join("instances/mi/game/mods/m.jar.0badf00d"),
            r.join("instances/mi/game/mods/backup-1.zip.part.txt"),
            // Inside the game, outside the content folders (worlds).
            r.join("instances/mi/game/saves/m/x.jar.0badf00d.part"),
            r.join("instances/mi/game/mods/sub/m.jar.0badf00d.part"),
        ];
        for (i, p) in quedan.iter().enumerate() {
            // The first two, recent; the rest, old.
            if i < 2 {
                escribir(p, "resto");
            } else {
                viejo(p, 5);
            }
        }
        testutil::core(r).await;
        for p in &quedan {
            assert!(p.exists(), "se borró: {}", p.display());
        }
    }

    #[tokio::test]
    async fn game_old_vuelve_si_falta_game() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        carpeta(&inst.join("game.old-1700000000"), "de antes");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/marca.txt")), "de antes");
        assert!(!inst.join("game.old-1700000000").exists());
    }

    #[tokio::test]
    async fn si_game_existe_no_se_toca_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        carpeta(&inst.join("game"), "actual");
        carpeta(&inst.join("game.old-1700000000"), "previa");
        carpeta(&inst.join("game.new-1700000000"), "a medias");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/marca.txt")), "actual");
        assert_eq!(leer(&inst.join("game.old-1700000000/marca.txt")), "previa");
        assert_eq!(
            leer(&inst.join("game.new-1700000000/marca.txt")),
            "a medias"
        );
    }

    #[tokio::test]
    async fn vuelve_la_mas_reciente_y_las_otras_se_quedan() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        // 999 < 1000 as a number, not as text; and `-3` is later than `-2`.
        for (n, t) in [
            ("game.old-999", "a"),
            ("game.old-1000", "b"),
            ("game.old-1000-2", "c"),
            ("game.old-1000-10", "d"),
            ("game.old-1000-3", "e"),
        ] {
            carpeta(&inst.join(n), t);
        }
        // What is not a folder with an epoch does not count.
        escribir(&inst.join("game.old-2000"), "archivo");
        carpeta(&inst.join("game.old-ayer"), "x");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/marca.txt")), "d");
        assert!(inst.join("game.old-999").exists());
        assert!(inst.join("game.old-1000-3").exists());
        assert!(!inst.join("game.old-1000-10").exists());
    }

    #[tokio::test]
    async fn saves_old_vuelve_si_falta_saves() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("instances/mi/game");
        escribir(&game.join("options.txt"), "o");
        carpeta(&game.join("saves.old-1700000000"), "mundos de antes");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&game.join("saves/marca.txt")), "mundos de antes");
        assert_eq!(leer(&game.join("options.txt")), "o");
    }

    /// "Mods and settings" (the doctor's undo) sets aside only `mods/`, `config/`… in
    /// `game.old-N`. Cut before the restored ones get in, `game/` is there but without its mods:
    /// they go back too, also what a Shard without markers left.
    #[tokio::test]
    async fn the_mods_set_aside_by_a_cut_undo_go_back() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        carpeta(&inst.join("game/saves/m"), "world");
        carpeta(&inst.join("game.old-1700000000/mods"), "my mods");
        carpeta(&inst.join("game.old-1700000000/config"), "my config");
        // `config` was already in place when it was cut; `mods` was not.
        carpeta(&inst.join("game/config"), "of the backup");
        carpeta(&inst.join("game.new-1700000000/mods"), "of the backup");
        // Another one, cut before setting `mods` aside.
        let early = tmp.path().join("instances/early");
        carpeta(&early.join("game/mods"), "my mods");
        carpeta(&early.join("game.old-1700000000/config"), "my config");
        carpeta(&early.join("game.new-1700000000/mods"), "of the backup");
        carpeta(&early.join("game.new-1700000000/config"), "of the backup");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/saves/m/marca.txt")), "world");
        for inst in [inst, early] {
            assert_eq!(leer(&inst.join("game/mods/marca.txt")), "my mods");
            assert_eq!(leer(&inst.join("game/config/marca.txt")), "my config");
            assert_eq!(names_in(&inst), ["game"]);
        }
    }

    /// If the game was opened after the cut, `game/` has new mods or settings: they are not
    /// replaced with the old ones.
    #[tokio::test]
    async fn a_cut_undo_does_not_replace_what_was_made_later() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        carpeta(&inst.join("game/mods"), "made later");
        carpeta(&inst.join("game.old-1700000000/mods"), "my mods");
        carpeta(&inst.join("game.new-1700000000/mods"), "of the backup");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/mods/marca.txt")), "made later");
        assert_eq!(
            leer(&inst.join("game.old-1700000000/mods/marca.txt")),
            "my mods"
        );

        // Here only `options.txt` was not in place yet, and there was none before: it is the game
        // that made it, after the cut.
        let inst = tmp.path().join("instances/later");
        carpeta(&inst.join("game/mods"), "added later");
        escribir(&inst.join("game/options.txt"), "made later");
        carpeta(&inst.join("game.old-1700000000/mods"), "my mods");
        escribir(&inst.join("game.new-1700000000/options.txt"), "backup");
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/mods/marca.txt")), "added later");
    }

    /// Another window opens while a restore is between its two renames: `game/` is missing, but
    /// it is not a cut.
    #[tokio::test]
    async fn the_game_folder_of_a_live_restore_is_not_moved_back() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        fs::create_dir_all(&inst).unwrap();
        let marker = RestoreMarker::new(&inst).unwrap();
        let old = inst.join(format!("game.old-{}", marker.epoch()));
        carpeta(&old, "set aside");
        testutil::core(tmp.path()).await;
        assert!(old.exists() && !inst.join("game").exists());
        assert!(marker.path.exists());

        // Dead, with its marker left behind: it goes back at once, and the marker goes away.
        let path = marker.path.clone();
        drop(marker);
        fs::write(&path, "").unwrap();
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/marca.txt")), "set aside");
        assert_eq!(names_in(&inst), ["game"]);
    }

    /// What a restore killed while extracting leaves: a second copy of the game, or of the worlds
    /// (which then goes into every backup). It is deleted at once if the restore left its marker,
    /// and when it is old if it did not; never while the restore is alive.
    #[tokio::test]
    async fn half_extracted_folders_are_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let inst = tmp.path().join("instances/mi");
        carpeta(&inst.join("game/saves/m"), "world");
        let now = now_secs();
        let cut = now - 60;
        escribir(&marker_path(&inst, cut), "");
        let gone = [
            inst.join("game.new-1700000000"),
            inst.join("game/saves.new-1700000000"),
            inst.join(format!("game.new-{cut}")),
            inst.join(format!("game/saves.new-{cut}")),
        ];
        let marker = RestoreMarker::new(&inst).unwrap();
        let stay = [
            inst.join(format!("game.new-{}", marker.epoch())),
            // Without a marker: a Shard of another version may be restoring now.
            inst.join(format!("game.new-{}", now - 30)),
        ];
        for p in gone.iter().chain(&stay) {
            carpeta(p, "half");
        }
        testutil::core(tmp.path()).await;
        assert_eq!(leer(&inst.join("game/saves/m/marca.txt")), "world");
        for p in &gone {
            assert!(!p.exists(), "still there: {}", p.display());
        }
        for p in &stay {
            assert!(p.exists(), "deleted: {}", p.display());
        }
        assert!(!marker_path(&inst, cut).exists());
        assert!(marker.path.exists());
    }

    #[tokio::test]
    async fn sin_instancias_ni_carpetas_abrir_no_crea_nada() {
        let tmp = tempfile::tempdir().unwrap();
        testutil::core(tmp.path()).await;
        let nombres: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(nombres.is_empty(), "{nombres:?}");
    }

    #[test]
    fn nombres_del_nucleo() {
        for si in [
            "a.jar.0badf00d.part",
            "backup-17.zip.part",
            ".x.00000000.part",
        ] {
            assert!(es_part_del_nucleo(si), "{si}");
        }
        for no in [
            "a.part",
            "a.jar.0BADF00D.part",
            "a.jar.0badf00.part",
            "a.jar.0badf00d",
            "backup-.zip.part",
            "backup-x.zip.part",
            ".0badf00d.part",
        ] {
            assert!(!es_part_del_nucleo(no), "{no}");
        }
    }

    // -----------------------------------------------------------------
    // Cuts in a restore
    // -----------------------------------------------------------------

    use proptest::prelude::*;

    use crate::proptest_util::config;

    type Arbol = BTreeMap<String, String>;

    fn arbol() -> impl Strategy<Value = Arbol> {
        prop::collection::btree_map(
            prop::sample::select(vec![
                "options.txt",
                "mods/a.jar",
                "config/a/b.toml",
                "saves/m/level.dat",
                "saves/n/region/r.0.0.mca",
            ])
            .prop_map(str::to_owned),
            "[a-z]{1,8}",
            1..5,
        )
    }

    fn poner(dir: &Path, arbol: &Arbol) {
        fs::create_dir_all(dir).unwrap();
        for (ruta, texto) in arbol {
            escribir(&dir.join(ruta), texto);
        }
    }

    fn leer_arbol(dir: &Path) -> Arbol {
        fn rec(base: &Path, dir: &Path, out: &mut Arbol) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    rec(base, &p, out);
                } else {
                    let rel = p
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(rel, fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut out = Arbol::new();
        rec(dir, dir, &mut out);
        out
    }

    /// Leaves the disk as a restore that died after step `corte` would leave it (the same
    /// steps as `swap_in`, one by one):
    /// 0 nothing, 1 `game.new-E` written, 2 `game` set aside as `game.old-E`,
    /// 3 `game.new-E` put in place as `game`, 4 `game.old-E` deleted.
    fn cortar(inst: &Path, antes: &Arbol, nuevo: &Arbol, corte: u8, previo: Option<&Arbol>) {
        const E: i64 = 1_700_000_000;
        // A `game.old-N` from an earlier cut, older than the current one.
        if let Some(p) = previo {
            poner(&inst.join(format!("game.old-{}", E - 1000)), p);
        }
        poner(&inst.join("game"), antes);
        if corte >= 1 {
            poner(&inst.join(format!("game.new-{E}")), nuevo);
        }
        if corte >= 2 {
            fs::rename(inst.join("game"), inst.join(format!("game.old-{E}"))).unwrap();
        }
        if corte >= 3 {
            fs::rename(inst.join(format!("game.new-{E}")), inst.join("game")).unwrap();
        }
        if corte >= 4 {
            fs::remove_dir_all(inst.join(format!("game.old-{E}"))).unwrap();
        }
    }

    proptest! {
        #![proptest_config(config(24))]

        /// Wherever the restore dies, after opening `game/` exists and has what was there
        /// before (if the new one never got in) or what is in the copy; never empty or absent.
        #[test]
        fn tras_un_corte_game_nunca_falta_ni_esta_vacio(
            antes in arbol(),
            nuevo in arbol(),
            previo in prop::option::of(arbol()),
            corte in 0u8..=4,
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let inst = tmp.path().join("instances/mi");
            cortar(&inst, &antes, &nuevo, corte, previo.as_ref());
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(testutil::core(tmp.path()));

            let game = inst.join("game");
            prop_assert!(game.is_dir(), "falta game/ tras un corte en el paso {}", corte);
            let esperado = if corte >= 3 { &nuevo } else { &antes };
            prop_assert_eq!(&leer_arbol(&game), esperado);
            // Opening again changes nothing.
            rt.block_on(testutil::core(tmp.path()));
            prop_assert_eq!(&leer_arbol(&game), esperado);
        }
    }
}
