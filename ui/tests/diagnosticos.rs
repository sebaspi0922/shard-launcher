//! The diagnostic types come from the core. The simple signatures, the pairs and the type
//! chosen by loader are also checked.
use shard_ui::{arb, i18n};
use std::collections::BTreeSet;

fn prefix(kind: &str) -> String {
    let mut key = String::from("diag");
    for word in kind.split(['_', '-']) {
        let mut chars = word.chars();
        key.extend(chars.next().unwrap().to_uppercase());
        key.push_str(chars.as_str());
    }
    key
}

#[test]
fn catalogo_del_doctor() {
    let mut kinds = BTreeSet::new();
    let mut params = std::collections::BTreeMap::<String, BTreeSet<String>>::new();
    let doctor = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/src/doctor");
    for file in std::fs::read_dir(doctor).unwrap() {
        let path = file.unwrap().path();
        if !path.is_file() || path.ends_with("tests.rs") {
            continue;
        }
        let src = std::fs::read_to_string(path).unwrap();
        for call in ["Diagnosis::new(", "\n    add("] {
            for rest in src.split(call).skip(1) {
                let arg = rest.trim_start().split(',').next().unwrap();
                if arg == "kind" {
                    continue;
                }
                let kind = arg.trim_matches('"').to_owned();
                kinds.insert(kind.clone());
                let keys = params.entry(kind).or_default();
                let body = rest
                    .split("Diagnosis::new(")
                    .next()
                    .unwrap()
                    .split("\n}")
                    .next()
                    .unwrap();
                for param in body.split(".param(").skip(1) {
                    keys.insert(param.trim_start().split('"').nth(1).unwrap().to_owned());
                }
            }
        }
        for lit in src
            .lines()
            .map(|s| s.trim().trim_end_matches(',').trim_matches('"'))
        {
            if lit.starts_with("incompatible_pair_")
                || lit.ends_with("_dependency_version_mismatch")
            {
                kinds.insert(lit.to_owned());
            }
        }
    }
    // Parameters of the indirect constructors and of the culprit field.
    for (kind, name) in [
        ("bad_jvm_flag", "flag"),
        ("world_tick_crash_known", "entity"),
        ("java_version_mismatch", "mod_file"),
        ("java_version_mismatch", "required_by"),
        ("forge_dependency_version_mismatch", "dependency"),
    ] {
        params.entry(kind.into()).or_default().insert(name.into());
    }
    for kind in kinds.iter().filter(|k| k.starts_with("incompatible_pair_")) {
        params
            .entry(kind.clone())
            .or_default()
            .insert("mods".into());
    }
    for lang in i18n::LANGS {
        for kind in &kinds {
            for suffix in ["Title", "Body"] {
                let key = format!("{}{suffix}", prefix(kind));
                assert_ne!(i18n::text(lang, &key), key, "falta {key} en {lang}");
            }
        }
        for (kind, expected) in [
            ("bisect_fails_without_mods", ""),
            ("unknown_crash", ""),
            ("java_version_mismatch", ""),
            ("java_version_mismatch_required", "required"),
            ("java_version_mismatch_required_by", "required required_by"),
            ("java_version_mismatch_tool", ""),
            ("java_version_mismatch_flag", "flag"),
            ("java_version_mismatch_mod", "mod_file required"),
            ("java_version_mismatch_only", "only_for required"),
            ("loader_too_old", "actual expected loader required_by"),
            ("loader_too_old_class", "actual required_by"),
            ("corrupted_config", "file"),
            ("corrupted_world", "world"),
            ("mod_needs_newer_opengl", "mod_file needs"),
            ("reserve_space_failed", "current"),
            ("out_of_memory", "current"),
            ("out_of_memory_native", ""),
            ("bad_jvm_flag", ""),
            ("bad_jvm_flag_arg", "flag"),
            ("bad_jvm_flag_unknown", ""),
            ("bad_jvm_flag_no_custom_args", ""),
            ("mixin_crash_known", "mod_id"),
            ("mixin_crash_unknown", ""),
            ("missing_dependency", ""),
            ("missing_dependency_list", "dependencies"),
            ("missing_dependency_by", "dependency expected required_by"),
            ("dependency_renamed", "dependency installed required_by"),
            ("dependency_version_mismatch", "dependency"),
            ("forge_dependency_version_mismatch", "dependency"),
            ("dependency_version_mismatch_class", "class mod_file"),
            (
                "dependency_version_mismatch_exact",
                "actual dependency expected",
            ),
            ("duplicate_mods", ""),
            ("duplicate_mods_files", "files mod_id"),
            ("incompatible_mod_set_fabric", ""),
            ("forge_mod_resolution_failed", ""),
            ("corrupted_archive", ""),
            ("corrupted_archive_mod", "mod_file"),
            ("corrupted_options", ""),
            ("corrupted_servers_dat", ""),
            ("session_lock_corrupted", ""),
            ("world_tick_crash_known", "entity"),
            ("world_tick_crash_unknown", ""),
            ("verify_error", ""),
            ("native_driver_crash", "library"),
            ("vanilla_opengl_not_supported", ""),
            ("pixel_format_not_accelerated", ""),
            ("address_already_in_use", ""),
            ("too_many_open_files", ""),
            ("disk_full", ""),
            ("access_denied_writing", ""),
            ("optifine_incompatibility", ""),
            ("loader_install_broken", ""),
            ("wrong_loader_mod", "instance_loader mod_file"),
            ("memory_exceeds_ram", "current total"),
            ("low_memory_for_mods", "current mods"),
            ("incompatible_mods", "actual mod_file other other_file"),
            ("mod_code_crash", "mod_file"),
            ("mod_code_crash_settings", "mod_file"),
            ("block_id_conflict", "mod number other"),
            ("resource_pack_missing", "pack"),
            ("resource_pack_incompatible", "pack"),
            ("shader_pack_missing", "pack"),
            ("shader_newer_than_game", "pack variable"),
            ("bisect_culprit", "files"),
            ("bisect_culprit_pair", "files"),
            ("bisect_inconclusive", "files"),
            ("incompatible_pair_optifine_sodium", "mods"),
            ("incompatible_pair_optifine_iris", "mods"),
            ("incompatible_pair_phosphor_starlight", "mods"),
            ("incompatible_pair_fabricproxy_fabricproxy-lite", "mods"),
        ] {
            let mut args = BTreeSet::new();
            for suffix in ["Title", "Body"] {
                let key = format!("{}{suffix}", prefix(kind));
                let text = i18n::text(lang, &key);
                assert_ne!(text, key, "{lang}: {key}");
                args.extend(arb::arg_order(&text).unwrap());
            }
            assert_eq!(
                args,
                expected.split_whitespace().map(str::to_owned).collect(),
                "{lang}: {kind}"
            );
            let base = kinds
                .iter()
                .filter(|k| kind.starts_with(k.as_str()))
                .max_by_key(|k| k.len())
                .unwrap();
            for arg in args {
                assert!(
                    params[base].contains(&arg),
                    "el núcleo no da {arg} para {kind}"
                );
            }
        }
    }
}

