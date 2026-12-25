//! The server's world: a new one (the server makes it on its first start) or a copy of
//! one of the instance's worlds.

use std::path::Path;

use super::{HostState, HostedServer, WORK_DIR};
use crate::fsutil::blocking;
use crate::launcher::Core;
use crate::{Error, Result};

/// The folder of the server's world, `level-name` in `server.properties`.
const DEFAULT_LEVEL: &str = "world";
/// Where the copy is made before it gets its name, inside the server's folder.
const COPY_STAGING: &str = ".world-copy";
/// The game's lock of the world it has open: the server makes its own.
const SESSION_LOCK: &str = "session.lock";

impl Core {
    /// Copies the instance's world `folder` (in `saves/`) to the server as its world.
    /// The game and the server have to be closed, and the server must not have a world
    /// yet: nothing is replaced.
    pub async fn copy_world_to_server(&self, id: &str, folder: &str) -> Result<HostedServer> {
        let server = self.hosted_server(id).await?;
        let Some(instance) = server.instance_id.clone() else {
            return Err(Error::InvalidInput(format!(
                "{}: the server was not made from an instance",
                server.id
            )));
        };
        let from = self.world_dir(&instance, folder).await?;
        self.ensure_instance_stopped(&instance).await?;
        if self.hosted_server_status(&server.id).await?.state != HostState::Stopped {
            return Err(Error::ServerRunning(server.id));
        }
        let work = self.hosted_server_dir(&server.id)?.join(WORK_DIR);
        let level = level_name(&work).await?;
        let to = work.join(&level);
        if tokio::fs::symlink_metadata(&to).await.is_ok() {
            return Err(Error::InvalidInput(format!(
                "{}: the server already has a world ({level})",
                server.id
            )));
        }
        let staging = work.join(COPY_STAGING);
        blocking(move || copy_world(&from, &staging, &to)).await?;
        Ok(server)
    }
}

/// `level-name` in the server's `server.properties`, or `world`.
pub(super) async fn level_name(work: &Path) -> Result<String> {
    let path = work.join("server.properties");
    let bytes = match tokio::fs::read(&path).await {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(Error::io(&path, e)),
    };
    // Like the server: UTF-8 and, if it is not, Latin-1.
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect());
    let level = text
        .lines()
        .filter(|l| !l.trim_start().starts_with(['#', '!']))
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "level-name")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_LEVEL.to_owned());
    // A name that leaves the server's folder is not followed.
    crate::paths::single_segment(&level)
        .map(str::to_owned)
        .map_err(|_| Error::InvalidInput(format!("level-name {level:?} is not a folder name")))
}

/// Copies `from` to `staging` without links or the game's `session.lock`, then moves it
/// to `to`. On an error nothing is left at `to`.
fn copy_world(from: &Path, staging: &Path, to: &Path) -> Result<()> {
    use crate::import::common::{Progress, Tree, copy_tree};
    let _ = std::fs::remove_dir_all(staging);
    let mut tree = Tree::default();
    let mut links = crate::notice::Warnings::default();
    let mut names: Vec<std::ffi::OsString> = std::fs::read_dir(from)
        .map_err(|e| Error::io(from, e))?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<std::io::Result<_>>()
        .map_err(|e| Error::io(from, e))?;
    names.sort();
    for name in names.iter().filter(|n| *n != SESSION_LOCK) {
        tree.add_path(from, Path::new(name), &mut links)
            .map_err(|e| Error::io(from.join(name), e))?;
    }
    for warning in links.messages() {
        tracing::warn!("{warning}");
    }
    let copied = copy_tree(
        from,
        staging,
        &tree,
        &Progress::new(crate::events::EventBus::new(), tree.files),
    )
    .and_then(|_| std::fs::rename(staging, to).map_err(|e| Error::io(to, e)));
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(staging);
    }
    copied
}
