//! Joining a friend's world (`docs/jugar-con-amigos.md`, "Joining a friend"): what the host
//! copies, what the friend pastes, and which instance opens in that world.
//!
//! The code is the e4mc address and, only when the world has mods that add blocks or items, the
//! loader and the ids of those mods: `word-word.cl.e4mc.link neoforge create farmersdelight`.
//! The version is not in it: the world says it when it is asked for its status.
//!
//! The code comes from someone else. It is only compared with what is on disk: nothing is
//! downloaded, run or opened because of what it says, and it only leads to an e4mc address.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde::Serialize;

use super::{DOMINIO_E4MC, MAX_DOMINIO};
use crate::auth::AccountKind;
use crate::doctor::metadata::{
    FabricSide, JarMeta, MetaFormat, adds_blocks_or_items, fabric_side, read_jar,
};
use crate::fsutil::blocking;
use crate::instance::{GameVersion, Instance, LoaderKind, NewInstance};
use crate::meta::is_version;
use crate::servers::{PingOptions, ServerStatus, ping_server_with, split_address};
use crate::{Core, Error, Result};

#[cfg(test)]
mod tests;

/// Longest code that is read.
const MAX_CODE: usize = 1024;
/// Mods a code names; the rest go as a number (`+30`), so that it still fits in a chat.
const MAX_MODS: usize = 12;
/// Longest mod id, as the loaders limit it.
const MAX_MOD_ID: usize = 64;

/// Why a code does not lead to a world.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InviteError {
    #[error("that is not a friend's code: it looks like word-word.cl.e4mc.link")]
    Damaged,
    /// A well-written address that is not of e4mc.
    #[error("{0} is not an e4mc address: to join a server, add it with `shard servers add`")]
    NotE4mc(String),
    /// The relay answered that it does not know that address.
    #[error("that world is closed: each time it is opened to LAN it has a new code")]
    WorldClosed,
    #[error("could not reach the world: {0}")]
    Unreachable(String),
    /// The world says a version that Mojang does not list.
    #[error("the world runs a Minecraft version that Shard does not know: {0:?}")]
    UnknownVersion(String),
}

impl InviteError {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            InviteError::Damaged => "invite_damaged",
            InviteError::NotE4mc(_) => "invite_not_e4mc",
            InviteError::WorldClosed => "invite_world_closed",
            InviteError::Unreachable(_) => "invite_unreachable",
            InviteError::UnknownVersion(_) => "invite_unknown_version",
        }
    }
}

/// What the host copies and the friend pastes. `to_string` writes it, [`Invite::parse`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    pub domain: String,
    /// The host's loader; `None` when the world does not need mods.
    pub loader: Option<LoaderKind>,
    /// Ids of the mods that add blocks or items, at most [`MAX_MODS`].
    pub mods: Vec<String>,
    /// How many more there are.
    pub more: u16,
}

impl fmt::Display for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.domain)?;
        if let Some(loader) = self.loader {
            write!(f, " {}", loader.as_str())?;
            for m in &self.mods {
                write!(f, " {m}")?;
            }
            if self.more > 0 {
                write!(f, " +{}", self.more)?;
            }
        }
        Ok(())
    }
}

fn is_mod_id(s: &str) -> bool {
    s.len() <= MAX_MOD_ID
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

impl Invite {
    fn new(domain: &str, loader: LoaderKind, mut mods: Vec<String>) -> Self {
        mods.retain(|m| is_mod_id(m));
        mods.sort();
        mods.dedup();
        let more = mods.len().saturating_sub(MAX_MODS);
        mods.truncate(MAX_MODS);
        Self {
            domain: domain.to_owned(),
            loader: (!mods.is_empty()).then_some(loader),
            mods,
            more: u16::try_from(more).unwrap_or(u16::MAX),
        }
    }

    /// Reads what the friend pasted. Upper case counts as lower case (phones capitalize the first
    /// letter); anything else that is not as Shard writes it is rejected whole.
    pub fn parse(code: &str) -> std::result::Result<Self, InviteError> {
        let code = code.trim();
        if code.is_empty() || code.len() > MAX_CODE || !code.is_ascii() {
            return Err(InviteError::Damaged);
        }
        let code = code.to_ascii_lowercase();
        // "Copy link" in a chat adds the protocol to an address.
        let code = code
            .strip_prefix("https://")
            .or_else(|| code.strip_prefix("http://"))
            .unwrap_or(&code);
        let code = code.strip_suffix('/').unwrap_or(code);
        let mut words = code.split_ascii_whitespace();
        let domain = words.next().unwrap_or_default();
        if domain.len() > MAX_DOMINIO || !DOMINIO_E4MC.is_match(domain) {
            return Err(foreign_address(code));
        }
        let mut invite = Invite {
            domain: domain.to_owned(),
            loader: None,
            mods: Vec::new(),
            more: 0,
        };
        let Some(loader) = words.next() else {
            return Ok(invite);
        };
        invite.loader = Some(
            LoaderKind::parse(loader)
                .filter(|l| l.as_str() == loader && family(*l).is_some())
                .ok_or(InviteError::Damaged)?,
        );
        let mut words = words.peekable();
        while let Some(word) = words.next() {
            if let Some(n) = word.strip_prefix('+') {
                if words.peek().is_some() || !n.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(InviteError::Damaged);
                }
                invite.more = n.parse().map_err(|_| InviteError::Damaged)?;
            } else if is_mod_id(word) && invite.mods.len() < MAX_MODS {
                invite.mods.push(word.to_owned());
            } else {
                return Err(InviteError::Damaged);
            }
        }
        if invite.mods.is_empty() {
            return Err(InviteError::Damaged);
        }
        Ok(invite)
    }
}

