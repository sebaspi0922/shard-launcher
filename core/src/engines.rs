//! Motores de las ediciones que no son Java, en una sola lista: los de Bedrock
//! (`crate::bedrock`) y las builds de Horizon (`crate::horizon`). Lo usan
//! `shard engines status|install` y las herramientas MCP `engines_status` e `install_engine`.

use std::path::PathBuf;

use serde::Serialize;

use crate::bedrock::{self, EngineId, InstallHint, LaunchKind, Via};
use crate::horizon::BuildInstall;
use crate::instance::Edition;
use crate::launcher::Core;
use crate::notice::Notice;
use crate::{Error, Result};

/// Id con el que Horizon aparece en la lista de motores.
pub const HORIZON_ID: &str = "horizon";
/// Dónde se ven las releases de Horizon.
const HORIZON_RELEASES_PAGE: &str = "https://github.com/horizon-rust/horizon/releases";

/// Un motor tal como lo encuentra Shard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EngineDetected {
    /// El ejecutable (Bedrock) o la carpeta de la build más nueva (Horizon).
    pub path: PathBuf,
    /// Versión del motor, o el tag de la build en Horizon.
    pub version: Option<String>,
    /// Cómo está instalado; `null` en Horizon.
    pub via: Option<Via>,
    /// Solo la Store: versión del paquete de Preview (`version` es la de Minecraft).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_version: Option<String>,
}

/// Una fila de `engines status`: lo mismo que `bedrock engines`, más la edición.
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
    /// El mismo aviso con su tipo estable (para que la UI lo traduzca).
    pub version_warning_notice: Option<Notice>,
    /// Solo Horizon: los tags instalados, del más nuevo al más viejo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub builds: Option<Vec<String>>,
}

/// Lo que devuelve `install_engine`: lo mismo que `bedrock install` o `horizon install`.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum EngineInstall {
    Bedrock(bedrock::Detected),
    Horizon(Box<BuildInstall>),
}

impl Core {
    /// Motores de Bedrock y Horizon, con su estado. `edition` filtra; Java no tiene motores.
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
            });
        }
        Ok(out)
    }

    /// Instala un motor que Shard descarga y comprueba: BedrockOnLinux, Blockintosh o Horizon
    /// (con `build`: `latest` o un tag). Los demás dan `invalid_input` con cómo instalarlos.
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
        // La Store y mcpelauncher no se instalan desde Shard: el error dice cómo.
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
