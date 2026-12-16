//! El orden de versiones del doctor es total y los predicados son coherentes
//! con él: iguales dan lo mismo y lo que cumple un predicado es un tramo
//! seguido del orden (nunca «cumple, no cumple, cumple» entre dos versiones).

use proptest::prelude::*;

use super::*;
use crate::proptest_util::config;

/// Versiones que chocan a propósito: pocos núcleos (con ceros de relleno y a
/// la izquierda) y pre-releases numéricas, alfanuméricas, vacías y enormes.
fn version() -> impl Strategy<Value = String> {
    let core = prop_oneof![
        Just("1".to_owned()),
        Just("1.0".to_owned()),
        Just("01.0.0".to_owned()),
        Just("1.2".to_owned()),
        Just("1.2.0".to_owned()),
        Just("1.2.3".to_owned()),
        "[0-3](\\.[0-3]){0,3}",
    ];
    let ident = prop_oneof![
        Just("0".to_owned()),
        Just("9".to_owned()),
        Just("10".to_owned()),
        Just("007".to_owned()),
        Just("pre9".to_owned()),
        Just("pre10".to_owned()),
        Just("beta".to_owned()),
        Just("99999999999999999999".to_owned()),
        Just("100000000000000000000".to_owned()),
        Just(String::new()),
        "[a-z0-9]{1,3}",
    ];
    let pre = prop::option::of(prop::collection::vec(ident, 1..4));
    (core, pre, prop::option::of("[a-z0-9]{1,3}")).prop_map(|(core, pre, build)| {
        let mut s = core;
        if let Some(p) = pre {
            s.push('-');
            s.push_str(&p.join("."));
        }
        if let Some(b) = build {
            s.push('+');
            s.push_str(&b);
        }
        s
    })
}

fn parse(s: &str) -> Version {
    Version::parse(s).unwrap_or_else(|| panic!("«{s}» debería ser una versión"))
}

/// Un término de predicado de Fabric sobre una versión de `version()`.
fn termino() -> impl Strategy<Value = String> {
    let op = prop::sample::select(&["", "=", ">=", "<=", ">", "<", "~", "^"][..]);
    prop_oneof![
        8 => (op, version()).prop_map(|(op, v)| format!("{op}{v}")),
        1 => Just("*".to_owned()),
        2 => "[0-3](\\.[0-3]){0,2}\\.[xX*]".prop_map(String::from),
    ]
}

/// Un rango Maven de un solo tramo: `[a,b)`, `(a,]`, `[,b]`, `[a]`…
fn rango_maven() -> impl Strategy<Value = String> {
    let open = prop::sample::select(&['[', '('][..]);
    let close = prop::sample::select(&[']', ')'][..]);
    prop_oneof![
        3 => (open, prop::option::of(version()), prop::option::of(version()), close).prop_map(
            |(o, lo, hi, c)| format!("{o}{},{}{c}", lo.unwrap_or_default(), hi.unwrap_or_default())
        ),
        1 => version().prop_map(|v| format!("[{v}]")),
    ]
}

