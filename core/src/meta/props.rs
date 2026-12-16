//! Propiedades de los JSON de versión: reglas, librerías y argumentos.

use proptest::prelude::*;
use serde_json::Value;

use super::library::{Coordinate, Library};
use super::rules::{Arch, Features, Os, OsRule, Platform, Rule, RuleAction, rules_allow};
use super::version::VersionInfo;
use crate::paths::safe_join;
use crate::proptest_util::{config, json_object_with, json_value, weird_string};

fn platform() -> impl Strategy<Value = Platform> {
    (
        prop::sample::select(&[Os::Linux, Os::Windows, Os::Osx][..]),
        prop::sample::select(&[Arch::X86_64, Arch::X86, Arch::Aarch64][..]),
        prop_oneof!["", "10\\.[0-9]{1,2}(\\.[0-9])?", "\\PC{0,8}"],
    )
        .prop_map(|(os, arch, os_version)| Platform {
            os,
            arch,
            os_version,
        })
}

fn features() -> impl Strategy<Value = Features> {
    prop::collection::btree_map(
        prop::sample::select(&["is_demo_user", "has_custom_resolution", "x"][..])
            .prop_map(str::to_owned),
        any::<bool>(),
        0..3,
    )
}

fn rule() -> impl Strategy<Value = Rule> {
    let os = (
        prop::option::of(prop_oneof![
            prop::sample::select(&["linux", "windows", "osx", "macos"][..]).prop_map(str::to_owned),
            weird_string(),
        ]),
        prop::option::of(prop_oneof![
            prop::sample::select(&["x86", "x86_64", "amd64", "arm64", "aarch64"][..])
                .prop_map(str::to_owned),
            weird_string(),
        ]),
        // Expresiones regulares válidas, rotas y enormes.
        prop::option::of(prop_oneof![
            Just("^10\\.5\\.\\d$".to_owned()),
            Just("(".to_owned()),
            Just("a{1000}{1000}".to_owned()),
            weird_string(),
        ]),
    )
        .prop_map(|(name, arch, version)| OsRule {
            name,
            arch,
            version,
        });
    (
        prop::sample::select(&[RuleAction::Allow, RuleAction::Disallow][..]),
        prop::option::of(os),
        prop::option::of(features()),
    )
        .prop_map(|(action, os, features)| Rule {
            action,
            os,
            features,
        })
}

/// Nombre canónico de lo que los JSON escriben de dos formas.
fn canonical(rule: &Rule) -> Rule {
    let mut r = rule.clone();
    if let Some(os) = &mut r.os {
        if os.name.as_deref() == Some("macos") {
            os.name = Some("osx".into());
        }
        os.arch = os.arch.take().map(|a| match a.as_str() {
            "amd64" => "x86_64".into(),
            "arm64" => "aarch64".into(),
            _ => a,
        });
    }
    r
}

fn library() -> impl Strategy<Value = Library> {
    (
        prop_oneof![
            "[a-z.]{1,8}:[a-z0-9_-]{1,8}:[0-9.]{1,6}(:[a-z0-9${}-]{1,10})?(@[a-z]{1,3})?",
            weird_string(),
        ],
        prop::option::of(prop::collection::vec(rule(), 0..3)),
        prop::option::of(prop::collection::btree_map(
            prop::sample::select(&["linux", "windows", "osx", "x"][..]).prop_map(str::to_owned),
            prop_oneof![Just("natives-${arch}".to_owned()), weird_string()],
            0..3,
        )),
        prop::option::of(weird_string()),
        json_object_with(&["artifact", "classifiers"]),
    )
        .prop_map(|(name, rules, natives, url, downloads)| {
            let mut v = serde_json::json!({ "name": name, "downloads": downloads });
            if let Some(r) = rules {
                v["rules"] = serde_json::to_value(r).unwrap();
            }
            if let Some(n) = natives {
                v["natives"] = serde_json::to_value(n).unwrap();
            }
            if let Some(u) = url {
                v["url"] = Value::String(u);
            }
            // Si `downloads` no encaja, la librería sin él.
            serde_json::from_value(v.clone()).unwrap_or_else(|_| {
                v.as_object_mut().unwrap().remove("downloads");
                serde_json::from_value(v).unwrap()
            })
        })
}

