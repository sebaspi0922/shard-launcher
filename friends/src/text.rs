//! What a text from another computer has to look like to be shown or used.

/// Longest name of a person, in characters.
pub const MAX_NAME: usize = 24;
/// Longest Minecraft or loader version.
const MAX_VERSION: usize = 40;
/// Longest host name.
const MAX_DOMAIN: usize = 253;

/// Characters that are not seen or that change the order of what is around them: with them a
/// name could look like another person's or rewrite the sentence it is in.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}')
}

/// Marks that stack on the letter before them.
fn stacks(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{0483}'..='\u{0489}' | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// The name as it is shown, or `None` if it cannot be shown. Nothing is removed from the middle:
/// a name with something hidden is refused, not repaired into another one.
pub fn name(raw: &str) -> Option<String> {
    let name = raw.trim();
    let fits = name.chars().count() <= MAX_NAME;
    let readable = name.chars().any(char::is_alphanumeric);
    let marks = name.chars().zip(name.chars().skip(1));
    let clean =
        !name.chars().any(hidden) && !marks.into_iter().any(|(a, b)| stacks(a) && stacks(b));
    (fits && readable && clean).then(|| name.to_owned())
}

/// A Minecraft or loader version. It ends in URLs and folder names, so only what they use.
pub fn version(v: &str) -> bool {
    (1..=MAX_VERSION).contains(&v.len())
        && v.starts_with(|c: char| c.is_ascii_alphanumeric())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
        && !v.contains("..")
}

/// The loaders a friend's world can ask for: the ones where e4mc runs.
pub fn loader(l: &str) -> bool {
    matches!(l, "fabric" | "quilt" | "forge" | "neoforge")
}

/// An address that e4mc gives (`word-word.relay.e4mc.link`), the only one a friend can send:
/// with any other, an invitation would be a way of sending someone to any server.
pub fn e4mc_domain(d: &str) -> bool {
    let Some(rest) = d.strip_suffix(".e4mc.link") else {
        return false;
    };
    let mut labels = rest.split('.');
    d.len() <= MAX_DOMAIN
        && labels.clone().all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && labels.next().is_some_and(|word| word.contains('-'))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn names_people_use() {
        for n in [
            "Ana",
            "  Beto ",
            "xX_Kiko_Xx",
            "José María",
            "Zoë",
            "ひなた",
            "Дима",
            "R2-D2 🐸",
        ] {
            assert_eq!(name(n).as_deref(), Some(n.trim()), "{n}");
        }
    }

    #[test]
    fn names_that_hide_something() {
        for n in [
            "",
            "   ",
            "...",
            "🐸",
            "Ana\n",
            "Ana\nBeto",
            "A\u{200B}na",
            "\u{202E}anA",
            "Ana\u{2066}",
            "Ana\u{0}",
            "A\u{0301}\u{0301}\u{0301}na",
            "\u{3164}",
            "Ana\u{FE0F}",
            "Ana\u{E0041}",
        ] {
            // Only what is around a name is cut; the newline at the end is a plain space.
            let expected = (n == "Ana\n").then(|| "Ana".to_owned());
            assert_eq!(name(n), expected, "{n:?}");
        }
        assert!(name(&"a".repeat(MAX_NAME)).is_some());
        assert!(name(&"a".repeat(MAX_NAME + 1)).is_none());
    }

    #[test]
    fn versions() {
        for v in [
            "1.21.8",
            "26.3",
            "26.4-pre-2",
            "25w14a",
            "0.19.3",
            "1.20.1-47.4.0",
            "21.1.200+x",
        ] {
            assert!(version(v), "{v}");
        }
        for v in [
            "",
            ".",
            "../../etc",
            "1..2",
            "1.21/../x",
            "1.21 8",
            "1.21%2f",
            "-jar",
            "1.21\0",
            "1:2",
        ] {
            assert!(!version(v), "{v:?}");
        }
        assert!(!version(&"1".repeat(MAX_VERSION + 1)));
    }

    #[test]
    fn only_e4mc_addresses() {
        for d in [
            "brave-otter.cl.e4mc.link",
            "a-b.e4mc.link",
            "one-two-three.eu.test.e4mc.link",
        ] {
            assert!(e4mc_domain(d), "{d}");
        }
        for d in [
            "",
            "e4mc.link",
            ".e4mc.link",
            "brave.cl.e4mc.link",
            "brave-otter.cl.e4mc.link.evil.example",
            "evil.example",
            "evil.example/.e4mc.link",
            "brave-otter.cl.e4mc.link:25565",
            "a-b..e4mc.link",
            "Brave-Otter.cl.e4mc.link",
            "a-b@evil.example#.e4mc.link",
            "a-b .e4mc.link",
            "-a-b.e4mc.link",
            "brave-otter.cl.e4mc.link\n",
            "10.0.0.1",
        ] {
            assert!(!e4mc_domain(d), "{d:?}");
        }
    }

    proptest! {
        #[test]
        fn a_shown_name_is_one_short_line(raw in "\\PC*|.{0,40}") {
            if let Some(n) = name(&raw) {
                prop_assert!(n.chars().count() <= MAX_NAME);
                prop_assert!(!n.chars().any(hidden));
                prop_assert_eq!(name(&n), Some(n));
            }
        }

        #[test]
        fn an_accepted_address_is_only_a_host(d in "[a-z@:/%.-]{0,20}(\\.e4mc\\.link)?") {
            if e4mc_domain(&d) {
                prop_assert!(!d.contains(['@', ':', '/', '%', ' ']));
            }
        }
    }
}
