//! Una imagen remota (icono de Modrinth, favicon de un servidor) nunca se
//! decodifica a más de 16 MiB, por pequeño que sea el archivo: un PNG de
//! 1×65535 o de 8192×8192 lisos pesa unos KB y pedía de 1,6 GB a 256 MiB.
//! Los iconos normales siguen saliendo.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder as _};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::content::decode_icon as decodificar_en_contenido;
use shard_ui::inst_content::{ICON_PX, decode_icon as decodificar_en_instancia};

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

/// PNG cuadrado de un solo tono de gris a 1 bit por píxel: de lado 8192 pesa
/// unos KB, y al decodificarlo son 64 MiB en gris y 256 MiB en RGBA.
fn png_gris_1_bit(lado: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, lado, lado);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::One);
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().unwrap();
    w.write_image_data(&vec![0u8; lado as usize / 8 * lado as usize])
        .unwrap();
    w.finish().unwrap();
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
    let datos = png_gris_1_bit(8192);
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
