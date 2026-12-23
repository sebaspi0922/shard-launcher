//! The version that a mod asks for, in the language of the interface. The loaders say it in
//! English in their log («any 0.8.x version», «1.0 or above, and below 2.0»), and the core passes
//! on those words.
use crate::i18n;

/// Words with which the loaders say a condition.
const WORDING: [&str; 7] = [
    "any", "version", "between", "above", "below", "later", "earlier",
];

fn say(lang: &str, key: &str, version: &str) -> String {
    i18n::text(lang, &format!("doctorExpected{key}")).replace("{version}", version)
}

/// `[0.25.0 , ∞)`, which Quilt puts after the word «version».
fn quilt(lang: &str, range: &str) -> Option<String> {
    let (from, to) = range.split_once(" , ")?;
    let bound = |v: &str, included: bool, keys: [&str; 2]| {
        (!v.ends_with('∞')).then(|| say(lang, keys[usize::from(included)], v))
    };
    let start = from.strip_prefix(['[', '('])?.trim();
    let end = to.strip_suffix([']', ')'])?.trim();
    let bounds = [
        bound(start, from.starts_with('['), ["After", "From"]),
        bound(end, to.ends_with(']'), ["Before", "UpTo"]),
    ];
    let bounds: Vec<String> = bounds.into_iter().flatten().collect();
    (!bounds.is_empty()).then(|| bounds.join(&format!(" {} ", say(lang, "And", ""))))
}

/// Takes one condition from the front of `words`.
fn condition<'a, 'b>(lang: &str, words: &'b [&'a str]) -> Option<(String, &'b [&'a str])> {
    let say = |key: &str, v: &str| say(lang, key, v);
    let between = |a: &str, from: bool, b: &str, to: bool| {
        format!(
            "{} {} {}",
            say(if from { "From" } else { "After" }, a),
            say("And", ""),
            say(if to { "UpTo" } else { "Before" }, b)
        )
    };
    let number = |v: &str| v.starts_with(|c: char| c.is_ascii_digit());
    let included = |w: &str| match w {
        "(inclusive)" => Some(true),
        "(exclusive)" => Some(false),
        _ => None,
    };
    Some(match words {
        // Fabric and Quilt.
        [
            "any",
            "version",
            "between",
            a,
            from,
            "and",
            b,
            to,
            rest @ ..,
        ] if included(from).is_some() && included(to).is_some() => {
            (between(a, included(from)?, b, included(to)?), rest)
        }
        ["any", "version", "before", v, rest @ ..] => (say("Before", v), rest),
        ["any", "version", "after", v, rest @ ..] => (say("After", v), rest),
        ["any", "version", rest @ ..] => (say("Any", ""), rest),
        ["any", v, "version", rest @ ..] if number(v) => ((*v).to_owned(), rest),
        [
            "at",
            "least",
            "version",
            v,
            "or",
            "any",
            "newer",
            "version",
            rest @ ..,
        ] => (say("From", v), rest),
        // Forge and NeoForge.
        ["between", a, "and", b, to, rest @ ..] if included(to).is_some() => {
            (between(a, included(to)?, b, included(to)?), rest)
        }
        ["above", v, rest @ ..] if number(v) => (say("After", v), rest),
        ["below", v, rest @ ..] if number(v) => (say("Before", v), rest),
        ["version", rest @ ..] | rest => match rest {
            [v, "or", "later" | "above", rest @ ..] if number(v) => (say("From", v), rest),
            [v, "or", "earlier" | "below", rest @ ..] if number(v) => (say("UpTo", v), rest),
            [v, rest @ ..] if number(v) => ((*v).to_owned(), rest),
            _ => return None,
        },
    })
}

/// `None` if it is not one of those sentences: a range such as `>=0.8` or `[1.0,2.0)` reads the
/// same in every language.
pub(super) fn translate(lang: &str, text: &str) -> Option<String> {
    // Forge colors its messages: «§o41.1.0 or above§r».
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '§' => {
                chars.next();
            }
            ',' => plain.push_str(" , "),
            c => plain.push(c),
        }
    }
    if let Some(range) = plain
        .trim()
        .strip_prefix("version ")
        .and_then(|r| quilt(lang, r))
    {
        return Some(range);
    }
    let words: Vec<&str> = plain.split_whitespace().collect();
    // What a mod declares («1.20.1 or 1.20.2») is shown as it is written.
    if !words.iter().any(|w| WORDING.contains(w)) {
        return None;
    }
    let (mut out, mut rest) = condition(lang, &words)?;
    loop {
        let (link, next) = match rest {
            [] => return Some(out),
            [",", "and", next @ ..] => {
                (format!(" {} ", i18n::text(lang, "doctorExpectedAnd")), next)
            }
            [",", next @ ..] => (", ".to_owned(), next),
            ["or", next @ ..] => (format!(" {} ", i18n::text(lang, "doctorExpectedOr")), next),
            _ => return None,
        };
        let (more, left) = condition(lang, next)?;
        out.push_str(&link);
        out.push_str(&more);
        rest = left;
    }
}