#[test]
fn plan_sin_red_con_el_nucleo_real() {
    use shard_ui::{doctor::Plan, fixtures};
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let core = lcore::Core::open(lcore::Options {
            data_dir: Some(dir.path().to_owned()),
            offline: true,
            secrets: Some(std::sync::Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        })
        .await
        .unwrap();
        fixtures::seed(&core).await.unwrap();
        let logs = core.instance_game_dir("survival-amigos").unwrap().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("latest.log"),
            "Mod 'Mod Menu' (modmenu) 9.0.0 requires version 0.91.0 or later of fabric-api, which is missing!\nFailed to load options.txt",
        )
        .unwrap();
        let raw = core.identify_and_fix("survival-amigos", false).await.unwrap();
        let json = serde_json::to_string(&raw).unwrap();
        assert!(!json.contains("error_code"));
        let plan = Plan::localized(&raw, "en");
        let blocked = plan.actions.iter().find(|a| a.error.is_some()).unwrap();
        assert_eq!(blocked.title, "fabric-api is missing");
        assert!(blocked.description.contains("Install fabric-api"));
        assert_eq!(blocked.error.as_deref(), Some("Offline, and what’s needed isn’t cached."));
        let failed = plan.actions.iter().find(|a| a.result.is_some()).unwrap();
        assert_eq!(failed.title, "The game settings are damaged");
        assert_eq!(failed.result, Some((false, i18n::text("en", "errInvalidInput"))));
    });
}

