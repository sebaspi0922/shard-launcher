use std::cmp::Ordering::{self, Equal, Greater, Less};

use super::MavenVersion;
use crate::doctor::version::{maven_cmp, maven_matches};

fn compare(a: &str, b: &str) -> Ordering {
    MavenVersion::parse(a).compare(&MavenVersion::parse(b))
}

/// What `DefaultArtifactVersion.compareTo` of maven-artifact 3.8.5 answers for each pair.
#[test]
fn it_orders_like_the_library_of_maven() {
    for (a, b, expected) in [
        ("1.20.1-1.5.2-neoforge", "1.20.1", Greater),
        ("1.20.1-1.5.2-neoforge", "1.20.1-", Greater),
        (
            "1.20.1-1.5.2-neoforge",
            "1.20.1-1.0.0-beta.1-forge",
            Greater,
        ),
        ("1.20.1-1.5.2-neoforge", "1.20.1-1.6", Less),
        ("1.20.1-1.5.2-neoforge", "1.20.1.1", Less),
        ("1.20.1-1.5.2-neoforge", "1.20.2", Less),
        ("1.20.1-forge", "1.20.1", Greater),
        ("1.20.1-forge", "1.20.1-1", Less),
        ("1.0-beta.6", "1.0", Less),
        ("1.0-beta.6", "1.0-beta.10", Less),
        ("1.0-alpha", "1.0-beta", Less),
        ("1.0-beta", "1.0-rc1", Less),
        ("1.0-rc1", "1.0-SNAPSHOT", Less),
        ("1.0-SNAPSHOT", "1.0", Less),
        ("1.0-cr1", "1.0-rc1", Equal),
        ("1.0b2", "1.0-beta-2", Equal),
        ("1.0.0", "1", Equal),
        ("1.0-0", "1", Equal),
        ("1.0-1", "1-1", Equal),
        ("01.02", "1.2", Equal),
        ("1.0-final", "1.0", Equal),
        ("1.0-sp", "1.0", Greater),
        ("1.0-sp", "1.0-1", Less),
        ("1.0-pre1", "1.0", Greater),
        ("1.2.3+mc1.20.1", "1.2.3", Greater),
        ("v1.2", "1.0", Less),
        ("99999999999999999999", "100000000000000000000", Less),
        ("1.a", "1-1", Less),
        ("1-1.0-1", "1-1-1", Equal),
    ] {
        assert_eq!(compare(a, b), expected, "{a} and {b}");
        assert_eq!(compare(b, a), expected.reverse(), "{b} and {a}");
    }
}

/// Maven's order has cycles; [`maven_cmp`] is not for sorting.
#[test]
fn it_has_cycles_like_the_one_of_maven() {
    assert_eq!(compare("1-alpha", "1.sp"), Greater);
    assert_eq!(compare("1.sp", "1"), Greater);
    assert_eq!(compare("1", "1-alpha"), Greater);
}

/// The version of a hostile jar can take up 1 MiB: it is not split.
#[test]
fn a_huge_version_is_not_understood() {
    let huge = format!("1-{}", "1a".repeat(500_000));
    assert_eq!(maven_matches("[0,)", &huge), None);
    assert_eq!(maven_matches(&format!("[{huge},)"), "1.0"), None);
    assert_eq!(maven_cmp(&huge, "1.0"), Less);
}