proptest! {
    #![proptest_config(config(256))]

    /// Escribir `macos`/`osx`, `amd64`/`x86_64` o `arm64`/`aarch64` da lo mismo,
    /// y una regla que no coincide no cambia el resultado.
    #[test]
    fn reglas_equivalentes(
        rules in prop::collection::vec(rule(), 0..5),
        p in platform(),
        f in features(),
    ) {
        let allowed = rules_allow(&rules, &p, &f);
        prop_assert_eq!(allowed, rules_allow(&rules, &p, &f));
        let canon: Vec<Rule> = rules.iter().map(canonical).collect();
        prop_assert_eq!(allowed, rules_allow(&canon, &p, &f));
        if !rules.is_empty() {
            let mut more = rules.clone();
            more.push(Rule {
                action: RuleAction::Allow,
                os: Some(OsRule { name: Some("no-existe".into()), arch: None, version: None }),
                features: None,
            });
            prop_assert_eq!(allowed, rules_allow(&more, &p, &f));
        }
        // Ida y vuelta por JSON.
        let back: Vec<Rule> = serde_json::from_str(&serde_json::to_string(&rules).unwrap()).unwrap();
        prop_assert_eq!(&back, &rules);
    }

    #[test]
    fn librerias_raras(lib in library(), p in platform(), f in features()) {
        let back: Library = serde_json::from_str(&serde_json::to_string(&lib).unwrap()).unwrap();
        prop_assert_eq!(&back, &lib);
        let _ = lib.dedup_key();
        for r in lib.resolve(&p, &f) {
            // La ruta puede ser mala (la rechaza `safe_join` al instalar), pero no
            // hace entrar en pánico a nadie.
            let _ = safe_join(std::path::Path::new("libs"), &r.path);
        }
    }

    /// Una coordenada se vuelve a leer igual a partir de sus partes.
    #[test]
    fn coordenadas_de_ida_y_vuelta(
        g in "[a-z][a-z.]{0,8}", a in "[a-z0-9_-]{1,8}", v in "[0-9][0-9a-z.+-]{0,6}",
        c in prop::option::of("[a-z0-9_-]{1,8}"), e in prop::option::of("[a-z]{1,3}"),
    ) {
        let mut name = format!("{g}:{a}:{v}");
        if let Some(c) = &c {
            name.push_str(&format!(":{c}"));
        }
        if let Some(e) = &e {
            name.push_str(&format!("@{e}"));
        }
        let coord = Coordinate::parse(&name).unwrap();
        prop_assert_eq!(&coord.group, &g);
        prop_assert_eq!(&coord.classifier, &c);
        let ext = e.unwrap_or_else(|| "jar".into());
        let suffix = format!(".{ext}");
        prop_assert_eq!(&coord.extension, &ext);
        prop_assert!(coord.path().ends_with(&suffix));
    }

    #[test]
    fn coordenadas_cualquiera(name in prop_oneof![weird_string(), "\\PC{0,40}"]) {
        if let Some(c) = Coordinate::parse(&name) {
            let _ = c.path();
        }
    }

    /// JSON de versión con tipos cambiados: o error, o algo que se puede usar.
    #[test]
    fn json_de_version_raro(
        mut v in json_object_with(&[
            "id", "inheritsFrom", "type", "mainClass", "minecraftArguments", "arguments",
            "libraries", "assetIndex", "assets", "downloads", "javaVersion", "releaseTime",
        ]),
        args in prop::collection::vec(json_value(), 0..4),
        p in platform(),
    ) {
        let _ = serde_json::from_value::<VersionInfo>(v.clone());
        v["id"] = Value::String("x".into());
        v["arguments"] = serde_json::json!({ "game": args.clone(), "jvm": args });
        if let Ok(info) = serde_json::from_value::<VersionInfo>(v) {
            let _ = info.java_major();
            for a in info.arguments.iter().flat_map(|a| a.game.iter().chain(&a.jvm)) {
                let _ = a.values(&p, &Features::new());
            }
            let back: VersionInfo =
                serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
            prop_assert_eq!(&back, &info);
            let parent = info.clone();
            let _ = info.merge_onto(parent);
        }
    }
}

