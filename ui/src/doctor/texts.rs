//! The type is stable, but the same diagnosis can have different explanations depending
//! on the data the core was able to gather.
use super::versions;
use crate::i18n;
use lcore::doctor::{Diagnosis, PlannedAction};

// In these two signatures the data already comes in the field that identifies the
// culprit. Only the catalog needs to give it a name when interpolating it.
fn param<'a>(d: &'a Diagnosis, name: &str) -> Option<&'a str> {
    match (d.kind.as_str(), name) {
        ("bad_jvm_flag", "flag") | ("world_tick_crash_known", "entity") => d.culprit.as_deref(),
        _ => d.params.get(name).map(String::as_str),
    }
}

fn variant(d: &Diagnosis) -> &str {
    let has = |key| param(d, key).is_some();
    match d.kind.as_str() {
        "java_version_mismatch" if has("mod_file") && has("required") => {
            "java_version_mismatch_mod"
        }
        "java_version_mismatch" if has("only_for") => "java_version_mismatch_only",
        "java_version_mismatch" if has("class_file_major") => "java_version_mismatch_tool",
        "java_version_mismatch" if has("flag") => "java_version_mismatch_flag",
        "java_version_mismatch" if has("required") && has("required_by") => {
            "java_version_mismatch_required_by"
        }
        "java_version_mismatch" if has("required") => "java_version_mismatch_required",
        "out_of_memory" if param(d, "scope") == Some("native") => "out_of_memory_native",
        "bad_jvm_flag"
            if param(d, "flag").is_some_and(|f| !f.to_ascii_lowercase().starts_with("-xmx")) =>
        {
            "bad_jvm_flag_arg"
        }
        // Only one is missing: who asks for it says more than a list.
        "missing_dependency"
            if has("required_by")
                && has("dependency")
                && has("expected")
                && param(d, "dependencies").is_none_or(|s| !s.contains(", ")) =>
        {
            "missing_dependency_by"
        }
        "missing_dependency" if has("dependencies") => "missing_dependency_list",
        "dependency_version_mismatch" if has("class") => "dependency_version_mismatch_class",
        "dependency_version_mismatch" if has("expected") && has("actual") => {
            "dependency_version_mismatch_exact"
        }
        "loader_too_old" if has("class") => "loader_too_old_class",
        "mod_code_crash" if has("settings") => "mod_code_crash_settings",
        "duplicate_mods" if has("files") && has("mod_id") => "duplicate_mods_files",
        "corrupted_archive" if has("mod_file") => "corrupted_archive_mod",
        "bisect_culprit" if param(d, "files").is_some_and(|s| s.contains(", ")) => {
            "bisect_culprit_pair"
        }
        kind => kind,
    }
}

// Interpolate only once. A file name can contain braces.
fn render(template: &str, value: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut parts = template.split('{');
    let mut out = parts.next()?.to_owned();
    for part in parts {
        let (name, rest) = part.split_once('}')?;
        out.push_str(&value(name)?);
        out.push_str(rest);
    }
    Some(out)
}

pub(super) fn diagnosis(lang: &str, d: &Diagnosis) -> (String, String) {
    let mut prefix = String::from("diag");
    for word in variant(d).split(['_', '-']) {
        let mut chars = word.chars();
        if let Some(c) = chars.next() {
            prefix.extend(c.to_uppercase());
            prefix.push_str(chars.as_str());
        }
    }
    let tr = |suffix, fallback: &str| {
        let key = format!("{prefix}{suffix}");
        let template = i18n::text(lang, &key);
        if template == key {
            return fallback.to_owned();
        }
        render(&template, |name| {
            let value = param(d, name)?;
            Some(match (name, value) {
                ("expected", "*") => i18n::text(lang, "doctorExpectedAny"),
                ("expected", s) if s.contains("||") => {
                    let or = i18n::text(lang, "doctorExpectedOr");
                    s.split("||")
                        .map(str::trim)
                        .collect::<Vec<_>>()
                        .join(&format!(" {or} "))
                }
                ("expected", s) => versions::translate(lang, s).unwrap_or_else(|| s.to_owned()),
                _ => value.to_owned(),
            })
        })
        .unwrap_or_else(|| fallback.to_owned())
    };
    let mut body = tr("Body", &d.explanation);
    // What to try when the cause is not known. The text of the core already has it.
    if body != d.explanation {
        let next = match (param(d, "last_added"), param(d, "halve")) {
            (Some(files), _) => i18n::text(lang, "doctorNextRecent").replace("{last_added}", files),
            (None, Some(_)) => i18n::text(lang, "doctorNextHalf"),
            (None, None) => String::new(),
        };
        if !next.is_empty() {
            body = format!("{body} {next}");
        }
    }
    (tr("Title", &d.title), body)
}

