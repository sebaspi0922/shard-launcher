//! Properties that would have caught already fixed doctor bugs: a mod of another
//! version that dragged in diagnostics (#30), `forge` in NeoForge 1.20.1 (#32),
//! Quilt's `provides` (#54), `type` missing in `neoforge.mods.toml` (#54), the FML
//! compatibility table (#67) and structured version requirements (#113).

use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;
use crate::proptest_util::{config, weird_string};

fn rule(id: &str, versions: &[&str]) -> Rule {
    Rule {
        id: id.into(),
        versions: versions.iter().map(|v| (*v).to_owned()).collect(),
        maven: false,
    }
}

fn jar_of(file: &str, mut m: ModMeta) -> JarMeta {
    m.file = file.into();
    JarMeta::Mods {
        mods: vec![m],
        packages: Vec::new(),
    }
}

fn kinds(ds: &[Diagnosis]) -> Vec<&str> {
    ds.iter().map(|d| d.kind.as_str()).collect()
}

// --- #30: a mod outside the platform does not drag in diagnostics ---------------------------

/// The names that mods can declare (`off` is the one from another version).
const IDS: [&str; 6] = ["m0", "m1", "m2", "m3", "off", "ausente"];
const PREDS: [&str; 5] = ["*", ">=1.1", "<1.1", ">=9", "1.0"];

type Links = Vec<(usize, usize)>;

fn links() -> impl Strategy<Value = Links> {
    prop::collection::vec((0..IDS.len(), 0..PREDS.len()), 0..4)
}

fn rules_from(owner: &str, links: &Links) -> Vec<Rule> {
    links
        .iter()
        .filter(|(i, _)| IDS[*i] != owner)
        .map(|(i, p)| rule(IDS[*i], &[PREDS[*p]]))
        .collect()
}

proptest! {
    #![proptest_config(config(256))]

    /// #30: a mod whose `minecraft` or loader does not meet the Target only produces its
    /// own platform warning; neither it nor what it declares changes the verdict on the
    /// others (as if the jar were not there).
    #[test]
    fn un_mod_fuera_de_plataforma_no_cambia_lo_demas(
        others in prop::collection::vec((links(), links(), links(), 0usize..3), 0..4),
        off_depends in links(),
        off_breaks in links(),
        off_conflicts in links(),
        bad_mc in any::<bool>(),
        bad_loader in any::<bool>(),
        off_provides in any::<bool>(),
    ) {
        let t = Target { mc: "1.21.1", loader: LoaderKind::Fabric, loader_version: Some("0.16.0") };
        let mut jars: Vec<JarMeta> = Vec::new();
        for (i, (deps, brks, cons, v)) in others.iter().enumerate() {
            let id = IDS[i];
            let mut m = new_meta(MetaFormat::Fabric, id, &format!("1.{v}"));
            m.depends = rules_from(id, deps);
            m.breaks = rules_from(id, brks);
            m.conflicts = rules_from(id, cons);
            jars.push(jar_of(&format!("{id}.jar"), m));
        }
        let mut off = new_meta(MetaFormat::Fabric, "off", "1.0");
        off.depends = rules_from("off", &off_depends);
        off.breaks = rules_from("off", &off_breaks);
        off.conflicts = rules_from("off", &off_conflicts);
        let mut failing = 0;
        if bad_mc || !bad_loader {
            off.depends.push(rule("minecraft", &["1.20.1"]));
            failing += 1;
        }
        if bad_loader {
            off.depends.push(rule("fabricloader", &[">=9"]));
            failing += 1;
        }
        if off_provides {
            off.provides.push(("ausente".into(), "1.0".into()));
        }
        let without = check(&jars, &t, &[]);
        jars.push(jar_of("off.jar", off));
        let with = check(&jars, &t, &[]);

        let (own, rest): (Vec<_>, Vec<_>) = with
            .into_iter()
            .partition(|d| d.culprit.as_deref() == Some("off.jar"));
        prop_assert_eq!(own.len(), failing, "avisos del mod de otra versión: {:?}", own);
        prop_assert!(own.iter().all(|d| d.kind == "dependency_version_mismatch"), "{:?}", own);
        prop_assert_eq!(rest, without);
    }
}