fn informe_con_dependencia(id: &str, versions: &[&str]) -> lcore::doctor::DoctorReport {
    use lcore::doctor::metadata::{self, JarMeta, MetaFormat, ModMeta, Rule, Target};
    use lcore::instance::LoaderKind;

    let target = Target {
        mc: "1.21.4",
        loader: LoaderKind::Fabric,
        loader_version: None,
    };
    let dep = Rule {
        id: id.into(),
        versions: versions.iter().map(|v| v.to_string()).collect(),
        maven: false,
    };
    let mapa = ModMeta {
        file: "mapa.jar".into(),
        enabled: true,
        format: MetaFormat::Fabric,
        id: "mapa".into(),
        version: "1.0".into(),
        name: None,
        provides: vec![],
        depends: vec![dep],
        breaks: vec![],
        conflicts: vec![],
        nested: vec![],
    };
    let jar = JarMeta::Mods {
        mods: vec![mapa],
        packages: vec![],
    };
    let diagnoses = metadata::check(&[jar], &target, &[]);
    assert_eq!(diagnoses.len(), 1);
    lcore::doctor::DoctorReport {
        healthy: false,
        diagnoses,
        crash_excerpt: None,
        crash_report_path: None,
    }
}

#[test]
fn dependencia_sin_restriccion_de_version() {
    use shard_ui::doctor::Report;

    let report = informe_con_dependencia("base", &[]);
    let d = &report.diagnoses[0];
    assert_eq!(
        d.explanation,
        "'mapa' needs 'base' (any version) and it is not installed."
    );
    assert_eq!(d.params["expected"], "*");
    assert!(
        Report::localized(&report, "es").diagnoses[0]
            .explanation
            .contains("base (cualquier versión)")
    );
    assert!(
        Report::localized(&report, "en").diagnoses[0]
            .explanation
            .contains("base (any version)")
    );
}

/// Without a known cause, the explanation says what to try, in the language of the interface.
#[test]
fn an_unknown_cause_comes_with_what_to_try() {
    use lcore::doctor::{DoctorInput, DoctorReport, ModFile, analyze};
    use shard_ui::doctor::Report;

    let explain = |last_added: &[&str], lang: &str| {
        let diagnoses = analyze(&DoctorInput {
            crash_text: Some("---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.IllegalStateException: nope\n\tat net.minecraft.class_310.<init>(class_310.java:1)\n".into()),
            mods: ["sodium.jar", "lithium.jar"]
                .map(|f| ModFile { file_name: f.into(), enabled: true })
                .into(),
            last_added: last_added.iter().map(|f| (*f).to_owned()).collect(),
            ..DoctorInput::default()
        });
        assert_eq!(diagnoses[0].fix, None);
        let report = DoctorReport {
            healthy: false,
            diagnoses,
            crash_excerpt: None,
            crash_report_path: None,
        };
        Report::localized(&report, lang).diagnoses[0]
            .explanation
            .clone()
    };
    assert_eq!(
        explain(&["lithium.jar"], "es"),
        "El Doctor no reconoce la causa. Prueba esto: desactiva lo último que añadiste (lithium.jar) y vuelve a jugar. Si el juego abre, era eso."
    );
    assert_eq!(
        explain(&["lithium.jar"], "en"),
        "The doctor does not recognize the cause. Try this: disable the last you added (lithium.jar) and play again. If the game opens, that was it."
    );
    assert!(explain(&[], "es").contains("la mitad de tus mods"));
    assert!(explain(&[], "en").contains("half of your mods"));
}

#[test]
fn la_linea_del_log_llega_a_la_interfaz() {
    use lcore::doctor::Evidence;
    use shard_ui::doctor::Report;

    let mut report = informe_con_dependencia("base", &[]);
    let line = "[main/ERROR]: mapa requires base";
    report.diagnoses[0].evidence = Some(Evidence {
        source: "latest.log".into(),
        line: 12,
        text: line.into(),
    });
    for lang in i18n::LANGS {
        let d = &Report::localized(&report, lang).diagnoses[0];
        assert_eq!(d.evidence.as_deref(), Some(line));
    }
}

#[test]
fn dependencia_con_versiones_alternativas() {
    use shard_ui::doctor::Report;

    let report = informe_con_dependencia("minecraft", &["1.20.1", "1.20.2"]);
    let d = &report.diagnoses[0];
    assert_eq!(
        d.explanation,
        "'mapa' (mapa.jar) asks for Minecraft 1.20.1 or 1.20.2 and the instance has 1.21.4. Download the right version or disable it."
    );
    assert_eq!(d.params["expected"], "1.20.1 || 1.20.2");
    assert!(
        Report::localized(&report, "es").diagnoses[0]
            .explanation
            .contains("1.20.1 o 1.20.2")
    );
    assert!(
        Report::localized(&report, "en").diagnoses[0]
            .explanation
            .contains("1.20.1 or 1.20.2")
    );
}

