//! Java servers, Vanilla and Fabric: the verified downloads, the instance's mods and
//! `server.properties` (docs/jugar-con-amigos.md, PR 6).
//!
//! `server.jar` comes from Mojang's version JSON (`downloads.server`, checked with its
//! sha1 and size). Fabric's server profile (`meta.fabricmc.net`, `/server/json`) lists
//! the loader's libraries, most with their sha1 and the rest with a `.sha1` on the
//! Maven; they go to the shared `libraries/` folder, like the client's. Fabric starts with
//! `KnotServer` and `fabric.gameJarPath` pointing at `server.jar`, which is what the
//! installer's `fabric-server-launch.jar` does.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{HostState, HostStatus, HostedServer, ServerKind, ServerLaunch, WORK_DIR};
use crate::doctor::metadata::{FabricSide, JarMeta, fabric_side, read_jar};
use crate::download::{DownloadTask, Verify, download_all, is_valid, maven_sha1};
use crate::fsutil::{blocking, sync_dir, sync_tree};
use crate::instance::LoaderKind;
use crate::launcher::Core;
use crate::meta::library::Library;
use crate::meta::rules::{Features, Platform};
use crate::{Error, Result};

#[cfg(test)]
mod tests;

pub(crate) const FABRIC_META: &str = "https://meta.fabricmc.net/v2";
const SERVER_JAR: &str = "server.jar";
const PROPERTIES: &str = "server.properties";
const MODS_DIR: &str = "mods";
/// Inside the server's `mods/`: the new ones until they are all there. Fabric does not look into
/// folders.
const NEW_MODS: &str = ".new";
/// Ports tried after the saved one when it is taken.
const PORT_TRIES: u16 = 100;
/// Java when the version JSON does not say (versions before 1.17 ran on Java 8).
const DEFAULT_JAVA: u32 = 8;

/// What a Java server runs, before the Java to run it with is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JavaServerFiles {
    pub java_major: u32,
    /// JVM arguments that Fabric's profile asks for, and the one for Log4j if its jar could not be
    /// corrected.
    pub jvm_args: Vec<String>,
    pub entry: Entry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    /// `java -jar server.jar`.
    Jar(PathBuf),
    Fabric {
        classpath: Vec<PathBuf>,
        main_class: String,
        game_jar: PathBuf,
    },
}

/// Fabric's server profile: only what the server needs from it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FabricServerProfile {
    main_class: String,
    #[serde(default)]
    arguments: FabricArguments,
    libraries: Vec<Library>,
}

#[derive(Default, Deserialize)]
struct FabricArguments {
    #[serde(default)]
    jvm: Vec<String>,
}

/// Why a mod of the instance does not go to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftOutReason {
    /// `"environment": "client"` in its `fabric.mod.json`.
    ClientOnly,
    /// e4mc's author advises against it on a dedicated server; the server has its own
    /// address.
    E4mc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeftOutMod {
    pub file: String,
    pub reason: LeftOutReason,
}

/// `sync_server_mods`: the instance's mods that the server got and those it did not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServerMods {
    pub server_id: String,
    pub copied: Vec<String>,
    pub left_out: Vec<LeftOutMod>,
}

/// What the server runs, when it is made from an instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerGame {
    /// The instance's game: Fabric with its mods, or Vanilla for a Vanilla instance.
    Same,
    Vanilla,
}

/// The server `create_server` would make, without making it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServerPlan {
    pub name: String,
    pub instance_id: String,
    pub kind: ServerKind,
    pub mc: String,
    pub loader_version: Option<String>,
    /// The instance's world (its folder in `saves/`) to copy; `None` for a new world.
    pub world: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CreatedServer {
    pub server: HostedServer,
    pub mods: ServerMods,
    pub world: Option<String>,
}

