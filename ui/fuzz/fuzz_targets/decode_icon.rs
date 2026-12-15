//! Cualquier bytes que se parezcan a una imagen remota (icono de Modrinth,
//! favicon de un servidor, textura de skin o cara) se decodifican a como mucho
//! 16 MiB o se rechazan; una captura de pantalla (local), a como mucho
//! `MAX_CAPTURA` y su miniatura a 16 MiB.
//!
//! Con semillas de PNG de 1×N y N×1:
//! `cargo +nightly fuzz run -s none decode_icon semillas/ -- -rss_limit_mb=1024`

#![no_main]

use libfuzzer_sys::fuzz_target;
use shard_ui::inst_content::{ICON_PX, decode_icon as en_instancia};
use shard_ui::media::MAX_DECODED;
use shard_ui::screenshots::{MAX_CAPTURA, decode as decodificar_captura};
use shard_ui::skin::SkinTexture;

fuzz_target!(|data: &[u8]| {
    if let Some(px) = en_instancia(data, ICON_PX) {
        assert!(px.width() as usize * px.height() as usize * 4 <= MAX_DECODED);
    }
    if let Some(r) = shard_ui::content::decode_icon(data) {
        assert!(r.pixels.len() <= MAX_DECODED);
    }
    if let Some(t) = SkinTexture::decode(data) {
        assert!(t.argb.len() * 4 <= MAX_DECODED);
    }
    // La captura se lee de un archivo.
    let ruta = std::env::temp_dir().join(format!("shard-fuzz-{}.img", std::process::id()));
    if std::fs::write(&ruta, data).is_ok() {
        if let Some(px) = decodificar_captura(&ruta, 0) {
            assert!(u64::from(px.width()) * u64::from(px.height()) * 4 <= MAX_CAPTURA);
        }
        if let Some(px) = decodificar_captura(&ruta, 600) {
            assert!(px.width() as usize * px.height() as usize * 4 <= MAX_DECODED);
        }
    }
});
