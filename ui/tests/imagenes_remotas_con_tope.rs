//! Una imagen remota (icono de Modrinth, favicon de un servidor) nunca se
//! decodifica a más de 16 MiB, por pequeño que sea el archivo: un PNG de
//! 1×65535 o de 8192×8192 lisos pesa unos KB y pedía de 1,6 GB a 256 MiB.
//! Lo mismo vale para las texturas de skin y las caras (`SkinTexture::decode`,
//! que baja de la red), el `icon.png` de un mundo (que puede venir en el
//! mundo descargado) y la miniatura de una captura de pantalla. Los iconos,
//! skins y capturas normales siguen saliendo.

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
use shard_ui::worlds::{ICON_SIDE, load_icon};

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

/// PNG de 16 bits por canal en RGBA de `w`×`h`: su búfer nativo ocupa
/// `w·h·8` bytes (32 MiB a 2048×2048).
fn png_rgba_16_bits(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Sixteen);
    enc.set_compression(png::Compression::Fast);
    let mut wr = enc.write_header().unwrap();
    wr.write_image_data(&vec![0u8; w as usize * h as usize * 8])
        .unwrap();
    wr.finish().unwrap();
    out
}

/// PNG entrelazado (Adam7) de `w`×`h` en gris de 8 bits. El codificador de
/// `png` no los escribe: se arma a mano (deflate sin comprimir).
fn png_entrelazado(w: u32, h: u32) -> Vec<u8> {
    fn crc32(trozos: &[&[u8]]) -> u32 {
        let mut c = !0u32;
        for b in trozos.iter().flat_map(|t| t.iter()) {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn trozo(out: &mut Vec<u8>, tipo: &[u8; 4], datos: &[u8]) {
        out.extend((datos.len() as u32).to_be_bytes());
        out.extend(tipo);
        out.extend(datos);
        out.extend(crc32(&[tipo, datos]).to_be_bytes());
    }
    // Siete pasadas: (x0, y0, salto x, salto y). Cada línea lleva su filtro (0).
    let mut crudo = Vec::new();
    for (x0, y0, dx, dy) in [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ] {
        if w <= x0 || h <= y0 {
            continue;
        }
        let (pw, ph) = ((w - x0).div_ceil(dx), (h - y0).div_ceil(dy));
        crudo.resize(crudo.len() + ph as usize * (1 + pw as usize), 0);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for x in &crudo {
        a = (a + u32::from(*x)) % 65_521;
        b = (b + a) % 65_521;
    }
    let mut z = vec![0x78, 0x01];
    let bloques = crudo.chunks(65_535).collect::<Vec<_>>();
    for (i, bl) in bloques.iter().enumerate() {
        z.push(u8::from(i + 1 == bloques.len()));
        z.extend((bl.len() as u16).to_le_bytes());
        z.extend((!(bl.len() as u16)).to_le_bytes());
        z.extend(*bl);
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 0, 0, 0, 1]); // 8 bits, gris, deflate, sin filtro, Adam7
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    trozo(&mut out, b"IHDR", &ihdr);
    trozo(&mut out, b"IDAT", &z);
    trozo(&mut out, b"IEND", &[]);
    out
}

/// JPEG liso en gris de `w`×`h`.
fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 50)
        .write_image(
            &vec![90u8; w as usize * h as usize],
            w,
            h,
            ExtendedColorType::L8,
        )
        .unwrap();
    out
}

