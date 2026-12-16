//! Contrato entre las variantes del núcleo y los dos catálogos de la UI.
use shard_ui::{arb, i18n};

#[test]
fn propuestas_y_resultados_de_cada_arreglo() {
    let src = include_str!("../../core/src/doctor/fixes.rs");
    let variants = src
        .split_once("pub enum FixAction {")
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0;
    let mut count = 0;
    for line in variants.lines().map(str::trim) {
        if !line.starts_with(char::is_uppercase) {
            continue;
        }
        let name = line.split([' ', ',', '{']).next().unwrap();
        let args = if line.contains('{') {
            vec!["value"]
        } else {
            vec![]
        };
        for lang in i18n::LANGS {
            for suffix in ["", "Done"] {
                let key = format!("fix{name}{suffix}");
                let text = i18n::text(lang, &key);
                assert_ne!(text, key, "falta {key} en {lang}");
                assert_eq!(arb::arg_order(&text).unwrap(), args, "{lang}: {key}");
            }
        }
        count += 1;
    }
    assert!(count >= 12, "solo se leyeron {count} variantes");
}
