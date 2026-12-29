//! Copy utilities shared by the importers of `.minecraft` and Prism/MultiMC: traversal
//! without following symbolic links, copy with progress and id reservation.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::download::part_path;
use crate::events::{Event, EventBus, ProgressUnit, TaskGuard};
use crate::instance::{otra_con_mayusculas, slugify};
use crate::launcher::Core;
use crate::notice::{self, Warnings};
use crate::paths::Paths;
use crate::{Error, Result};

static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1 << 40);

/// Maximum size of the small JSON/INI files that are read from another launcher.
pub(crate) const MAX_META_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// Path relative to the origin root.
    pub rel: PathBuf,
    pub is_dir: bool,
}

/// List of entries to copy with their totals.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tree {
    pub entries: Vec<Entry>,
    pub files: u64,
    pub bytes: u64,
}

impl Tree {
    pub fn push_dir(&mut self, rel: PathBuf) {
        self.entries.push(Entry { rel, is_dir: true });
    }

    pub fn push_file(&mut self, rel: PathBuf, size: u64) {
        self.files += 1;
        self.bytes += size;
        self.entries.push(Entry { rel, is_dir: false });
    }

    /// Adds `root/rel` (file or folder) to the list. Symbolic links are skipped with a
    /// warning: the import copies, it does not link or leave the origin. Returns `false` if
    /// `rel` does not exist.
    pub fn add_path(
        &mut self,
        root: &Path,
        rel: &Path,
        warnings: &mut Warnings,
    ) -> io::Result<bool> {
        let path = root.join(rel);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            warnings.push(notice::symlink_skipped(rel.display()));
            return Ok(false);
        }
        if ft.is_file() {
            self.push_file(rel.to_path_buf(), meta.len());
        } else if ft.is_dir() {
            self.push_dir(rel.to_path_buf());
            self.add_dir(root, rel, warnings)?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// Contents of a folder, in alphabetical order and in preorder.
    pub fn add_dir(
        &mut self,
        root: &Path,
        rel_dir: &Path,
        warnings: &mut Warnings,
    ) -> io::Result<()> {
        let mut names: Vec<OsString> = fs::read_dir(root.join(rel_dir))?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<_>>()?;
        names.sort();
        for name in names {
            let rel = rel_dir.join(&name);
            let meta = match fs::symlink_metadata(root.join(&rel)) {
                Ok(m) => m,
                // It disappeared during the traversal.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                warnings.push(notice::symlink_skipped(rel.display()));
            } else if ft.is_dir() {
                self.push_dir(rel.clone());
                self.add_dir(root, &rel, warnings)?;
            } else if ft.is_file() {
                self.push_file(rel, meta.len());
            }
        }
        Ok(())
    }
}

/// Copies a file keeping the modification date and the permissions (as far as possible).
fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    copy_with(src, dst, |p| fs::File::create(p))
}

/// Like `copy_file`, but it only creates: if `dst` already exists (even as a link) it
/// fails with `AlreadyExists` instead of writing through it.
pub(crate) fn copy_file_new(src: &Path, dst: &Path) -> io::Result<()> {
    copy_with(src, dst, |p| fs::File::create_new(p))
}

/// Copies `src` to `dst` through a new file next to it. `dst` may be a link to a file of the other
/// launcher, so it is never opened, and it is never left half written. What one that was cut
/// leaves is swept with the leftovers of the downloads.
pub(crate) fn copy_aside(src: &Path, dst: &Path) -> io::Result<()> {
    let tmp = part_path(dst);
    let copied = copy_file_new(src, &tmp).and_then(|()| fs::rename(&tmp, dst));
    if copied.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    copied
}

fn copy_with(
    src: &Path,
    dst: &Path,
    open: impl FnOnce(&Path) -> io::Result<fs::File>,
) -> io::Result<()> {
    let mut input = fs::File::open(src)?;
    let meta = input.metadata()?;
    let mut out = open(dst)?;
    io::copy(&mut input, &mut out)?;
    if let Ok(modified) = meta.modified() {
        let _ = out.set_modified(modified);
    }
    drop(out);
    let _ = fs::set_permissions(dst, meta.permissions());
    Ok(())
}