impl Core {
    /// The server that `create_server` would make from `instance`. A Fabric instance
    /// gets a Fabric server with its loader version; Vanilla, Vanilla. Other loaders
    /// only get a Vanilla server: their mods are not copied yet.
    pub async fn plan_server(
        &self,
        instance: &str,
        game: ServerGame,
        world: Option<&str>,
        name: Option<&str>,
    ) -> Result<ServerPlan> {
        let instance = self.get_instance(instance).await?;
        let (kind, loader_version) = match (game, instance.game.loader) {
            (_, LoaderKind::Bedrock) => {
                return Err(Error::InvalidInput(
                    "Shard cannot host Bedrock servers yet".into(),
                ));
            }
            (ServerGame::Vanilla, _) | (ServerGame::Same, LoaderKind::Vanilla) => {
                (ServerKind::Vanilla, None)
            }
            (ServerGame::Same, LoaderKind::Fabric) => {
                (ServerKind::Fabric, instance.game.loader_version.clone())
            }
            (ServerGame::Same, other) => {
                return Err(Error::InvalidInput(format!(
                    "{} uses {}: the server only copies Fabric mods for now, so it can only \
                     be Vanilla",
                    instance.id,
                    other.as_str()
                )));
            }
        };
        if let Some(folder) = world {
            self.world_dir(&instance.id, folder).await?;
        }
        Ok(ServerPlan {
            name: name
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or(&instance.name)
                .to_owned(),
            instance_id: instance.id,
            kind,
            mc: instance.game.mc,
            loader_version,
            world: world.map(str::to_owned),
        })
    }

    /// Makes the server of `plan`: its folder and `server.json`, the instance's mods
    /// (Fabric) and the world to copy. The EULA stays to be accepted. It is only listed
    /// once it is whole: if it fails or is cut halfway, there is no server.
    pub async fn create_server(&self, plan: ServerPlan) -> Result<CreatedServer> {
        let (staged, server) = self
            .stage_hosted_server(super::NewHostedServer {
                name: plan.name,
                instance_id: Some(plan.instance_id),
                kind: plan.kind,
                mc: plan.mc,
                loader_version: plan.loader_version,
            })
            .await?;
        let filled = async {
            let mods = self.sync_server_mods(&server.id).await?;
            if let Some(folder) = &plan.world {
                self.copy_world_to_server(&server.id, folder).await?;
            }
            Ok::<_, Error>(mods)
        }
        .await;
        let mut mods = match filled {
            Ok(mods) => mods,
            Err(e) => {
                staged.discard().await;
                return Err(e);
            }
        };
        let server = self.place_hosted_server(staged, server).await?;
        mods.server_id.clone_from(&server.id);
        Ok(CreatedServer {
            server,
            mods,
            world: plan.world,
        })
    }

    /// Downloads what a Java server needs (checked), makes sure Java is there, writes
    /// `server.properties` and starts it under its supervisor.
    ///
    /// Without the EULA accepted it fails with `consent_required` before downloading
    /// anything; with the server on, with `server_running`. A taken port moves to the
    /// next free one, saved in `server.json`.
    pub async fn start_server(&self, id: &str) -> Result<HostStatus> {
        self.start_server_from(id, FABRIC_META).await
    }

    pub(crate) async fn start_server_from(
        &self,
        id: &str,
        fabric_meta: &str,
    ) -> Result<HostStatus> {
        let server = self.hosted_server(id).await?;
        if server.eula.is_none() {
            return Err(Error::ConsentRequired(server.id));
        }
        if !matches!(server.kind, ServerKind::Vanilla | ServerKind::Fabric) {
            return Err(Error::InvalidInput(format!(
                "{}: Shard cannot run {:?} servers yet",
                server.id, server.kind
            )));
        }
        if self.hosted_server_status(&server.id).await?.state != HostState::Stopped {
            return Err(Error::ServerRunning(server.id));
        }
        let files = self.java_server_files(&server, fabric_meta).await?;
        let java = self.ensure_java(files.java_major).await?;
        let server = self.free_server_port(server).await?;
        let work = self.hosted_server_dir(&server.id)?.join(WORK_DIR);
        write_properties(&work, &server).await?;
        let launch = java_launch(&java.path, server.memory_mb, &files)?;
        self.start_hosted_server(&server.id, launch).await
    }

