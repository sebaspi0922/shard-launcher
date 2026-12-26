//! Blockintosh (blockintosh.multision.dev): the port of the Windows version for macOS.
//! It has no public CLI or URL scheme: Shard opens it by its bundle id and Blockintosh
//! chooses the version. Its `launcher_service.py` is internal and is not used.
//!
//! Install: the Sparkle feed (`updates/appcast.xml`, or `appcast-intel.xml` on Intel) gives
//! the `.zip` and its Ed25519 signature (`sparkle:edSignature`), which is checked with the
//! key in `sparkle-public-key.txt` before opening the zip. After that Sparkle updates it by
//! itself.

use std::path::{Path, PathBuf};

use base64::Engine as _;

use super::host::Host;
use super::{Detected, Handoff, Launch, Via};
use crate::doctor::version::Version;
use crate::{Error, Result};

pub const BUNDLE_ID: &str = "dev.bedrockonmacos.launcher";
pub const APP: &str = "Blockintosh.app";
pub const APPCAST_ARM: &str =
    "https://raw.githubusercontent.com/multision/blockintosh-releases/main/updates/appcast.xml";
pub const APPCAST_INTEL: &str = "https://raw.githubusercontent.com/multision/blockintosh-releases/main/updates/appcast-intel.xml";
/// `sparkle-public-key.txt` de multision/blockintosh-releases (Ed25519, base64).
pub const PUBLIC_KEY: &str = "u7iSU5xaSIZspc/lycR6MXyJ//dnxnTumgpWpdFwWfg=";

/// Looks for the app: in `/Applications`, in `~/Applications` and by bundle id with
/// Spotlight.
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

/// `CFBundleShortVersionString` from `Info.plist` (with `plutil`, which also reads binary
/// files).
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

/// `open -b dev.bedrockonmacos.launcher`: Blockintosh chooses the version and the account.
pub fn launch() -> Launch {
    Launch::Handoff(Handoff::Bundle(BUNDLE_ID.into()))
}

/// The version of macOS (`14.6.1`), or `None` if it is not known.
pub async fn macos_version(host: &Host) -> Option<Version> {
    let sw_vers = host.which("sw_vers")?;
    Version::parse(&host.output(&sw_vers, &["-productVersion"]).await?)
}

/// What the error says, before the version, when this macOS is too old for every build: the UI
/// tells it apart from other `invalid_input`.
pub const NEEDS_MACOS: &str = "Blockintosh needs macOS ";

/// An appcast entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// `sparkle:shortVersionString` (`0.7.1`).
    pub version: String,
    /// `sparkle:version` (build number).
    pub build: u64,
    /// `sparkle:minimumSystemVersion` (`15.0`): an older macOS cannot open it.
    pub minimum_macos: Option<String>,
    pub url: String,
    pub length: u64,
    /// Ed25519 signature of the zip, in base64.
    pub signature: String,
}

/// What is between `<tag>` and `</tag>` (without surrounding spaces).
fn inner<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    Some(xml[start..end].trim())
}

/// Value of the `name="…"` attribute inside a tag.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let end = start + tag[start..].find('"')?;
    Some(&tag[start..end])
}

impl Item {
    fn opens_on(&self, macos: &Version) -> bool {
        let minimum = self.minimum_macos.as_deref().and_then(Version::parse);
        minimum.is_none_or(|minimum| *macos >= minimum)
    }
}

/// The newest appcast entry with its full zip (not the deltas), of those that `macos` can open
/// if it is known.
pub fn newest(appcast: &str, macos: Option<&Version>) -> Option<Item> {
    appcast
        .split("<item>")
        .skip(1)
        .filter_map(|item| {
            let item = item.split("</item>").next()?;
            // The first `<enclosure` of the item, before `<sparkle:deltas>`, is the whole zip.
            let head = item.split("<sparkle:deltas>").next()?;
            let start = head.find("<enclosure")?;
            let tag = &head[start..start + head[start..].find('>')?];
            Some(Item {
                version: inner(item, "sparkle:shortVersionString")?.to_owned(),
                build: inner(item, "sparkle:version")?.parse().ok()?,
                minimum_macos: inner(item, "sparkle:minimumSystemVersion").map(str::to_owned),
                url: attr(tag, "url")?.to_owned(),
                length: attr(tag, "length")?.parse().ok()?,
                signature: attr(tag, "sparkle:edSignature")?.to_owned(),
            })
        })
        .filter(|i| macos.is_none_or(|v| i.opens_on(v)))
        .max_by_key(|i| i.build)
}

/// Checks Sparkle's Ed25519 signature over the whole file.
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

/// Opens the zip with `ditto` (it keeps the app's Apple signature) in `/Applications` or, if
/// it cannot be written there, in `~/Applications`. It extracts to a hidden folder there, and the
/// app only gets its name once it is whole.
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
        // Always the same name: what an install that was cut left there goes away here.
        let tmp = dir.join(format!(".{APP}.part"));
        let _ = tokio::fs::remove_dir_all(&tmp).await;
        let _ = tokio::fs::create_dir_all(&tmp).await;
        let out = tokio::process::Command::new("ditto")
            .arg("-x")
            .arg("-k")
            .arg(zip)
            .arg(&tmp)
            .output()
            .await;
        let done = match out {
            Ok(out) if out.status.success() => tokio::fs::rename(tmp.join(APP), dir.join(APP))
                .await
                .map_err(|e| e.to_string()),
            Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
            Err(e) => Err(format!("ditto: {e}")),
        };
        let _ = tokio::fs::remove_dir_all(&tmp).await;
        match done {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(Error::InvalidInput(format!(
        "could not open the Blockintosh zip: {}",
        last.unwrap_or_default()
    )))
}

/// The appcast that applies to this Mac.
pub fn appcast_url() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        APPCAST_ARM
    } else {
        APPCAST_INTEL
    }
}