#[test]
fn una_os_version_enorme_no_coincide() {
    // Compilarla costaba ~1 s por regla y librería: se descarta por tamaño.
    let r = Rule {
        action: RuleAction::Allow,
        os: Some(OsRule {
            name: None,
            arch: None,
            version: Some("(a+)+".repeat(2000)),
        }),
        features: None,
    };
    let p = Platform {
        os_version: "a".repeat(10_000),
        ..Platform::new(Os::Osx, Arch::Aarch64)
    };
    assert!(!rules_allow(&[r], &p, &Features::new()));
}

/// Regla con `os.version` y la acción dadas.
fn regla_con_version(action: RuleAction, version: &str) -> Rule {
    Rule {
        action,
        os: Some(OsRule {
            name: None,
            arch: None,
            version: Some(version.to_owned()),
        }),
        features: None,
    }
}

fn plataforma(os_version: &str) -> Platform {
    Platform {
        os_version: os_version.to_owned(),
        ..Platform::new(Os::Osx, Arch::Aarch64)
    }
}

proptest! {
    #![proptest_config(config(16))]

    /// Una `os.version` cuya expresión compilada pasa del tope (500 a 2500
    /// repeticiones de un grupo anidado: sin tope compilaba hasta ~1 s y casaba)
    /// no coincide, se resuelva sola o dentro de una regla `disallow`. (El
    /// tiempo no se mide: es lento en una CI cargada y el bug ya se ve por el
    /// resultado.)
    #[test]
    fn una_os_version_gigante_no_coincide(
        unit in prop::sample::select(&["(a+)+", "(a|b)+", "(a|a)+"][..]),
        n in 500usize..2500,
        extra in 0usize..200,
    ) {
        let version = unit.repeat(n);
        let p = plataforma(&"a".repeat(n + extra));
        let allow = rules_allow(&[regla_con_version(RuleAction::Allow, &version)], &p, &Features::new());
        // `allow` suelto: si no coincide queda en "no permitido".
        prop_assert!(!allow, "una regla allow con una expresión gigante se aplicó");
        // Un `disallow` que no coincide no quita lo que el `allow` general permite.
        let rules = [
            Rule { action: RuleAction::Allow, os: None, features: None },
            regla_con_version(RuleAction::Disallow, &version),
        ];
        prop_assert!(rules_allow(&rules, &p, &Features::new()));
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Las expresiones normales siguen funcionando: una versión anclada
    /// coincide con ella misma y no con otra, aunque la del sistema sea larga.
    #[test]
    fn una_os_version_normal_coincide_solo_con_ella(
        v in "\\PC{0,60}",
        other in "\\PC{0,60}",
        pad in 0usize..10_000,
    ) {
        let anclada = format!("^{}$", regex::escape(&v));
        let regla = [regla_con_version(RuleAction::Allow, &anclada)];
        prop_assert!(rules_allow(&regla, &plataforma(&v), &Features::new()));
        if other != v {
            prop_assert!(!rules_allow(&regla, &plataforma(&other), &Features::new()));
        }
        // Sin anclar, una versión del sistema larga también se recorre bien.
        let suelta = [regla_con_version(RuleAction::Allow, &regex::escape(&v))];
        let larga = format!("{}{v}{}", "x".repeat(pad), "y".repeat(pad));
        prop_assert!(rules_allow(&suelta, &plataforma(&larga), &Features::new()));
    }

    /// Texto cualquiera como expresión (también inválido o con repeticiones
    /// enormes): no entra en pánico y, si no compila, la regla `allow` no se aplica.
    #[test]
    fn una_os_version_cualquiera_no_entra_en_panico(
        version in prop_oneof![
            weird_string(),
            "[a-z(){}\\[\\]+*?|\\\\^$.0-9,]{0,24}",
            (1u32..100_000, 1u32..100_000).prop_map(|(m, n)| format!("(a{{{m},{n}}}){{{m},{n}}}")),
        ],
        os_version in "[a-z0-9.()]{0,40}",
    ) {
        let allowed = rules_allow(
            &[regla_con_version(RuleAction::Allow, &version)],
            &plataforma(&os_version),
            &Features::new(),
        );
        // Con un tope de 1 MiB, no el de 10 de `Regex::new`: compilar hasta el
        // tope es lo que cuesta aquí, y a más tope, más cuesta. Lo que no cabe en
        // 1 MiB tampoco cabe en el de la librería, que es menor.
        let compila = regex::RegexBuilder::new(&version)
            .size_limit(1 << 20)
            .build()
            .is_ok();
        if !compila {
            prop_assert!(!allowed);
        }
    }
}
