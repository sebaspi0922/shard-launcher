//! Servidores propios («Jugar con amigos», docs/jugar-con-amigos.md).
//!
//! Cada servidor vive en `<datos>/hosting/<id>/`: `server.json` con sus metadatos (sin
//! secretos), `server/` como carpeta de trabajo y, desde que se prende por primera vez,
//! el registro entre procesos `.run.json` (`process.rs`). No se llama `servers` porque
//! `servers.rs` es la lista de servidores a los que uno se une.
//!
//! Este módulo no baja nada: el servidor que se arranca es un comando que da quien llama
//! (`ServerLaunch`). Los tipos de servidor (Vanilla, Fabric, Bedrock) lo armarán a
//! partir de `server.json`.

mod consent;
mod control;
mod java;
mod process;
mod world;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fsutil::{now_secs, read_json, write_json};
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
/// Carpeta de trabajo del servidor: su jar o `bedrock_server`, el mundo, `logs/`.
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
    /// Servidor de Java (`eula.txt`, `server.jar`); el resto es el de Bedrock.
    pub fn is_java(self) -> bool {
        !matches!(self, ServerKind::Bedrock)
    }

    fn default_port(self) -> u16 {
        if self.is_java() { 25565 } else { 19132 }
    }
}

/// Túnel de playit por el que se publica (la dirección pública no es secreta).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: String,
    pub address: String,
}

/// `server.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostedServer {
    /// Nombre de la carpeta en `hosting/` (manda sobre lo que diga el archivo).
    pub id: String,
    pub name: String,
    /// Instancia de la que salió (sus mods, su versión, sus mundos).
    #[serde(default)]
    pub instance_id: Option<String>,
    pub kind: ServerKind,
    pub mc: String,
    #[serde(default)]
    pub loader_version: Option<String>,
    pub port: u16,
    pub memory_mb: u32,
    /// «Solo entran los que invites».
    pub allowlist_only: bool,
    #[serde(default)]
    pub publish: bool,
    #[serde(default)]
    pub tunnel: Option<Tunnel>,
    /// El EULA aceptado por la persona; sin él no arranca (`consent.rs`).
    #[serde(default)]
    pub eula: Option<EulaConsent>,
    pub created_at: i64,
    /// Campos que esta versión no conoce: se conservan al reescribir.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// Lo que hace falta para crear un servidor; el resto toma su valor por defecto.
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
    /// Carpeta de un servidor propio. Un id que no es un nombre de carpeta no existe.
    pub fn hosted_server_dir(&self, id: &str) -> Result<PathBuf> {
        let id = single_segment(id).map_err(|_| Error::ServerNotFound(id.to_owned()))?;
        Ok(self.paths().hosting_dir().join(id))
    }

    /// Los servidores propios, del más viejo al más nuevo. Los `server.json` rotos se
    /// saltan con un aviso en el log.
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

    /// Crea la carpeta y el `server.json` de un servidor nuevo, sin el EULA aceptado: eso
    /// lo hace la persona después (`accept_server_eula`). El id sale del nombre; si ya
    /// está, se le añade `-2`, `-3`… (crear la carpeta reserva el id, también frente a
    /// otro proceso).
    pub async fn create_hosted_server(&self, new: NewHostedServer) -> Result<HostedServer> {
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
        let root = self.paths().hosting_dir();
        tokio::fs::create_dir_all(&root)
            .await
            .map_err(|e| Error::io(&root, e))?;
        let base = server_slug(name);
        let mut n = 1;
        let (id, dir) = loop {
            let id = if n == 1 {
                base.clone()
            } else {
                with_suffix(&base, n)
            };
            let dir = root.join(&id);
            match tokio::fs::create_dir(&dir).await {
                Ok(()) => break (id, dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(Error::io(&dir, e)),
            }
        };
        let server = HostedServer {
            id,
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
            // Solo la persona: ahí va el socket de control.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                    .await
                    .map_err(|e| Error::io(&dir, e))?;
            }
            let work = dir.join(WORK_DIR);
            tokio::fs::create_dir(&work)
                .await
                .map_err(|e| Error::io(&work, e))?;
            write_json(&dir.join(SERVER_FILE), &server).await
        }
        .await;
        if let Err(e) = result {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(e);
        }
        Ok(server)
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

    /// Lee, cambia y reescribe un `server.json` (un cambio a la vez en este proceso).
    async fn update_hosted_server(
        &self,
        id: &str,
        change: impl FnOnce(&mut HostedServer),
    ) -> Result<HostedServer> {
        let _guard = self.inner.hosting_lock.lock().await;
        let mut server = self.hosted_server(id).await?;
        change(&mut server);
        write_json(&self.hosted_server_dir(id)?.join(SERVER_FILE), &server).await?;
        Ok(server)
    }
}

/// Id de carpeta a partir del nombre: el de las instancias, más corto.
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