// --- #32: Fabric's `^` and `~` -----------------------------------------------------------
// (in version.rs itself, next to the other version properties)

// --- #32: NeoForge 1.20.1 presents itself as `forge` ---------------------------------------

proptest! {
    #![proptest_config(config(128))]

    /// #32: before 1.20.2 NeoForge loads Forge mods and `forge` is the platform; from
    /// 1.20.2 on it does not, and whoever asks for it without having it gets a
    /// missing-dependency warning.
    #[test]
    fn forge_es_plataforma_en_neoforge_solo_antes_de_1_20_2(
        mc in prop::sample::select(&["1.20", "1.20.1", "1.20.2", "1.20.4", "1.20.6", "1.21", "1.21.1", "1.21.4"][..]),
        forge_from in 1u32..=47,
        fml_from in proptest::option::of(1u32..=47),
        neoforge_from in proptest::option::of(1u32..=47),
        mc_dep in any::<bool>(),
        forge_format in any::<bool>(),
    ) {
        let before = matches!(mc, "1.20" | "1.20.1");
        let t = Target { mc, loader: LoaderKind::NeoForge, loader_version: Some("47.1.106") };
        let maven = |id: &str, from: u32| Rule {
            id: id.into(),
            versions: vec![format!("[{from},)")],
            maven: true,
        };
        // The Forge format is only loaded by NeoForge before 1.20.2.
        let format = if forge_format && before { MetaFormat::Forge } else { MetaFormat::NeoForge };
        let mut m = new_meta(format, "jei", "15.2.0");
        m.depends.push(maven("forge", forge_from));
        if let Some(f) = fml_from {
            m.depends.push(maven("fml", f));
        }
        // `neoforge` is a platform in all NeoForge versions.
        if let Some(n) = neoforge_from {
            m.depends.push(maven("neoforge", n));
        }
        if mc_dep {
            m.depends.push(Rule { id: "minecraft".into(), versions: vec!["[1.16,)".into()], maven: true });
        }
        let ds = check(&[jar_of("jei.jar", m)], &t, &[]);
        if before {
            prop_assert!(ds.is_empty(), "{mc}: {:?}", ds);
        } else {
            prop_assert_eq!(kinds(&ds), ["missing_dependency"], "{}", mc);
            prop_assert_eq!(ds[0].params.get("dependency").map(String::as_str), Some("forge"));
        }
    }
}

// --- #54: `provides` de Quilt ------------------------------------------------------------

#[derive(Debug, Clone)]
enum Provide {
    Text {
        group: Option<String>,
        id: String,
    },
    Obj {
        group: Option<String>,
        id: String,
        version: Option<String>,
    },
    /// A version that is not text: counts as absent.
    ObjNumericVersion {
        id: String,
    },
    /// Without a usable id: it is ignored.
    Sin(Value),
}

fn simple_id() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z][a-z0-9_-]{0,8}",
        // Odd ones, but with the `:` left out: that is the group separator.
        weird_string()
            .prop_map(|s| s.replace(':', "_"))
            .prop_filter("sin id no hay entrada", |s| !s.is_empty()),
    ]
}

fn group() -> impl Strategy<Value = Option<String>> {
    proptest::option::of("[a-z]{1,5}(\\.[a-z]{1,5}){0,2}")
}

fn provide() -> impl Strategy<Value = Provide> {
    prop_oneof![
        (group(), simple_id()).prop_map(|(group, id)| Provide::Text { group, id }),
        (group(), simple_id(), proptest::option::of(weird_string()))
            .prop_map(|(group, id, version)| Provide::Obj { group, id, version }),
        simple_id().prop_map(|id| Provide::ObjNumericVersion { id }),
        prop_oneof![
            Just(json!({"version": "9"})),
            Just(json!({"id": 3})),
            Just(json!(7)),
            Just(Value::Null),
            Just(json!([])),
        ]
        .prop_map(Provide::Sin),
    ]
}

