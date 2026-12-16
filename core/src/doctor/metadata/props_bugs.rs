//! Propiedades que habrían atrapado bugs ya arreglados del doctor: un mod de
//! otra versión que arrastraba diagnósticos (#30), `forge` en NeoForge 1.20.1
//! (#32), `provides` de Quilt (#54), `type` ausente en `neoforge.mods.toml`
//! (#54), la tabla de compatibilidad de FML (#67) y los requisitos de versión
//! estructurados (#113).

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

// --- #30: un mod fuera de plataforma no arrastra diagnósticos ---------------------------

/// Los nombres que pueden declarar los mods (`off` es el de otra versión).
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

    /// #30: un mod cuyo `minecraft` o loader no cumple el Target solo produce su
    /// propio aviso de plataforma; ni él ni lo que declara cambia el veredicto
    /// sobre los demás (como si el jar no estuviera).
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

// --- #32: `^` y `~` de Fabric -----------------------------------------------------------
// (en la propia version.rs, junto a las demás propiedades de versiones)

// --- #32: NeoForge 1.20.1 se presenta como `forge` ---------------------------------------

proptest! {
    #![proptest_config(config(128))]

    /// #32: antes de 1.20.2 NeoForge carga los mods de Forge y `forge` es la plataforma;
    /// desde 1.20.2 ya no, y quien lo pide sin tenerlo recibe un aviso de falta.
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
        // El formato de Forge solo lo carga NeoForge antes de 1.20.2.
        let format = if forge_format && before { MetaFormat::Forge } else { MetaFormat::NeoForge };
        let mut m = new_meta(format, "jei", "15.2.0");
        m.depends.push(maven("forge", forge_from));
        if let Some(f) = fml_from {
            m.depends.push(maven("fml", f));
        }
        // `neoforge` es plataforma en todas las versiones de NeoForge.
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
    /// Una versión que no es texto: cuenta como ausente.
    ObjNumericVersion {
        id: String,
    },
    /// Sin id utilizable: se ignora.
    Sin(Value),
}

fn simple_id() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z][a-z0-9_-]{0,8}",
        // Raros, pero con el `:` fuera: ese es el separador del grupo.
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

    /// #54: cada `provides` de Quilt aparece una vez, en orden, con el id sin el
    /// grupo y con su versión propia si es un objeto que la trae (si no, la del mod).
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
    // El último es un texto, no un booleano: no cuenta como `true`.
    proptest::option::of(prop::sample::select(&["true", "false", "\"true\""][..]))
}

/// Dónde cae una dependencia según la especificación de cada formato.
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
        Some(_) => Slot::Nowhere,
        // `required` es el valor por defecto en NeoForge; en Forge manda `mandatory`.
        None if format == MetaFormat::NeoForge => Slot::Depends,
        None if mandatory == Some("true") => Slot::Depends,
        None => Slot::Nowhere,
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// #54: toda combinación de `type`, `mandatory` y `side` deja cada dependencia
    /// en depends, breaks, conflicts o en ninguna según el formato.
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

/// La tabla (`VersionSupportMatrix`): loader, Minecraft, id de la plataforma y la
/// versión extra que FML acepta ahí.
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

/// `[a,b)`, `[a,b]`, `(a,b)`, `(a,]`, `[a,)`, `(,b]` y `[a]` con versiones de la tabla.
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

/// Un rango con un grupo bueno y una cola ilegible (`[1.21],[a`): su veredicto depende de
/// la versión (`Some` si un grupo anterior la acepta, `None` si llega a la cola).
fn maven_range_roto() -> impl Strategy<Value = String> {
    (
        maven_range(),
        prop::sample::select(&[",[a", ",[1.20", ",[a,b)x"][..]),
    )
        .prop_map(|(r, tail)| format!("{r}{tail}"))
}

/// Las filas de la tabla con una instancia real: loader, Minecraft, versión del loader
/// (que no es la de la tabla), id de la plataforma y la versión extra que acepta FML.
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

/// Las de la tabla y, sobre todo, sus vecinas: la de una fila con otro loader, otro
/// Minecraft u otro id (donde se equivoca quien amplía la tabla a más casos).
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

/// La tabla de FML ensancha solo en sus cinco combinaciones y nunca estrecha.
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
        // Solo ensancha un rechazo seguro: un rango ilegible (`None`) sigue sin decidirse.
        Some(extra) if dep.maven => {
            let widened = plain == Some(false) && dep.matches(extra) == Some(true);
            prop_assert_eq!(got, if widened { Some(true) } else { plain });
        }
        _ => prop_assert_eq!(got, plain),
    }
    Ok(())
}

