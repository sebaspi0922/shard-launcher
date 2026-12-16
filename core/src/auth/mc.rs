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

/// Firma PNG y cabecera IHDR: ancho y alto decididos antes de subir.
fn validar_skin(bytes: &[u8]) -> std::result::Result<(), &'static str> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("no es un PNG");
    }
    if bytes.len() > MAX_SKIN_BYTES as usize {
        return Err("demasiado grande para ser una skin");
    }
    // 8 firma + 4 longitud + "IHDR" + ancho + alto.
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return Err("PNG sin cabecera válida");
    }
    let ancho = u32::from_be_bytes(bytes[16..20].try_into().expect("4 bytes"));
    let alto = u32::from_be_bytes(bytes[20..24].try_into().expect("4 bytes"));
    match (ancho, alto) {
        (64, 64) | (64, 32) => Ok(()),
        _ => Err("la skin debe ser de 64x64 o 64x32"),
    }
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

    fn png(ancho: u32, alto: u32, resto: usize) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        v.extend(ancho.to_be_bytes());
        v.extend(alto.to_be_bytes());
        v.resize(v.len() + resto, 0);
        v
    }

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

        /// La cabecera decide: solo 64x64 y 64x32 llegan a subirse.
        #[test]
        fn cabecera_decide_tamano(
            ancho in prop_oneof![Just(64u32), Just(32), any::<u32>()],
            alto in prop_oneof![Just(64u32), Just(32), any::<u32>()],
            resto in 0usize..2048,
        ) {
            let ok = validar_skin(&png(ancho, alto, resto)).is_ok();
            prop_assert_eq!(ok, matches!((ancho, alto), (64, 64) | (64, 32)));
        }

        /// Bytes arbitrarios, con o sin firma, nunca pasan sin cabecera válida.
        #[test]
        fn bytes_arbitrarios(bytes in proptest::collection::vec(any::<u8>(), 0..64), con_firma: bool) {
            let mut v = if con_firma { b"\x89PNG\r\n\x1a\n".to_vec() } else { vec![] };
            v.extend(bytes);
            if validar_skin(&v).is_ok() {
                prop_assert!(v.len() >= 24 && &v[12..16] == b"IHDR");
            }
        }
    }

    #[test]
    fn archivo_enorme_se_rechaza_sin_leerlo() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("enorme.png");
        let mut datos = png(64, 64, 0);
        datos.resize(64, 0);
        std::fs::write(&f, &datos).unwrap();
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
    fn dispositivo_con_firma_se_rechaza() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("zero.png");
        if std::os::unix::fs::symlink("/dev/zero", &f).is_err() {
            return;
        }
        assert!(matches!(subir(&f), Err(Error::InvalidInput(_))));
    }

    #[test]
    fn skin_normal_pasa_la_validacion() {
        assert!(validar_skin(&png(64, 64, 4000)).is_ok());
        assert!(validar_skin(&png(64, 32, 0)).is_ok());
    }
}
