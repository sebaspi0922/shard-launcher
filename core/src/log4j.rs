//! Log4j before 2.15 interprets the text of the messages it writes. Minecraft 1.7.2 to 1.18.1
//! carries one of those, and here it writes them as they are.
//!
//! Mojang's launcher passes another log configuration to those versions. Here the game keeps its
//! own, or its loader's: it starts with a copy of the jar in which the class that writes the
//! messages (`MessagePatternConverter`) is created without a configuration. So the lines keep the
//! format that the console, the Doctor and `lan.rs` read, and it needs no network and nothing
//! installed again.
//!
//! `log4j2.formatMsgNoLookups` does not replace this: versions before 2.10 do not know it.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use crate::fsutil::{blocking, write_atomic_std};
use crate::launcher::Core;
use crate::meta::VersionInfo;
use crate::{Error, Result};

#[cfg(test)]
mod tests;

/// For a jar that cannot be corrected: the one of the 1.18 and 1.18.1 server carries Log4j inside
/// another jar, whose hash it checks.
const NO_LOOKUPS: &str = "-Dlog4j2.formatMsgNoLookups=true";
const CONVERTER: &str = "org/apache/logging/log4j/core/pattern/MessagePatternConverter.class";
/// The class takes less than 6 KB.
const MAX_CLASS: u64 = 64 * 1024;

/// Does this version of `log4j-core` interpret what a message says? The first one that does is
/// 2.0-beta9; since 2.15 none does.
fn reads_messages(version: &str) -> bool {
    let mut parts = version.split(['.', '-']);
    parts.next() == Some("2")
        && parts
            .next()
            .and_then(|minor| minor.parse().ok())
            .is_some_and(|minor: u32| minor < 15)
}

/// The version of a `log4j-core-<version>.jar`.
fn core_jar_version(jar: &Path) -> Option<&str> {
    jar.file_name()?
        .to_str()?
        .strip_prefix("log4j-core-")?
        .strip_suffix(".jar")
}

impl Core {
    /// Changes each affected `log4j-core` of `classpath` for its corrected copy. Returns the JVM
    /// arguments for the ones that could not be.
    pub(crate) async fn literal_log_classpath(
        &self,
        classpath: &mut [PathBuf],
    ) -> Result<Vec<String>> {
        let mut args = Vec::new();
        for jar in classpath {
            let Some(version) = core_jar_version(jar).filter(|v| reads_messages(v)) else {
                continue;
            };
            match self.literal_log_jar(jar, version).await? {
                Some(copy) => *jar = copy,
                None => args = vec![NO_LOOKUPS.to_owned()],
            }
        }
        Ok(args)
    }

    /// The same for the server's jar, which carries Log4j inside. `version` is Minecraft's, and
    /// `work` the folder where the server runs.
    pub(crate) async fn literal_log_server(
        &self,
        jar: &mut PathBuf,
        version: &VersionInfo,
        work: &Path,
    ) -> Result<Vec<String>> {
        let affected = version.libraries.iter().any(|l| {
            l.name
                .strip_prefix("org.apache.logging.log4j:log4j-core:")
                .is_some_and(reads_messages)
        });
        if !affected {
            return Ok(Vec::new());
        }
        match self
            .literal_log_jar(jar, &format!("server-{}", version.id))
            .await?
        {
            Some(copy) => *jar = copy,
            None => return Ok(vec![NO_LOOKUPS.to_owned()]),
        }
        let work = work.to_owned();
        blocking(move || correct_remapped(&work)).await?;
        Ok(Vec::new())
    }

    /// The corrected copy of `jar`, in `cache/log4j/<folder>/`, or `None` if it has no class to
    /// correct. It is made on every start, and written only when it is not already the same: a
    /// game that is open may be using it.
    async fn literal_log_jar(&self, jar: &Path, folder: &str) -> Result<Option<PathBuf>> {
        let dir = self
            .paths()
            .log4j_dir()
            .join(crate::paths::single_segment(folder)?);
        let jar = jar.to_owned();
        blocking(move || {
            let to = dir.join(jar.file_name().unwrap_or_default());
            Ok(correct(&jar, &to)?.then_some(to))
        })
        .await
    }
}

/// Leaves in `to` the corrected copy of `jar`; `false` if it has no class to correct.
fn correct(jar: &Path, to: &Path) -> Result<bool> {
    let bytes = std::fs::read(jar).map_err(|e| Error::io(jar, e))?;
    let copy = match literal_copy(&bytes) {
        Ok(Some(copy)) => copy,
        Ok(None) => return Ok(false),
        // The game says better than this what is wrong with a broken jar.
        Err(e) => {
            tracing::warn!(error = %e, "{} could not be read", jar.display());
            return Ok(false);
        }
    };
    if std::fs::read(to).is_ok_and(|there| there == copy) {
        return Ok(true);
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }
    write_atomic_std(to, &copy)?;
    Ok(true)
}

/// Fabric translates the server's jar on its first start and from then on uses only that
/// translation: the one of a server that was already started comes from the official jar.
fn correct_remapped(work: &Path) -> Result<()> {
    let entries = |dir: PathBuf| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
    };
    for jar in entries(work.join(".fabric").join("remappedJars")).flat_map(entries) {
        if jar.extension().is_some_and(|e| e == "jar") {
            correct(&jar, &jar)?;
        }
    }
    Ok(())
}

/// `jar` with the class that writes the messages corrected; `None` if it is not there or is not
/// one of the known ones. The rest is copied as it is. Neither Log4j nor the server's jar is
/// signed.
fn literal_copy(jar: &[u8]) -> zip::result::ZipResult<Option<Vec<u8>>> {
    let mut from = zip::ZipArchive::new(Cursor::new(jar))?;
    let (class, options) = match from.by_name(CONVERTER) {
        Ok(entry) => {
            let options = entry.options();
            let mut class = Vec::new();
            entry.take(MAX_CLASS).read_to_end(&mut class)?;
            (class, options)
        }
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(class) = literal_class(class) else {
        return Ok(None);
    };
    let mut to = zip::ZipWriter::new(Cursor::new(Vec::with_capacity(jar.len())));
    for i in 0..from.len() {
        let entry = from.by_index_raw(i)?;
        if entry.name_raw() == CONVERTER.as_bytes() {
            to.start_file(CONVERTER, options)?;
            to.write_all(&class)?;
        } else {
            to.raw_copy_file(entry)?;
        }
    }
    Ok(Some(to.finish()?.into_inner()))
}

/// `newInstance(config, options)` is `return new MessagePatternConverter(config, options)`, and
/// without a `config` the class writes the message as it is. It is the same code from 2.0-beta9 to
/// 2.14.1: `new #, dup, aload_0, aload_1, invokespecial #, areturn`, and `aload_0` (the
/// configuration) becomes `aconst_null`.
fn literal_class(mut class: Vec<u8>) -> Option<Vec<u8>> {
    const LEN: usize = 10;
    const CONFIG: usize = 4;
    let mut found = class.windows(LEN).enumerate().filter_map(|(at, w)| {
        matches!(w, [0xbb, _, _, 0x59, 0x2a, 0x2b, 0xb7, _, _, 0xb0]).then_some(at)
    });
    let (at, None) = (found.next()?, found.next()) else {
        return None;
    };
    class[at + CONFIG] = 0x01;
    Some(class)
}
