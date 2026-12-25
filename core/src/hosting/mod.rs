//! Own servers («Jugar con amigos», docs/jugar-con-amigos.md).
//!
//! Each server lives in `<datos>/hosting/<id>/`: `server.json` with its metadata (no
//! secrets), `server/` as the working folder and, from the first time it is started, the
//! cross-process registry `.run.json` (`process.rs`). It is not called `servers` because
//! `servers.rs` is the list of servers that one joins.
//!
//! This module downloads nothing: the server that is started is a command given by the
//! caller (`ServerLaunch`). The server types (Vanilla, Fabric, Bedrock) will build it from
//! `server.json`.

mod consent;
mod control;
pub(crate) mod java;
mod process;
mod world;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fsutil::{blocking, now_secs, read_json, write_json, write_json_std};
use crate::instance::{IMPORT_STAGING_LOCK, Staging, reservar_y_mover};
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub use consent::{ConsentVia, EulaConsent, MICROSOFT_PRIVACY_URL, MINECRAFT_EULA_URL};
pub use java::{CreatedServer, LeftOutMod, LeftOutReason, ServerGame, ServerMods, ServerPlan};
pub use process::{
    DEFAULT_STOP_TIMEOUT, HOST_RUN_ARG, HostState, HostStatus, Invitation, Players, RunRecord,
    RunState, ServerLaunch, ServerLog, StopOutcome, run_host_supervisor,
};

const SERVER_FILE: &str = "server.json";
/// Working folder of the server: its jar or `bedrock_server`, the world, `logs/`.
const WORK_DIR: &str = "server";
/// Longest server id, also with a `-2`, `-3`… suffix: it names a folder, like an
/// instance id, but shorter.
const MAX_ID_LEN: usize = 32;
const DEFAULT_MEMORY_MB: u32 = 2048;
/// Where removed servers go, inside `hosting/`. Not the instances' trash: that one
/// lists instances.
const TRASH_DIR: &str = ".trash";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerKind {
    Vanilla,
    Fabric,
    Paper,
    Bedrock,
}

impl ServerKind {
    /// Java server (`eula.txt`, `server.jar`); the rest is the Bedrock one.
    pub fn is_java(self) -> bool {
        !matches!(self, ServerKind::Bedrock)
    }

    fn default_port(self) -> u16 {
        if self.is_java() { 25565 } else { 19132 }
    }
}

/// playit tunnel through which it is published (the public address is not a secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: String,
    pub address: String,
}

/// `server.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostedServer {
    /// Name of the folder in `hosting/` (it takes priority over what the file says).
    pub id: String,
    pub name: String,
    /// Instance it came from (its mods, its version, its worlds).
    #[serde(default)]
    pub instance_id: Option<String>,
    pub kind: ServerKind,
    pub mc: String,
    #[serde(default)]
    pub loader_version: Option<String>,
    pub port: u16,
    pub memory_mb: u32,
    /// «Solo entran los que invites» (only those you invite can join).
    pub allowlist_only: bool,
    #[serde(default)]
    pub publish: bool,
    #[serde(default)]
    pub tunnel: Option<Tunnel>,
    /// The EULA accepted by the person; without it the server does not start (`consent.rs`).
    #[serde(default)]
    pub eula: Option<EulaConsent>,
    pub created_at: i64,
    /// Fields that this version does not know: they are kept when rewriting.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// What is needed to create a server; the rest takes its default value.
#[derive(Debug, Clone)]
pub struct NewHostedServer {
    pub name: String,
    pub instance_id: Option<String>,
    pub kind: ServerKind,
    pub mc: String,
    pub loader_version: Option<String>,
}

/// `remove_hosted_server`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovedServer {
    pub server_id: String,
    pub trash_path: PathBuf,
}

impl Core {
    /// Folder of an own server. An id that is not a folder name does not exist.
    pub fn hosted_server_dir(&self, id: &str) -> Result<PathBuf> {
        let id = single_segment(id).map_err(|_| Error::ServerNotFound(id.to_owned()))?;
        Ok(self.paths().hosting_dir().join(id))
    }