/// Fabric, Quilt and Forge write in English the version that a mod asks for, and the Spanish
/// explanation said «Se necesita la versión any 0.8.x version».
#[test]
fn the_required_version_is_in_the_language_of_the_interface() {
    use lcore::doctor::{DoctorInput, DoctorReport, analyze};
    use shard_ui::doctor::Report;

    let explain = |asked: &str, lang: &str| {
        let log = format!(
            "[main/ERROR]: Incompatible mods found!\n\t - Mod 'Iris' (iris) 1.8.8 requires {asked} of mod 'Sodium' (sodium), but only the wrong version is present: 0.5.13!\n"
        );
        let report = DoctorReport {
            healthy: false,
            diagnoses: analyze(&DoctorInput {
                log_tail: Some(log),
                ..DoctorInput::default()
            }),
            crash_excerpt: None,
            crash_report_path: None,
        };
        Report::localized(&report, lang).diagnoses[0]
            .explanation
            .clone()
    };
    for (asked, es, en) in [
        ("any 0.8.x version", "0.8.x", "0.8.x"),
        ("version 0.6.9", "0.6.9", "0.6.9"),
        (
            "version 0.6.9 or later",
            "0.6.9 o posterior",
            "0.6.9 or later",
        ),
        (
            "version 0.6.9 or earlier",
            "0.6.9 o anterior",
            "0.6.9 or earlier",
        ),
        ("any version after 0.6", "posterior a 0.6", "later than 0.6"),
        (
            "any version before 0.7",
            "anterior a 0.7",
            "earlier than 0.7",
        ),
        (
            "any version between 0.6 (inclusive) and 0.7 (exclusive)",
            "0.6 o posterior y anterior a 0.7",
            "0.6 or later and earlier than 0.7",
        ),
        (
            "any 0.6.x version, version 0.7.1 or version 0.8 or later",
            "0.6.x, 0.7.1 o 0.8 o posterior",
            "0.6.x, 0.7.1 or 0.8 or later",
        ),
        (
            "at least version 0.6 or any newer version",
            "0.6 o posterior",
            "0.6 or later",
        ),
        ("version [0.6.0, ∞)", "0.6.0 o posterior", "0.6.0 or later"),
        (
            "version (0.6.0, 0.7.0)",
            "posterior a 0.6.0 y anterior a 0.7.0",
            "later than 0.6.0 and earlier than 0.7.0",
        ),
        // A range, or a sentence that is not known, stays as it is.
        (">=0.6 <0.7", ">=0.6 <0.7", ">=0.6 <0.7"),
        (
            "some other version",
            "some other version",
            "some other version",
        ),
    ] {
        assert_eq!(
            explain(asked, "es"),
            format!("La instancia tiene sodium 0.5.13. Se necesita la versión {es}.")
        );
        assert_eq!(
            explain(asked, "en"),
            format!("sodium 0.5.13 is installed. The required version is {en}.")
        );
    }
}

/// Forge and NeoForge, with the colors of their messages too.
#[test]
fn the_version_that_forge_asks_for_is_in_the_language_of_the_interface() {
    use lcore::doctor::{DoctorInput, DoctorReport, analyze};
    use shard_ui::doctor::Report;

    for (asked, es, en) in [
        (
            "0.6.10 or above, and below 1.0.0",
            "0.6.10 o posterior y anterior a 1.0.0",
            "0.6.10 or later and earlier than 1.0.0",
        ),
        (
            "§o0.6.10 or above§r",
            "0.6.10 o posterior",
            "0.6.10 or later",
        ),
        (
            "between 1.19 and 1.19.2 (inclusive)",
            "1.19 o posterior y 1.19.2 o anterior",
            "1.19 or later and 1.19.2 or earlier",
        ),
    ] {
        let mut diagnoses = analyze(&DoctorInput {
            log_tail: Some(format!(
                "\tFailure message: Mod jei requires mezz_config {asked}\n\t\tCurrently, mezz_config is not installed\n"
            )),
            ..DoctorInput::default()
        });
        // Without the list, the text is the one that names the version.
        diagnoses[0].params.remove("dependencies");
        let report = DoctorReport {
            healthy: false,
            diagnoses,
            crash_excerpt: None,
            crash_report_path: None,
        };
        for (lang, want) in [("es", es), ("en", en)] {
            let got = &Report::localized(&report, lang).diagnoses[0].explanation;
            assert!(got.contains(&format!("mezz_config ({want})")), "{got}");
        }
    }
}
