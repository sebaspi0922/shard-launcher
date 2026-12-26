//! Horizon releases: which build to download and how to verify it.
//!
//! Each release has the platform archive, `SHA256SUMS` and its signature
//! (Ed25519 over `horizon release <version>\n` + `SHA256SUMS`, one base64 signature per
//! line). A normal release signs its tag in `SHA256SUMS.sig`. A nightly (tag `nightly`,
//! which moves) is installed as the version in its title (`Nightly 2026-12-13 · 7ec3f5b`
//! → `nightly-2026-12-13-7ec3f5b`) and only with `SHA256SUMS.v2.sig`, signed for that
//! exact version: its `SHA256SUMS.sig` signs the `nightly` channel and any old nightly
//! has it (Horizon's docs/security.md, "Nightly signatures"). The public keys are those
//! in Horizon's `crates/horizon-release-sign/release-keys.txt`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// List of Horizon releases (GitHub API). It is changed with the setting
/// `horizon_releases_url` if the origin moves.
pub const DEFAULT_RELEASES_URL: &str = "https://api.github.com/repos/horizon-rust/horizon/releases";

/// Keys with which Horizon signs its releases (base64, 32 bytes).
pub const RELEASE_KEYS: &[&str] = &["MU4oiIQcCxkZvbwSjjXs7SySCuM6ywRQ3nGaJYZG0gw="];

pub const SUMS: &str = "SHA256SUMS";
pub const SUMS_SIG: &str = "SHA256SUMS.sig";
pub const SUMS_SIG_V2: &str = "SHA256SUMS.v2.sig";

const NIGHTLY: &str = "nightly";

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    /// Title; the one of a nightly states its version.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }

    /// Whether it can be installed on this platform: with which version and which signature.
    fn installable(&self, archive: &str) -> Option<Pick<'_>> {
        if self.draft || self.asset(archive).is_none() || self.asset(SUMS).is_none() {
            return None;
        }
        let is_nightly = self.tag_name == NIGHTLY || self.tag_name.starts_with("nightly-");
        let (version, signature) = if is_nightly {
            (nightly_version(self.name.as_deref()?)?, SUMS_SIG_V2)
        } else {
            (self.tag_name.clone(), SUMS_SIG)
        };
        self.asset(signature)?;
        Some(Pick {
            release: self,
            version,
            signature,
        })
    }
}

/// The chosen release, the version it is installed with (the one it signs) and the file
/// of its signature.
#[derive(Debug)]
pub struct Pick<'a> {
    pub release: &'a Release,
    pub version: String,
    pub signature: &'static str,
}

/// `Nightly <fecha> · <commit>` → `nightly-<fecha>-<commit>`; any other title, nothing.
fn nightly_version(title: &str) -> Option<String> {
    let (date, commit) = title.strip_prefix("Nightly ")?.split_once(" · ")?;
    let date_ok = date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    let commit_ok = (7..=40).contains(&commit.len())
        && commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    (date_ok && commit_ok).then(|| format!("{NIGHTLY}-{date}-{commit}"))
}

/// Name of the build archive for the current platform.
pub fn platform_archive() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("horizon-linux-x86_64.tar.gz")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("horizon-windows-x64.zip")
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Some("horizon-windows-arm64.zip")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("horizon-macos-arm64.zip")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("horizon-macos-x64.zip")
    } else {
        None
    }
}

/// The version of an archive that an install leaves in `downloads/` (`<version>-<archive>`).
pub(crate) fn version_of_download(name: &str) -> Option<&str> {
    [
        "-horizon-linux-x86_64.tar.gz",
        "-horizon-windows-x64.zip",
        "-horizon-windows-arm64.zip",
        "-horizon-macos-arm64.zip",
        "-horizon-macos-x64.zip",
    ]
    .iter()
    .find_map(|archive| name.strip_suffix(archive))
    .filter(|version| !version.is_empty())
}