/// Copies the folder `src` to `dst`, which must not exist, as moving it would leave it: links stay
/// links, without following them, and dates and permissions are kept (as far as possible).
/// `except` is an entry of `src` to leave out.
pub(crate) fn copy_folder(src: &Path, dst: &Path, except: Option<&str>) -> Result<()> {
    fs::create_dir(dst).map_err(|e| Error::io(dst, e))?;
    for entry in fs::read_dir(src).map_err(|e| Error::io(src, e))? {
        let entry = entry.map_err(|e| Error::io(src, e))?;
        if except.is_some_and(|name| entry.file_name() == name) {
            continue;
        }
        let (from, to) = (entry.path(), dst.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| Error::io(&from, e))?;
        if kind.is_dir() {
            copy_folder(&from, &to, None)?;
        } else if kind.is_symlink() {
            let to_dir = fs::metadata(&from).is_ok_and(|m| m.is_dir());
            fs::read_link(&from)
                .and_then(|target| crate::fsutil::make_link(&target, &to, to_dir))
                .map_err(|e| Error::io(&from, e))?;
        } else if kind.is_file() {
            copy_file_new(&from, &to).map_err(|e| Error::io(&from, e))?;
        } else {
            tracing::warn!(path = %from.display(), "neither a file nor a folder; not copied");
        }
    }
    if let Ok(meta) = fs::metadata(src) {
        let _ = fs::set_permissions(dst, meta.permissions());
    }
    Ok(())
}

/// Copies the entries from `src_root` to `dst_root`. Returns the files created.
pub(crate) fn copy_tree(
    src_root: &Path,
    dst_root: &Path,
    tree: &Tree,
    progress: &Progress,
) -> Result<u64> {
    fs::create_dir_all(dst_root).map_err(|e| Error::io(dst_root, e))?;
    let mut copied = 0;
    for entry in &tree.entries {
        let dst = dst_root.join(&entry.rel);
        if entry.is_dir {
            fs::create_dir_all(&dst).map_err(|e| Error::io(&dst, e))?;
        } else {
            let src = src_root.join(&entry.rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
            }
            copy_file(&src, &dst).map_err(|e| Error::io(&src, e))?;
            copied += 1;
            progress.tick(1);
        }
    }
    Ok(copied)
}

/// Reads a small file (JSON, INI), rejecting those that are too large.
pub(crate) fn read_capped(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    fs::File::open(path)?.take(max + 1).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
    }
    Ok(out)
}

/// Largest icon that is copied.
const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;

/// Whether the file another launcher gives as an icon is an image and is on this computer. On
/// Windows, just opening a path of another one sends it the person's session.
pub(crate) fn local_image(path: &Path) -> io::Result<()> {
    use std::path::{Component, Prefix};
    let local = match path.components().next() {
        Some(Component::Prefix(p)) => {
            matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        _ => true,
    };
    if !local || !path.is_absolute() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let meta = fs::metadata(path)?;
    // A pipe would wait for ever.
    if !meta.is_file() || meta.len() > MAX_ICON_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut head = Vec::new();
    fs::File::open(path)?.take(12).read_to_end(&mut head)?;
    let image = head.starts_with(b"\x89PNG\r\n\x1a\n")
        || head.starts_with(b"\xff\xd8\xff")
        || head.starts_with(b"GIF8")
        || (head.starts_with(b"RIFF") && head.ends_with(b"WEBP"));
    if image {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// The origin and the destination cannot contain each other.
pub(crate) fn guard_overlap(source: &Path, dest: &Path) -> Result<()> {
    let s = fs::canonicalize(source).map_err(|e| Error::io(source, e))?;
    let Ok(d) = fs::canonicalize(dest) else {
        return Ok(());
    };
    if s.starts_with(&d) || d.starts_with(&s) {
        return Err(Error::InvalidInput(format!(
            "the source ({}) and the data directory ({}) cannot contain each other",
            source.display(),
            dest.display()
        )));
    }
    Ok(())
}

/// Locked by whoever is importing into this data folder.
const IMPORT_LOCK: &str = ".import.lock";

/// The turn to import (`Core::lock_import`). Closing the file is not enough to end it: a process
/// that another thread starts at that moment has a copy of it until its own program begins.
pub(crate) struct ImportLock(fs::File);

impl Drop for ImportLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Core {
    /// Lets one import at a time work in this data folder, among all the processes that use it: two
    /// at once would bring the same thing twice. It lasts as long as the lock is held, and the
    /// system releases it if the process dies.
    pub(crate) fn lock_import(&self) -> Result<ImportLock> {
        let path = self.paths().root().join(IMPORT_LOCK);
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| Error::io(&path, e))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(Error::ImportRunning),
            // A disk without locks: as it was before there was one.
            Err(fs::TryLockError::Error(e)) => {
                tracing::warn!(error = %e, "could not lock the import");
            }
        }
        Ok(ImportLock(file))
    }

    /// Whether this or another process is importing into this data folder now. One that was killed
    /// still counts until the system ends the copy it was at: with a slow disk, some seconds.
    pub fn import_running(&self) -> bool {
        fs::File::open(self.paths().root().join(IMPORT_LOCK)).is_ok_and(|f| {
            let running = matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock));
            // Or this look would take the turn of whoever wants to import (see `ImportLock`).
            let _ = f.unlock();
            running
        })
    }

    /// Already imported instances of `kind` (`ImportedFrom::kind`): original id at the origin
    /// → id of the instance here. The importers use it to skip what is already imported unless
    /// `force`.
    pub(crate) async fn imported_ids(&self, kind: &str) -> Result<HashMap<String, String>> {
        Ok(self
            .list_instances()
            .await?
            .into_iter()
            .filter_map(|i| {
                i.imported_from
                    .filter(|f| f.kind == kind)
                    .map(|f| (f.original_id, i.id))
            })
            .collect())
    }
}

