//! Cualquier bytes que se parezcan a una imagen remota (icono de Modrinth,
//! favicon de un servidor) se decodifican a como mucho 16 MiB o se rechazan.
//!
//! Con semillas de PNG de 1×N y N×1:
//! `cargo +nightly fuzz run -s none decode_icon semillas/ -- -rss_limit_mb=1024`

#![no_main]

use libfuzzer_sys::fuzz_target;
use shard_ui::inst_content::{ICON_PX, decode_icon as en_instancia};
use shard_ui::media::MAX_DECODED;

fuzz_target!(|data: &[u8]| {
    if let Some(px) = en_instancia(data, ICON_PX) {
        assert!(px.width() as usize * px.height() as usize * 4 <= MAX_DECODED);
    }
    if let Some(r) = shard_ui::content::decode_icon(data) {
        assert!(r.pixels.len() <= MAX_DECODED);
    }
});
