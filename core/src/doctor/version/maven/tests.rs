use std::cmp::Ordering::{self, Equal, Greater, Less};

use super::MavenVersion;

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

/// Each `-` nests a list in Maven: a huge version from a hostile jar cannot use up the stack.
#[test]
fn a_huge_version_is_compared_without_recursion() {
    let deep = "1-".repeat(500_000);
    assert_eq!(compare(&deep, &format!("{deep}1")), Less);
    assert_eq!(compare(&deep, &deep), Equal);
}
