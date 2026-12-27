//! Property of #113 in the UI: the version requirements of a diagnostic are translated
//! without touching the text of the predicates. Before, the Spanish text was split looking
//! for « o », and a predicate with « o » inside broke.
use lcore::doctor::metadata::{self, JarMeta, MetaFormat, ModMeta, Rule, Target};
use lcore::doctor::{Diagnosis, DoctorReport};
use lcore::instance::LoaderKind;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::{doctor::Report, i18n};

/// Fixed seed and no persistence, so CI is deterministic.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Free-text predicates: with « o » inside, without spaces at the edges, without `||` (the
/// separator) and not being `*` (which means "any version").
fn predicate() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("1.0 o 2.0".to_owned()),
        Just("o".to_owned()),
        Just("a o b o c".to_owned()),
        Just("1.20.1 or 1.20.2".to_owned()),
        "[a-z0-9.]{1,8} o [a-z0-9.]{1,8}",
        "[a-z0-9.<>=~^ ]{1,12}",
        "\\PC{1,12}",
    ]
    .prop_filter("sin separador ni bordes", |s| {
        !s.contains("||") && s.trim() == s && !s.is_empty() && s != "*"
    })
}

/// Predicates that neither version `1.0` of the present mod nor the instance meets.
fn false_predicate() -> impl Strategy<Value = String> {
    prop::sample::select(&["1.20.1", ">=2", "<1", "0.x", "2.0.0"][..]).prop_map(str::to_owned)
}

fn mod_with(id: &str, depends: Vec<Rule>) -> JarMeta {
    JarMeta::Mods {
        mods: vec![ModMeta {
            file: format!("{id}.jar"),
            enabled: true,
            format: MetaFormat::Fabric,
            id: id.into(),
            version: "1.0".into(),
            name: None,
            provides: vec![],
            depends,
            breaks: vec![],
            conflicts: vec![],
            nested: vec![],
        }],
        packages: vec![],
    }
}

fn informe(diagnoses: Vec<Diagnosis>) -> DoctorReport {
    DoctorReport {
        healthy: false,
        diagnoses,
        crash_excerpt: None,
        crash_report_path: None,
    }
}

/// What must be seen: «cualquier versión» (any version) with no predicates and, otherwise,
/// the literal predicates joined by the word «o» (or) of the language.
fn visto(lang: &str, preds: &[String]) -> String {
    if preds.is_empty() {
        i18n::text(lang, "doctorExpectedAny")
    } else {
        preds.join(&format!(" {} ", i18n::text(lang, "doctorExpectedOr")))
    }
}

fn explicacion(report: &DoctorReport, lang: &str) -> String {
    let local = Report::localized(report, lang);
    assert_eq!(local.diagnoses.len(), 1);
    local.diagnoses[0].explanation.clone()
}

proptest! {
    #![proptest_config(config(128))]

    /// #113: in each language, the requirement shown by the notice of a missing dependency and
    /// that of a wrong version (of the platform or of another mod) are the literal predicates
    /// with the language's «o», or «cualquier versión» if there are none.
    #[test]
    fn los_requisitos_se_traducen_sin_romper_los_predicados(
        free in prop::collection::vec(predicate(), 0..4),
        falses in prop::collection::vec(false_predicate(), 1..4),
        platform in any::<bool>(),
    ) {
        let t = Target { mc: "1.21.1", loader: LoaderKind::Fabric, loader_version: Some("0.16.0") };

        // A dependency with those requirements is missing.
        let dep = Rule { id: "ausente".into(), versions: free.clone(), maven: false };
        let ds = metadata::check(&[mod_with("a", vec![dep])], &t, &[]);
        prop_assert_eq!(ds.len(), 1, "{:?}", ds);
        let report = informe(ds);
        for lang in i18n::LANGS {
            let text = explicacion(&report, lang);
            let want = format!("({})", visto(lang, &free));
            prop_assert!(text.contains(&want), "{lang}: {text:?} sin {want:?}");
        }

        // Wrong version, of the platform or of another present mod.
        let id = if platform { "minecraft" } else { "c" };
        let dep = Rule { id: id.into(), versions: falses.clone(), maven: false };
        let ds = metadata::check(&[mod_with("d", vec![dep]), mod_with("c", vec![])], &t, &[]);
        prop_assert_eq!(ds.len(), 1, "{:?}", ds);
        let report = informe(ds);
        for lang in i18n::LANGS {
            let text = explicacion(&report, lang);
            let want = visto(lang, &falses);
            prop_assert!(text.contains(&want), "{lang}: {text:?} sin {want:?}");
        }
    }
}