    /// Downloads `server.jar` and, for Fabric, the loader's libraries, checking each
    /// file's sha1. What is already there and matches is not downloaded again.
    pub(crate) async fn java_server_files(
        &self,
        server: &HostedServer,
        fabric_meta: &str,
    ) -> Result<JavaServerFiles> {
        let version = self.vanilla_version(&server.mc).await?;
        let download = version
            .downloads
            .as_ref()
            .and_then(|d| d.server.clone())
            .ok_or_else(|| {
                Error::InvalidInput(format!(
                    "Minecraft {} has no official server download",
                    server.mc
                ))
            })?;
        let java_major = version
            .java_version
            .as_ref()
            .map_or(DEFAULT_JAVA, |j| j.major_version);
        let work = self.hosted_server_dir(&server.id)?.join(WORK_DIR);
        let mut game_jar = work.join(SERVER_JAR);
        let mut tasks = vec![DownloadTask {
            url: download.url.clone(),
            dest: game_jar.clone(),
            sha1: download.sha1.clone(),
            size: download.size,
        }];
        let fabric = match server.kind {
            ServerKind::Fabric => {
                let profile = self.fabric_server_profile(server, fabric_meta).await?;
                let libs: Vec<_> = profile
                    .libraries
                    .iter()
                    .flat_map(|l| l.resolve(&Platform::current(), &Features::new()))
                    .collect();
                let mut lib_tasks = self.library_downloads(&libs)?;
                // The profile gives the sha1 of most libraries; the loader's and
                // intermediary's come from the Maven (`.sha1`). Nothing is downloaded unchecked;
                // what is already there needs no Maven, as in the client.
                for task in lib_tasks.iter_mut().filter(|t| t.sha1.is_none()) {
                    if is_valid(task, Verify::Size).await {
                        continue;
                    }
                    task.sha1 =
                        Some(maven_sha1(self.http(), &task.url).await?.ok_or_else(|| {
                            Error::InvalidInput(format!(
                                "{} publishes no sha1: it is not downloaded unchecked",
                                task.url
                            ))
                        })?);
                }
                let classpath: Vec<_> = lib_tasks.iter().map(|t| t.dest.clone()).collect();
                tasks.append(&mut lib_tasks);
                Some((classpath, profile))
            }
            _ => None,
        };
        let concurrency = self.settings().await.max_concurrent_downloads.max(1);
        download_all(self.http(), tasks, concurrency, Verify::Size, |_, _| {}).await?;
        let mut jvm_args = self
            .literal_log_server(&mut game_jar, &version, &work)
            .await?;
        let entry = match fabric {
            Some((classpath, profile)) => {
                jvm_args.extend(profile.arguments.jvm);
                Entry::Fabric {
                    classpath,
                    main_class: profile.main_class,
                    game_jar,
                }
            }
            None => Entry::Jar(game_jar),
        };
        Ok(JavaServerFiles {
            java_major,
            jvm_args,
            entry,
        })
    }

    async fn fabric_server_profile(
        &self,
        server: &HostedServer,
        fabric_meta: &str,
    ) -> Result<FabricServerProfile> {
        let loader = match &server.loader_version {
            Some(v) => v.clone(),
            None => {
                crate::loader::fabric::latest_stable(
                    self,
                    crate::loader::fabric::Flavor::Fabric,
                    &server.mc,
                )
                .await?
            }
        };
        let url = format!(
            "{}/versions/loader/{}/{}/server/json",
            fabric_meta.trim_end_matches('/'),
            urlencode(&server.mc),
            urlencode(&loader)
        );
        // Asked for once, like the client's: with it on disk, the server starts without Fabric's
        // site.
        match self.http().get_json_cached(&url, Duration::MAX).await {
            Err(Error::HttpStatus {
                status: 400 | 404, ..
            }) => Err(Error::VersionNotFound(format!(
                "Fabric {loader} server for {}",
                server.mc
            ))),
            profile => profile,
        }
    }

