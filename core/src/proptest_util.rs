//! Configuración común de los tests de propiedades: semilla fija para que CI
//! sea determinista y pocos casos para que no se alargue.

use proptest::test_runner::{Config, RngSeed};

pub mod extraccion;

pub fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

use proptest::prelude::*;
use serde_json::Value;

/// Textos con lo que suele romper parsers: rutas que escapan, NUL, unicode,
/// separadores de Windows y números enormes.
pub fn weird_string() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("..".to_owned()),
        Just("../../x".to_owned()),
        Just("/etc/passwd".to_owned()),
        Just("C:\\Windows\\x".to_owned()),
        Just("a\\..\\..\\b".to_owned()),
        Just("a\0b".to_owned()),
        Just("ñ§é😀\u{202e}".to_owned()),
        Just("99999999999999999999999999".to_owned()),
        Just("${file.jarVersion}".to_owned()),
        "\\PC{0,24}",
        "[a-z0-9./:@\\-\\[\\](),<>=~^*|x ]{0,16}",
    ]
}

/// JSON cualquiera, de profundidad acotada.
pub fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        weird_string().prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 32, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::btree_map(weird_string(), inner, 0..6)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// Un objeto con algunas de estas claves (con valores cualquiera) y otras al azar.
pub fn json_object_with(keys: &'static [&'static str]) -> impl Strategy<Value = Value> {
    (
        prop::collection::vec(
            (prop::sample::select(keys), json_value()),
            0..keys.len() + 1,
        ),
        prop::collection::btree_map(weird_string(), json_value(), 0..3),
    )
        .prop_map(|(known, extra)| {
            let mut obj: serde_json::Map<String, Value> = extra.into_iter().collect();
            for (k, v) in known {
                obj.insert(k.to_owned(), v);
            }
            Value::Object(obj)
        })
}

/// Rutas hechas de trozos peligrosos con `/` o `\`.
pub fn tricky_path() -> impl Strategy<Value = String> {
    let seg = prop_oneof![
        Just(String::new()),
        Just(".".to_owned()),
        Just("..".to_owned()),
        Just("...".to_owned()),
        Just("C:".to_owned()),
        Just("c:..".to_owned()),
        Just("\\\\?\\C:".to_owned()),
        Just("~".to_owned()),
        Just("a\0b".to_owned()),
        "[a-zA-Z0-9 ._-]{1,6}",
        "\\PC{1,4}",
    ];
    (
        prop::collection::vec((seg, prop::sample::select(&["/", "\\", "//"][..])), 0..6),
        any::<bool>(),
    )
        .prop_map(|(parts, abs)| {
            let mut s = if abs { "/".to_owned() } else { String::new() };
            for (seg, sep) in parts {
                s.push_str(&seg);
                s.push_str(sep);
            }
            s.trim_end_matches(['/', '\\']).to_owned()
        })
}