fn qualified(group: &Option<String>, id: &str) -> String {
    match group {
        Some(g) => format!("{g}:{id}"),
        None => id.to_owned(),
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// #54: each Quilt `provides` appears once, in order, with the id without the group
    /// and with its own version if it is an object that carries one (otherwise, the mod's).
    #[test]
    fn quilt_provides_con_su_version_y_sin_grupo(
        entries in prop::collection::vec(provide(), 0..6),
        mod_version in weird_string(),
    ) {
        let mut json_entries = Vec::new();
        let mut expected = Vec::new();
        for e in &entries {
            match e {
                Provide::Text { group, id } => {
                    json_entries.push(json!(qualified(group, id)));
                    expected.push((id.clone(), mod_version.clone()));
                }
                Provide::Obj { group, id, version } => {
                    let mut o = json!({"id": qualified(group, id)});
                    if let Some(v) = version {
                        o["version"] = json!(v);
                    }
                    json_entries.push(o);
                    expected.push((id.clone(), version.clone().unwrap_or_else(|| mod_version.clone())));
                }
                Provide::ObjNumericVersion { id } => {
                    json_entries.push(json!({"id": id, "version": 7}));
                    expected.push((id.clone(), mod_version.clone()));
                }
                Provide::Sin(v) => json_entries.push(v.clone()),
            }
        }
        let text = json!({"quilt_loader": {
            "id": "paquete", "version": mod_version, "provides": json_entries,
        }})
        .to_string();
        let (m, _) = parse_quilt(&text, &mut Budget::new()).expect("quilt.mod.json válido");
        prop_assert_eq!(m.provides, expected);
    }
}

// --- #54: `type` ausente en `neoforge.mods.toml` -----------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Slot {
    Depends,
    Breaks,
    Conflicts,
    Nowhere,
}

fn type_value() -> impl Strategy<Value = Option<&'static str>> {
    proptest::option::of(prop::sample::select(
        &[
            "required",
            "REQUIRED",
            "Required",
            "incompatible",
            "INCOMPATIBLE",
            "discouraged",
            "Discouraged",
            "optional",
            "OPTIONAL",
            "raro",
            "",
        ][..],
    ))
}

fn mandatory_value() -> impl Strategy<Value = Option<&'static str>> {
    // The last one is text, not a boolean: it does not count as `true`.
    proptest::option::of(prop::sample::select(&["true", "false", "\"true\""][..]))
}