/// #67: sobre todas las combinaciones loader, Minecraft e id, y todos los rangos
/// `[x]` (y `[x],[a`, con cola ilegible) con todas las versiones, la tabla solo
/// ensancha en sus cinco filas. Es exhaustivo porque el espacio es pequeño y la fila que sobra o el loader de más
/// (`(_, "1.21.1", "minecraft")`) se escapa a un muestreo aleatorio. Llama a
/// `platform_matches` (privada) porque `check` no deja elegir la versión de la plataforma;
/// de punta a punta lo cubre `check_acepta_el_equivalente_de_fml_en_cada_fila`.
#[test]
fn la_tabla_de_fml_no_ensancha_fuera_de_sus_filas() {
    for loader in LOADERS {
        for mc in MCS {
            for id in PLAT_IDS {
                for x in VERSIONS {
                    // Y el mismo rango con una cola ilegible: la tabla no lo rescata.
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

    /// #67: la tabla de FML solo ensancha lo que acepta un rango Maven y solo en
    /// sus cinco combinaciones; en cualquier otro sitio es el rango a secas.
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

    /// #67: de extremo a extremo, para cada fila de la tabla (`minecraft`, `forge` y
    /// `neoforge`), `check` avisa de «mod para otra versión» justo cuando el rango no
    /// acepta ni la versión de la instancia ni su equivalente en la tabla. Un mod que
    /// solo acepta la tabla carga: conserva sus `depends`, `breaks` y `conflicts`; uno
    /// que no la acepta solo da su aviso de plataforma.
    #[test]
    fn check_acepta_el_equivalente_de_fml_en_cada_fila(
        case in prop::sample::select(&CHECK_FML[..]),
        range in maven_range(),
        near_alias in proptest::option::of(0usize..6),
    ) {
        let (loader, mc, loader_version, id, alias) = case;
        let have = if id == "minecraft" { mc } else { loader_version };
        // La mitad de las veces, un rango pegado al equivalente de la tabla (y a la
        // versión real), que es donde la tabla decide.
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
        // Con el mod en la plataforma, estas tres cosas salen; fuera de ella, ninguna.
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
            prop_assert_eq!(got, ["dependency_version_mismatch"], "{} en {}: {:?}", range, id, ds);
        }
    }
}

// --- #113: los requisitos de versión van estructurados -----------------------------------

/// Predicados de texto libre, con ` o ` dentro; sin `||`, que es el separador.
fn predicate() -> impl Strategy<Value = String> {
    prop_oneof![
        weird_string().prop_filter("sin separador", |s| !s.contains("||")),
        Just("1.0 o 2.0".to_owned()),
        Just(" o ".to_owned()),
        Just("o".to_owned()),
        "[a-z0-9. ]{0,8} o [a-z0-9.]{0,8}",
    ]
}

/// Predicados que no cumple ninguna versión de la instancia ni del proveedor `1.0`.
fn false_predicate() -> impl Strategy<Value = String> {
    prop::sample::select(&["1.20.1", ">=2", "<1", "0.x", "2.0.0"][..]).prop_map(str::to_owned)
}

/// Lo que se espera en `expected`: `*` sin versiones y, si no, los predicados
/// tal cual, separados por ` || `.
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

    /// #113: `expected` es `*` sin versiones y, si no, los predicados literales
    /// unidos por ` || `, sin mezclar texto en español; sea cual sea el
    /// diagnóstico que lo lleve (falta, versión incorrecta o incompatibilidad).
    #[test]
    fn expected_separa_los_requisitos_del_texto_en_espanol(
        free in prop::collection::vec(predicate(), 0..4),
        falses in prop::collection::vec(false_predicate(), 1..4),
        star_at in 0usize..5,
        platform in any::<bool>(),
    ) {
        let t = Target { mc: "1.21.1", loader: LoaderKind::Fabric, loader_version: Some("0.16.0") };
        let free_rule = Rule { id: "ausente".into(), versions: free.clone(), maven: false };

        // Falta una dependencia con esos requisitos.
        let mut m = new_meta(MetaFormat::Fabric, "a", "1.0");
        m.depends.push(free_rule.clone());
        let ds = check(&[jar_of("a.jar", m)], &t, &[]);
        assert_expected(only(&ds, "missing_dependency")?, &free)?;

        // Una incompatibilidad declarada: casa por el `*` metido entre los predicados.
        let mut with_star = free.clone();
        with_star.insert(star_at.min(free.len()), "*".into());
        let mut b = new_meta(MetaFormat::Fabric, "b", "1.0");
        b.breaks.push(Rule { id: "c".into(), versions: with_star.clone(), maven: false });
        let c = new_meta(MetaFormat::Fabric, "c", "1.0");
        let ds = check(&[jar_of("b.jar", b), jar_of("c.jar", c)], &t, &[]);
        assert_expected(only(&ds, "incompatible_mods")?, &with_star)?;

        // Versión incorrecta, de la plataforma o de otro mod presente.
        let id = if platform { "minecraft" } else { "c" };
        let mut d = new_meta(MetaFormat::Fabric, "d", "1.0");
        d.depends.push(Rule { id: id.into(), versions: falses.clone(), maven: false });
        let c = new_meta(MetaFormat::Fabric, "c", "1.0");
        let ds = check(&[jar_of("d.jar", d), jar_of("c.jar", c)], &t, &[]);
        assert_expected(only(&ds, "dependency_version_mismatch")?, &falses)?;
    }
}
