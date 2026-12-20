//! El EULA de Minecraft de cada servidor propio (docs/jugar-con-amigos.md, «EULA»).
//!
//! Lo acepta la persona, nunca Shard ni un agente: el registro solo se escribe cuando
//! marca la casilla en la UI o escribe «yes» en una terminal interactiva (`ConsentVia`
//! no tiene otra vía), y sin él el servidor no arranca (`Error::ConsentRequired`). Se
//! pide por servidor, igual que Mojang lo pide en cada `eula.txt`, y ese `eula.txt` se
//! escribe justo antes de arrancar, nunca de antemano.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{HostedServer, ServerKind};
use crate::Result;
use crate::fsutil::{now_secs, write_atomic};
use crate::launcher::Core;

/// El EULA que se enseña junto a la casilla.
pub const MINECRAFT_EULA_URL: &str = "https://www.minecraft.net/en-us/eula";
/// La política de privacidad que el servidor de Bedrock pide aceptar junto al EULA
/// (minecraft.net la pone al lado de la descarga).
pub const MICROSOFT_PRIVACY_URL: &str = "https://go.microsoft.com/fwlink/?LinkId=521839";

/// Dónde dijo que sí la persona.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentVia {
    /// Marcó la casilla del diálogo «Crear servidor».
    Ui,
    /// Escribió «yes» en `shard host eula`, en una terminal interactiva.
    Cli,
}

/// Quién (por qué vía), cuándo y qué aceptó.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EulaConsent {
    pub accepted_at: i64,
    /// El EULA que se le enseñó.
    pub url: String,
    /// Solo en Bedrock: la política de privacidad que se acepta con el EULA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_url: Option<String>,
    pub via: ConsentVia,
}

impl Core {
    /// Anota que la persona aceptó el EULA de este servidor (y, en Bedrock, la política
    /// de privacidad de Microsoft). Llamarla solo como respuesta a ese sí explícito:
    /// nunca por defecto, ni desde el MCP o una orden sin terminal.
    pub async fn accept_server_eula(&self, id: &str, via: ConsentVia) -> Result<HostedServer> {
        self.update_hosted_server(id, |s| {
            s.eula = Some(EulaConsent {
                accepted_at: now_secs(),
                url: MINECRAFT_EULA_URL.to_owned(),
                privacy_url: (s.kind == ServerKind::Bedrock)
                    .then(|| MICROSOFT_PRIVACY_URL.to_owned()),
                via,
            });
        })
        .await
    }
}

/// `eula.txt` con `eula=true` en la carpeta de trabajo de un servidor de Java. Solo
/// con el consentimiento anotado, que es lo que pide el tipo.
pub(super) async fn write_eula_txt(work_dir: &Path, consent: &EulaConsent) -> Result<()> {
    let text = format!(
        "# Accepted by the user in Shard ({:?}) at {} (Unix time): {}\neula=true\n",
        consent.via, consent.accepted_at, consent.url
    );
    write_atomic(&work_dir.join("eula.txt"), text.as_bytes()).await
}