/// Where a dependency lands according to each format's specification.
fn slot_for(
    format: MetaFormat,
    ty: Option<&str>,
    mandatory: Option<&str>,
    side: Option<&str>,
) -> Slot {
    if side == Some("SERVER") {
        return Slot::Nowhere;
    }
    match ty.map(str::to_ascii_lowercase).as_deref() {
        Some("required") => Slot::Depends,
        Some("incompatible") => Slot::Breaks,
        Some("discouraged") => Slot::Conflicts,
        // If it is there, it breaks with the versions outside its range.
        Some("optional") => Slot::Breaks,
        Some(_) => Slot::Nowhere,
        // `required` is the default value in NeoForge; in Forge `mandatory` decides.
        None if format == MetaFormat::NeoForge => Slot::Depends,
        None if mandatory == Some("true") => Slot::Depends,
        None if mandatory == Some("false") => Slot::Breaks,
        None => Slot::Nowhere,
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// #54: every combination of `type`, `mandatory` and `side` leaves each dependency in
    /// depends, breaks, conflicts or none, according to the format.
    #[test]
    fn dependencias_de_mods_toml_segun_su_formato(
        neoforge in any::<bool>(),
        deps in prop::collection::vec(
            (type_value(), mandatory_value(), proptest::option::of(prop::sample::select(&["BOTH", "CLIENT", "SERVER"][..]))),
            1..6),
    ) {
        let format = if neoforge { MetaFormat::NeoForge } else { MetaFormat::Forge };
        let mut toml = String::from("modLoader=\"javafml\"\n[[mods]]\nmodId=\"mimod\"\nversion=\"1.0\"\n");
        let mut expected: Vec<(Slot, String)> = Vec::new();
        for (i, (ty, mandatory, side)) in deps.iter().enumerate() {
            toml.push_str(&format!("[[dependencies.mimod]]\nmodId=\"dep{i}\"\nversionRange=\"[1,)\"\n"));
            if let Some(t) = ty { toml.push_str(&format!("type=\"{t}\"\n")); }
            if let Some(m) = mandatory { toml.push_str(&format!("mandatory={m}\n")); }
            if let Some(s) = side { toml.push_str(&format!("side=\"{s}\"\n")); }
            expected.push((slot_for(format, *ty, *mandatory, *side), format!("dep{i}")));
        }
        let mods = parse_mods_toml(&toml, format, None, &mut Budget::new());
        prop_assert_eq!(mods.len(), 1);
        let ids = |rules: &[Rule]| rules.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let of = |slot| expected.iter().filter(|(s, _)| *s == slot).map(|(_, id)| id.clone()).collect::<Vec<_>>();
        prop_assert_eq!(ids(&mods[0].depends), of(Slot::Depends));
        prop_assert_eq!(ids(&mods[0].breaks), of(Slot::Breaks));
        prop_assert_eq!(ids(&mods[0].conflicts), of(Slot::Conflicts));
    }
}

// --- #67: tabla de compatibilidad de FML -------------------------------------------------

/// The table (`VersionSupportMatrix`): loader, Minecraft, platform id and the extra
/// version that FML accepts there.
const FML: [(LoaderKind, &str, &str, &str); 5] = [
    (LoaderKind::NeoForge, "1.21.1", "minecraft", "1.21"),
    (LoaderKind::NeoForge, "1.21.1", "neoforge", "21.0.166"),
    (LoaderKind::Forge, "1.19.2", "minecraft", "1.19.1"),
    (LoaderKind::Forge, "1.19.2", "forge", "42.0.9"),
    (LoaderKind::Forge, "1.20.1", "forge", "47.1.79"),
];

const VERSIONS: [&str; 12] = [
    "1.19", "1.19.1", "1.19.2", "1.20", "1.20.1", "1.21", "1.21.1", "1.21.2", "21.0.166", "42.0.9",
    "47.1.79", "47.1.3",
];

/// `[a,b)`, `[a,b]`, `(a,b)`, `(a,]`, `[a,)`, `(,b]` and `[a]` with versions from the
/// table.
fn maven_range() -> impl Strategy<Value = String> {
    let v = || prop::sample::select(&VERSIONS[..]);
    prop_oneof![
        (
            v(),
            v(),
            prop::sample::select(&["[", "("][..]),
            prop::sample::select(&["]", ")"][..])
        )
            .prop_map(|(a, b, o, c)| format!("{o}{a},{b}{c}")),
        (v(), prop::sample::select(&["[", "("][..])).prop_map(|(a, o)| format!("{o}{a},)")),
        v().prop_map(|b| format!("(,{b}]")),
        v().prop_map(|a| format!("[{a}]")),
    ]
}

/// A range with a good group and an unreadable tail (`[1.21],[a`): its verdict depends
/// on the version (`Some` if an earlier group accepts it, `None` if it reaches the
/// tail).
fn maven_range_roto() -> impl Strategy<Value = String> {
    (
        maven_range(),
        prop::sample::select(&[",[a", ",[1.20", ",[a,b)x"][..]),
    )
        .prop_map(|(r, tail)| format!("{r}{tail}"))
}

/// The table's rows with a real instance: loader, Minecraft, loader version (which is
/// not the table's), platform id and the extra version that FML accepts.
const CHECK_FML: [(LoaderKind, &str, &str, &str, &str); 5] = [
    (
        LoaderKind::NeoForge,
        "1.21.1",
        "21.1.268",
        "minecraft",
        "1.21",
    ),
    (
        LoaderKind::NeoForge,
        "1.21.1",
        "21.1.268",
        "neoforge",
        "21.0.166",
    ),
    (LoaderKind::Forge, "1.19.2", "43.2.0", "minecraft", "1.19.1"),
    (LoaderKind::Forge, "1.19.2", "43.2.0", "forge", "42.0.9"),
    (LoaderKind::Forge, "1.20.1", "47.1.0", "forge", "47.1.79"),
];

const LOADERS: [LoaderKind; 4] = [
    LoaderKind::Fabric,
    LoaderKind::Quilt,
    LoaderKind::Forge,
    LoaderKind::NeoForge,
];
const MCS: [&str; 7] = [
    "1.19.2", "1.20", "1.20.1", "1.20.4", "1.21", "1.21.1", "1.21.2",
];
const PLAT_IDS: [&str; 4] = ["minecraft", "forge", "neoforge", "otro"];

fn loader() -> impl Strategy<Value = LoaderKind> {
    prop::sample::select(&LOADERS[..])
}

/// Those of the table and, above all, their neighbors: that of a row with another
/// loader, another Minecraft or another id (where whoever extends the table to more
/// cases gets it wrong).
fn combination() -> impl Strategy<Value = (LoaderKind, &'static str, &'static str)> {
    prop_oneof![
        2 => prop::sample::select(&FML[..]).prop_map(|(l, m, i, _)| (l, m, i)),
        6 => (
            prop::sample::select(&FML[..]),
            loader(),
            prop::sample::select(&MCS[..]),
            prop::sample::select(&PLAT_IDS[..]),
            0u8..3,
        )
            .prop_map(|((l, m, i, _), l2, m2, i2, which)| match which {
                0 => (l2, m, i),
                1 => (l, m2, i),
                _ => (l, m, i2),
            }),
        1 => (loader(), prop::sample::select(&MCS[..]), prop::sample::select(&PLAT_IDS[..])),
    ]
}

/// The FML table widens only in its five combinations and never narrows.
fn comprobar_tabla(
    (loader, mc, id): (LoaderKind, &str, &str),
    dep: &Rule,
    have: &str,
) -> Result<(), TestCaseError> {
    let t = Target {
        mc,
        loader,
        loader_version: None,
    };
    let plain = dep.matches(have);
    let got = platform_matches(dep, have, &t);
    // Nunca estrecha.
    if plain == Some(true) {
        prop_assert_eq!(got, Some(true));
    }
    let extra = FML
        .iter()
        .find(|(l, m, i, _)| *l == loader && *m == mc && *i == id)
        .map(|(.., v)| *v);
    match extra {
        // It only widens a safe rejection: an unreadable range (`None`) is still undecided.
        Some(extra) if dep.maven => {
            let widened = plain == Some(false) && dep.matches(extra) == Some(true);
            prop_assert_eq!(got, if widened { Some(true) } else { plain });
        }
        _ => prop_assert_eq!(got, plain),
    }
    Ok(())
}

/// #67: over all the combinations of loader, Minecraft and id, and all the `[x]`
/// ranges (and `[x],[a`, with an unreadable tail) with all the versions, the table
/// widens only in its five rows. It is exhaustive because the space is small and the
/// extra row or the extra loader (`(_, "1.21.1", "minecraft")`) escapes random
/// sampling. It calls `platform_matches` (private) because `check` does not let you
/// choose the platform version; the end-to-end case is covered by
/// `check_acepta_el_equivalente_de_fml_en_cada_fila`.
#[test]
fn la_tabla_de_fml_no_ensancha_fuera_de_sus_filas() {
    for loader in LOADERS {
        for mc in MCS {
            for id in PLAT_IDS {
                for x in VERSIONS {
                    // And the same range with an unreadable tail: the table does not rescue it.
                    for range in [format!("[{x}]"), format!("[{x}],[a")] {
                        let dep = Rule {
                            id: id.into(),
                            versions: vec![range.clone()],
                            maven: true,
                        };
                        for have in VERSIONS {
                            comprobar_tabla((loader, mc, id), &dep, have).unwrap_or_else(|e| {
                                panic!("{loader:?} {mc} {id}: {range} con {have}: {e}")
                            });
                        }
                    }
                }
            }
        }
    }
}

proptest! {
    #![proptest_config(config(512))]

    /// #67: the FML table only widens what a Maven range accepts and only in its five
    /// combinations; anywhere else it is just the range.
    #[test]
    fn la_tabla_de_fml_solo_ensancha_en_sus_casos(
        combo in combination(),
        range in prop_oneof![5 => maven_range(), 1 => maven_range_roto()],
        maven in any::<bool>(),
        fabric_pred in prop::sample::select(&["*", ">=1.21", "1.21", "<1.20"][..]),
        have in prop::sample::select(&VERSIONS[..]),
    ) {
        let dep = if maven {
            Rule { id: combo.2.into(), versions: vec![range], maven: true }
        } else {
            rule(combo.2, &[fabric_pred])
        };
        comprobar_tabla(combo, &dep, have)?;
    }

    /// #67: end to end, for each row of the table (`minecraft`, `forge` and `neoforge`),
    /// `check` warns of "mod para otra versión" (mod for another version) exactly when the
    /// range accepts neither the instance's version nor its equivalent in the table. A mod
    /// that only the table accepts loads: it keeps its `depends`, `breaks` and
    /// `conflicts`; one that it does not accept only gives its platform warning.
    #[test]
    fn check_acepta_el_equivalente_de_fml_en_cada_fila(
        case in prop::sample::select(&CHECK_FML[..]),
        range in maven_range(),
        near_alias in proptest::option::of(0usize..6),
    ) {
        let (loader, mc, loader_version, id, alias) = case;
        let have = if id == "minecraft" { mc } else { loader_version };
        // Half of the time, a range right next to the table's equivalent (and to the real
        // version), which is where the table decides.
        let range = match near_alias {
            None => range,
            Some(0) => format!("[{alias}]"),
            Some(1) => format!("[{alias},)"),
            Some(2) => format!("(,{alias}]"),
            Some(3) => format!("[{alias},{have}]"),
            Some(4) => format!("[{alias},{have})"),
            Some(_) => format!("({alias},{have}]"),
        };
        let format = if loader == LoaderKind::Forge { MetaFormat::Forge } else { MetaFormat::NeoForge };
        let t = Target { mc, loader, loader_version: Some(loader_version) };
        let mut m = new_meta(format, "jei", "1.0");
        m.depends.push(Rule { id: id.into(), versions: vec![range.clone()], maven: true });
        // With the mod on the platform, these three things appear; outside it, none.
        m.depends.push(rule("ausente", &["*"]));
        m.breaks.push(rule("otro", &["*"]));
        m.conflicts.push(rule("otro", &["*"]));
        let otro = new_meta(format, "otro", "1.0");
        let ds = check(&[jar_of("jei.jar", m), jar_of("otro.jar", otro)], &t, &[]);
        let loads = maven_matches(&range, have) == Some(true) || maven_matches(&range, alias) == Some(true);
        let mut got = kinds(&ds);
        got.sort_unstable();
        if loads {
            prop_assert_eq!(got, ["incompatible_mods", "incompatible_mods", "missing_dependency"], "{} en {}: {:?}", range, id, ds);
        } else {
            // If the first version of the range is a newer build of the same line, the loader is old.
            prop_assert!(
                got == ["dependency_version_mismatch"] || (id != "minecraft" && got == ["loader_too_old"]),
                "{} en {}: {:?}", range, id, ds
            );
        }
    }
}

// --- #113: version requirements are structured -----------------------------------

/// Free-text predicates, with ` o ` inside; without `||`, which is the separator.
fn predicate() -> impl Strategy<Value = String> {
    prop_oneof![
        weird_string().prop_filter("sin separador", |s| !s.contains("||")),
        Just("1.0 o 2.0".to_owned()),
        Just(" o ".to_owned()),
        Just("o".to_owned()),
        "[a-z0-9. ]{0,8} o [a-z0-9.]{0,8}",
    ]
}

/// Predicates that no version of the instance or of the `1.0` provider satisfies.
fn false_predicate() -> impl Strategy<Value = String> {
    prop::sample::select(&["1.20.1", ">=2", "<1", "0.x", "2.0.0"][..]).prop_map(str::to_owned)
}

/// What is expected in `expected`: `*` with no versions and, otherwise, the predicates
/// as they are, separated by ` || `.
fn assert_expected(d: &Diagnosis, preds: &[String]) -> Result<(), TestCaseError> {
    let got = d.params.get("expected").expect("falta `expected`");
    if preds.is_empty() {
        prop_assert_eq!(got, "*");
    } else {
        prop_assert_eq!(got, &preds.join(" || "));
        let back: Vec<&str> = got.split("||").map(str::trim).collect();
        let want: Vec<&str> = preds.iter().map(|p| p.trim()).collect();
        prop_assert_eq!(back, want);
    }
    Ok(())
}

fn only<'a>(ds: &'a [Diagnosis], kind: &str) -> Result<&'a Diagnosis, TestCaseError> {
    let found: Vec<_> = ds.iter().filter(|d| d.kind == kind).collect();
    prop_assert_eq!(found.len(), 1, "{:?}", ds);
    Ok(found[0])
}