proptest! {
    #![proptest_config(config(256))]

    /// `cmp` es antisimétrico, transitivo y coherente con `==` y con `PartialOrd`.
    #[test]
    fn orden_total_con_versiones_que_chocan(a in version(), b in version(), c in version()) {
        let (a, b, c) = (parse(&a), parse(&b), parse(&c));
        prop_assert_eq!(a.cmp(&a), Ordering::Equal);
        prop_assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
        prop_assert_eq!(a == b, a.cmp(&b) == Ordering::Equal);
        prop_assert_eq!(a.partial_cmp(&b), Some(a.cmp(&b)));
        if a <= b && b <= c {
            prop_assert!(a <= c, "{a:?} <= {b:?} <= {c:?}");
        }
        if a == b && b == c {
            prop_assert!(a == c);
        }
    }

    /// Ordenar una lista da lo mismo se parta del orden que se parta (un orden
    /// que no fuera total haría que `sort` entrara en pánico o dependiera de la entrada).
    #[test]
    fn ordenar_no_depende_de_la_entrada(versions in prop::collection::vec(version(), 0..24)) {
        let mut a: Vec<Version> = versions.iter().map(|s| parse(s)).collect();
        let mut b = a.clone();
        b.reverse();
        a.sort();
        b.sort();
        prop_assert_eq!(&a, &b);
        prop_assert!(a.windows(2).all(|w| w[0] <= w[1]));
    }

    /// Una release es mayor que cualquiera de sus pre-releases y menor que
    /// la release siguiente; `1.2` y `1.2.0` son la misma versión.
    #[test]
    fn la_release_gana_a_sus_prereleases(
        core in prop::collection::vec(0u64..40, 1..4),
        pre in "[a-z0-9]{1,4}([.-][a-z0-9]{1,4}){0,2}",
        zeros in 0usize..3,
    ) {
        let nucleo = core.iter().map(u64::to_string).collect::<Vec<_>>().join(".");
        let release = parse(&nucleo);
        let prerelease = parse(&format!("{nucleo}-{pre}"));
        prop_assert!(prerelease < release);
        prop_assert!(release > prerelease);
        let mut siguiente = core.clone();
        *siguiente.last_mut().unwrap() += 1;
        let siguiente_pre = siguiente.iter().map(u64::to_string).collect::<Vec<_>>().join(".");
        let mayor = parse(&format!("{siguiente_pre}-{pre}"));
        prop_assert!(release < mayor);
        let con_ceros = format!("{nucleo}{}", ".0".repeat(zeros));
        prop_assert_eq!(parse(&con_ceros), release);
    }

    /// Versiones iguales dan siempre el mismo resultado, y lo que cumple un
    /// predicado de Fabric (`>=`, `<`, `~`, `^`, `1.x`…, varios términos juntos)
    /// es un tramo del orden: si cumplen `v <= u <= w` y `w`, también `u`.
    #[test]
    fn fabric_cumplir_es_un_tramo(
        terms in prop::collection::vec(termino(), 1..4),
        v in version(),
        u in version(),
        w in version(),
    ) {
        let pred = terms.join(" ");
        let mut vs = [v, u, w];
        vs.sort_by_key(|s| parse(s));
        let [v, u, w] = vs;
        let m = |x: &str| fabric_matches(&pred, x);
        if m(&v) == Some(true) && m(&w) == Some(true) {
            prop_assert_eq!(m(&u), Some(true), "«{}» cumple {} y {} pero no {}", pred, v, w, u);
        }
        // Dos escrituras de lo mismo no se distinguen.
        if parse(&v) == parse(&u) {
            prop_assert_eq!(m(&v), m(&u), "«{}» con {} y {}", pred, v, u);
        }
    }

    /// Lo mismo para un tramo Maven.
    #[test]
    fn maven_cumplir_es_un_tramo(range in rango_maven(), v in version(), u in version(), w in version()) {
        let mut vs = [v, u, w];
        vs.sort_by_key(|s| parse(s));
        let [v, u, w] = vs;
        let m = |x: &str| maven_matches(&range, x);
        if m(&v) == Some(true) && m(&w) == Some(true) {
            prop_assert_eq!(m(&u), Some(true), "«{}» cumple {} y {} pero no {}", range, v, w, u);
        }
        if parse(&v) == parse(&u) {
            prop_assert_eq!(m(&v), m(&u), "«{}» con {} y {}", range, v, u);
        }
    }

    /// Un tope inferior (`>=a`, `>a`, `[a,)`) lo cumple todo lo posterior y uno
    /// superior (`<=a`, `<a`, `(,a]`) todo lo anterior.
    #[test]
    fn los_topes_son_monotonos(a in version(), v in version(), w in version()) {
        let (lo, hi) = if parse(&v) <= parse(&w) { (v, w) } else { (w, v) };
        for (pred, sube) in [
            (format!(">={a}"), true),
            (format!(">{a}"), true),
            (format!("<={a}"), false),
            (format!("<{a}"), false),
        ] {
            let (de, a_) = if sube { (&lo, &hi) } else { (&hi, &lo) };
            if fabric_matches(&pred, de) == Some(true) {
                prop_assert_eq!(fabric_matches(&pred, a_), Some(true), "«{}» con {} y {}", pred, de, a_);
            }
        }
        for (range, sube) in [(format!("[{a},)"), true), (format!("({a},)"), true), (format!("(,{a}]"), false), (format!("(,{a})"), false)] {
            let (de, a_) = if sube { (&lo, &hi) } else { (&hi, &lo) };
            if maven_matches(&range, de) == Some(true) {
                prop_assert_eq!(maven_matches(&range, a_), Some(true), "«{}» con {} y {}", range, de, a_);
            }
        }
    }
}