/// What is not an e4mc code: the address of a server, or nothing that can be read.
fn foreign_address(code: &str) -> InviteError {
    let host_like = |h: &str| {
        h.contains('.')
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            && h.split('.').all(|label| !label.is_empty())
    };
    // `word-word.cl.e4mc.lin`: an e4mc address that was cut when copying it.
    let cut = |h: &str| h.rsplit('.').take(2).any(|label| label == "e4mc");
    match split_address(code) {
        Ok((host, _)) if host_like(&host) && !cut(&host) => InviteError::NotE4mc(host),
        _ => InviteError::Damaged,
    }
}

/// Loaders whose mods work with each other. `None`: it loads no mods.
fn family(loader: LoaderKind) -> Option<u8> {
    match loader {
        LoaderKind::Fabric | LoaderKind::Quilt => Some(0),
        LoaderKind::Forge => Some(1),
        LoaderKind::NeoForge => Some(2),
        _ => None,
    }
}

/// The active mods of a `mods/` folder.
#[derive(Debug, Default)]
struct LocalMods {
    /// Those that add blocks or items: whoever joins needs them too.
    needed: Vec<String>,
    /// Every id there is, also of what the jars carry inside.
    ids: HashSet<String>,
}

fn local_mods(dir: &Path, loader: LoaderKind) -> Result<LocalMods> {
    let mut out = LocalMods::default();
    if family(loader).is_none() {
        return Ok(out);
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(Error::io(dir, e)),
    };
    for entry in entries {
        let path = entry.map_err(|e| Error::io(dir, e))?.path();
        let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !file.ends_with(".jar") {
            continue;
        }
        let JarMeta::Mods { mods, .. } = read_jar(&path, file, true) else {
            continue;
        };
        let reads = |f: MetaFormat| match loader {
            LoaderKind::Forge => f == MetaFormat::Forge,
            LoaderKind::NeoForge => matches!(f, MetaFormat::NeoForge | MetaFormat::Forge),
            _ => matches!(f, MetaFormat::Fabric | MetaFormat::Quilt),
        };
        let Some(main) = mods.iter().find(|m| reads(m.format)).or(mods.first()) else {
            continue;
        };
        // On Fabric and Quilt a mod can say that it is only for one side.
        let one_side = reads(MetaFormat::Fabric)
            && matches!(
                fabric_side(&path),
                Some(FabricSide::Client | FabricSide::Server)
            );
        if !one_side && adds_blocks_or_items(&path) {
            out.needed.push(main.id.to_lowercase());
        }
        for m in &mods {
            out.ids.insert(m.id.to_lowercase());
            out.ids
                .extend(m.provides.iter().map(|(id, _)| id.to_lowercase()));
        }
    }
    Ok(out)
}

/// The instance that opens in the friend's world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JoinInstance {
    pub id: String,
    pub name: String,
}

/// What it takes to enter a friend's world (see [`Core::join_plan`]). Nothing was changed yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JoinPlan {
    /// e4mc address of the world.
    pub address: String,
    /// Id of the world's Minecraft version.
    pub mc: String,
    /// Loader that the instance needs: `vanilla` when the world does not need mods.
    pub loader: LoaderKind,
    /// The instance that fits; `None` = one has to be prepared ([`Core::join_prepare`]).
    pub instance: Option<JoinInstance>,
    /// Mods that the code names and the instance does not have.
    pub missing_mods: Vec<String>,
    /// How many mods more are missing, at least: the code names only some of them, and the rest
    /// can only be counted.
    pub unnamed_mods: usize,
    /// Microsoft account to enter with: the active one or, if that is another kind, the first
    /// there is. `None` = the world will not let the player in, because it checks with Mojang
    /// that they bought the game.
    pub account: Option<String>,
}

impl JoinPlan {
    /// Whether some mod of the world is missing.
    pub fn lacks_mods(&self) -> bool {
        !self.missing_mods.is_empty() || self.unnamed_mods > 0
    }

