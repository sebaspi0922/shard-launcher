//! Imágenes remotas en caché de disco (compartido entre pantallas: skins,
//! iconos de mods, servidores). Mismo criterio y misma carpeta que
//! `cached_image` del bridge de Flutter (`<datos>/cache/icons/<fnv64 url>`),
//! así las dos UIs comparten caché.

use std::io::Cursor;
use std::path::PathBuf;

use image::{ImageDecoder as _, ImageReader, Limits, RgbaImage};
use lcore::Core;

/// Tamaño máximo de una imagen descargada.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

/// Lo máximo que ocupa una imagen remota ya decodificada (RGBA). Un PNG liso
/// de unos KB puede declarar 65535×65535 o 8192×8192: el tamaño de la
/// descarga no dice cuánta memoria pide al decodificar.
pub const MAX_DECODED: usize = 16 * 1024 * 1024;

/// Decodifica una imagen (PNG, JPEG, WebP) a RGBA, o `None` si no es una
/// imagen o decodificada pasaría de [`MAX_DECODED`]. Mira las dimensiones
/// antes de reservar nada.
pub fn decode_rgba(bytes: &[u8]) -> Option<RgbaImage> {
    let mut dec = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (w, h) = dec.dimensions();
    if u64::from(w) * u64::from(h) * 4 > MAX_DECODED as u64 {
        return None;
    }
    // Hasta el doble de RGBA 8 bits: el búfer nativo de una imagen de 16 bits
    // por canal de 2048×2048 ocupa justo eso (32 MiB) y sale.
    let mut limits = Limits::default();
    limits.max_alloc = Some(2 * MAX_DECODED as u64);
    dec.set_limits(limits).ok()?;
    Some(image::DynamicImage::from_decoder(dec).ok()?.into_rgba8())
}

/// FNV-1a de 64 bits (nombre del archivo en caché).
pub fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Descarga (una vez) una imagen `https://` de como mucho 2 MB y devuelve
/// sus bytes. `None` si no se pudo (sin red, error, demasiado grande).
pub async fn cached_image(core: &Core, url: &str) -> Option<Vec<u8>> {
    if !url.starts_with("https://") || url.len() > 2048 {
        return None;
    }
    let dir = core.paths().root().join("cache").join("icons");
    let path: PathBuf = dir.join(format!("{:016x}", fnv64(url)));
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Some(bytes);
    }
    if core.http().is_offline() {
        return None;
    }
    let resp = core
        .http()
        .send(|c| c.get(url))
        .await
        .ok()
        .filter(|r| r.status().is_success())?;
    if resp
        .content_length()
        .is_some_and(|n| n as usize > MAX_BYTES)
    {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    // La imagen se entrega ya; el disco (con su `sync_all`) va en segundo plano.
    // Si falla o la app se cierra antes, la próxima vez se vuelve a bajar.
    let guardar = bytes.clone();
    tokio::spawn(async move {
        if let Err(e) = tokio::fs::create_dir_all(&dir).await {
            tracing::debug!(error = %e, "no se pudo crear la caché de imágenes");
        } else if let Err(e) = lcore::fsutil::write_atomic(&path, &guardar).await {
            tracing::debug!(error = %e, "no se pudo guardar la imagen en caché");
        }
    });
    Some(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    /// PNG liso de `w`×`h`.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::new(w, h)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn decodifica_hasta_el_tope_y_no_mas() {
        // 2048×2048 son justo 16 MiB.
        let img = super::decode_rgba(&png(2048, 2048)).expect("en el tope");
        assert_eq!((img.width(), img.height()), (2048, 2048));
        assert!(super::decode_rgba(&png(2049, 2048)).is_none());
        assert!(super::decode_rgba(b"no soy una imagen").is_none());
    }

    #[test]
    fn mismo_hash_que_el_bridge() {
        // Valor de referencia de FNV-1a 64 («a»).
        assert_eq!(super::fnv64("a"), 0xaf63_dc4c_8601_ec8c);
    }
}