/// Chooses the release: `latest` is the installable one published most recently; any
/// other value is a version (`nightly-2026-12-13-7ec3f5b`) or an exact tag.
pub fn pick<'a>(releases: &'a [Release], wanted: &str, archive: &str) -> Option<Pick<'a>> {
    let mut found = releases.iter().filter_map(|r| r.installable(archive));
    if wanted == "latest" {
        found.max_by(|a, b| a.release.published_at.cmp(&b.release.published_at))
    } else {
        found.find(|p| p.version == wanted || p.release.tag_name == wanted)
    }
}

/// Day (`YYYY-MM-DD`) of the build `tag`: the one a nightly has in its name, or the one it was
/// published on. `None` if it is neither (an imported build).
pub fn day(releases: &[Release], tag: &str) -> Option<String> {
    let day = match tag.strip_prefix("nightly-") {
        Some(rest) => rest,
        None => releases
            .iter()
            .find(|r| r.tag_name == tag)?
            .published_at
            .as_deref()?,
    };
    day.get(..10).map(str::to_owned)
}

/// Pares `(archivo, sha256)` de un `SHA256SUMS` (`<hex>  <nombre>` o `<hex> *<nombre>`).
pub fn parse_sums(text: &str) -> Result<Vec<(String, String)>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let bad = || Error::InvalidInput(format!("{SUMS}: invalid line: {line:?}"));
            let (hex, name) = line.split_once(' ').ok_or_else(bad)?;
            let name = name.strip_prefix([' ', '*']).unwrap_or(name);
            if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) || name.is_empty() {
                return Err(bad());
            }
            Ok((name.to_owned(), hex.to_ascii_lowercase()))
        })
        .collect()
}

