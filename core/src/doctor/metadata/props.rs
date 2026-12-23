//! Properties of metadata reading: no jar or manifest, however odd, makes the doctor
//! panic.

use std::io::Cursor;

use proptest::prelude::*;
use serde_json::{Value, json};

use super::tests::jar;
use super::*;
use crate::proptest_util::{config, json_object_with, json_value, weird_string};

const FABRIC_KEYS: &[&str] = &[
    "id",
    "version",
    "name",
    "provides",
    "depends",
    "breaks",
    "conflicts",
    "jars",
];
const QUILT_KEYS: &[&str] = &[
    "id", "version", "metadata", "provides", "depends", "breaks", "jars",
];

fn target(mc: &str) -> Target<'_> {
    Target {
        mc,
        loader: LoaderKind::Fabric,
        loader_version: Some("0.16.0"),
    }
}

/// A `mods.toml` with values of any type where strings are expected.
fn mods_toml() -> impl Strategy<Value = String> {
    let value = prop_oneof![
        weird_string().prop_map(|s| toml::Value::String(s).to_string()),
        any::<i64>().prop_map(|n| n.to_string()),
        any::<bool>().prop_map(|b| b.to_string()),
        Just("[]".to_owned()),
        Just("{}".to_owned()),
        Just("1979-05-27T07:32:00Z".to_owned()),
    ];
    (
        prop::collection::vec(
            (
                prop::sample::select(&["modId", "version", "displayName"][..]),
                value.clone(),
            ),
            0..4,
        ),
        prop::collection::vec(
            (
                prop::sample::select(&["modId", "versionRange", "type", "side", "mandatory"][..]),
                value,
            ),
            0..6,
        ),
        weird_string(),
    )
        .prop_map(|(m, d, id)| {
            let id = toml::Value::String(id).to_string();
            let mut s = format!("[[mods]]\nmodId={id}\n");
            for (k, v) in m {
                s.push_str(&format!("[[mods]]\n{k}={v}\n"));
            }
            s.push_str(&format!("[[dependencies.{id}]]\n"));
            for (k, v) in d {
                s.push_str(&format!("{k}={v}\n"));
            }
            s
        })
}