pub(super) fn description(lang: &str, a: &PlannedAction) -> String {
    if a.changes.is_empty() {
        return super::fix_text(lang, &a.fix, false);
    }
    a.changes
        .iter()
        .map(|c| {
            if let Some(old) = &c.replaces {
                return format!("{old} → {} ({})", c.file, c.version_number);
            }
            render(&i18n::text(lang, "doctorPlanInstall"), |key| match key {
                "file" => Some(c.file.clone()),
                "version" => Some(c.version_number.clone()),
                _ => None,
            })
            .unwrap_or_else(|| c.describe())
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod propiedades {
    use std::collections::BTreeMap;

    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    use super::render;

    fn config(cases: u32) -> Config {
        Config {
            cases,
            rng_seed: RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Config::default()
        }
    }

    /// A piece of template: text without `{` (it may carry `}`) or a placeholder.
    #[derive(Clone, Debug)]
    enum Trozo {
        Texto(String),
        Marca(&'static str),
    }

    fn plantilla() -> impl Strategy<Value = Vec<Trozo>> {
        let trozo = prop_oneof![
            "[^{]{0,6}".prop_map(Trozo::Texto),
            prop::sample::select(vec!["a", "b", "c", "z"]).prop_map(Trozo::Marca),
        ];
        prop::collection::vec(trozo, 0..6)
    }

    /// Values with braces and with template placeholders: they are not reinterpreted.
    fn valor() -> impl Strategy<Value = String> {
        prop_oneof![
            "\\PC{0,8}",
            "[{}ab ]{0,8}",
            Just("{b}".to_owned()),
            Just("{a}{b}{c}".to_owned()),
            Just("{".to_owned()),
            Just("}".to_owned()),
        ]
    }

    fn valores() -> impl Strategy<Value = BTreeMap<String, String>> {
        prop::collection::btree_map(
            prop::sample::select(vec!["a", "b", "c"]).prop_map(str::to_owned),
            valor(),
            3,
        )
    }

    proptest! {
        #![proptest_config(config(512))]

        /// Each placeholder is replaced only once by its value as is; if there is one without a
        /// value, there is no text (the caller falls back to the core's).
        #[test]
        fn render_pone_cada_valor_una_vez_y_sin_reinterpretarlo(trozos in plantilla(), vals in valores()) {
            let texto: String = trozos
                .iter()
                .map(|t| match t {
                    Trozo::Texto(s) => s.clone(),
                    Trozo::Marca(n) => format!("{{{n}}}"),
                })
                .collect();
            let esperado = trozos
                .iter()
                .map(|t| match t {
                    Trozo::Texto(s) => Some(s.as_str()),
                    Trozo::Marca(n) => vals.get(*n).map(String::as_str),
                })
                .collect::<Option<String>>();
            prop_assert_eq!(render(&texto, |n| vals.get(n).cloned()), esperado);
        }

        /// A brace that is not closed is not interpolated: neither half a text nor a panic.
        #[test]
        fn render_con_una_llave_sin_cerrar_no_da_texto(
            antes in "[^{]{0,6}",
            nombre in prop_oneof![prop::sample::select(vec!["a", "b", "c", "z"]).prop_map(str::to_owned), "[^{}]{0,6}"],
            vals in valores(),
        ) {
            let texto = format!("{antes}{{{nombre}");
            prop_assert_eq!(render(&texto, |n| vals.get(n).cloned()), None);
        }
    }
}
