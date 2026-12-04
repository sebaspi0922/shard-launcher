//! Releases de Horizon: qué build bajar y cómo comprobarla.
//!
//! Cada release trae el archivo de la plataforma, `SHA256SUMS` y `SHA256SUMS.sig`
//! (Ed25519 sobre `horizon release <tag>\n` + `SHA256SUMS`, una firma en base64
//! por línea). Las claves públicas son las de
//! `crates/horizon-release-sign/release-keys.txt` de Horizon.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Lista de releases de Horizon (API de GitHub). Se cambia con el ajuste
/// `horizon_releases_url` si el origen se muda.
pub const DEFAULT_RELEASES_URL: &str = "https://api.github.com/repos/horizon-rust/horizon/releases";

/// Claves con las que Horizon firma sus releases (base64, 32 bytes).
pub const RELEASE_KEYS: &[&str] = &["MU4oiIQcCxkZvbwSjjXs7SySCuM6ywRQ3nGaJYZG0gw="];

pub const SUMS: &str = "SHA256SUMS";
pub const SUMS_SIG: &str = "SHA256SUMS.sig";

/// Tag móvil que apunta a la nightly más reciente; no se fija en una instancia.
const MOVING_TAG: &str = "nightly";

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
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

    /// Tiene lo necesario para instalarla en esta plataforma.
    fn installable(&self, archive: &str) -> bool {
        !self.draft
            && self.asset(archive).is_some()
            && self.asset(SUMS).is_some()
            && self.asset(SUMS_SIG).is_some()
    }
}

/// Nombre del archivo de la build para la plataforma actual.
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

/// Elige la release: `latest` es la más reciente con tag fijo (no el móvil
/// `nightly`); cualquier otro valor es un tag exacto.
pub fn pick<'a>(releases: &'a [Release], wanted: &str, archive: &str) -> Option<&'a Release> {
    if wanted == "latest" {
        releases
            .iter()
            .filter(|r| r.tag_name != MOVING_TAG && r.installable(archive))
            .max_by(|a, b| a.published_at.cmp(&b.published_at))
    } else {
        releases
            .iter()
            .find(|r| r.tag_name == wanted && r.installable(archive))
    }
}

/// Pares `(archivo, sha256)` de un `SHA256SUMS` (`<hex>  <nombre>` o `<hex> *<nombre>`).
pub fn parse_sums(text: &str) -> Result<Vec<(String, String)>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let bad = || Error::InvalidInput(format!("{SUMS}: línea no válida: {line:?}"));
            let (hex, name) = line.split_once(' ').ok_or_else(bad)?;
            let name = name.strip_prefix([' ', '*']).unwrap_or(name);
            if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) || name.is_empty() {
                return Err(bad());
            }
            Ok((name.to_owned(), hex.to_ascii_lowercase()))
        })
        .collect()
}

/// Comprueba que alguna de `keys` firmó `sums` para `tag` y devuelve la lista.
/// Las nightlies con fecha se firman como `nightly`, así que también se acepta.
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
    let mut tags = vec![tag];
    if tag.starts_with("nightly-") {
        tags.push(MOVING_TAG);
    }
    let signed = tags.iter().any(|t| {
        let mut message = format!("horizon release {t}\n").into_bytes();
        message.extend_from_slice(sums);
        signatures
            .lines()
            .filter_map(|l| STANDARD.decode(l.trim()).ok())
            .any(|sig| {
                keys.iter().any(|k| {
                    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, k)
                        .verify(&message, &sig)
                        .is_ok()
                })
            })
    });
    if !signed {
        return Err(Error::SignatureInvalid {
            what: format!("{SUMS} de Horizon {tag}"),
        });
    }
    let text = std::str::from_utf8(sums)
        .map_err(|_| Error::InvalidInput(format!("{SUMS} no es texto")))?;
    parse_sums(text)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    /// Par de claves de prueba determinista y su clave pública en base64.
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
        // La clave real de Horizon no firmó esto.
        let sig = sign(&pair, "v0.3.0", SUMS_TEXT.as_bytes());
        let err = verify_sums("v0.3.0", SUMS_TEXT.as_bytes(), &sig, RELEASE_KEYS).unwrap_err();
        assert_eq!(err.kind(), "signature_invalid");
        // Lista cambiada después de firmar.
        let tampered = SUMS_TEXT.replace("0000", "1111");
        let err = verify_sums("v0.3.0", tampered.as_bytes(), &sig, &[&public]).unwrap_err();
        assert_eq!(err.kind(), "signature_invalid");
    }

    #[test]
    fn la_nightly_con_fecha_se_firma_como_nightly() {
        let (pair, public) = test_key();
        let sig = sign(&pair, "nightly", SUMS_TEXT.as_bytes());
        assert!(
            verify_sums(
                "nightly-2026-12-04-abc",
                SUMS_TEXT.as_bytes(),
                &sig,
                &[&public]
            )
            .is_ok()
        );
        assert!(verify_sums("v0.3.0", SUMS_TEXT.as_bytes(), &sig, &[&public]).is_err());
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

    fn release(tag: &str, published: &str, assets: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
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

    #[test]
    fn latest_es_la_mas_nueva_instalable_y_no_la_movil() {
        let a = "horizon-linux-x86_64.tar.gz";
        let full = [a, SUMS, SUMS_SIG];
        let releases = vec![
            release("nightly", "2026-12-05T00:00:00Z", &full),
            release("nightly-2026-12-04-aaa", "2026-12-04T00:00:00Z", &full),
            release("nightly-2026-12-03-bbb", "2026-12-03T00:00:00Z", &full),
            release("pr-evidence-x", "2026-12-06T00:00:00Z", &["captura.png"]),
            release("v0.3.0", "2026-12-01T00:00:00Z", &[a, SUMS]),
        ];
        assert_eq!(
            pick(&releases, "latest", a).unwrap().tag_name,
            "nightly-2026-12-04-aaa"
        );
        assert_eq!(
            pick(&releases, "nightly-2026-12-03-bbb", a)
                .unwrap()
                .tag_name,
            "nightly-2026-12-03-bbb"
        );
        // Sin firma no se puede instalar.
        assert!(pick(&releases, "v0.3.0", a).is_none());
        assert!(pick(&releases, "latest", "horizon-macos-arm64.zip").is_none());
    }
}