proptest! {
    #![proptest_config(config(256))]

    /// #113: `expected` is `*` with no versions and, otherwise, the literal predicates
    /// joined by ` || `, without mixing in Spanish text; whatever the diagnosis that
    /// carries it (missing, wrong version or incompatibility).
    #[test]
    fn expected_separa_los_requisitos_del_texto_en_espanol(
        free in prop::collection::vec(predicate(), 0..4),
        falses in prop::collection::vec(false_predicate(), 1..4),
        star_at in 0usize..5,
        platform in any::<bool>(),
    ) {
        let t = Target { mc: "1.21.1", loader: LoaderKind::Fabric, loader_version: Some("0.16.0") };
        let free_rule = Rule { id: "ausente".into(), versions: free.clone(), maven: false };

        // A dependency with those requirements is missing.
        let mut m = new_meta(MetaFormat::Fabric, "a", "1.0");
        m.depends.push(free_rule.clone());
        let ds = check(&[jar_of("a.jar", m)], &t, &[]);
        assert_expected(only(&ds, "missing_dependency")?, &free)?;

        // A declared incompatibility: it matches by the `*` put in between the predicates.
        let mut with_star = free.clone();
        with_star.insert(star_at.min(free.len()), "*".into());
        let mut b = new_meta(MetaFormat::Fabric, "b", "1.0");
        b.breaks.push(Rule { id: "c".into(), versions: with_star.clone(), maven: false });
        let c = new_meta(MetaFormat::Fabric, "c", "1.0");
        let ds = check(&[jar_of("b.jar", b), jar_of("c.jar", c)], &t, &[]);
        assert_expected(only(&ds, "incompatible_mods")?, &with_star)?;

        // Wrong version, of the platform or of another mod that is present.
        let id = if platform { "minecraft" } else { "c" };
        let mut d = new_meta(MetaFormat::Fabric, "d", "1.0");
        d.depends.push(Rule { id: id.into(), versions: falses.clone(), maven: false });
        let c = new_meta(MetaFormat::Fabric, "c", "1.0");
        let ds = check(&[jar_of("d.jar", d), jar_of("c.jar", c)], &t, &[]);
        assert_expected(only(&ds, "dependency_version_mismatch")?, &falses)?;
    }
}
