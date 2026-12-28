//! `cache/upgrades`: the files of an upgrade by their SHA-1, checked before the instance changes. The
//! plan reads the mods from here, and the upgrade that follows does not download them again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::record::sha1_of;
use crate::content::Content;
use crate::content::modpack::each_override;
use crate::fsutil::{BorraAlSoltar, write_atomic_std};
use crate::{Error, Result};

/// What somebody who decided to wait leaves here is deleted after this time.
const TTL: Duration = Duration::from_secs(3 * 24 * 3600);

#[derive(Clone)]
pub(super) struct Store {
    dir: PathBuf,
}

impl Content {
    pub(super) fn upgrade_store(&self) -> Store {
        Store {
            dir: self.core.paths().root().join("cache").join("upgrades"),
        }
    }
}

impl Store {
    pub fn path(&self, sha1: &str) -> PathBuf {
        self.dir.join(sha1)
    }

    /// Copies here the overrides of a pack that are in `wanted` (path -> SHA-1).
    pub fn fill(
        &self,
        archive: &Path,
        prefixes: &[String],
        wanted: &HashMap<String, String>,
    ) -> Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::io(&self.dir, e))?;
        each_override(archive, prefixes, |rel, entry| {
            let Some(sha1) = wanted.get(rel).filter(|_| !entry.is_dir()) else {
                return Ok(());
            };
            let dest = self.path(sha1);
            if self.has(sha1) {
                return Ok(());
            }
            let part = BorraAlSoltar(crate::download::part_path(&dest));
            let mut file = std::fs::File::create(&part.0).map_err(|e| Error::io(&part.0, e))?;
            std::io::copy(entry, &mut file).map_err(|e| Error::io(&part.0, e))?;
            drop(file);
            // The same path can be in two folders of the pack: only the last one is wanted.
            if self.is(&part.0, sha1) {
                std::fs::rename(&part.0, &dest).map_err(|e| Error::io(&dest, e))?;
            }
            Ok(())
        })
    }

    pub fn put(&self, bytes: &[u8]) -> Result<String> {
        let sha1 = sha1_of(bytes).map_err(|e| Error::io(&self.dir, e))?;
        write_atomic_std(&self.path(&sha1), bytes)?;
        Ok(sha1)
    }

    /// Whether the file is here, whole.
    pub fn has(&self, sha1: &str) -> bool {
        self.is(&self.path(sha1), sha1)
    }

    fn is(&self, path: &Path, sha1: &str) -> bool {
        std::fs::File::open(path)
            .and_then(sha1_of)
            .is_ok_and(|h| h == sha1)
    }

    pub fn prune(&self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > TTL));
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}
