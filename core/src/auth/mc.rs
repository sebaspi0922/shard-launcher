//! Minecraft Services: token, game ownership, profile, skins and capes.

use std::path::Path;

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::AsyncReadExt;

use super::{Endpoints, join};
use crate::net::{Http, check_status, leer_cuerpo};
use crate::secrets::Secret;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// UUID simple (32 hex).
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub skins: Vec<Skin>,
    #[serde(default)]
    pub capes: Vec<Cape>,
}

impl Profile {
    pub fn active_skin(&self) -> Option<&Skin> {
        self.skins.iter().find(|s| s.state == "ACTIVE")
    }

    pub fn active_cape(&self) -> Option<&Cape> {
        self.capes.iter().find(|c| c.state == "ACTIVE")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skin {
    pub id: String,
    pub state: String,
    pub url: String,
    /// `CLASSIC` o `SLIM`.
    #[serde(default)]
    pub variant: String,
    #[serde(default)]
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cape {
    pub id: String,
    pub state: String,
    pub url: String,
    #[serde(default)]
    pub alias: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinVariant {
    Classic,
    Slim,
}

impl SkinVariant {
    fn as_str(self) -> &'static str {
        match self {
            SkinVariant::Classic => "classic",
            SkinVariant::Slim => "slim",
        }
    }
}

/// The JSON of a successful response, read with the cap of `leer_cuerpo`: a broken server
/// that never stops sending does not fill the RAM.
async fn json<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    let resp = check_status(resp)?;
    let url = resp.url().to_string();
    let cuerpo = leer_cuerpo(resp).await?;
    serde_json::from_slice(&cuerpo).map_err(|e| Error::json(&url, e))
}

/// Player profile; `None` if the account does not have a profile yet.
pub async fn profile(http: &Http, ep: &Endpoints, token: &Secret) -> Result<Option<Profile>> {
    let url = join(&ep.minecraft, "minecraft/profile");
    let resp = http
        .send(|c| c.get(&url).bearer_auth(token.expose()))
        .await?;
    if resp.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    Ok(Some(json(resp).await?))
}

pub async fn set_skin_url(
    http: &Http,
    ep: &Endpoints,
    token: &Secret,
    url: &str,
    variant: SkinVariant,
) -> Result<Profile> {
    let endpoint = join(&ep.minecraft, "minecraft/profile/skins");
    let body = json!({ "variant": variant.as_str(), "url": url });
    let resp = http
        .send(|c| c.post(&endpoint).bearer_auth(token.expose()).json(&body))
        .await?;
    json(resp).await
}

/// Read cap for a skin: a 64x64 one weighs a few KiB; the margin covers uncompressed PNG.
const MAX_SKIN_BYTES: u64 = 1024 * 1024;

/// PNG signature and size cap; the dimensions are decided by Mojang.
fn validar_skin(bytes: &[u8]) -> std::result::Result<(), &'static str> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("not a PNG");
    }
    if bytes.len() > MAX_SKIN_BYTES as usize {
        return Err("too large to be a skin");
    }
    Ok(())
}

