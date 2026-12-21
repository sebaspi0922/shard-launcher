//! Engines of the non-Java editions, in a single list: those of Bedrock (`crate::bedrock`)
//! and the Horizon builds (`crate::horizon`). Used by `shard engines status|install` and by
//! the MCP tools `engines_status` and `install_engine`.

use std::path::PathBuf;

use serde::Serialize;

use crate::bedrock::{self, EngineId, InstallHint, LaunchKind, Via};
use crate::horizon::BuildInstall;
use crate::instance::Edition;
use crate::launcher::Core;
use crate::notice::Notice;
use crate::{Error, Result};

/// Id with which Horizon appears in the engine list.
pub const HORIZON_ID: &str = "horizon";
/// Where the Horizon releases can be seen.
const HORIZON_RELEASES_PAGE: &str = "https://github.com/horizon-rust/horizon/releases";

/// An engine as Shard finds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EngineDetected {
    /// The executable (Bedrock) or the folder of the newest build (Horizon).
    pub path: PathBuf,
    /// Engine version, or the build tag in Horizon.
    pub version: Option<String>,
    /// How it is installed; `null` in Horizon.
    pub via: Option<Via>,
    /// Store only: version of the Preview package (`version` is Minecraft's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_version: Option<String>,
}

/// A row of `engines status`: the same as `bedrock engines`, plus the edition.
#[derive(Debug, Clone, Serialize)]
pub struct EngineEntry {
    pub edition: Edition,
    pub id: String,
    pub name: &'static str,
    pub available: bool,
    pub detected: Option<EngineDetected>,
    pub install: InstallHint,
    pub chooses_version: bool,
    pub launch: LaunchKind,
    pub warning: Option<&'static str>,
    pub version_warning: Option<String>,
    /// The same warning with its stable type (so that the UI translates it).
    pub version_warning_notice: Option<Notice>,
    /// Horizon only: the installed tags, from newest to oldest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub builds: Option<Vec<String>>,
    /// BedrockOnLinux only, when detected: Xbox Live signed out (`shard bedrock login`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in_needed: Option<bool>,
}

/// What `install_engine` returns: the same as `bedrock install` or `horizon install`.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum EngineInstall {
    Bedrock(bedrock::Detected),
    Horizon(Box<BuildInstall>),
}

impl Core {
    /// Bedrock and Horizon engines, with their state. `edition` filters; Java has no engines.
    pub async fn engines_status(&self, edition: Option<Edition>) -> Result<Vec<EngineEntry>> {
        if edition == Some(Edition::Java) {
            return Err(Error::InvalidInput(
                "Java has no engines: choose bedrock or horizon.".into(),
            ));
        }
        let mut out = Vec::new();
        if edition != Some(Edition::Horizon) {
            for s in self.bedrock_engines().await {
                out.push(EngineEntry {
                    edition: Edition::Bedrock,
                    id: s.id.as_str().to_owned(),
                    name: s.name,
                    available: s.available,
                    detected: s.detected.map(|d| EngineDetected {
                        path: d.path,
                        version: d.version,
                        via: Some(d.via),
                        preview_version: d.preview_version,
                    }),
                    install: s.install,
                    chooses_version: s.chooses_version,
                    launch: s.launch,
                    warning: s.warning,
                    version_warning: s.version_warning,
                    version_warning_notice: s.version_warning_notice,
                    builds: None,
                    sign_in_needed: s.sign_in_needed,
                });
            }
        }
        if edition != Some(Edition::Bedrock) {
            let builds = self.horizon_builds().await?;
            out.push(EngineEntry {
                edition: Edition::Horizon,
                id: HORIZON_ID.into(),
                name: "Horizon",
                available: true,
                detected: builds.first().map(|b| EngineDetected {
                    path: b.dir.clone(),
                    version: Some(b.tag.clone()),
                    via: None,
                    preview_version: None,
                }),
                install: InstallHint::Verified {
                    url: HORIZON_RELEASES_PAGE.into(),
                },
                chooses_version: true,
                launch: LaunchKind::Process,
                warning: None,
                version_warning: None,
                version_warning_notice: None,
                builds: Some(builds.into_iter().map(|b| b.tag).collect()),
                sign_in_needed: None,
            });
        }
        Ok(out)
    }

    /// Installs an engine that Shard downloads and checks: BedrockOnLinux, Blockintosh or
    /// Horizon (with `build`: `latest` or a tag). The others give `invalid_input` with how to
    /// install them.
    pub async fn install_engine(
        &self,
        engine: &str,
        build: Option<&str>,
        dry_run: bool,
    ) -> Result<EngineInstall> {
        if engine.trim().eq_ignore_ascii_case(HORIZON_ID) {
            let build = build.unwrap_or("latest");
            return Ok(EngineInstall::Horizon(Box::new(
                self.install_horizon_build(build, dry_run).await?,
            )));
        }
        let id = EngineId::parse(engine).ok_or_else(|| {
            let ids: Vec<_> = bedrock::ENGINES
                .iter()
                .map(|e| e.as_str())
                .chain([HORIZON_ID])
                .collect();
            Error::InvalidInput(format!(
                "unknown engine: '{engine}' (valid: {})",
                ids.join(", ")
            ))
        })?;
        // The Store and mcpelauncher are not installed from Shard: the error says how.
        match id.install_hint() {
            InstallHint::Verified { .. } => {}
            InstallHint::Store { uri: donde } | InstallHint::Page { url: donde } => {
                return Err(Error::InvalidInput(format!(
                    "Shard does not install {id}: install it from {donde}"
                )));
            }
        }
        if build.is_some() {
            return Err(Error::InvalidInput(format!(
                "{id} does not let you pick the build when installing: drop --build"
            )));
        }
        if dry_run {
            return Err(Error::InvalidInput(format!(
                "installing {id} has no --dry-run"
            )));
        }
        Ok(EngineInstall::Bedrock(
            self.install_bedrock_engine(id).await?,
        ))
    }
}
