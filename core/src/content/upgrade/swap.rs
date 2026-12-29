//! The step from one version to the other. Everything new waits in `<instance>/.upgrading/new`, on
//! the same disk; each file goes to its place with a rename and the one that was there goes to
//! `.upgrading/old`. `.upgrading/plan.json` is written before the first rename and deleted after the
//! last one: if Shard is killed in between, whoever opens it next puts everything back.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{sync_dir, write_json_std};
use crate::{Error, Result};

pub(crate) const STAGING: &str = ".upgrading";
const PLAN: &str = "plan.json";

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Swap {
    steps: Vec<Step>,
    /// The folders that did not exist, from the outer to the inner ones.
    new_dirs: Vec<String>,
}

/// One path of the instance, with `/`.
#[derive(Debug, Serialize, Deserialize)]
struct Step {
    path: String,
    /// There was a file, which is set aside.
    old: bool,
    /// There is a new one.
    new: bool,
}

pub(super) fn staging(instance_dir: &Path) -> PathBuf {
    instance_dir.join(STAGING)
}

/// Where the new file of `path` waits.
pub(super) fn new_path(instance_dir: &Path, path: &str) -> PathBuf {
    staging(instance_dir).join("new").join(path)
}

fn old_path(instance_dir: &Path, path: &str) -> PathBuf {
    staging(instance_dir).join("old").join(path)
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn move_to(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }
    std::fs::rename(from, to).map_err(|e| Error::io(to, e))
}

impl Swap {
    /// `paths`, in order: those with a file in `new` get it, and the others are only set aside.
    pub fn new(instance_dir: &Path, paths: impl IntoIterator<Item = String>) -> Self {
        let mut swap = Self::default();
        let mut dirs = BTreeSet::new();
        for path in paths {
            let old = exists(&instance_dir.join(&path));
            let new = exists(&new_path(instance_dir, &path));
            if new {
                let mut dir = Path::new(&path);
                while let Some(up) = dir.parent().filter(|d| !d.as_os_str().is_empty()) {
                    if !exists(&instance_dir.join(up)) {
                        dirs.insert(up.to_string_lossy().replace('\\', "/"));
                    }
                    dir = up;
                }
            }
            if old || new {
                swap.steps.push(Step { path, old, new });
            }
        }
        swap.new_dirs = dirs.into_iter().collect();
        swap
    }

    /// Everything or nothing. If going back fails too, the plan stays for the next start.
    pub fn run(&self, instance_dir: &Path) -> Result<()> {
        let plan = staging(instance_dir).join(PLAN);
        write_json_std(&plan, self)?;
        sync_dir(&staging(instance_dir));
        if let Err(e) = self.go(instance_dir) {
            self.go_back(instance_dir)?;
            discard(instance_dir)?;
            return Err(e);
        }
        self.end(instance_dir);
        Ok(())
    }

    fn go(&self, dir: &Path) -> Result<()> {
        for step in &self.steps {
            let place = dir.join(&step.path);
            if step.old {
                #[cfg(test)]
                cut::here(dir)?;
                move_to(&place, &old_path(dir, &step.path))?;
            }
            if step.new {
                #[cfg(test)]
                cut::here(dir)?;
                move_to(&new_path(dir, &step.path), &place)?;
            }
        }
        #[cfg(test)]
        cut::here(dir)?;
        Ok(())
    }

    /// Whether every file is already in its place.
    fn is_done(&self, dir: &Path) -> bool {
        self.steps.iter().all(|s| {
            (!s.old || exists(&old_path(dir, &s.path)))
                && (!s.new || !exists(&new_path(dir, &s.path)))
        })
    }

    /// Can be repeated if it is cut too: what is in the staging folder says how far it got.
    fn go_back(&self, dir: &Path) -> Result<()> {
        for step in self.steps.iter().rev() {
            let place = dir.join(&step.path);
            let (new, old) = (new_path(dir, &step.path), old_path(dir, &step.path));
            if step.new && !exists(&new) && exists(&place) {
                move_to(&place, &new)?;
            }
            if step.old && exists(&old) {
                move_to(&old, &place)?;
            }
        }
        for made in self.new_dirs.iter().rev() {
            // Only if it is empty: anything else in it is not ours.
            let _ = std::fs::remove_dir(dir.join(made));
        }
        self.sync(dir);
        Ok(())
    }

    /// Without the plan, what is set aside no longer goes back.
    fn end(&self, dir: &Path) {
        self.sync(dir);
        if let Err(e) = discard(dir) {
            tracing::warn!(error = %e, "could not delete what an upgrade set aside");
        }
    }

    fn sync(&self, dir: &Path) {
        let parents: BTreeSet<_> = (self.steps.iter())
            .filter_map(|s| Some(dir.join(&s.path).parent()?.to_owned()))
            .collect();
        parents.iter().for_each(|d| sync_dir(d));
    }
}

/// Deletes the staging folder, the plan first.
pub(super) fn discard(instance_dir: &Path) -> Result<()> {
    let dir = staging(instance_dir);
    if !exists(&dir) {
        return Ok(());
    }
    let plan = dir.join(PLAN);
    match std::fs::remove_file(&plan) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io(&plan, e)),
        _ => sync_dir(&dir),
    }
    #[cfg(test)]
    let _ = cut::here(instance_dir);
    std::fs::remove_dir_all(&dir).map_err(|e| Error::io(&dir, e))
}

/// What an upgrade whose Shard was killed left: if it did not get to the end, everything goes back.
pub(super) fn recover(instance_dir: &Path) -> Result<()> {
    let plan = staging(instance_dir).join(PLAN);
    if exists(&plan) {
        let text = std::fs::read(&plan).map_err(|e| Error::io(&plan, e))?;
        let swap: Swap = serde_json::from_slice(&text)
            .map_err(|e| Error::json(plan.display().to_string(), e))?;
        if swap.is_done(instance_dir) {
            tracing::info!(dir = %instance_dir.display(), "finished an interrupted upgrade");
            swap.sync(instance_dir);
        } else {
            swap.go_back(instance_dir)?;
            tracing::info!(dir = %instance_dir.display(), "undid an interrupted upgrade");
        }
    }
    discard(instance_dir)
}

/// Tests: stops the change of an instance at a given step, as a power cut or as an error of the disk.
#[cfg(test)]
pub(crate) mod cut {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use crate::{Error, Result};

    #[derive(Clone, Copy, PartialEq)]
    pub(crate) enum How {
        Killed,
        Failed,
    }

    static AT: Mutex<Option<HashMap<PathBuf, (usize, How)>>> = Mutex::new(None);

    /// `steps` renames of the instance in `dir` go through and the next one does not.
    pub(crate) fn after(dir: &Path, steps: usize, how: How) {
        let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
        at.get_or_insert_default()
            .insert(dir.to_owned(), (steps, how));
    }

    /// Whether the cut has not happened, and forgets it.
    pub(crate) fn take(dir: &Path) -> bool {
        let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
        at.get_or_insert_default().remove(dir).is_some()
    }

    pub(super) fn here(dir: &Path) -> Result<()> {
        let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
        let all = at.get_or_insert_default();
        let Some((left, how)) = all.get_mut(dir) else {
            return Ok(());
        };
        if *left > 0 {
            *left -= 1;
            return Ok(());
        }
        let how = *how;
        all.remove(dir);
        drop(at);
        match how {
            How::Killed => panic!("killed here"),
            How::Failed => Err(Error::io(dir, std::io::ErrorKind::StorageFull.into())),
        }
    }
}
