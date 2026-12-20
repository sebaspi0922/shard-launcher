//! Properties of the skin viewer: with the outer layer opaque over the whole body, the inner
//! one does not show from any angle (neither through seams between quads nor through hidden
//! faces painted on top), and an outer layer with transparencies never shows less than
//! without it.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::skin::SkinTexture;
use shard_ui::skin_mesh::{Camera, Pixels, render};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Capa interior: amarillo puro.
const BASE: u32 = 0xFFFF_FF00;

/// Rectangles (u, v, width, height, depth) of the template's pieces.
const INTERIOR: [(usize, usize, usize, usize, usize); 6] = [
    (0, 0, 8, 8, 8),
    (16, 16, 8, 12, 4),
    (40, 16, 4, 12, 4),
    (32, 48, 4, 12, 4),
    (0, 16, 4, 12, 4),
    (16, 48, 4, 12, 4),
];
const EXTERIOR: [(usize, usize, usize, usize, usize); 6] = [
    (32, 0, 8, 8, 8),
    (16, 32, 8, 12, 4),
    (40, 32, 4, 12, 4),
    (48, 48, 4, 12, 4),
    (0, 32, 4, 12, 4),
    (0, 48, 4, 12, 4),
];

/// Paints the six faces of a template box (`h` high, `d` deep) with the color of
/// `color(x, y)`.
fn caja(
    argb: &mut [u32],
    ancho: usize,
    (u, v, w, h, d): (usize, usize, usize, usize, usize),
    mut color: impl FnMut(usize, usize) -> u32,
) {
    for y in v..v + d + h {
        for x in u..u + 2 * (w + d) {
            if y < v + d && (x < u + d || x >= u + d + 2 * w) {
                continue;
            }
            argb[y * ancho + x] = color(x, y);
        }
    }
}

/// Opaque color that is not confused with the inner layer's yellow or with it darkened by
/// the light (high blue).
fn exterior_opaco() -> impl Strategy<Value = u32> {
    (any::<u8>(), any::<u8>(), 64u8..=255)
        .prop_map(|(r, g, b)| 0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
}

/// 64 × 64 skin with the full inner layer and the opaque outer one, of a different color
/// per region, or the old 64 × 32 one (no layers other than the hat).
fn skin(antigua: bool, colores: &[u32]) -> SkinTexture {
    let alto = if antigua { 32 } else { 64 };
    let mut argb = vec![0u32; 64 * alto];
    if antigua {
        caja(&mut argb, 64, INTERIOR[0], |_, _| BASE);
        caja(&mut argb, 64, EXTERIOR[0], |_, _| colores[0]);
    } else {
        for r in INTERIOR {
            caja(&mut argb, 64, r, |_, _| BASE);
        }
        for (c, r) in colores.iter().zip(EXTERIOR) {
            caja(&mut argb, 64, r, |_, _| *c);
        }
    }
    SkinTexture {
        width: 64,
        height: alto as u32,
        argb,
    }
}

/// Pixels of the inner layer (yellow) that show in a render.
fn interior_visible(p: &Pixels) -> usize {
    p.rgba
        .chunks(4)
        .filter(|c| c[3] > 0 && c[2] < 8 && c[0] > 60 && c[0].abs_diff(c[1]) < 8)
        .count()
}

fn opacos(p: &Pixels) -> usize {
    p.rgba.chunks(4).filter(|c| c[3] == 255).count()
}

proptest! {
    #![proptest_config(config(96))]

    /// For any rotation, tilt, scale, size and model, and with any color of the outer layer,
    /// not a single pixel of the inner layer shows: neither through a crack between texture
    /// pixels nor through a face of the inner one painted over the outer one.
    #[test]
    fn la_capa_exterior_opaca_no_deja_ver_la_interior(
        yaw in -1000.0f64..1000.0,
        pitch in -0.6f64..=0.8,
        escala in 0.5f64..3.0,
        (w, h) in (50.0f64..600.0, 50.0f64..600.0),
        slim in any::<bool>(),
        antigua in any::<bool>(),
        colores in prop::collection::vec(exterior_opaco(), 6),
    ) {
        let s = skin(antigua, &colores);
        let p = render(&s, None, slim, Camera { yaw, pitch }, w, h, escala, false);
        prop_assert_eq!(p.rgba.len(), (p.width * p.height * 4) as usize);
        let n = interior_visible(&p);
        prop_assert!(n == 0, "se ven {n} px de la capa interior ({}x{} a {escala}, {})", p.width, p.height, if antigua { "64x32" } else { "64x64" });
    }

    /// With transparencies in the outer layer (alpha from 0 to 255 per region), removing it
    /// never leaves more opaque pixels than putting it on.
    #[test]
    fn una_capa_exterior_con_alfa_no_quita_lo_que_se_ve(
        yaw in -1000.0f64..1000.0,
        pitch in -0.6f64..=0.8,
        escala in 0.5f64..3.0,
        slim in any::<bool>(),
        alfas in prop::collection::vec(any::<u8>(), 6),
    ) {
        let con: Vec<u32> = alfas.iter().map(|a| (*a as u32) << 24 | 0x00_20_40_C0).collect();
        let s = skin(false, &con);
        let mut sin = s.clone();
        // The inner one is the same; the outer one, empty.
        for r in EXTERIOR {
            caja(&mut sin.argb, 64, r, |_, _| 0);
        }
        let cam = Camera { yaw, pitch };
        let a = opacos(&render(&s, None, slim, cam, 300.0, 420.0, escala, false));
        let b = opacos(&render(&sin, None, slim, cam, 300.0, 420.0, escala, false));
        prop_assert!(a >= b, "con la capa exterior {a} px opacos, sin ella {b}");
    }
}