proptest! {
    #![proptest_config(config(256))]

    #[test]
    fn textos_cualquiera(text in "\\PC{0,200}") {
        let _ = parse_fabric(&text, &mut Budget::new());
        let _ = parse_quilt(&text, &mut Budget::new());
        for format in [MetaFormat::Forge, MetaFormat::NeoForge] {
            let _ = parse_mods_toml(&text, format, Some(&text), &mut Budget::new());
        }
    }

    #[test]
    fn fabric_con_valores_raros(mut v in json_object_with(FABRIC_KEYS), id in weird_string(), version in weird_string()) {
        let _ = parse_fabric(&v.to_string(), &mut Budget::new());
        v["id"] = Value::String(id);
        let parsed = parse_fabric(&v.to_string(), &mut Budget::new());
        prop_assert!(parsed.is_some());
        let (m, _) = parsed.unwrap();
        // Checking cannot panic with anything that was read.
        let jars = vec![JarMeta::Mods { mods: vec![m], packages: Vec::new(), forge_era: Default::default() }];
        let _ = check(&jars, &target(&version), &[]);
    }

    #[test]
    fn quilt_con_valores_raros(mut q in json_object_with(QUILT_KEYS), id in weird_string()) {
        let _ = parse_quilt(&json!({"quilt_loader": q}).to_string(), &mut Budget::new());
        q["id"] = Value::String(id);
        let parsed = parse_quilt(&json!({"quilt_loader": q}).to_string(), &mut Budget::new());
        prop_assert!(parsed.is_some());
    }

    #[test]
    fn mods_toml_con_valores_raros(text in mods_toml(), manifest in weird_string()) {
        for format in [MetaFormat::Forge, MetaFormat::NeoForge] {
            let mods = parse_mods_toml(&text, format, Some(&manifest), &mut Budget::new());
            let jars = vec![JarMeta::Mods { mods, packages: Vec::new(), forge_era: Default::default() }];
            let _ = check(&jars, &target("1.20.1"), &[]);
        }
    }

    #[test]
    fn bytes_cualquiera_no_son_un_jar(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = read_archive(Cursor::new(bytes), "x.jar", true);
    }

    /// Jar with any metadata and nested jars that point anywhere.
    #[test]
    fn jars_con_metadatos_raros(
        fabric in json_value(),
        jarjar in json_value(),
        manifest in "\\PC{0,64}",
        names in prop::collection::btree_set(weird_string(), 0..4),
    ) {
        let fabric = fabric.to_string();
        let jarjar = jarjar.to_string();
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("fabric.mod.json", fabric.as_bytes()),
            ("META-INF/jarjar/metadata.json", jarjar.as_bytes()),
            ("META-INF/MANIFEST.MF", manifest.as_bytes()),
        ];
        for n in names.iter().filter(|n| !n.is_empty() && !n.contains("META-INF") && *n != "fabric.mod.json") {
            entries.push((n.as_str(), b"PK\x03\x04"));
        }
        let _ = read_archive(Cursor::new(jar(&entries)), "x.jar", true);
    }

    /// Copies of a mod: the result does not depend on the order and it is not proposed to
    /// remove the newest one.
    #[test]
    fn duplicados_sin_depender_del_orden(
        versions in prop::collection::vec(
            prop_oneof!["[0-9]{1,2}(\\.[0-9]{1,2}){0,2}", "[a-z]{1,4}"], 2..5),
        rotate in 0usize..5,
    ) {
        let jars: Vec<JarMeta> = versions
            .iter()
            .enumerate()
            .map(|(i, v)| copy(&format!("m{}.jar", (i * 7) % 10), v))
            .collect();
        let mut rotated = jars.clone();
        rotated.rotate_left(rotate % jars.len());
        // It is never proposed to remove the copy with the highest version.
        let parsed: Vec<_> = versions.iter().map(|v| Version::parse(v)).collect();
        if let Some(max) = parsed.iter().flatten().max() {
            let newest: Vec<String> = parsed
                .iter()
                .enumerate()
                .filter(|(_, v)| v.as_ref() == Some(max))
                .map(|(i, _)| format!("m{}.jar", (i * 7) % 10))
                .collect();
            let ds = check(&jars, &target("1.20.1"), &[]);
            if let Some(FixAction::DisableMod { file_name }) = &ds[0].fix
                && newest.len() == 1
            {
                prop_assert_ne!(file_name, &newest[0]);
            }
        }
        let mut reversed = jars.clone();
        reversed.reverse();
        let base = check(&jars, &target("1.20.1"), &[]);
        prop_assert_eq!(&base, &check(&rotated, &target("1.20.1"), &[]));
        prop_assert_eq!(&base, &check(&reversed, &target("1.20.1"), &[]));
    }
}

fn copy(file: &str, version: &str) -> JarMeta {
    read_archive(
        Cursor::new(jar(&[(
            "fabric.mod.json",
            json!({"id": "m", "version": version})
                .to_string()
                .as_bytes(),
        )])),
        file,
        true,
    )
}

#[test]
fn duplicados_con_una_version_ilegible() {
    // The unreadable one was compared by file name and the others by version: the order
    // was not total and it was proposed to remove the newest copy.
    let jars = [
        copy("a.jar", "0.16.0"),
        copy("b.jar", "rara"),
        copy("c.jar", "0.15.0"),
    ];
    let ds = check(&jars, &target("1.20.1"), &[]);
    assert_eq!(
        ds[0].fix,
        Some(FixAction::DisableMod {
            file_name: "b.jar".into()
        })
    );
}

/// Anidamiento enorme: ni JSON ni TOML pueden desbordar la pila.
#[test]
fn anidamiento_profundo() {
    let deep = 100_000;
    let json = format!("{}{}", "[".repeat(deep), "]".repeat(deep));
    assert!(parse_fabric(&json, &mut Budget::new()).is_none());
    assert!(parse_quilt(&json, &mut Budget::new()).is_none());
    let toml_arrays = format!("a = {}{}", "[".repeat(deep), "]".repeat(deep));
    let toml_tables = format!("a = {}{}", "{b = ".repeat(deep), "}".repeat(deep));
    for text in [toml_arrays, toml_tables] {
        assert!(parse_mods_toml(&text, MetaFormat::Forge, None, &mut Budget::new()).is_empty());
    }
}
