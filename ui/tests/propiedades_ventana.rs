//! Propiedades de la escala de la UI (`ui_scale_for`): sea cual sea la escala
//! del sistema, la ventana mínima (960 × 600 lógicos) cabe en 1366 × 768
//! píxeles físicos, y la escala crece o se queda igual con el tamaño.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::appearance::ui_scale_for;

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Escalas del sistema que dan los sistemas operativos (1 a 4, con decimales).
fn sistema() -> impl Strategy<Value = f32> {
    prop_oneof![
        1 => prop::sample::select(vec![1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0]),
        3 => 1.0f32..=4.0,
    ]
}

proptest! {
    #![proptest_config(config(1024))]

    /// La ventana mínima (768 × 480 físicos) se queda en una escala total de
    /// 0,8: 960 × 600 lógicos, que caben en 1366 × 768 con cualquier escala.
    #[test]
    fn la_ventana_minima_cabe_en_1366x768(s in sistema()) {
        let u = ui_scale_for(768.0 / s, 480.0 / s, s);
        let total = s * u;
        prop_assert!((total - 0.8).abs() < 1e-4, "a {s}: escala total {total}");
        prop_assert!(960.0 * total <= 768.0 + 0.1 && 600.0 * total <= 480.0 + 0.1);
        prop_assert!(960.0 * total <= 1366.0 && 600.0 * total <= 768.0);
    }

    /// Con cualquier tamaño y escala del sistema, la escala total nunca baja
    /// de 0,8, la de la UI no pasa de 1,5 y todo es finito.
    #[test]
    fn la_escala_total_no_baja_de_0_8(s in sistema(), w in 1.0f32..10_000.0, h in 1.0f32..10_000.0) {
        let u = ui_scale_for(w, h, s);
        prop_assert!(u.is_finite() && u <= 1.5, "u = {u}");
        prop_assert!(s * u >= 0.8 - 1e-4, "a {s} con {w}x{h}: total {}", s * u);
    }

    /// A escala 1 es la de siempre (de 0,8 a 1,5); crece con el tamaño de la
    /// ventana y no sube al subir la escala del sistema.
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
}