    /// Saves the next free port when the server's own is taken (by another program, or
    /// another server of Shard that is on).
    async fn free_server_port(&self, server: HostedServer) -> Result<HostedServer> {
        // A server opens its port some seconds after it starts: until then only its
        // `server.json` says which one it is.
        let mut in_use = Vec::new();
        for other in self.hosted_servers().await? {
            // Itself, if another start got ahead: that one fails later, and the port saved is
            // still the one it opens.
            if other.id != server.id
                && self
                    .hosted_server_status(&other.id)
                    .await
                    .is_ok_and(|s| s.state != HostState::Stopped)
            {
                in_use.push(other.port);
            }
        }
        let port = server.port;
        let free = blocking(move || {
            Ok((0..PORT_TRIES)
                .filter_map(|n| port.checked_add(n))
                .find(|p| !in_use.contains(p) && port_is_free(*p)))
        })
        .await?;
        match free {
            Some(p) if p == server.port => Ok(server),
            Some(p) => self.update_hosted_server(&server.id, |s| s.port = p).await,
            None => Err(Error::InvalidInput(format!(
                "ports {port} to {} are all taken",
                port.saturating_add(PORT_TRIES - 1)
            ))),
        }
    }

    /// Copies the instance's Fabric mods to the server's `mods/`: all but those that
    /// only run on the client and e4mc. What the server had in `mods/` from before is
    /// replaced, and the server takes the instance's version of Fabric Loader, which the
    /// new mods may ask for. Fails, copying nothing, when a mod that would go needs one that only
    /// runs on the client, or when the instance is gone or is no longer Fabric for the
    /// Minecraft version of the server.
    pub async fn sync_server_mods(&self, id: &str) -> Result<ServerMods> {
        let server = self.hosted_server(id).await?;
        let mut out = ServerMods {
            server_id: server.id.clone(),
            copied: Vec::new(),
            left_out: Vec::new(),
        };
        let (ServerKind::Fabric, Some(instance)) = (server.kind, &server.instance_id) else {
            return Ok(out);
        };
        if self.hosted_server_status(&server.id).await?.state != HostState::Stopped {
            return Err(Error::ServerRunning(server.id));
        }
        // By its exact id: `lan_file` also takes another instance with a similar name.
        let origin = self.get_instance(instance).await?;
        if origin.game.mc != server.mc || origin.game.loader != LoaderKind::Fabric {
            return Err(Error::InvalidInput(format!(
                "{} now uses {} {} and the server is Fabric {}: its mods would not work there",
                origin.id,
                origin.game.loader.as_str(),
                origin.game.mc,
                server.mc
            )));
        }
        let from = self.instance_game_dir(instance)?.join(MODS_DIR);
        let to = self
            .hosted_server_dir(&server.id)?
            .join(WORK_DIR)
            .join(MODS_DIR);
        let e4mc = self.content().lan_files(&origin.id).await?;
        let e4mc: Vec<_> = e4mc.into_iter().map(|c| c.file).collect();
        let dir = to.clone();
        let staged = blocking(move || stage_mods(&from, &dir, &e4mc)).await?;
        // Without a version yet (not played with it), the instance uses the latest: the server
        // keeps its own unless the new mods refuse it.
        let refused = |loader: &str| {
            let mods = staged.mods.iter().filter_map(|j| match j {
                JarMeta::Mods { mods, .. } => Some(mods),
                JarMeta::Corrupt { .. } => None,
            });
            mods.flatten().flat_map(|m| &m.depends).any(|d| {
                matches!(d.id.as_str(), "fabricloader" | "fabric-loader")
                    && d.matches(loader) == Some(false)
            })
        };
        let loader = origin.game.loader_version;
        if loader != server.loader_version
            && (loader.is_some() || server.loader_version.as_deref().is_some_and(refused))
        {
            // Before the mods: if it is cut here, the ones it had also run on a newer loader, while
            // the new ones may not run on the old one.
            let saved = self
                .update_hosted_server(&server.id, |s| s.loader_version = loader)
                .await;
            if let Err(e) = saved {
                let _ = tokio::fs::remove_dir_all(to.join(NEW_MODS)).await;
                return Err(e);
            }
        }
        out.copied = staged.copied.clone();
        out.left_out = staged.left_out;
        blocking(move || place_mods(&to, &staged.copied)).await?;
        Ok(out)
    }
}