/// Free id: like `unique_instance_id`, but it also discards those already reserved in this
/// same plan (they do not exist on disk yet). It is only the plan's forecast: when placing
/// the instance, `Core::place_imported` really reserves the folder and, if another took the
/// id in the meantime, gives another.
pub(crate) fn alloc_id(
    paths: &Paths,
    base: &str,
    reserved: &mut HashSet<String>,
) -> Result<String> {
    let base = slugify(base);
    // As on create: if the id from the name collides in case with another (`Survival` made by
    // hand), error; a numbered one that collides this way is skipped.
    if let Some(existing) = otra_con_mayusculas(&paths.instances_dir(), &base)? {
        return Err(Error::InstanceIdCaseConflict { id: base, existing });
    }
    let mut candidate = base.clone();
    let mut n = 2;
    loop {
        let taken = reserved.contains(&candidate)
            || paths.instance_dir(&candidate)?.exists()
            || paths.backups_dir().join(&candidate).exists()
            || otra_con_mayusculas(&paths.instances_dir(), &candidate)?.is_some();
        if !taken {
            reserved.insert(candidate.clone());
            return Ok(candidate);
        }
        candidate = format!("{base}-{n}");
        n += 1;
    }
}

/// JVM arguments as a list, without `-Xmx`/`-Xms` (memory sets those).
/// Blank = `None` (global value). What is between double quotes is not split.
pub(crate) fn split_jvm_args(args: &str) -> Option<Vec<String>> {
    let args = args.trim();
    if args.is_empty() {
        return None;
    }
    let mut quoted = false;
    let words = args.split(|c: char| {
        quoted ^= c == '"';
        !quoted && c.is_whitespace()
    });
    Some(
        words
            .map(|a| a.replace('"', ""))
            .filter(|a| !a.is_empty() && !a.starts_with("-Xmx") && !a.starts_with("-Xms"))
            .collect(),
    )
}

/// Progress per file copied, as a `Progress` event with stage `import`. The copying threads hold it
/// too: a dropped import closes its task when the last of them lets go.
pub(crate) struct Progress {
    events: EventBus,
    pub task_id: u64,
    total: u64,
    done: AtomicU64,
    /// Taken by [`Progress::finish`].
    task: Mutex<Option<TaskGuard>>,
}

