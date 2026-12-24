//! Versions and ranges of mod metadata: the Fabric/Quilt format (`>=1.2 <2`, `~1.20`,
//! `1.20.x`, `*`) and the Maven ranges of Forge/NeoForge (`[1.20.1,1.21)`). When
//! something is not understood the answer is "don't know" (`None`): the doctor prefers
//! to stay quiet over blaming without evidence.

use std::cmp::Ordering;

use maven::MavenVersion;

mod maven;

/// A split-up version: numbers of the main part, pre-release and nothing else (the
/// `+build` does not count). `1.2` and `1.2.0` are the same version.
#[derive(Debug, Clone)]
pub struct Version {
    core: Vec<u64>,
    pre: Vec<String>,
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches(['v', 'V']);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let core: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
        let core = core.filter(|c| !c.is_empty())?;
        let pre = pre
            .map(|p| p.split(['.', '-']).map(str::to_owned).collect())
            .unwrap_or_default();
        Some(Self { core, pre })
    }

    fn core_at(&self, i: usize) -> u64 {
        self.core.get(i).copied().unwrap_or(0)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.core.len().max(other.core.len());
        for i in 0..n {
            match self.core_at(i).cmp(&other.core_at(i)) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&other.pre) {
                    let o = match (a.parse::<u64>(), b.parse::<u64>()) {
                        // «1.0-», with nothing after the hyphen, goes before all of them.
                        _ if a.is_empty() || b.is_empty() => b.is_empty().cmp(&a.is_empty()),
                        (Ok(x), Ok(y)) => x.cmp(&y),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        _ => a.cmp(b),
                    };
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        }
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Does `version` satisfy any of the Fabric/Quilt predicates? (`any` of a list).
pub fn fabric_matches_any(preds: &[String], version: &str) -> Option<bool> {
    let mut unknown = false;
    for p in preds {
        match fabric_matches(p, version) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unknown = true,
        }
    }
    if unknown { None } else { Some(false) }
}

/// A Fabric predicate: several terms separated by spaces (all must be satisfied).
pub fn fabric_matches(pred: &str, version: &str) -> Option<bool> {
    let pred = pred.trim();
    if pred.is_empty() || pred == "*" {
        return Some(true);
    }
    // Quilt: «any» de varias versiones separadas por «||».
    if pred.contains("||") {
        let parts: Vec<String> = pred.split("||").map(|s| s.trim().to_owned()).collect();
        return fabric_matches_any(&parts, version);
    }
    let v = Version::parse(version)?;
    for term in pred.split_whitespace() {
        if !term_matches(term, &v)? {
            return Some(false);
        }
    }
    Some(true)
}

fn term_matches(term: &str, v: &Version) -> Option<bool> {
    let (op, rest) = ["<=", ">=", "<", ">", "=", "~", "^"]
        .iter()
        .find_map(|op| term.strip_prefix(op).map(|r| (*op, r)))
        .unwrap_or(("", term));
    // `1.20.x` or `1.x`: wildcard in a number.
    if rest.contains(['x', 'X', '*']) && matches!(op, "" | "=") {
        let fixed: Vec<&str> = rest
            .split('.')
            .take_while(|p| !matches!(*p, "x" | "X" | "*"))
            .collect();
        let nums: Option<Vec<u64>> = fixed.iter().map(|p| p.parse().ok()).collect();
        let nums = nums?;
        return Some(nums.iter().enumerate().all(|(i, n)| v.core_at(i) == *n));
    }
    let target = Version::parse(rest)?;
    Some(match op {
        "" | "=" => v == &target,
        ">=" => v >= &target,
        "<=" => v <= &target,
        ">" => v > &target,
        "<" => v < &target,
        // ~1.20.1: same major and minor; ^1.2: same major (also in 0.x, like Fabric Loader and
        // not like npm).
        "~" => {
            v >= &target && v.core_at(0) == target.core_at(0) && v.core_at(1) == target.core_at(1)
        }
        "^" => v >= &target && v.core_at(0) == target.core_at(0),
        _ => return None,
    })
}

