//! Properties of the UI scale (`ui_scale_for`): whatever the system scale, the minimum
//! window (960 × 600 logical) fits in 1366 × 768 physical pixels, and the scale grows or
//! stays the same with size. And of the thickness of an edge (`hairline_for`) at that scale.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::appearance::{hairline_for, ui_scale_for};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// System scales that operating systems give (1 to 4, with decimals).
fn sistema() -> impl Strategy<Value = f32> {
    prop_oneof![
        1 => prop::sample::select(vec![1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0]),
        3 => 1.0f32..=4.0,
    ]
}

proptest! {
    #![proptest_config(config(1024))]

    /// The minimum window (768 × 480 physical) stays at a total scale of 0.8: 960 × 600 logical,
    /// which fit in 1366 × 768 at any scale.
    #[test]
    fn la_ventana_minima_cabe_en_1366x768(s in sistema()) {
        let u = ui_scale_for(768.0 / s, 480.0 / s, s);
        let total = s * u;
        prop_assert!((total - 0.8).abs() < 1e-4, "a {s}: escala total {total}");
        prop_assert!(960.0 * total <= 768.0 + 0.1 && 600.0 * total <= 480.0 + 0.1);
        prop_assert!(960.0 * total <= 1366.0 && 600.0 * total <= 768.0);
    }

    /// With any size and system scale, the total scale never drops below 0.8, the UI one does
    /// not exceed 1.5 and everything is finite.
    #[test]
    fn la_escala_total_no_baja_de_0_8(s in sistema(), w in 1.0f32..10_000.0, h in 1.0f32..10_000.0) {
        let u = ui_scale_for(w, h, s);
        prop_assert!(u.is_finite() && u <= 1.5, "u = {u}");
        prop_assert!(s * u >= 0.8 - 1e-4, "a {s} con {w}x{h}: total {}", s * u);
    }

    /// At scale 1 it is the usual one (0.8 to 1.5); it grows with the window size and does not
    /// go up when the system scale goes up.
    #[test]
    fn es_monotona_y_a_escala_1_es_la_de_siempre(
        s in sistema(),
        s2 in sistema(),
        (w, h) in (1.0f32..6000.0, 1.0f32..4000.0),
        (dw, dh) in (0.0f32..2000.0, 0.0f32..2000.0),
    ) {
        let antigua = (w / 1280.0).min(h / 800.0).clamp(0.8, 1.5);
        prop_assert_eq!(ui_scale_for(w, h, 1.0), antigua);
        prop_assert!(ui_scale_for(w + dw, h + dh, s) >= ui_scale_for(w, h, s));
        let (bajo, alto) = if s <= s2 { (s, s2) } else { (s2, s) };
        prop_assert!(ui_scale_for(w, h, bajo) >= ui_scale_for(w, h, alto));
    }

    /// An edge is one logical pixel, exactly, from a total scale of 1 up. Below, it is one
    /// physical pixel once the renderer has cut it to whole ones.
    #[test]
    fn una_linea_fina_no_baja_de_un_pixel(s in sistema(), w in 1.0f32..2000.0, h in 1.0f32..1250.0) {
        let total = s * ui_scale_for(w, h, s);
        let linea = hairline_for(total);
        if total < 1.0 {
            prop_assert_eq!((linea * total) as i16, 1, "{} a {}", linea, total);
        } else {
            prop_assert_eq!(linea, 1.0);
        }
    }
}