impl Progress {
    pub fn new(events: EventBus, total: u64) -> Self {
        let task_id = NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            task: Mutex::new(Some(TaskGuard::new(&events, task_id))),
            events,
            task_id,
            total,
            done: AtomicU64::new(0),
        }
    }

    pub fn tick(&self, n: u64) {
        let done = self.done.fetch_add(n, Ordering::Relaxed) + n;
        if done / 64 != (done - n) / 64 || done >= self.total {
            self.events.emit(Event::Progress {
                task_id: self.task_id,
                owner: None,
                stage: "import".into(),
                done,
                total: self.total.max(done),
                unit: ProgressUnit::Files,
            });
        }
    }

    pub fn finish<T>(&self, result: &Result<T>) {
        if let Some(task) = self.task.lock().unwrap().take() {
            task.finish(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The copying thread keeps a clone after the import is dropped and goes on ticking.
    #[test]
    fn a_dropped_import_closes_its_task_when_the_last_holder_lets_go() {
        use crate::testutil::{closes, vaciar};
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let waiting = std::sync::Arc::new(Progress::new(bus, 1));
        let thread = waiting.clone();
        drop(waiting);
        thread.tick(1);
        assert_eq!(closes(&vaciar(&mut rx)), []);
        drop(thread);
        assert_eq!(closes(&vaciar(&mut rx)), [(false, None)]);
    }

    #[test]
    fn a_finished_import_closes_its_task_only_once() {
        use crate::testutil::{closes, vaciar};
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let progress = Progress::new(bus, 1);
        progress.finish(&Ok(()));
        drop(progress);
        assert_eq!(closes(&vaciar(&mut rx)), [(true, None)]);
    }

    #[test]
    fn jvm_args_sin_memoria() {
        assert_eq!(split_jvm_args("   "), None);
        assert_eq!(
            split_jvm_args("-Xmx12G -Xms2G  -XX:+UseG1GC -Dx=1"),
            Some(vec!["-XX:+UseG1GC".to_owned(), "-Dx=1".to_owned()])
        );
        assert_eq!(split_jvm_args("-Xmx4G"), Some(vec![]));
    }

    #[cfg(unix)]
    #[test]
    fn el_recorrido_omite_enlaces() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("saves/a")).unwrap();
        fs::write(root.join("saves/a/level.dat"), b"12345").unwrap();
        fs::write(root.join("secreto.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(root.join("secreto.txt"), root.join("saves/enlace")).unwrap();
        std::os::unix::fs::symlink(root.join("saves"), root.join("mods")).unwrap();

        let mut warnings = Warnings::default();
        let mut tree = Tree::default();
        assert!(
            tree.add_path(root, Path::new("saves"), &mut warnings)
                .unwrap()
        );
        assert!(
            !tree
                .add_path(root, Path::new("mods"), &mut warnings)
                .unwrap()
        );
        assert!(
            !tree
                .add_path(root, Path::new("no-existe"), &mut warnings)
                .unwrap()
        );
        assert_eq!((tree.files, tree.bytes), (1, 5));
        assert_eq!(warnings.len(), 2);
        let rels: Vec<_> = tree
            .entries
            .iter()
            .map(|e| e.rel.to_str().unwrap())
            .collect();
        assert_eq!(rels, ["saves", "saves/a", "saves/a/level.dat"]);
    }

    /// While one import works in a data folder, another one fails, whichever process it is. The
    /// wizard's brings a `.minecraft` only once.
    #[tokio::test]
    async fn una_importacion_a_la_vez() {
        use crate::import::DotMinecraftImport;
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join(".minecraft"), tmp.path().join("data"));
        fs::create_dir_all(src.join("versions/1.20.1")).unwrap();
        fs::write(src.join("versions/1.20.1/1.20.1.json"), "{}").unwrap();
        let open = async || {
            Core::open(crate::Options {
                data_dir: Some(data.clone()),
                offline: true,
                ..Default::default()
            })
            .await
            .unwrap()
        };
        let (a, b) = (open().await, open().await);
        let mut opts = DotMinecraftImport::new(&src);
        opts.once = true;

        let lock = a.lock_import().unwrap();
        assert!(b.import_running());
        let refused = b.import_dot_minecraft(&opts).await.unwrap_err();
        assert_eq!(refused.kind(), "import_running");
        opts.dry_run = true;
        b.import_dot_minecraft(&opts).await.unwrap();
        opts.dry_run = false;
        drop(lock);

        assert!(!a.dot_minecraft_in(&src).await.unwrap());
        let mut brought = Vec::new();
        for core in [&b, &a] {
            brought.extend(core.import_dot_minecraft(&opts).await.unwrap().imported);
        }
        assert_eq!(brought, ["minecraft-1-20-1"]);
        assert!(a.dot_minecraft_in(&src).await.unwrap());
        opts.once = false;
        let again = a.import_dot_minecraft(&opts).await.unwrap();
        assert!(again.imported.is_some(), "asked for by hand");
    }

    /// A process that is being started has a copy of the lock until its own program begins.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_process_being_started_does_not_keep_the_turn_to_import() {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core(dir.path()).await;
        let lock = core.lock_import().unwrap();
        let starting = crate::testutil::Starting::new();
        drop(lock);
        let running = core.import_running();
        let again = core.lock_import().map(drop);
        starting.finish();
        assert!(!running);
        again.unwrap();
    }
}
