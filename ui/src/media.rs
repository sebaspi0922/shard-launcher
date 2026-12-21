//! Remote images in a disk cache (shared between screens: skins, mod icons, servers). Same
//! criterion and same folder as `cached_image` in the Flutter bridge
//! (`<datos>/cache/icons/<fnv64 url>`), so both UIs share the cache.

use std::io::Cursor;
use std::path::PathBuf;

use image::{ImageDecoder as _, ImageReader, Limits, RgbaImage};
use lcore::Core;

/// Maximum size of a downloaded image.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

/// The most a decoded remote image (RGBA) may take. A flat PNG of a few KB can declare
/// 65535×65535 or 8192×8192: the download size does not say how much memory it asks for
/// when decoded.
pub const MAX_DECODED: usize = 16 * 1024 * 1024;

/// Decodes an image (PNG, JPEG, WebP) to RGBA, or `None` if it is not an image or if,
/// decoded, it would exceed [`MAX_DECODED`]. It looks at the dimensions before reserving
/// anything.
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
    // Up to double the 8-bit RGBA: the native buffer of a 2048×2048 image with 16 bits per
    // channel takes exactly that (32 MiB) and is accepted.
    let mut limits = Limits::default();
    limits.max_alloc = Some(2 * MAX_DECODED as u64);
    dec.set_limits(limits).ok()?;
    Some(image::DynamicImage::from_decoder(dec).ok()?.into_rgba8())
}

/// 64-bit FNV-1a (name of the cache file).
pub fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Downloads (once) an `https://` image of at most 2 MB and returns its bytes. `None` if
/// it could not be done (no network, error, too large).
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
    // Read in chunks up to the cap: a body without `content-length` that never ends does not
    // fill the RAM.
    let bytes = lcore::net::leer_cuerpo_hasta(resp, MAX_BYTES as u64)
        .await
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    // The image is handed over right away; the disk write (with its `sync_all`) goes in the
    // background. If it fails or the app closes first, it is downloaded again next time.
    let guardar = bytes.clone();
    tokio::spawn(async move {
        if let Err(e) = tokio::fs::create_dir_all(&dir).await {
            tracing::debug!(error = %e, "no se pudo crear la caché de imágenes");
        } else if let Err(e) = lcore::fsutil::write_atomic(&path, &guardar).await {
            tracing::debug!(error = %e, "no se pudo guardar la imagen en caché");
        }
    });
    Some(bytes)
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
