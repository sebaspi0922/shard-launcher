//! Did the last game open a world, and is the instance still the one that did it? Then nothing
//! stopped it from starting, whatever its log and the metadata of its mods complain about.

use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::bytes::Regex;

use super::signatures::SERVER_EXCEPTION;
use super::{Diagnosis, DoctorInput, Severity};
use crate::bedrock::engine_of;
use crate::fsutil::blocking;
use crate::instance::GameVersion;
use crate::launcher::Core;
use crate::logs::latest_log;
use crate::sessions::{Ending, LaunchRecord};
use crate::{Error, Result};

/// What the log says of a crash, of a world that opens, of a player that joined it, and of the
/// computer's details that old Forge writes under the header of a crash report (see
/// `without_specs`).
static SIGN: LazyLock<Regex> = LazyLock::new(|| {
    let crash = [
        "---- Minecraft Crash Report ----",
        "Game crashed",
        "A fatal error has been detected by the Java Runtime Environment",
        "Error occurred during initialization of VM",
        "Could not create the Java Virtual Machine",
        "Exception in thread \"main\"",
        SERVER_EXCEPTION,
    ]
    .join("|");
    Regex::new(&format!(
        "(?i-u)(?<crash>{crash})|(?<opening>starting integrated minecraft server)|(?<joined>joined the game|logged in with entity id)|This is just a prompt for computer specs"
    ))
    .expect("valid regular expression")
});
/// How much of the log is in memory at once.
const CHUNK: usize = 1 << 20;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Signs {
    /// There is a mark of a crash.
    pub crashed: bool,
    /// There is one that no player joining a world comes after: the game did not survive it.
    pub fatal: bool,
    /// A player joined a world, and after it there is no mark, nor another world that opens.
    pub joined: bool,
}

/// Reads the signs of a log in order.
#[derive(Default)]
struct Reader {
    now: Signs,
    before_the_crash: Signs,
}

impl Reader {
    fn read(&mut self, text: &[u8]) {
        for sign in SIGN.captures_iter(text) {
            if sign.name("crash").is_some() {
                self.before_the_crash = self.now;
                self.now = Signs {
                    crashed: true,
                    fatal: true,
                    joined: false,
                };
            } else if sign.name("opening").is_some() {
                self.now.joined = false;
            } else if sign.name("joined").is_some() {
                self.now.fatal = false;
                self.now.joined = true;
            } else {
                self.now = self.before_the_crash;
            }
        }
    }
}

pub(crate) fn signs(log: &str) -> Signs {
    let mut reader = Reader::default();
    reader.read(log.as_bytes());
    reader.now
}

/// Did a player join a world, with no crash after it, according to the whole log? A pack can
/// write more in a minute than what the rules read of it. If it cannot be read, nobody joined.
pub(crate) async fn joined_in(log: &Path) -> bool {
    let path = log.to_owned();
    let read = blocking(move || {
        let error = |e| Error::io(&path, e);
        let mut file = std::fs::File::open(&path).map_err(error)?;
        let mut reader = Reader::default();
        let mut buf = Vec::with_capacity(CHUNK);
        loop {
            let room = (CHUNK - buf.len()) as u64;
            let read = file.by_ref().take(room).read_to_end(&mut buf);
            if read.map_err(error)? == 0 {
                reader.read(&buf);
                return Ok(reader.now.joined);
            }
            // Whole lines, so that no sign is cut in two. One that does not fit goes as it is.
            let end = memchr::memrchr(b'\n', &buf).map_or(buf.len(), |i| i + 1);
            reader.read(&buf[..end]);
            buf.drain(..end);
        }
    });
    read.await.unwrap_or_else(|e| {
        tracing::debug!(error = %e, "could not look for a world in the whole log");
        false
    })
}

/// Did it close without failing? With Shard's own Stop there is no `ending`.
pub(crate) fn closed_well(ending: Option<Ending>, stop_requested: bool) -> bool {
    ending.map_or(stop_requested, |e| !e.is_failure())
}

impl Core {
    /// When the last game started, if it closed when Shard's Stop asked and a player had joined a
    /// world: then the doctor counts it as played, and only the player knows whether it had frozen
    /// (see [`Core::game_froze`]).
    pub async fn stopped_in_a_world(&self, instance_id: &str) -> Result<Option<i64>> {
        // The doctor does not read the games of Bedrock.
        if engine_of(&self.get_instance(instance_id).await?.game).is_ok() {
            return Ok(None);
        }
        let last = self.last_launch(instance_id).await?;
        let Some(last) = last.filter(|r| !r.running && r.stop_requested && r.ending.is_none())
        else {
            return Ok(None);
        };
        // The same log that the doctor reads.
        let instance_dir = self.instance_dir(instance_id)?;
        let log = latest_log(&instance_dir, &self.instance_game_dir(instance_id)?).await;
        let joined = match log {
            Some(log) => joined_in(&log).await,
            None => false,
        };
        Ok(joined.then_some(last.started_at))
    }
}

/// Did the game open a world and then close without an error? `crashed` is
/// [`super::signatures::is_crash`].
pub(crate) fn played(input: &DoctorInput, crashed: bool) -> bool {
    if crashed || !closed_well(input.ending, input.stop_requested) {
        return false;
    }
    let log = input.log_tail.as_deref().unwrap_or("");
    if input.joined || signs(log).joined {
        return true;
    }
    // Stopped by hand, a world that was opening could be one that never opens.
    let log = log.to_lowercase();
    input.ending.is_some()
        && ["starting integrated minecraft server", "]: done ("]
            .iter()
            .any(|s| log.contains(s))
}

/// Does `game` have what `last` was launched with, and has nothing in `mods` changed since then?
/// `since` is when it started. The date of the log is not enough: mods also change with the game
/// open, and overwriting a jar does not touch its folder.
pub(crate) async fn same_setup(
    last: &LaunchRecord,
    since: Option<SystemTime>,
    game: &GameVersion,
    mods: &Path,
) -> bool {
    let Some(since) = since.filter(|_| last.game.as_ref() == Some(game)) else {
        return false;
    };
    let mods = mods.to_owned();
    let untouched = blocking(move || {
        let error = |e| Error::io(&mods, e);
        let old = |m: std::fs::Metadata| m.modified().map(|t| t <= since);
        if !std::fs::metadata(&mods).and_then(old).map_err(error)? {
            return Ok(false);
        }
        for entry in std::fs::read_dir(&mods).map_err(error)? {
            // It follows symbolic links, like `list_mods`.
            let meta = std::fs::metadata(entry.map_err(error)?.path()).map_err(error)?;
            if meta.is_file() && !old(meta).map_err(error)? {
                return Ok(false);
            }
        }
        Ok(true)
    });
    untouched.await.unwrap_or(false)
}

/// What is left of `d`, a finding of the metadata, after a world opened with these same mods: the
/// loader checks it before it starts, and it did start.
pub(crate) fn refuted(mut d: Diagnosis) -> Option<Diagnosis> {
    if d.severity != Severity::Critical {
        return Some(d);
    }
    match d.kind.as_str() {
        "missing_dependency"
        | "dependency_version_mismatch"
        | "loader_too_old"
        | "incompatible_mods" => return None,
        // The copies are there, but it kept one.
        "duplicate_mods" => d.severity = Severity::Info,
        _ => {}
    }
    Some(d)
}
