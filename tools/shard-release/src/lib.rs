//! Signs the packages of a release and writes its `latest.json` (decision D8
//! in `docs/decisiones.md`). The format is that of `lcore::update::Manifest`; the
//! test in `tests/manifest.rs` reads it with that parser and verifies the signatures
//! with the same code the app uses.

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use minisign::{PublicKey, PublicKeyBox, SecretKey, SecretKeyBox};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub type Result<T> = std::result::Result<T, String>;

/// Package key in the manifest according to the file ending
/// (`Shard-<version><suffix>`). These are the ones
/// `lcore::update::Package::artifact_key` asks for on each system.
const KINDS: &[(&str, &str)] = &[
    ("-linux-x86_64.AppImage", "linux-x86_64-appimage"),
    ("-linux-x86_64.tar.gz", "linux-x86_64-tar"),
    ("-linux-x86_64.deb", "linux-x86_64-deb"),
    ("-linux-x86_64.rpm", "linux-x86_64-rpm"),
    ("-windows-x86_64-setup.exe", "windows-x86_64-nsis"),
    ("-windows-x86_64.zip", "windows-x86_64-zip"),
    ("-macos-universal.dmg", "macos-universal-dmg"),
];

#[derive(Debug, Serialize)]
pub struct Manifest {
    pub schema: u32,
    pub version: String,
    pub pub_date: String,
    pub notes: Option<String>,
    pub notes_url: Option<String>,
    pub files: BTreeMap<String, Artifact>,
}

#[derive(Debug, Serialize)]
pub struct Artifact {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
}

pub struct Release<'a> {
    /// Folder with the packages; the `.minisig` files and `latest.json` are left there.
    pub dir: &'a Path,
    pub version: &'a str,
    /// URL of the downloads folder (`.../releases/download/v<version>`).
    pub base_url: &'a str,
    pub pub_date: &'a str,
    pub notes: Option<String>,
    pub notes_url: Option<String>,
}

pub fn read_secret_key(text: &str) -> Result<SecretKey> {
    SecretKeyBox::from_string(text.trim())
        .and_then(SecretKeyBox::into_unencrypted_secret_key)
        .map_err(|e| format!("invalid private key: {e}"))
}

/// Public key in the `minisign.pub` format (two lines).
pub fn read_public_key(text: &str) -> Result<PublicKey> {
    PublicKeyBox::from_string(text)
        .and_then(PublicKeyBox::into_public_key)
        .map_err(|e| format!("invalid public key: {e}"))
}

/// New pair without a password: (`minisign.key`, `minisign.pub`).
pub fn generate_keypair() -> Result<(String, String)> {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().map_err(|e| e.to_string())?;
    let sk = kp
        .sk
        .to_box(Some("Shard: clave de releases"))
        .map_err(|e| e.to_string())?;
    let pk = kp.pk.to_box().map_err(|e| e.to_string())?;
    Ok((sk.into_string(), pk.into_string()))
}

/// Signs each package (`<file>.minisig`, trusted comment
/// `shard <version> <package>`), checks the signature with `public_key` and
/// writes `latest.json`. Fails if there is a `Shard-*` it does not know or if the
/// AppImage is missing, the only one the app installs by itself.
pub fn build(release: &Release, sk: &SecretKey, public_key: &PublicKey) -> Result<Manifest> {
    let mut files = BTreeMap::new();
    for (name, path) in packages(release.dir)? {
        let rest = name
            .strip_prefix(&format!("Shard-{}", release.version))
            .ok_or_else(|| format!("{name} is not of version {}", release.version))?;
        let key = KINDS
            .iter()
            .find(|(suffix, _)| rest == *suffix)
            .map(|(_, key)| *key)
            .ok_or_else(|| format!("unknown package: {name}"))?;
        let data = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let comment = format!("shard {} {key}", release.version);
        let signature = minisign::sign(
            Some(public_key),
            sk,
            Cursor::new(&data),
            Some(&comment),
            None,
        )
        .map_err(|e| {
            format!("could not sign {name} (is the private key the one for minisign.pub?): {e}")
        })?
        .into_string();
        let sig_path = PathBuf::from(format!("{}.minisig", path.display()));
        fs::write(&sig_path, &signature).map_err(|e| format!("{}: {e}", sig_path.display()))?;
        files.insert(
            key.to_owned(),
            Artifact {
                url: format!("{}/{name}", release.base_url.trim_end_matches('/')),
                size: data.len() as u64,
                sha256: hex::encode(Sha256::digest(&data)),
                signature,
            },
        );
    }
    if !files.contains_key("linux-x86_64-appimage") {
        return Err("the Linux AppImage is missing".into());
    }
    let manifest = Manifest {
        schema: 1,
        version: release.version.to_owned(),
        pub_date: release.pub_date.to_owned(),
        notes: release.notes.clone(),
        notes_url: release.notes_url.clone(),
        files,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())? + "\n";
    let out = release.dir.join("latest.json");
    fs::write(&out, json).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(manifest)
}

/// `Shard-*` files in the folder (without `.minisig`), by name.
fn packages(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out = vec![];
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("Shard-") && !name.ends_with(".minisig") && entry.path().is_file() {
            out.push((name, entry.path()));
        }
    }
    out.sort();
    Ok(out)
}
