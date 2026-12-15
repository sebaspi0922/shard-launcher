//! Una imagen remota (icono de Modrinth, favicon de un servidor) nunca se
//! decodifica a más de 16 MiB, por pequeño que sea el archivo: un PNG de
//! 1×65535 o de 8192×8192 lisos pesa unos KB y pedía de 1,6 GB a 256 MiB.
//! Lo mismo vale para las texturas de skin y las caras (`SkinTexture::decode`,
//! que baja de la red) y, con otro tope, para las capturas de pantalla
//! (locales). Los iconos, skins y capturas normales siguen saliendo.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder as _};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::accounts::face_from_png;
use shard_ui::content::decode_icon as decodificar_en_contenido;
use shard_ui::inst_content::{ICON_PX, decode_icon as decodificar_en_instancia};
use shard_ui::screenshots::{MAX_CAPTURA, decode as decodificar_captura};
use shard_ui::skin::SkinTexture;

const TOPE: usize = 16 << 20;

fn config(casos: u32) -> Config {
    Config {
        cases: casos,
        // Sin reducción: con el fallo presente cada caso cuesta segundos.
        max_shrink_iters: 0,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// PNG liso de `w`×`h` en RGBA.
fn png(w: u32, h: u32) -> Vec<u8> {
    let datos = vec![90u8; w as usize * h as usize * 4];
    let mut out = Vec::new();
    PngEncoder::new_with_quality(
        Cursor::new(&mut out),
        CompressionType::Fast,
        FilterType::NoFilter,
    )
    .write_image(&datos, w, h, ExtendedColorType::Rgba8)
    .unwrap();
    out
}

/// PNG de `w`×`h` de un solo tono de gris a 1 bit por píxel: de 8192×8192
/// pesa unos KB, y al decodificarlo son 64 MiB en gris y 256 MiB en RGBA.
fn png_gris_1_bit(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::One);
    enc.set_compression(png::Compression::Fast);
    let mut wr = enc.write_header().unwrap();
    wr.write_image_data(&vec![0u8; w.div_ceil(8) as usize * h as usize])
        .unwrap();
    wr.finish().unwrap();
    out
}

/// Bytes que ocupa lo que devuelve cada decodificador (`None` = lo rechaza).
fn bytes_en_instancia(png: &[u8]) -> Option<usize> {
    decodificar_en_instancia(png, ICON_PX).map(|b| b.width() as usize * b.height() as usize * 4)
}

fn bytes_en_contenido(png: &[u8]) -> Option<usize> {
    decodificar_en_contenido(png).map(|r| r.pixels.len())
}

#[test]
fn un_icono_muy_alargado_no_reserva_cientos_de_mb() {
    for (w, h) in [(1, 65_535), (2, 60_000), (65_535, 1)] {
        let datos = png(w, h);
        assert!(
            datos.len() < 2 << 20,
            "{w}x{h} cabe en los 2 MiB que se descargan"
        );
        let b = bytes_en_instancia(&datos).unwrap_or(0);
        assert!(
            b <= TOPE,
            "{w}x{h}: la pestaña de la instancia reserva {b} bytes"
        );
        let b = bytes_en_contenido(&datos).unwrap_or(0);
        assert!(b <= TOPE, "{w}x{h}: Contenido reserva {b} bytes");
    }
}

#[test]
fn una_imagen_enorme_pero_lisa_no_se_decodifica() {
    let datos = png_gris_1_bit(8192, 8192);
    assert!(
        datos.len() < 2 << 20,
        "pesa {} bytes y no cabe en los 2 MiB que se descargan",
        datos.len()
    );
    let b = bytes_en_instancia(&datos).unwrap_or(0);
    assert!(b <= TOPE, "la pestaña de la instancia reserva {b} bytes");
    let b = bytes_en_contenido(&datos).unwrap_or(0);
    assert!(b <= TOPE, "Contenido reserva {b} bytes");
}

/// Bytes que ocupa una skin decodificada (`None` = la rechaza).
fn bytes_en_skin(png: &[u8]) -> Option<usize> {
    SkinTexture::decode(png).map(|t| t.argb.len() * 4)
}

#[test]
fn una_skin_enorme_pero_lisa_no_se_decodifica() {
    for (w, h) in [(8192, 8192), (8000, 8000), (1, 65_535), (65_535, 1)] {
        let datos = png_gris_1_bit(w, h);
        assert!(
            datos.len() < 2 << 20,
            "{w}x{h} cabe en los 2 MiB que se descargan"
        );
        let b = bytes_en_skin(&datos).unwrap_or(0);
        assert!(
            b <= TOPE,
            "{w}x{h}: la textura reserva {b} bytes (tope {TOPE})"
        );
        // Una textura alargada pero pequeña (1×65535) no pasa del tope.
        if w as usize * h as usize * 4 > TOPE {
            assert!(
                face_from_png(&datos).is_none(),
                "{w}x{h}: la cara sale de una textura que pasa de {TOPE} bytes"
            );
        }
    }
}

#[test]
fn las_skins_hd_siguen_saliendo_hasta_2048() {
    for (w, h) in [(64, 64), (64, 32), (128, 128), (1024, 1024), (2048, 2048)] {
        let t = SkinTexture::decode(&png(w, h)).unwrap_or_else(|| panic!("{w}x{h} no sale"));
        assert_eq!((t.width, t.height), (w, h));
        assert_eq!(face_from_png(&png(w, h)).map(|c| c.len()), Some(8 * 8 * 4));
    }
    assert!(SkinTexture::decode(&png_gris_1_bit(2049, 2048)).is_none());
}

/// Escribe `datos` en un archivo temporal y lo decodifica como captura.
fn captura(datos: &[u8], max_width: u32) -> Option<usize> {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("captura.png");
    std::fs::write(&ruta, datos).unwrap();
    decodificar_captura(&ruta, max_width).map(|b| b.width() as usize * b.height() as usize * 4)
}

#[test]
fn una_captura_muy_alta_no_reserva_cientos_de_mb() {
    // 601×65535: 157 MB decodificada (y su miniatura, de 600 px, igual).
    for (w, h) in [(601, 65_535), (600, 65_535), (1, 65_535)] {
        let datos = png_gris_1_bit(w, h);
        for ancho in [600, 0] {
            let b = captura(&datos, ancho).unwrap_or(0);
            assert!(
                b as u64 <= MAX_CAPTURA,
                "{w}x{h} a {ancho}: la captura reserva {b} bytes (tope {MAX_CAPTURA})"
            );
            if ancho > 0 {
                assert!(
                    b <= TOPE,
                    "{w}x{h}: la miniatura reserva {b} bytes (tope {TOPE})"
                );
            }
        }
    }
}

#[test]
fn una_miniatura_alta_pero_admitida_se_recorta_a_16_mib() {
    // 600×30000 son 72 MB: se ve la captura entera, la miniatura es la parte de arriba.
    let datos = png_gris_1_bit(600, 30_000);
    assert!(captura(&datos, 0).unwrap() as u64 <= MAX_CAPTURA);
    let b = captura(&datos, 600).expect("la miniatura sale");
    assert!(b <= TOPE, "la miniatura reserva {b} bytes (tope {TOPE})");
}

#[test]
fn las_capturas_normales_siguen_saliendo() {
    let datos = png_gris_1_bit(3840, 2160);
    assert_eq!(captura(&datos, 0), Some(3840 * 2160 * 4));
    assert_eq!(captura(&datos, 600), Some(600 * 337 * 4));
    // 8K UHD cabe en el tope (no se decodifica aquí: tarda unos segundos).
    const _: () = assert!(7680 * 4320 * 4 <= MAX_CAPTURA);
}

proptest! {
    #![proptest_config(config(8))]

    /// Sea cual sea la forma de una textura de skin, lo decodificado (y la
    /// cara) no pasa de 16 MiB.
    #[test]
    fn la_textura_decodificada_tiene_tope(
        (w, h) in prop_oneof![
            (1u32..4, 40_000u32..=65_535),
            (40_000u32..=65_535, 1u32..4),
            (2_049u32..=9_000, 2_049u32..=9_000),
        ],
    ) {
        let datos = png_gris_1_bit(w, h);
        prop_assert!(bytes_en_skin(&datos).unwrap_or(0) <= TOPE);
        if w as usize * h as usize * 4 > TOPE {
            prop_assert!(face_from_png(&datos).is_none());
        }
    }

    /// Una captura no pasa de su tope ni su miniatura de 16 MiB, sea alta o ancha.
    #[test]
    fn la_captura_decodificada_tiene_tope(
        (w, h) in prop_oneof![
            (1u32..4, 40_000u32..=65_535),
            (560u32..=700, 55_000u32..=65_535),
            (40_000u32..=65_535, 1u32..4),
        ],
    ) {
        let datos = png_gris_1_bit(w, h);
        prop_assert!(captura(&datos, 0).unwrap_or(0) as u64 <= MAX_CAPTURA);
        prop_assert!(captura(&datos, 600).unwrap_or(0) <= TOPE);
    }
}

proptest! {
    #![proptest_config(config(16))]

    /// Sea cual sea la forma (muy alargada, enorme o normal), lo decodificado
    /// no pasa de 16 MiB.
    #[test]
    fn lo_decodificado_tiene_tope(
        (w, h) in prop_oneof![
            (1u32..4, 40_000u32..=65_535),
            (40_000u32..=65_535, 1u32..4),
            (1u32..=700, 1u32..=700),
        ],
    ) {
        let datos = png(w, h);
        prop_assert!(bytes_en_instancia(&datos).unwrap_or(0) <= TOPE);
        prop_assert!(bytes_en_contenido(&datos).unwrap_or(0) <= TOPE);
    }
}

proptest! {
    #![proptest_config(config(48))]

    /// Un icono normal (hasta 700 px de lado y como mucho 4:1) se sigue
    /// viendo, y a 80 px de ancho como pide la pestaña.
    #[test]
    fn los_iconos_normales_siguen_saliendo(
        w in 16u32..=700,
        h in 16u32..=700,
    ) {
        prop_assume!(w <= 4 * h && h <= 4 * w);
        let datos = png(w, h);
        let b = decodificar_en_instancia(&datos, ICON_PX);
        prop_assert!(b.is_some(), "{w}x{h} no sale en la pestaña de la instancia");
        prop_assert_eq!(b.unwrap().width(), ICON_PX);
        let r = decodificar_en_contenido(&datos);
        prop_assert!(r.is_some(), "{w}x{h} no sale en Contenido");
        let r = r.unwrap();
        prop_assert_eq!((r.width, r.height), (w, h));
    }
}