pub async fn upload_skin(
    http: &Http,
    ep: &Endpoints,
    token: &Secret,
    file: &Path,
    variant: SkinVariant,
) -> Result<Profile> {
    // Before reading: a huge file (or a device with the PNG signature) must not be loaded
    // whole into memory or cloned on each retry.
    let meta = tokio::fs::metadata(file)
        .await
        .map_err(|e| Error::io(file, e))?;
    if !meta.is_file() || meta.len() > MAX_SKIN_BYTES {
        return Err(Error::InvalidInput(format!(
            "{} cannot be a skin (max {} KiB)",
            file.display(),
            MAX_SKIN_BYTES / 1024
        )));
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(file)
        .await
        .map_err(|e| Error::io(file, e))?
        .take(MAX_SKIN_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| Error::io(file, e))?;
    validar_skin(&bytes).map_err(|m| Error::InvalidInput(format!("{}: {m}", file.display())))?;
    let endpoint = join(&ep.minecraft, "minecraft/profile/skins");
    let resp = http
        .send(|c| {
            let part = reqwest::multipart::Part::bytes(bytes.clone())
                .file_name("skin.png")
                .mime_str("image/png")
                .expect("fixed MIME type");
            let form = reqwest::multipart::Form::new()
                .text("variant", variant.as_str())
                .part("file", part);
            c.post(&endpoint)
                .bearer_auth(token.expose())
                .multipart(form)
        })
        .await?;
    json(resp).await
}

pub async fn reset_skin(http: &Http, ep: &Endpoints, token: &Secret) -> Result<Profile> {
    let url = join(&ep.minecraft, "minecraft/profile/skins/active");
    let resp = http
        .send(|c| c.delete(&url).bearer_auth(token.expose()))
        .await?;
    json(resp).await
}

pub async fn show_cape(
    http: &Http,
    ep: &Endpoints,
    token: &Secret,
    cape_id: &str,
) -> Result<Profile> {
    let url = join(&ep.minecraft, "minecraft/profile/capes/active");
    let body = json!({ "capeId": cape_id });
    let resp = http
        .send(|c| c.put(&url).bearer_auth(token.expose()).json(&body))
        .await?;
    json(resp).await
}

pub async fn hide_cape(http: &Http, ep: &Endpoints, token: &Secret) -> Result<Profile> {
    let url = join(&ep.minecraft, "minecraft/profile/capes/active");
    let resp = http
        .send(|c| c.delete(&url).bearer_auth(token.expose()))
        .await?;
    json(resp).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proptest_util::config;
    use proptest::prelude::*;

    fn subir(file: &Path) -> Result<Profile> {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let ep = Endpoints::all("http://127.0.0.1:1");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(upload_skin(
            &http,
            &ep,
            &Secret::new("t"),
            file,
            SkinVariant::Classic,
        ))
    }

    proptest! {
        #![proptest_config(config(256))]

        /// With a PNG signature and up to the cap it passes, whatever the rest; with more, it does
        /// not.
        #[test]
        fn solo_firma_y_tope(resto in proptest::collection::vec(any::<u8>(), 0..2048), de_mas: bool) {
            let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
            v.extend(resto);
            if de_mas {
                v.resize(MAX_SKIN_BYTES as usize + 1, 0);
            }
            prop_assert_eq!(validar_skin(&v).is_ok(), !de_mas);
        }
    }

    #[test]
    fn archivo_enorme_se_rechaza_sin_leerlo() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("enorme.png");
        std::fs::write(&f, b"\x89PNG\r\n\x1a\n").unwrap();
        // 2 GiB sparse: if it were read whole, the test would take long or fail.
        if std::fs::OpenOptions::new()
            .write(true)
            .open(&f)
            .and_then(|h| h.set_len(2 << 30))
            .is_err()
        {
            return;
        }
        assert!(matches!(subir(&f), Err(Error::InvalidInput(_))));
    }

    #[cfg(unix)]
    #[test]
    fn dispositivo_se_rechaza() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("zero.png");
        if std::os::unix::fs::symlink("/dev/zero", &f).is_err() {
            return;
        }
        assert!(matches!(subir(&f), Err(Error::InvalidInput(_))));
    }

    #[test]
    fn skin_de_otro_tamano_no_se_rechaza_en_cliente() {
        // 128x128 (HD) or an odd header: the server decides, not the client.
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        v.extend(128u32.to_be_bytes());
        v.extend(128u32.to_be_bytes());
        assert!(validar_skin(&v).is_ok());
        assert!(validar_skin(b"\x89PNG\r\n\x1a\n").is_ok());
    }

    /// A 64x64 skin and an old 64x32 one arrive whole at Mojang, with the token and the
    /// variant, and the profile that comes back is returned.
    #[tokio::test]
    async fn a_whole_skin_reaches_the_server() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/minecraft/profile/skins"))
            .and(header("authorization", "Bearer t"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "0123456789abcdef0123456789abcdef", "name": "Steve", "skins": [
                    {"id": "s", "state": "ACTIVE", "url": "http://skins.invalid/s", "variant": "SLIM"}
                ],
            })))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let ep = Endpoints::all(&server.uri());
        let file = dir.path().join("skin.png");
        for (height, variant, name) in [
            (64u32, SkinVariant::Slim, "slim"),
            (32, SkinVariant::Classic, "classic"),
        ] {
            let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            png.extend(64u32.to_be_bytes());
            png.extend(height.to_be_bytes());
            // As many bytes as its pixels, with every value in them.
            png.extend((0..64 * height * 4).map(|i| i as u8));
            std::fs::write(&file, &png).unwrap();
            let token = Secret::new("t");
            let profile = upload_skin(&http, &ep, &token, &file, variant)
                .await
                .unwrap();
            assert_eq!(profile.active_skin().unwrap().id, "s");

            let sent = server.received_requests().await.unwrap().pop().unwrap();
            let has = |bytes: &[u8]| sent.body.windows(bytes.len()).any(|w| w == bytes);
            assert!(has(&png), "64x{height}: the file did not arrive whole");
            assert!(has(b"Content-Type: image/png"), "64x{height}");
            let field = format!("name=\"variant\"\r\n\r\n{name}\r\n");
            assert!(has(field.as_bytes()), "64x{height}: not {name}");
        }
    }

    /// A profile larger than `TOPE_CUERPO` is not read whole into memory: it is cut, even if
    /// it is valid JSON.
    #[tokio::test]
    async fn un_perfil_enorme_no_se_lee_entero() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let relleno = "a".repeat(crate::net::TOPE_CUERPO as usize + 1);
        let id = "0123456789abcdef0123456789abcdef";
        Mock::given(method("GET"))
            .and(path("/minecraft/profile"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"id": id, "name": "Steve", "skins": [], "capes": [], "relleno": relleno}),
            ))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let ep = Endpoints::all(&server.uri());
        let err = profile(&http, &ep, &Secret::new("t")).await.unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
    }
}