/// Maven range of Forge/NeoForge: `[a,b)`, `(,b]`, `[a,]`, `[a]`, unions separated by
/// commas. A bare version ("1.0") is only a recommendation and any version accepts it. They are
/// compared as Maven does (see [`maven`]), but only those that [`Version`] understands.
pub fn maven_matches(range: &str, version: &str) -> Option<bool> {
    let range = range.trim();
    if range.is_empty() || range == "*" {
        return Some(true);
    }
    if !range.starts_with(['[', '(']) {
        return Some(true);
    }
    let v = maven_version(version)?;
    let mut rest = range;
    let mut any_known = false;
    while !rest.is_empty() {
        rest = rest.trim_start_matches([',', ' ']);
        if rest.is_empty() {
            break;
        }
        let open = rest.chars().next()?;
        if !matches!(open, '[' | '(') {
            return None;
        }
        let end = rest.find([']', ')'])?;
        let close = rest[end..].chars().next()?;
        let body = &rest[1..end];
        rest = &rest[end + 1..];
        any_known = true;
        let ok = match body.split_once(',') {
            None => v.compare(&maven_version(body)?).is_eq(),
            Some((lo, hi)) => {
                let lo_ok = if lo.trim().is_empty() {
                    true
                } else {
                    let o = v.compare(&maven_version(lo)?);
                    if open == '[' { o.is_ge() } else { o.is_gt() }
                };
                let hi_ok = if hi.trim().is_empty() {
                    true
                } else {
                    let o = v.compare(&maven_version(hi)?);
                    if close == ']' { o.is_le() } else { o.is_lt() }
                };
                lo_ok && hi_ok
            }
        };
        if ok {
            return Some(true);
        }
    }
    any_known.then_some(false)
}

/// Longest version that is compared as Maven does. No real one gets close, and splitting one of
/// 1 MiB (the manifest of a hostile jar) for each rule would take minutes.
const MAX_MAVEN_VERSION: usize = 256;

fn maven_version(s: &str) -> Option<MavenVersion> {
    if s.len() > MAX_MAVEN_VERSION {
        return None;
    }
    Version::parse(s).map(|_| MavenVersion::parse(s))
}

