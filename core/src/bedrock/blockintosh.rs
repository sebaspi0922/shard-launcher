//! Blockintosh (blockintosh.multision.dev): el port de la versión de Windows para macOS.
//! No tiene CLI ni URL scheme públicos: Shard lo abre por su bundle id y Blockintosh elige
//! la versión. Su `launcher_service.py` es interno y no se usa.
//!
//! Instalar: el feed de Sparkle (`updates/appcast.xml`, o `appcast-intel.xml` en Intel) da
//! el `.zip` y su firma Ed25519 (`sparkle:edSignature`), que se comprueba con la clave de
//! `sparkle-public-key.txt` antes de abrir el zip. Después Sparkle lo actualiza solo.

use std::path::{Path, PathBuf};

use base64::Engine as _;

use super::host::Host;
use super::{Detected, Handoff, Launch, Via};
use crate::{Error, Result};

pub const BUNDLE_ID: &str = "dev.bedrockonmacos.launcher";
pub const APP: &str = "Blockintosh.app";
pub const APPCAST_ARM: &str =
    "https://raw.githubusercontent.com/multision/blockintosh-releases/main/updates/appcast.xml";
pub const APPCAST_INTEL: &str = "https://raw.githubusercontent.com/multision/blockintosh-releases/main/updates/appcast-intel.xml";
/// `sparkle-public-key.txt` de multision/blockintosh-releases (Ed25519, base64).
pub const PUBLIC_KEY: &str = "u7iSU5xaSIZspc/lycR6MXyJ//dnxnTumgpWpdFwWfg=";

/// Busca la app: en `/Applications`, en `~/Applications` y por bundle id con Spotlight.
pub async fn detect(host: &Host) -> Option<Detected> {
    let mut candidates: Vec<PathBuf> = host.applications.iter().map(|d| d.join(APP)).collect();
    if let Some(mdfind) = host.which("mdfind") {
        let query = format!("kMDItemCFBundleIdentifier == '{BUNDLE_ID}'");
        if let Some(out) = host.output(&mdfind, &[query.as_str()]).await {
            candidates.extend(out.lines().map(|l| PathBuf::from(l.trim())));
        }
    }
    let path = candidates
        .into_iter()
        .find(|p| p.join("Contents/Info.plist").is_file())?;
    let version = version_of(host, &path).await;
    Some(Detected {
        path,
        version,
        via: Via::App,
        preview_version: None,
    })
}

/// `CFBundleShortVersionString` del `Info.plist` (con `plutil`, que lee también los binarios).
pub(super) async fn version_of(host: &Host, app: &Path) -> Option<String> {
    let plist = app.join("Contents/Info.plist");
    let plutil = host.which("plutil")?;
    let plist = plist.to_string_lossy();
    let out = host
        .output(
            &plutil,
            &[
                "-extract",
                "CFBundleShortVersionString",
                "raw",
                "-o",
                "-",
                plist.as_ref(),
            ],
        )
        .await?;
    let v = out.trim();
    (!v.is_empty()).then(|| v.to_owned())
}

/// `open -b dev.bedrockonmacos.launcher`: Blockintosh elige la versión y la cuenta.
pub fn launch() -> Launch {
    Launch::Handoff(Handoff::Bundle(BUNDLE_ID.into()))
}

/// Una entrada del appcast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// `sparkle:shortVersionString` (`0.7.1`).
    pub version: String,
    /// `sparkle:version` (número de build).
    pub build: u64,
    pub url: String,
    pub length: u64,
    /// Firma Ed25519 del zip, en base64.
    pub signature: String,
}

/// Lo que hay entre `<tag>` y `</tag>` (sin espacios alrededor).
fn inner<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    Some(xml[start..end].trim())
}

/// Valor del atributo `name="…"` dentro de una etiqueta.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let end = start + tag[start..].find('"')?;
    Some(&tag[start..end])
}

/// La entrada más nueva del appcast con su zip completo (no los deltas).
pub fn newest(appcast: &str) -> Option<Item> {
    appcast
        .split("<item>")
        .skip(1)
        .filter_map(|item| {
            let item = item.split("</item>").next()?;
            // El primer `<enclosure` del item, antes de `<sparkle:deltas>`, es el zip entero.
            let head = item.split("<sparkle:deltas>").next()?;
            let start = head.find("<enclosure")?;
            let tag = &head[start..start + head[start..].find('>')?];
            Some(Item {
                version: inner(item, "sparkle:shortVersionString")?.to_owned(),
                build: inner(item, "sparkle:version")?.parse().ok()?,
                url: attr(tag, "url")?.to_owned(),
                length: attr(tag, "length")?.parse().ok()?,
                signature: attr(tag, "sparkle:edSignature")?.to_owned(),
            })
        })
        .max_by_key(|i| i.build)
}

/// Comprueba la firma Ed25519 de Sparkle sobre el archivo entero.
pub fn verify(data: &[u8], signature_b64: &str, public_key_b64: &str) -> Result<()> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let bad = |why: &str| Error::SignatureInvalid {
        what: format!("Blockintosh ({why})"),
    };
    let sig = b64
        .decode(signature_b64.trim())
        .map_err(|_| bad("unreadable signature"))?;
    let key = b64
        .decode(public_key_b64.trim())
        .map_err(|_| bad("unreadable key"))?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(data, &sig)
        .map_err(|_| bad("does not match the key in sparkle-public-key.txt"))
}

/// Abre el zip con `ditto` (conserva la firma de Apple de la app) en `/Applications` o, si
/// no se puede escribir ahí, en `~/Applications`.
pub async fn unpack(host: &Host, zip: &Path) -> Result<()> {
    if !cfg!(target_os = "macos") {
        return Err(Error::InvalidInput(
            "Blockintosh can only be installed on macOS".into(),
        ));
    }
    let mut last = None;
    for dir in &host.applications {
        if dir.join(APP).exists() {
            return Err(Error::InvalidInput(format!(
                "{APP} already exists in {}: Sparkle updates it",
                dir.display()
            )));
        }
        let _ = tokio::fs::create_dir_all(dir).await;
        let out = tokio::process::Command::new("ditto")
            .arg("-x")
            .arg("-k")
            .arg(zip)
            .arg(dir)
            .output()
            .await
            .map_err(|e| Error::io("ditto", e))?;
        if out.status.success() && dir.join(APP).is_dir() {
            return Ok(());
        }
        last = Some(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Err(Error::InvalidInput(format!(
        "could not open the Blockintosh zip: {}",
        last.unwrap_or_default()
    )))
}

/// El appcast que toca a esta Mac.
pub fn appcast_url() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        APPCAST_ARM
    } else {
        APPCAST_INTEL
    }
}