/// `java [-Xmx] [Fabric's JVM arguments] (-jar server.jar | -cp … KnotServer) nogui`.
pub(crate) fn java_launch(
    java: &Path,
    memory_mb: u32,
    files: &JavaServerFiles,
) -> Result<ServerLaunch> {
    let text = |p: &Path| {
        p.to_str().map(str::to_owned).ok_or_else(|| {
            Error::InvalidInput(format!("{}: the path is not valid UTF-8", p.display()))
        })
    };
    let mut args = vec![format!("-Xmx{memory_mb}M")];
    args.extend(files.jvm_args.iter().cloned());
    match &files.entry {
        Entry::Jar(jar) => {
            args.push("-jar".into());
            args.push(text(jar)?);
        }
        Entry::Fabric {
            classpath,
            main_class,
            game_jar,
        } => {
            args.push(format!("-Dfabric.gameJarPath={}", text(game_jar)?));
            let joined = std::env::join_paths(classpath)
                .map_err(|e| Error::InvalidInput(format!("Fabric's classpath: {e}")))?;
            args.push("-cp".into());
            args.push(text(Path::new(&joined))?);
            args.push(main_class.clone());
        }
    }
    args.push("nogui".into());
    Ok(ServerLaunch {
        program: java.to_owned(),
        args,
    })
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn port_is_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// What Shard decides in `server.properties`; the rest stays as the server wrote it.
fn owned_properties(server: &HostedServer) -> Vec<(&'static str, String)> {
    vec![
        ("online-mode", "true".into()),
        ("white-list", server.allowlist_only.to_string()),
        ("enforce-whitelist", server.allowlist_only.to_string()),
        // playit's agent connects over loopback: the server is not open to the LAN.
        ("server-ip", "127.0.0.1".into()),
        ("server-port", server.port.to_string()),
    ]
}

async fn write_properties(work: &Path, server: &HostedServer) -> Result<()> {
    let path = work.join(PROPERTIES);
    let existing = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(Error::io(&path, e)),
    };
    // It can be in UTF-8 or in Latin-1. One character per byte, there and back, keeps either as it
    // was; what Shard sets is ASCII.
    let existing: String = existing.into_iter().map(char::from).collect();
    let text = merge_properties(&existing, &owned_properties(server));
    let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
    crate::fsutil::write_atomic(&path, &bytes).await
}