    /// The own servers, from oldest to newest. Broken `server.json` files are skipped with a
    /// warning in the log.
    pub async fn hosted_servers(&self) -> Result<Vec<HostedServer>> {
        let root = self.paths().hosting_dir();
        let mut entries = match tokio::fs::read_dir(&root).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::io(&root, e)),
        };
        let mut out = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| Error::io(&root, e))?
        {
            let Ok(id) = entry.file_name().into_string() else {
                continue;
            };
            // The trash, and the servers still being made.
            if id.starts_with('.') {
                continue;
            }
            match self.hosted_server(&id).await {
                Ok(s) => out.push(s),
                Err(Error::ServerNotFound(_)) => {}
                Err(e) => tracing::warn!(error = %e, id, "skipping an unreadable server.json"),
            }
        }
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    pub async fn hosted_server(&self, id: &str) -> Result<HostedServer> {
        let path = self.hosted_server_dir(id)?.join(SERVER_FILE);
        let mut server: HostedServer = read_json(&path)
            .await?
            .ok_or_else(|| Error::ServerNotFound(id.to_owned()))?;
        server.id = id.to_owned();
        Ok(server)
    }

    /// Creates the folder and the `server.json` of a new server, without the EULA accepted: the
    /// person does that afterwards (`accept_server_eula`). The id comes from the name; if it is
    /// already taken, `-2`, `-3`… is added (creating the folder reserves the id, also against
    /// another process).
    pub async fn create_hosted_server(&self, new: NewHostedServer) -> Result<HostedServer> {
        let (staged, server) = self.stage_hosted_server(new).await?;
        self.place_hosted_server(staged, server).await
    }

    /// Makes the new server in a hidden folder of `hosting/`, whose name is its id until
    /// `place_hosted_server`: it can be filled, but it is not listed. If it is cut halfway, a
    /// later start deletes it.
    async fn stage_hosted_server(&self, new: NewHostedServer) -> Result<(Staging, HostedServer)> {
        let name = new.name.trim();
        if name.is_empty() {
            return Err(Error::InvalidInput(
                "the server name cannot be empty".into(),
            ));
        }
        let mc = new.mc.trim();
        if mc.is_empty() {
            return Err(Error::InvalidInput(
                "the Minecraft version of the server cannot be empty".into(),
            ));
        }
        if let Some(instance) = &new.instance_id {
            self.get_instance(instance).await?;
        }
        let dir = self.staging_dir_in(&self.paths().hosting_dir()).await?;
        let server = HostedServer {
            id: dir.file_name().unwrap().to_string_lossy().into_owned(),
            name: name.to_owned(),
            instance_id: new.instance_id,
            kind: new.kind,
            mc: mc.to_owned(),
            loader_version: new.loader_version,
            port: new.kind.default_port(),
            memory_mb: DEFAULT_MEMORY_MB,
            allowlist_only: true,
            publish: false,
            tunnel: None,
            eula: None,
            created_at: now_secs(),
            extra: Default::default(),
        };
        let result = async {
            // Only the owner may enter: the control socket lives there.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                tokio::fs::set_permissions(&*dir, std::fs::Permissions::from_mode(0o700))
                    .await
                    .map_err(|e| Error::io(&*dir, e))?;
            }
            let work = dir.join(WORK_DIR);
            tokio::fs::create_dir(&work)
                .await
                .map_err(|e| Error::io(&work, e))?;
            write_json(&dir.join(SERVER_FILE), &server).await
        }
        .await;
        if let Err(e) = result {
            dir.discard().await;
            return Err(e);
        }
        Ok((dir, server))
    }

    /// Gives a finished server its id and its folder: from here on it is listed.
    async fn place_hosted_server(
        &self,
        staged: Staging,
        mut server: HostedServer,
    ) -> Result<HostedServer> {
        staged.release();
        let (from, root) = (staged.to_path_buf(), self.paths().hosting_dir());
        let placed = blocking(move || {
            let base = server_slug(&server.name);
            let mut n = 1;
            loop {
                server.id = if n == 1 {
                    base.clone()
                } else {
                    with_suffix(&base, n)
                };
                write_json_std(&from.join(SERVER_FILE), &server)?;
                let dir = root.join(&server.id);
                match reservar_y_mover(&from, &dir) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(dir.join(IMPORT_STAGING_LOCK));
                        return Ok(server);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                    Err(e) => return Err(Error::io(&dir, e)),
                }
            }
        })
        .await;
        if placed.is_err() {
            staged.discard().await;
        }
        placed
    }

    /// Moves the server's folder to `hosting/.trash/<id>__<seconds>`: nothing is
    /// deleted, and it can be put back by hand. The server has to be off.
    pub async fn remove_hosted_server(&self, id: &str) -> Result<RemovedServer> {
        let server = self.hosted_server(id).await?;
        if self.hosted_server_status(&server.id).await?.state != HostState::Stopped {
            return Err(Error::ServerRunning(server.id));
        }
        let from = self.hosted_server_dir(&server.id)?;
        let trash = self.paths().hosting_dir().join(TRASH_DIR);
        tokio::fs::create_dir_all(&trash)
            .await
            .map_err(|e| Error::io(&trash, e))?;
        let now = now_secs();
        let mut to = trash.join(format!("{}__{now}", server.id));
        let mut n = 1;
        while tokio::fs::try_exists(&to)
            .await
            .map_err(|e| Error::io(&trash, e))?
        {
            n += 1;
            to = trash.join(format!("{}-{n}__{now}", server.id));
        }
        tokio::fs::rename(&from, &to)
            .await
            .map_err(|e| Error::io(&from, e))?;
        Ok(RemovedServer {
            server_id: server.id,
            trash_path: to,
        })
    }

    /// Reads, changes and rewrites a `server.json` (one change at a time, also between processes).
    async fn update_hosted_server(
        &self,
        id: &str,
        change: impl FnOnce(&mut HostedServer),
    ) -> Result<HostedServer> {
        let _guard = self.inner.hosting_lock.lock().await;
        let _turn = self.save_turn("hosting").await;
        let mut server = self.hosted_server(id).await?;
        change(&mut server);
        write_json(&self.hosted_server_dir(id)?.join(SERVER_FILE), &server).await?;
        Ok(server)
    }
}

/// Folder id from the name: that of instances, but shorter.
fn server_slug(name: &str) -> String {
    trim_id(
        crate::instance::slugify(name)
            .chars()
            .take(MAX_ID_LEN)
            .collect(),
    )
}

/// `base-n`, cutting `base` so the whole id still fits in [`MAX_ID_LEN`].
fn with_suffix(base: &str, n: u32) -> String {
    let suffix = format!("-{n}");
    let keep = MAX_ID_LEN.saturating_sub(suffix.len());
    format!("{}{suffix}", trim_id(base.chars().take(keep).collect()))
}

fn trim_id(mut id: String) -> String {
    while id.ends_with('-') {
        id.pop();
    }
    id
}