/// Checks that one of `keys` signed `sums` for exactly `tag` and returns the list.
pub fn verify_sums(
    tag: &str,
    sums: &[u8],
    signatures: &str,
    keys: &[&str],
) -> Result<Vec<(String, String)>> {
    let keys: Vec<Vec<u8>> = keys
        .iter()
        .filter_map(|k| STANDARD.decode(k.trim()).ok())
        .filter(|k| k.len() == 32)
        .collect();
    let mut message = format!("horizon release {tag}\n").into_bytes();
    message.extend_from_slice(sums);
    let signed = signatures
        .lines()
        .filter_map(|l| STANDARD.decode(l.trim()).ok())
        .any(|sig| {
            keys.iter().any(|k| {
                ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, k)
                    .verify(&message, &sig)
                    .is_ok()
            })
        });
    if !signed {
        return Err(Error::SignatureInvalid {
            what: format!("{SUMS} of Horizon {tag}"),
        });
    }
    let text = std::str::from_utf8(sums)
        .map_err(|_| Error::InvalidInput(format!("{SUMS} is not text")))?;
    parse_sums(text)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    /// Deterministic test key pair and its public key in base64.
    pub(crate) fn test_key() -> (Ed25519KeyPair, String) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap();
        let public = STANDARD.encode(pair.public_key().as_ref());
        (pair, public)
    }

    pub(crate) fn sign(pair: &Ed25519KeyPair, tag: &str, sums: &[u8]) -> String {
        let mut message = format!("horizon release {tag}\n").into_bytes();
        message.extend_from_slice(sums);
        STANDARD.encode(pair.sign(&message).as_ref())
    }

    const SUMS_TEXT: &str = "0000000000000000000000000000000000000000000000000000000000000000  horizon-linux-x86_64.tar.gz\n";

    #[test]
    fn firma_valida_devuelve_la_lista() {
        let (pair, public) = test_key();
        let sig = sign(&pair, "v0.3.0", SUMS_TEXT.as_bytes());
        let list = verify_sums("v0.3.0", SUMS_TEXT.as_bytes(), &sig, &[&public]).unwrap();
        assert_eq!(list[0].0, "horizon-linux-x86_64.tar.gz");
    }

    #[test]
    fn firma_de_otro_tag_o_de_otra_clave_se_rechaza() {
        let (pair, public) = test_key();
        let sig = sign(&pair, "v0.2.0", SUMS_TEXT.as_bytes());
        let err = verify_sums("v0.3.0", SUMS_TEXT.as_bytes(), &sig, &[&public]).unwrap_err();
        assert_eq!(err.kind(), "signature_invalid");
        // Horizon's real key did not sign this.
        let sig = sign(&pair, "v0.3.0", SUMS_TEXT.as_bytes());
        let err = verify_sums("v0.3.0", SUMS_TEXT.as_bytes(), &sig, RELEASE_KEYS).unwrap_err();
        assert_eq!(err.kind(), "signature_invalid");
        // List changed after signing.
        let tampered = SUMS_TEXT.replace("0000", "1111");
        let err = verify_sums("v0.3.0", tampered.as_bytes(), &sig, &[&public]).unwrap_err();
        assert_eq!(err.kind(), "signature_invalid");
    }

    #[test]
    fn la_firma_del_canal_no_vale_por_la_de_la_version() {
        // `SHA256SUMS.sig` firma `nightly`: cualquier nightly vieja la tiene.
        let (pair, public) = test_key();
        let sig = sign(&pair, "nightly", SUMS_TEXT.as_bytes());
        let err = verify_sums(
            "nightly-2026-12-04-abc1234",
            SUMS_TEXT.as_bytes(),
            &sig,
            &[&public],
        )
        .unwrap_err();
        assert_eq!(err.kind(), "signature_invalid");
    }

    #[test]
    fn lineas_de_sums() {
        let ok = parse_sums(
            "ABCDEF0000000000000000000000000000000000000000000000000000000000 *a.zip\n\n",
        )
        .unwrap();
        assert_eq!(
            ok,
            vec![(
                "a.zip".into(),
                "abcdef0000000000000000000000000000000000000000000000000000000000".into()
            )]
        );
        assert!(parse_sums("corto  a.zip").is_err());
    }

    fn release(tag: &str, title: &str, published: &str, assets: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            name: Some(title.into()),
            draft: false,
            published_at: Some(published.into()),
            assets: assets
                .iter()
                .map(|n| Asset {
                    name: (*n).into(),
                    browser_download_url: format!("https://x/{tag}/{n}"),
                    size: 1,
                })
                .collect(),
        }
    }

    const ARCHIVE: &str = "horizon-linux-x86_64.tar.gz";

    #[test]
    fn latest_es_la_mas_nueva_instalable_con_la_version_de_su_titulo() {
        let a = ARCHIVE;
        let nightly = [a, SUMS, SUMS_SIG, SUMS_SIG_V2];
        let releases = vec![
            release(
                "nightly",
                "Nightly 2026-12-13 · 7ec3f5b",
                "2026-12-14T00:00:00Z",
                &nightly,
            ),
            release(
                "nightly-2026-12-04-aaa",
                "Nightly 2026-12-04 · aaa1111",
                "2026-12-04T00:00:00Z",
                &nightly,
            ),
            // Nightly from before v2: it is no longer installed.
            release(
                "nightly-2026-12-03-bbb",
                "Nightly 2026-12-03 · bbb2222",
                "2026-12-03T00:00:00Z",
                &[a, SUMS, SUMS_SIG],
            ),
            release(
                "pr-evidence-x",
                "",
                "2026-12-16T00:00:00Z",
                &["captura.png"],
            ),
            release("v0.3.0", "v0.3.0", "2026-12-01T00:00:00Z", &[a, SUMS]),
            release(
                "v0.2.0",
                "v0.2.0",
                "2026-11-01T00:00:00Z",
                &[a, SUMS, SUMS_SIG],
            ),
        ];
        let latest = pick(&releases, "latest", a).unwrap();
        assert_eq!(latest.release.tag_name, "nightly");
        assert_eq!(latest.version, "nightly-2026-12-13-7ec3f5b");
        assert_eq!(latest.signature, SUMS_SIG_V2);
        // By version or by tag.
        let older = pick(&releases, "nightly-2026-12-04-aaa1111", a).unwrap();
        assert_eq!(older.release.tag_name, "nightly-2026-12-04-aaa");
        assert_eq!(
            pick(&releases, "nightly", a).unwrap().version,
            latest.version
        );
        assert!(pick(&releases, "nightly-2026-12-03-bbb2222", a).is_none());
        // Normal releases are signed for their tag with `SHA256SUMS.sig`.
        let v = pick(&releases, "v0.2.0", a).unwrap();
        assert_eq!((v.version.as_str(), v.signature), ("v0.2.0", SUMS_SIG));
        // Without a signature it cannot be installed.
        assert!(pick(&releases, "v0.3.0", a).is_none());
        assert!(pick(&releases, "latest", "horizon-macos-arm64.zip").is_none());
    }

    #[test]
    fn nightly_con_titulo_que_no_dice_fecha_y_commit_no_se_instala() {
        let assets = [ARCHIVE, SUMS, SUMS_SIG_V2];
        for title in [
            "Nightly",
            "Nightly 2026-12-13",
            "Nightly 13-12-2026 · 7ec3f5b",
            "Nightly 2026-12-13 · xyz",
            "Snapshot 2026-12-13 · 7ec3f5b",
        ] {
            let releases = vec![release("nightly", title, "2026-12-14T00:00:00Z", &assets)];
            assert!(pick(&releases, "latest", ARCHIVE).is_none(), "{title}");
        }
    }

    fn fixture(name: &str) -> Vec<u8> {
        let path = format!(
            "{}/tests/fixtures/horizon/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    /// Real response of the `horizon-rust/horizon` releases API (14-Dec-2026, one of each
    /// kind): `launcher@…`, `sdk-…` and `mod-index-…` are not builds.
    #[test]
    fn releases_reales_de_horizon_eligen_la_nightly() {
        let releases: Vec<Release> =
            serde_json::from_slice(&fixture("releases-2026-12-14.json")).unwrap();
        assert_eq!(releases.len(), 4);
        for archive in [
            "horizon-linux-x86_64.tar.gz",
            "horizon-windows-x64.zip",
            "horizon-macos-arm64.zip",
        ] {
            let p = pick(&releases, "latest", archive).unwrap();
            assert_eq!(p.release.tag_name, "nightly");
            assert_eq!(p.version, "nightly-2026-12-13-7ec3f5b");
        }
        for other in [
            "launcher@0.2.110",
            "sdk-7ec3f5b46c2cd06bff377e8080bffef3e7edff19",
            "mod-index-nightly-2026-11-22-2b77287",
        ] {
            assert!(pick(&releases, other, ARCHIVE).is_none(), "{other}");
        }
    }

    /// Real signatures of that nightly, with the Horizon key that Shard ships.
    #[test]
    fn firma_v2_real_de_horizon_se_comprueba() {
        let sums = fixture("nightly-SHA256SUMS");
        let v2 = String::from_utf8(fixture("nightly-SHA256SUMS.v2.sig")).unwrap();
        let v1 = String::from_utf8(fixture("nightly-SHA256SUMS.sig")).unwrap();
        let list = verify_sums("nightly-2026-12-13-7ec3f5b", &sums, &v2, RELEASE_KEYS).unwrap();
        assert!(list.iter().any(|(n, h)| n == ARCHIVE
            && h == "d7b952a591caa323d8f02cd7b25d876fc475abf8c60ee658e7c3b4b14d3a3774"));
        // The v2 is not valid for another version and the channel one is not valid for this one.
        for (tag, sig) in [
            ("nightly-2026-12-12-7ec3f5b", &v2),
            ("nightly", &v2),
            ("nightly-2026-12-13-7ec3f5b", &v1),
        ] {
            let err = verify_sums(tag, &sums, sig, RELEASE_KEYS).unwrap_err();
            assert_eq!(err.kind(), "signature_invalid", "{tag}");
        }
    }
}