/// Sets `set` in a `.properties` text: each key on the line where it already is, the
/// rest at the end. Comments and other keys stay as they were.
pub(crate) fn merge_properties(existing: &str, set: &[(&str, String)]) -> String {
    let mut pending: Vec<&(&str, String)> = set.iter().collect();
    let mut out = String::new();
    for line in existing.lines() {
        let trimmed = line.trim_start();
        let key = if trimmed.starts_with(['#', '!']) {
            ""
        } else {
            trimmed
                .split(['=', ':'])
                .next()
                .unwrap_or_default()
                .trim_end()
        };
        match pending
            .iter()
            .position(|(k, _)| !key.is_empty() && *k == key)
        {
            Some(i) => {
                let (k, v) = pending.remove(i);
                out.push_str(&format!("{k}={v}\n"));
            }
            None if set.iter().any(|(k, _)| *k == key) => {} // a repeated key: dropped
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    for (k, v) in pending {
        out.push_str(&format!("{k}={v}\n"));
    }
    out
}

/// What `stage_mods` left in [`NEW_MODS`].
struct StagedMods {
    copied: Vec<String>,
    left_out: Vec<LeftOutMod>,
    /// What the copied jars say.
    mods: Vec<JarMeta>,
}

/// Copies the `.jar`s of `from` that run on the server into a folder of `to`, whose own jars
/// stay as they were until `place_mods`.
fn stage_mods(from: &Path, to: &Path, e4mc: &[String]) -> Result<StagedMods> {
    let mut jars: Vec<String> = match std::fs::read_dir(from) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".jar"))
            // Of what a link points to: the game follows it. If that is not there (another disk)
            // and the server has the mod, it is no leftover.
            .filter_map(|n| match std::fs::metadata(from.join(&n)) {
                Ok(m) => m.is_file().then_some(Ok(n)),
                Err(e) => to
                    .join(&n)
                    .exists()
                    .then(|| Err(Error::io(from.join(&n), e))),
            })
            .collect::<Result<_>>()?,
        // `mods/` or `game/` linked to a disk that is not there is not an instance without mods.
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && !from
                    .ancestors()
                    .take(2)
                    .any(|p| p.is_symlink() && !p.exists()) =>
        {
            Vec::new()
        }
        Err(e) => return Err(Error::io(from, e)),
    };
    jars.sort();
    let mut copied = Vec::new();
    let mut left_out = Vec::new();
    // Mod ids (and what they provide) that only the client has.
    let mut client_ids = BTreeSet::new();
    let mut server_mods = Vec::new();
    for file in jars {
        let path = from.join(&file);
        let meta = read_jar(&path, &file, true);
        let reason = if e4mc.contains(&file) {
            Some(LeftOutReason::E4mc)
        } else if fabric_side(&path) == Some(FabricSide::Client) {
            Some(LeftOutReason::ClientOnly)
        } else {
            None
        };
        match reason {
            Some(reason) => {
                if reason == LeftOutReason::ClientOnly
                    && let JarMeta::Mods { mods, .. } = &meta
                {
                    for m in mods {
                        client_ids.insert(m.id.clone());
                        client_ids.extend(m.provides.iter().map(|(id, _)| id.clone()));
                    }
                }
                left_out.push(LeftOutMod { file, reason });
            }
            None => {
                server_mods.push(meta);
                copied.push(file);
            }
        }
    }
    // An id that a server mod also provides is there on the server too.
    for meta in &server_mods {
        if let JarMeta::Mods { mods, .. } = meta {
            for m in mods {
                client_ids.remove(&m.id);
                for (id, _) in &m.provides {
                    client_ids.remove(id);
                }
            }
        }
    }
    for meta in &server_mods {
        let JarMeta::Mods { mods, .. } = meta else {
            continue;
        };
        for m in mods {
            if let Some(dep) = m.depends.iter().find(|d| client_ids.contains(&d.id)) {
                return Err(Error::InvalidInput(format!(
                    "{} needs {}, which only runs on the client: the server would not start",
                    m.file, dep.id
                )));
            }
        }
    }
    // Whole and apart first: a full disk leaves the server with the mods it had. Inside `to`, to
    // be on its disk.
    let new = to.join(NEW_MODS);
    let _ = std::fs::remove_dir_all(&new); // what a cut copy left
    std::fs::create_dir_all(&new).map_err(|e| Error::io(&new, e))?;
    for file in &copied {
        if let Err(e) = std::fs::copy(from.join(file), new.join(file)) {
            let _ = std::fs::remove_dir_all(&new);
            return Err(Error::io(to.join(file), e));
        }
    }
    // On the disk before the old ones go: a power cut would leave empty files.
    sync_tree(&new)?;
    Ok(StagedMods {
        copied,
        left_out,
        mods: server_mods,
    })
}

/// Puts the jars that `stage_mods` copied in `to`, and removes from `to` the ones that are not
/// among them.
fn place_mods(to: &Path, copied: &[String]) -> Result<()> {
    let new = to.join(NEW_MODS);
    let remove_jars = |leftover: &dyn Fn(&str) -> bool| -> Result<()> {
        for entry in std::fs::read_dir(to).map_err(|e| Error::io(to, e))? {
            let entry = entry.map_err(|e| Error::io(to, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".jar") && leftover(&name) {
                let path = entry.path();
                std::fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
            }
        }
        Ok(())
    };
    // Before the new ones only what can be the same file as one of them, with other capitals.
    let capitals: Vec<String> = copied.iter().map(|f| f.to_lowercase()).collect();
    remove_jars(&|n| !copied.iter().any(|f| f == n) && capitals.contains(&n.to_lowercase()))?;
    for file in copied {
        let dest = to.join(file);
        std::fs::rename(new.join(file), &dest).map_err(|e| Error::io(&dest, e))?;
    }
    let _ = std::fs::remove_dir(&new);
    sync_dir(to);
    // Last: if one cannot be deleted, the new ones are already there.
    remove_jars(&|n| !copied.iter().any(|f| f == n))
}
