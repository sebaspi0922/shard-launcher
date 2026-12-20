//! The Minecraft EULA of each own server (docs/jugar-con-amigos.md, "EULA").
//!
//! The person accepts it, never Shard or an agent: the record is only written when they
//! tick the checkbox in the UI or type "yes" in an interactive terminal (`ConsentVia` has
//! no other way), and without it the server does not start (`Error::ConsentRequired`). It
//! is asked per server, just as Mojang asks it in each `eula.txt`, and that `eula.txt` is
//! written right before starting, never in advance.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{HostedServer, ServerKind};
use crate::Result;
use crate::fsutil::{now_secs, write_atomic};
use crate::launcher::Core;

/// The EULA that is shown next to the checkbox.
pub const MINECRAFT_EULA_URL: &str = "https://www.minecraft.net/en-us/eula";
/// The privacy policy that the Bedrock server asks to accept along with the EULA
/// (minecraft.net puts it next to the download).
pub const MICROSOFT_PRIVACY_URL: &str = "https://go.microsoft.com/fwlink/?LinkId=521839";

/// Where the person said yes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentVia {
    /// Ticked the checkbox of the «Crear servidor» dialog.
    Ui,
    /// Typed "yes" in `shard host eula`, in an interactive terminal.
    Cli,
}

/// Who (by which way), when and what they accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EulaConsent {
    pub accepted_at: i64,
    /// The EULA that was shown to them.
    pub url: String,
    /// Bedrock only: the privacy policy that is accepted with the EULA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_url: Option<String>,
    pub via: ConsentVia,
}

impl Core {
    /// Records that the person accepted the EULA of this server (and, in Bedrock, Microsoft's
    /// privacy policy). Call it only as an answer to that explicit yes: never by default, nor
    /// from the MCP or a command without a terminal.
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

/// `eula.txt` with `eula=true` in the working folder of a Java server. Only with the
/// consent recorded, which is what the type requires.
pub(super) async fn write_eula_txt(work_dir: &Path, consent: &EulaConsent) -> Result<()> {
    let text = format!(
        "# Accepted by the user in Shard ({:?}) at {} (Unix time): {}\neula=true\n",
        consent.via, consent.accepted_at, consent.url
    );
    write_atomic(&work_dir.join("eula.txt"), text.as_bytes()).await
}