/// WebP liso (sin pérdida) en RGB de `w`×`h`.
fn webp(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .write_image(
            &vec![90u8; w as usize * h as usize * 3],
            w,
            h,
            ExtendedColorType::Rgb8,
        )
        .unwrap();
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

#[test]
fn una_skin_entrelazada_de_2048_sale() {
    let t = SkinTexture::decode(&png_entrelazado(2048, 2048)).expect("2048x2048 entrelazada");
    assert_eq!((t.width, t.height), (2048, 2048));
    let t = SkinTexture::decode(&png_entrelazado(64, 64)).expect("64x64 entrelazada");
    assert_eq!((t.width, t.height), (64, 64));
}

/// Un RGBA de 16 bits de 2048×2048 (32 MiB de búfer nativo) sale en todos los
/// decodificadores: el límite de reserva de `decode_rgba` deja justo eso.
#[test]
fn un_rgba_de_16_bits_de_2048_sale() {
    let datos = png_rgba_16_bits(2048, 2048);
    assert_eq!(bytes_en_contenido(&datos), Some(TOPE));
    assert_eq!(
        bytes_en_instancia(&datos),
        Some(ICON_PX as usize * ICON_PX as usize * 4)
    );
    assert_eq!(bytes_en_skin(&datos), Some(TOPE));
}

/// El tope sale de las dimensiones del archivo, no del códec: JPEG y WebP se
/// comportan como PNG.
#[test]
fn jpeg_y_webp_tienen_el_mismo_tope() {
    // 2049×2049 son 16 MiB + 16 KB en RGBA; 65535×65 también.
    let normales: [(&str, Vec<u8>); 4] = [
        ("jpeg 64x48", jpeg(64, 48)),
        ("jpeg 1024x1024", jpeg(1024, 1024)),
        ("webp 64x48", webp(64, 48)),
        ("webp 1024x1024", webp(1024, 1024)),
    ];
    for (nombre, datos) in &normales {
        assert!(
            bytes_en_contenido(datos).is_some(),
            "{nombre} no sale en Contenido"
        );
        assert!(
            bytes_en_instancia(datos).is_some(),
            "{nombre} no sale en la instancia"
        );
    }
    let enormes: [(&str, Vec<u8>); 3] = [
        ("jpeg 65535x65", jpeg(65_535, 65)),
        ("jpeg 2049x2049", jpeg(2049, 2049)),
        ("webp 2049x2049", webp(2049, 2049)),
    ];
    for (nombre, datos) in &enormes {
        assert!(
            datos.len() < 2 << 20,
            "{nombre} cabe en los 2 MiB que se descargan"
        );
        assert!(
            bytes_en_contenido(datos).is_none(),
            "{nombre} sale en Contenido"
        );
        assert!(
            bytes_en_instancia(datos).is_none(),
            "{nombre} sale en la instancia"
        );
    }
}

/// Escribe `datos` como `icon.png` de un mundo y lo lee como la lista de mundos.
fn icono_de_mundo(datos: &[u8]) -> Option<(u32, u32)> {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("icon.png");
    std::fs::write(&ruta, datos).unwrap();
    load_icon(&ruta).map(|i| (i.size().width, i.size().height))
}

#[test]
fn el_icono_de_un_mundo_enorme_pero_liso_no_se_decodifica() {
    // 8192×8192 a 1 bit pesa 57 KB y `Image::load_from_path` lo decodificaba
    // entero (256 MiB RGBA).
    for (w, h) in [(8192, 8192), (1, 65_535), (65_535, 1)] {
        let datos = png_gris_1_bit(w, h);
        let px = icono_de_mundo(&datos).map_or(0, |(w, h)| w as usize * h as usize * 4);
        assert!(px <= TOPE, "{w}x{h}: el icono del mundo reserva {px} bytes");
    }
    assert_eq!(icono_de_mundo(&png_gris_1_bit(8192, 8192)), None);
}

#[test]
fn el_icono_de_un_mundo_normal_sale() {
    assert_eq!(icono_de_mundo(&png(64, 64)), Some((64, 64)));
    // Más ancho que alto: el cuadrado central (como lo pinta `cover`).
    assert_eq!(icono_de_mundo(&png(128, 96)), Some((96, 96)));
    assert_eq!(
        icono_de_mundo(&png(ICON_SIDE, ICON_SIDE)),
        Some((ICON_SIDE, ICON_SIDE))
    );
    assert_eq!(icono_de_mundo(b"no soy un png"), None);
    let dir = tempfile::tempdir().unwrap();
    assert!(load_icon(&dir.path().join("no_existe.png")).is_none());
}

#[test]
fn los_iconos_de_muchos_mundos_suman_poco() {
    // Un `icon.png` liso de 2048×2048 pesa unos KB (cabe en los 2 MiB) pero
    // decodificado son 16 MiB: 20 mundos así eran 320 MiB vivos. Se guarda el
    // tamaño al que se pinta (52 y 72 px).
    let dir = tempfile::tempdir().unwrap();
    let mut datos = Vec::new();
    image::RgbaImage::from_pixel(2048, 2048, image::Rgba([90, 90, 90, 255]))
        .write_to(&mut Cursor::new(&mut datos), image::ImageFormat::Png)
        .unwrap();
    assert!(datos.len() < 2 << 20, "pesa {} bytes", datos.len());
    let mut vivos = Vec::new();
    for i in 0..20 {
        let ruta = dir.path().join(format!("mundo{i}.png"));
        std::fs::write(&ruta, &datos).unwrap();
        vivos.push(load_icon(&ruta).expect("el icono sale"));
    }
    let total: usize = vivos
        .iter()
        .map(|i| i.size().width as usize * i.size().height as usize * 4)
        .sum();
    assert!(total <= 20 * 64 * 1024, "20 mundos suman {total} bytes");
    for i in &vivos {
        assert!(i.size().width <= ICON_SIDE && i.size().height <= ICON_SIDE);
    }
}

#[test]
fn el_icono_de_un_mundo_de_mas_de_2_mib_no_se_lee() {
    // PNG válido pero de ruido: no comprime y pasa de los 2 MiB.
    let mut x = 0x9E37_79B9u32;
    let ruido: Vec<u8> = (0..1000 * 1000 * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    let mut datos = Vec::new();
    PngEncoder::new_with_quality(
        Cursor::new(&mut datos),
        CompressionType::Fast,
        FilterType::NoFilter,
    )
    .write_image(&ruido, 1000, 1000, ExtendedColorType::Rgba8)
    .unwrap();
    assert!(
        datos.len() > 2 << 20,
        "el PNG de ruido pesa {} bytes",
        datos.len()
    );
    assert_eq!(icono_de_mundo(&datos), None);
}

/// Escribe `datos` en un archivo temporal y lo decodifica como captura.
fn captura(datos: &[u8], max_width: u32) -> Option<usize> {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("captura.png");
    std::fs::write(&ruta, datos).unwrap();
    decodificar_captura(&ruta, max_width).map(|b| b.width() as usize * b.height() as usize * 4)
}

#[test]
fn la_miniatura_de_una_captura_muy_alta_tiene_tope() {
    // 600×12000 son 28,8 MB decodificada y su miniatura de 600 px igual: se
    // recorta por abajo a lo que cabe en 16 MiB (la captura se ve entera en el visor).
    let datos = png_gris_1_bit(600, 12_000);
    let b = captura(&datos, 600).expect("la miniatura sale");
    assert!(
        b <= TOPE && b + 600 * 4 > TOPE,
        "la miniatura reserva {b} bytes (tope {TOPE})"
    );
    assert_eq!(captura(&datos, 0), Some(600 * 12_000 * 4));
    // Más ancha que la miniatura: primero se reduce a 600 px y luego se recorta.
    let b = captura(&png_gris_1_bit(660, 11_000), 600).expect("la miniatura sale");
    assert!(b <= TOPE && b + 600 * 4 > TOPE, "reserva {b} bytes");
    // Una muy alargada también (1×65535, sin recorte: son 262 KB).
    assert_eq!(captura(&png_gris_1_bit(1, 65_535), 600), Some(65_535 * 4));
}

#[test]
fn una_captura_de_mas_de_512_mib_no_se_decodifica() {
    // 16385×8192 en RGBA son 512 MiB + 32 KB: 16 KB de PNG liso.
    let datos = png_gris_1_bit(16_385, 8192);
    assert!(datos.len() < 1 << 20, "pesa {} bytes", datos.len());
    assert_eq!(captura(&datos, 0), None);
    assert_eq!(captura(&datos, 600), None);
}

#[test]
fn las_capturas_normales_siguen_saliendo() {
    let datos = png_gris_1_bit(3840, 2160);
    assert_eq!(captura(&datos, 0), Some(3840 * 2160 * 4));
    assert_eq!(captura(&datos, 600), Some(600 * 337 * 4));
    // 8K UHD y 16K×8K caben en el tope (no se decodifican aquí: tardan segundos).
    const _: () = assert!(7680 * 4320 * 4 <= MAX_CAPTURA);
    const _: () = assert!(16_384 * 8192 * 4 <= MAX_CAPTURA);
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
            (560u32..=600, 8_500u32..=10_000),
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
