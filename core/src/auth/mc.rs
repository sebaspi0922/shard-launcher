//! Minecraft Services: token, propiedad del juego, perfil, skins y capas.

use std::path::Path;

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::AsyncReadExt;

use super::{Endpoints, join};
use crate::net::{Http, check_status};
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

/// Perfil del jugador; `None` si la cuenta aún no tiene perfil.
pub async fn profile(http: &Http, ep: &Endpoints, token: &Secret) -> Result<Option<Profile>> {
    let url = join(&ep.minecraft, "minecraft/profile");
    let resp = http
        .send(|c| c.get(&url).bearer_auth(token.expose()))
        .await?;
    if resp.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    Ok(Some(check_status(resp)?.json().await?))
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
    Ok(check_status(resp)?.json().await?)
}

/// Tope de lectura de una skin: una de 64x64 pesa pocos KiB; el margen cubre
/// PNG sin comprimir.
const MAX_SKIN_BYTES: u64 = 1024 * 1024;

/// Firma PNG y tope de tamaño; las dimensiones las decide Mojang.
fn validar_skin(bytes: &[u8]) -> std::result::Result<(), &'static str> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("no es un PNG");
    }
    if bytes.len() > MAX_SKIN_BYTES as usize {
        return Err("demasiado grande para ser una skin");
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
    // Antes de leer: un archivo enorme (o un dispositivo con la firma PNG) no
    // debe cargarse entero en memoria ni clonarse en cada reintento.
    let meta = tokio::fs::metadata(file)
        .await
        .map_err(|e| Error::io(file, e))?;
    if !meta.is_file() || meta.len() > MAX_SKIN_BYTES {
        return Err(Error::InvalidInput(format!(
            "{} no puede ser una skin (máximo {} KiB)",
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
                .expect("tipo MIME fijo");
            let form = reqwest::multipart::Form::new()
                .text("variant", variant.as_str())
                .part("file", part);
            c.post(&endpoint)
                .bearer_auth(token.expose())
                .multipart(form)
        })
        .await?;
    Ok(check_status(resp)?.json().await?)
}

pub async fn reset_skin(http: &Http, ep: &Endpoints, token: &Secret) -> Result<Profile> {
    let url = join(&ep.minecraft, "minecraft/profile/skins/active");
    let resp = http
        .send(|c| c.delete(&url).bearer_auth(token.expose()))
        .await?;
    Ok(check_status(resp)?.json().await?)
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
    Ok(check_status(resp)?.json().await?)
}

pub async fn hide_cape(http: &Http, ep: &Endpoints, token: &Secret) -> Result<Profile> {
    let url = join(&ep.minecraft, "minecraft/profile/capes/active");
    let resp = http
        .send(|c| c.delete(&url).bearer_auth(token.expose()))
        .await?;
    Ok(check_status(resp)?.json().await?)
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

        /// Con firma PNG y hasta el tope pasa, sea cual sea el resto; con más, no.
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
        // Sparse de 2 GiB: si se leyera entero, el test tardaría o fallaría.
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
        // 128x128 (HD) o cabecera rara: lo decide el servidor, no el cliente.
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        v.extend(128u32.to_be_bytes());
        v.extend(128u32.to_be_bytes());
        assert!(validar_skin(&v).is_ok());
        assert!(validar_skin(b"\x89PNG\r\n\x1a\n").is_ok());
    }
}