    /// Nothing is missing to open the game in that world.
    pub fn ready(&self) -> bool {
        self.instance.is_some() && !self.lacks_mods() && self.account.is_some()
    }
}

/// The world's answer: the name of its version, or why it cannot be joined.
fn world_version(status: ServerStatus) -> std::result::Result<String, InviteError> {
    if !status.online {
        return Err(InviteError::Unreachable(status.error.unwrap_or_default()));
    }
    // For an address without a world, the relay answers itself: version "e4mc", protocol -1.
    if status.protocol < 0 {
        return Err(InviteError::WorldClosed);
    }
    Ok(status.version_name)
}

impl Core {
    /// What the friend has to receive to join the world that `instance` published at `domain`:
    /// the address, and behind it the mods that they need too, if there are any.
    pub async fn lan_invite(&self, instance: &str, domain: &str) -> Result<String> {
        let inst = self.find_instance(instance).await?;
        let loader = inst.game.loader;
        let dir = self.instance_game_dir(&inst.id)?.join("mods");
        let mods = blocking(move || local_mods(&dir, loader)).await?;
        Ok(Invite::new(domain, loader, mods.needed).to_string())
    }

    /// Reads a friend's code, asks the world for its version and chooses the instance to enter
    /// with. It changes nothing.
    pub async fn join_plan(&self, code: &str) -> Result<JoinPlan> {
        let invite = Invite::parse(code)?;
        if self.http().is_offline() {
            return Err(Error::Offline { url: invite.domain });
        }
        // The relay cuts the connection if the protocol is negative, the "does not matter" that
        // other servers accept. The version of the handshake changes nothing in the answer.
        let opts = PingOptions {
            protocol: 0,
            ..PingOptions::default()
        };
        let world = world_version(ping_server_with(&invite.domain, &opts).await?)?;
        self.join_plan_for(invite, world).await
    }

    async fn join_plan_for(&self, invite: Invite, world: String) -> Result<JoinPlan> {
        let more = usize::from(invite.more);
        // Mods missing, own mods with content and how recently it was played: the lowest wins.
        type Rank = (usize, usize, i64);
        let mut best: Option<(Rank, JoinInstance, Vec<String>, usize)> = None;
        let mut mc = None;
        for inst in self.list_instances().await? {
            let loader = inst.game.loader;
            let fits = match invite.loader {
                Some(needed) => family(needed) == family(loader),
                None => loader == LoaderKind::Vanilla || family(loader).is_some(),
            };
            if !is_version(&inst.game.mc, &world) || !fits {
                continue;
            }
            let dir = self.instance_game_dir(&inst.id)?.join("mods");
            let have = blocking(move || local_mods(&dir, loader)).await?;
            // A world without mods is entered without mods: with others, the game may refuse.
            if invite.loader.is_none() && !have.needed.is_empty() {
                continue;
            }
            let missing: Vec<String> = invite
                .mods
                .iter()
                .filter(|m| !have.ids.contains(*m))
                .cloned()
                .collect();
            // Its other mods are, at best, the ones that the code only counts.
            let others = have.needed.iter().filter(|m| !invite.mods.contains(m));
            let unnamed = more.saturating_sub(others.count());
            let rank = (
                missing.len() + unnamed,
                have.needed.len(),
                -inst.last_played.unwrap_or(0),
            );
            if best.as_ref().is_none_or(|(r, ..)| rank < *r) {
                let found = JoinInstance {
                    id: inst.id,
                    name: inst.name,
                };
                best = Some((rank, found, missing, unnamed));
                mc = Some(inst.game.mc);
            }
        }
        // Without an instance one has to be prepared, and only with a version that exists.
        let mc = match mc {
            Some(mc) => mc,
            None => {
                let versions = self.version_manifest().await?.versions;
                let known = versions.into_iter().find(|v| is_version(&v.id, &world));
                known.ok_or(InviteError::UnknownVersion(world))?.id
            }
        };
        let accounts = self.accounts().await?;
        let account = accounts
            .active_account()
            .into_iter()
            .chain(&accounts.accounts)
            .find(|a| a.kind == AccountKind::Msa)
            .map(|a| a.id.clone());
        let (instance, missing_mods, unnamed_mods) = match best {
            Some((_, instance, missing, unnamed)) => (Some(instance), missing, unnamed),
            None => (None, invite.mods, more),
        };
        Ok(JoinPlan {
            address: invite.domain,
            mc,
            loader: invite.loader.unwrap_or(LoaderKind::Vanilla),
            instance,
            missing_mods,
            unnamed_mods,
            account,
        })
    }

    /// Creates the instance that `plan` needs: that version and loader, without mods. The game is
    /// downloaded when it is opened.
    pub async fn join_prepare(&self, plan: &JoinPlan, name: &str) -> Result<Instance> {
        self.create_instance(NewInstance {
            name: name.to_owned(),
            game: GameVersion {
                mc: plan.mc.clone(),
                loader: plan.loader,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
    }
}
