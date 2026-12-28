//! Turns between processes: the app, the CLI and the MCP can work in the same data folder at the
//! same time, and the locks in memory only order the tasks of one of them.
//!
//! Each turn is an empty file in `locks/`, outside the instances and the backups: Windows does not
//! move a folder with an open file inside. The files stay, because deleting one while another
//! process waits for it would give two owners to the same turn.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

/// How often a taken turn is tried again.
const RETRY: Duration = Duration::from_millis(10);

/// Another process still has the turn when the wait ends.
#[derive(Debug, PartialEq)]
pub(crate) struct Busy;

/// A turn taken. Dropping it releases the lock, and does not only close the file: a program that
/// another task is starting has a copy of every open file for a moment, and with one the lock
/// would stay taken.
#[derive(Debug)]
pub(crate) struct Turn {
    file: File,
    /// A program keeps the turn too (see [`stdin_with`]): it is free when both have closed it.
    shared: AtomicBool,
}

impl Drop for Turn {
    fn drop(&mut self) {
        if !self.shared.load(Relaxed) {
            let _ = self.file.unlock();
        }
    }
}

/// Takes the turn `name` of the data folder `root`, waiting for `wait` at most (`None`: as long as
/// it takes). It lasts until it is dropped, and the system releases it if the process dies.
///
/// `Ok(None)` is a disk without locks, or one where the file cannot be created: the work goes on
/// as if there were no turns. Two turns of the same process exclude each other too, so nobody may
/// ask for one that it already has.
pub(crate) async fn take_turn(
    root: &Path,
    name: &str,
    wait: Option<Duration>,
) -> Result<Option<Turn>, Busy> {
    let dir = root.join("locks");
    let path = dir.join(format!("{name}.lock"));
    let opened = std::fs::create_dir_all(&dir).and_then(|()| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
    });
    let file = match opened {
        Ok(file) => file,
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "could not open the lock");
            return Ok(None);
        }
    };
    let start = tokio::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                let shared = AtomicBool::new(false);
                return Ok(Some(Turn { file, shared }));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => {
                tracing::warn!(error = %e, path = %path.display(), "could not lock");
                return Ok(None);
            }
        }
        if wait.is_some_and(|w| start.elapsed() >= w) {
            return Err(Busy);
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// The standard input for a program that Shard runs under `turn`: a copy of the lock, so that the
/// turn stays taken until the program ends too, even if Shard is killed before. The file is empty,
/// so reading it gives the same as `Stdio::null()`.
///
/// Not on Windows: there a lock belongs to the process that took it, whoever else has the file.
pub(crate) fn stdin_with(turn: Option<&Turn>) -> Stdio {
    let Some(turn) = turn.filter(|_| cfg!(unix)) else {
        return Stdio::null();
    };
    match turn.file.try_clone() {
        Ok(copy) => {
            turn.shared.store(true, Relaxed);
            copy.into()
        }
        Err(_) => Stdio::null(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Option<Duration> = Some(Duration::from_millis(50));

    #[tokio::test]
    async fn a_turn_excludes_the_others_until_it_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let first = take_turn(dir.path(), "x", SHORT).await.unwrap();
        assert!(first.is_some());
        assert_eq!(take_turn(dir.path(), "x", SHORT).await.unwrap_err(), Busy);
        // Another turn is not affected.
        assert!(take_turn(dir.path(), "y", SHORT).await.unwrap().is_some());
        let waiting = take_turn(dir.path(), "x", None);
        let release = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(first);
        };
        let (second, ()) = tokio::join!(waiting, release);
        assert!(second.unwrap().is_some());
    }

    /// A program that is starting has a copy of the file until it runs: it must not keep the turn.
    #[tokio::test]
    async fn a_dropped_turn_is_free_with_a_copy_of_its_file_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let turn = take_turn(dir.path(), "x", SHORT).await.unwrap().unwrap();
        let _copy = turn.file.try_clone().unwrap();
        drop(turn);
        let again = take_turn(dir.path(), "x", Some(Duration::ZERO)).await;
        assert!(again.unwrap().is_some());
    }

    /// An installer that is being stopped may still be writing: the turn waits for its end.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_that_was_given_the_turn_keeps_it_until_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let turn = take_turn(dir.path(), "x", SHORT).await.unwrap();
        let mut program = std::process::Command::new("sleep")
            .arg("60")
            .stdin(stdin_with(turn.as_ref()))
            .spawn()
            .unwrap();
        drop(turn);
        let while_it_runs = take_turn(dir.path(), "x", SHORT).await;
        program.kill().unwrap();
        program.wait().unwrap();
        assert_eq!(while_it_runs.unwrap_err(), Busy);
        assert!(take_turn(dir.path(), "x", SHORT).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn without_a_place_for_the_lock_the_work_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("locks"), "not a folder").unwrap();
        assert!(take_turn(dir.path(), "x", SHORT).await.unwrap().is_none());
    }
}