/// How Forge and NeoForge compare the versions of two copies of a mod; one that is not
/// understood is the oldest. Maven's order has cycles (`1-alpha` > `1.sp` > `1` > `1-alpha`):
/// it is no good for sorting.
pub fn maven_cmp(a: &str, b: &str) -> Ordering {
    match (maven_version(a), maven_version(b)) {
        (Some(a), Some(b)) => a.compare(&b),
        (a, b) => a.is_some().cmp(&b.is_some()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicados_de_fabric() {
        let m = |p: &str, v: &str| fabric_matches(p, v);
        assert_eq!(m("*", "1.0"), Some(true));
        assert_eq!(m(">=0.15.0", "0.16.10"), Some(true));
        assert_eq!(m(">=0.15.0", "0.14.9"), Some(false));
        assert_eq!(m("<=1.12.0", "1.11.7"), Some(true));
        assert_eq!(m("<=1.12.0", "1.12.1"), Some(false));
        assert_eq!(m(">=1.20 <1.21", "1.20.6"), Some(true));
        assert_eq!(m(">=1.20 <1.21", "1.21"), Some(false));
        assert_eq!(m("1.20.x", "1.20.4"), Some(true));
        assert_eq!(m("1.20.x", "1.21"), Some(false));
        assert_eq!(m("26.x", "26.3"), Some(true));
        assert_eq!(m("~1.20.1", "1.20.6"), Some(true));
        assert_eq!(m("~1.20.1", "1.21"), Some(false));
        assert_eq!(m("^0.9.0", "0.9.4"), Some(true));
        // In Fabric `^` is "same major", also in 0.x (it is not npm's).
        assert_eq!(m("^0.14.0", "0.16.10"), Some(true));
        assert_eq!(m("^0.14.0", "0.13.9"), Some(false));
        assert_eq!(m("^0.14.0", "1.0.0"), Some(false));
        assert_eq!(m("1.21.1", "1.21.1"), Some(true));
        assert_eq!(m("1.21.1", "1.21"), Some(false));
        // What is not a version: unknown.
        assert_eq!(m(">=1.0", "24w10a"), None);
    }

    #[test]
    fn prereleases_ordenan_antes_que_la_release() {
        let m = |p: &str, v: &str| fabric_matches(p, v);
        // «0.23.0-» is how a mod asks for any 0.23.0, its pre-releases too: Ok Zoomer with fiber.
        assert_eq!(m(">=0.23.0-", "0.23.0-2"), Some(true));
        assert_eq!(m(">=0.23.0-", "0.23.0-beta"), Some(true));
        assert_eq!(m(">=0.23.0-", "0.23.0"), Some(true));
        assert_eq!(m(">=0.23.0-", "0.22.9"), Some(false));
        assert_eq!(m("<0.23.0-", "0.23.0-2"), Some(false));
        // Caso real: Sodium 0.9.3-beta.4 rompe Iris <= 1.11.7.
        assert_eq!(m(">=0.9.3-beta.3", "0.9.3-beta.3"), Some(true));
        assert_eq!(m(">=0.9.3-beta.3", "0.9.3-beta.2"), Some(false));
        assert_eq!(m(">=0.9.3-beta.3", "0.9.3"), Some(true));
        assert_eq!(m("<0.9.3", "0.9.3-beta.10"), Some(true));
        assert!(Version::parse("0.9.3-beta.10") > Version::parse("0.9.3-beta.9"));
        assert_eq!(
            Version::parse("0.9.4-beta.2+mc26.3"),
            Version::parse("0.9.4-beta.2")
        );
    }

    #[test]
    fn escrituras_de_la_misma_version_son_iguales() {
        // `cmp` already treated them as equal; `==` has to say the same.
        assert_eq!(Version::parse("0"), Version::parse("0.0"));
        assert_eq!(Version::parse("1.20"), Version::parse("01.20.0"));
    }

    #[test]
    fn rangos_maven() {
        let m = |r: &str, v: &str| maven_matches(r, v);
        assert_eq!(m("[1.20.1,1.21)", "1.20.1"), Some(true));
        assert_eq!(m("[1.20.1,1.21)", "1.21"), Some(false));
        assert_eq!(m("[1.20.1,1.21)", "1.21.1"), Some(false));
        assert_eq!(m("[47,)", "47.2.0"), Some(true));
        assert_eq!(m("[47,)", "46.0.1"), Some(false));
        assert_eq!(m("(,1.20]", "1.20"), Some(true));
        assert_eq!(m("[1.21.1]", "1.21.1"), Some(true));
        assert_eq!(m("[1.19,1.20),[1.21,)", "1.21.1"), Some(true));
        assert_eq!(m("[1.19,1.20),[1.21,)", "1.20.4"), Some(false));
        // Bare version: recommendation, any is valid.
        assert_eq!(m("1.0", "0.1"), Some(true));
        assert_eq!(m("*", "3"), Some(true));
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::config;

    /// Versions similar to the real ones (leading zeros, pre-releases, `+build`).
    fn version() -> impl Strategy<Value = String> {
        "[vV]?0?[0-9]{1,2}(\\.0?[0-9]{1,2}){0,3}(-[a-z0-9]{1,3}([.-][a-z0-9]{1,3}){0,2})?(\\+[a-z0-9.]{1,4})?"
    }

    /// A purely numeric version, with or without leading zeros when written.
    #[derive(Debug, Clone)]
    struct Numeric(Vec<u64>, Vec<bool>);

    impl Numeric {
        fn render(&self) -> String {
            self.0
                .iter()
                .zip(&self.1)
                .map(|(n, pad)| if *pad { format!("0{n}") } else { n.to_string() })
                .collect::<Vec<_>>()
                .join(".")
        }
    }

    fn numeric() -> impl Strategy<Value = Numeric> {
        // Small components (often 0): there `0.0.x` and `0.x` are told apart from npm.
        let component = prop_oneof![3 => 0u64..3, 1 => 0u64..30];
        prop::collection::vec((component, any::<bool>()), 1..5).prop_map(|c| {
            Numeric(
                c.iter().map(|x| x.0).collect(),
                c.iter().map(|x| x.1).collect(),
            )
        })
    }

    /// Component `i` with implicit trailing zeros (`1.2` is `1.2.0`).
    fn padded(c: &[u64], i: usize) -> u64 {
        c.get(i).copied().unwrap_or(0)
    }

    fn cmp_padded(a: &[u64], b: &[u64]) -> Ordering {
        (0..a.len().max(b.len()))
            .map(|i| padded(a, i).cmp(&padded(b, i)))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    }

    /// A version close to `t` (seven times out of eight): equal, with one component one
    /// unit up or down, with padding zeros or with the same prefix and another tail.
    fn near(t: &Numeric, other: &Numeric, mode: u8, at: usize) -> Numeric {
        let mut v = t.clone();
        let i = at % v.0.len();
        match mode {
            0 | 1 => {}
            2 => v.0[i] += 1,
            3 => v.0[i] = v.0[i].saturating_sub(1),
            4 => {
                v.0.push(0);
                v.1.push(false);
            }
            5 | 6 => {
                v.0.truncate(i);
                v.1.truncate(i);
                v.0.extend(&other.0);
                v.1.extend(&other.1);
            }
            _ => return other.clone(),
        }
        v
    }

    proptest! {
        #![proptest_config(config(256))]

        #[test]
        fn nada_entra_en_panico(pred in "\\PC{0,40}", v in "\\PC{0,20}") {
            let _ = Version::parse(&v);
            let _ = fabric_matches(&pred, &v);
            let _ = maven_matches(&pred, &v);
        }

        #[test]
        fn rangos_con_forma_de_maven(
            pred in "([\\[(][0-9.,x ]{0,8}[\\])],?){1,3}",
            v in version(),
        ) {
            let _ = maven_matches(&pred, &v);
            let _ = fabric_matches(&pred, &v);
        }

        /// `cmp` is a total order and consistent with `==`.
        #[test]
        fn orden_total(a in version(), b in version(), c in version()) {
            let (a, b, c) = (
                Version::parse(&a).unwrap(),
                Version::parse(&b).unwrap(),
                Version::parse(&c).unwrap(),
            );
            prop_assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
            prop_assert_eq!(a == b, a.cmp(&b) == Ordering::Equal);
            if a <= b && b <= c {
                prop_assert!(a <= c);
            }
        }

        /// #32: `^` is "same major" and `~` "same major and minor" also in 0.x (Fabric Loader,
        /// not npm); both include `>=` the target.
        #[test]
        fn caret_y_tilde_de_fabric(
            t in numeric(),
            other in numeric(),
            mode in 0u8..8,
            at in 0usize..4,
            t_zero in any::<bool>(),
            minor_zero in any::<bool>(),
        ) {
            // Plenty of 0.x and 0.0.x: that is where npm and Fabric disagree.
            let mut t = t;
            if t_zero {
                t.0[0] = 0;
            }
            if minor_zero && t.0.len() > 1 {
                t.0[1] = 0;
            }
            // `v` is born from `t` (equal, one component up or down, same prefix with another
            // tail): if it were independent it would almost never share major and minor with `t`.
            let v = near(&t, &other, mode, at);
            let (ts, vs) = (t.render(), v.render());
            let (ge, major, minor) = (
                cmp_padded(&v.0, &t.0) != Ordering::Less,
                padded(&v.0, 0) == padded(&t.0, 0),
                padded(&v.0, 1) == padded(&t.0, 1),
            );
            prop_assert_eq!(fabric_matches(&format!("^{ts}"), &vs), Some(ge && major), "^{} con {}", ts, vs);
            prop_assert_eq!(fabric_matches(&format!("~{ts}"), &vs), Some(ge && major && minor), "~{} con {}", ts, vs);
            // The target itself matches both.
            prop_assert_eq!(fabric_matches(&format!("^{ts}"), &ts), Some(true));
            prop_assert_eq!(fabric_matches(&format!("~{ts}"), &ts), Some(true));
        }

        /// #32: `1.2.x`, `>=a <b` y `||` equivalen a su forma booleana.
        #[test]
        fn comodin_rango_y_alternativas(a in numeric(), b in numeric(), v in numeric(), keep in 1usize..4) {
            let (a_s, b_s, v_s) = (a.render(), b.render(), v.render());
            let range = cmp_padded(&v.0, &a.0) != Ordering::Less && cmp_padded(&v.0, &b.0) == Ordering::Less;
            prop_assert_eq!(fabric_matches(&format!(">={a_s} <{b_s}"), &v_s), Some(range));
            let fixed: Vec<String> = a.0.iter().take(keep).map(u64::to_string).collect();
            let wild = (0..fixed.len()).all(|i| padded(&v.0, i) == padded(&a.0, i));
            prop_assert_eq!(fabric_matches(&format!("{}.x", fixed.join(".")), &v_s), Some(wild));
            let caret = padded(&v.0, 0) == padded(&b.0, 0) && cmp_padded(&v.0, &b.0) != Ordering::Less;
            prop_assert_eq!(
                fabric_matches(&format!(">={a_s} <{b_s} || ^{b_s}"), &v_s),
                Some(range || caret)
            );
        }

        /// Two spellings of the same version (`1.2` and `1.2.0`, `01` and `1`) are equal.
        #[test]
        fn escrituras_equivalentes(core in prop::collection::vec(0u64..50, 1..4), zeros in 1usize..3) {
            let a = core.iter().map(u64::to_string).collect::<Vec<_>>().join(".");
            let b = format!("0{a}{}", ".0".repeat(zeros));
            let (a, b) = (Version::parse(&a).unwrap(), Version::parse(&b).unwrap());
            prop_assert_eq!(a.cmp(&b), Ordering::Equal);
            prop_assert_eq!(&a, &b);
        }
    }
}

#[cfg(test)]
mod props_orden;
