//! Fabric Loader writes its dependency errors in the language of the system: English and, today,
//! six more. Here those lines are put into its current English, so that the signatures read one
//! wording only.
//!
//! The sentences are the ones of `net/fabricmc/loader/Messages*.properties` of Fabric Loader
//! (copyright FabricMC, Apache License 2.0), as of 0.20.1 and with the ones it used before. The
//! heading of the error is not translated. Each `{n}` is what the loader puts there: 0 the mod,
//! 1 its version, 2 the other mod, 3 the versions, 4 the ones present and 5 a plural.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

#[derive(Clone, Copy)]
enum Says {
    Missing,
    WrongVersion,
    Breaks,
}

const SENTENCES: &[(Says, &str)] = &[
    // English. The current wording is here as well: a line has to be recognised to be evidence.
    (
        Says::Missing,
        "{0} {1} requires {3} of {2}, which is missing!",
    ),
    (
        Says::WrongVersion,
        "{0} {1} requires {3} of {2}, but only the wrong version{5} present: {4}!",
    ),
    (
        Says::Breaks,
        "{0} {1} is incompatible with {3} of {2}, yet{5} conflicting version{5} present: {4}!",
    ),
    // Until April 2026.
    (
        Says::Breaks,
        "{0} {1} is incompatible with {3} of {2}, but{5} matching version{5} present: {4}!",
    ),
    // Spanish
    (
        Says::Missing,
        "¡{0} {1} necesita {3} de {2}, que no tienes!",
    ),
    (
        Says::WrongVersion,
        "¡{0} {1} necesita {3} de {2}, pero sólo tienes{5}: {4}!",
    ),
    (
        Says::Breaks,
        "¡{0} {1} no es compatible con {3} de {2}, pero tienes{5} : {4}!",
    ),
    // Japanese
    (
        Says::Missing,
        "{0} {1} は {3} の {2} を必要としますが、そのModがありません!",
    ),
    (
        Says::WrongVersion,
        "{0} {1} は {3} の {2} を必要としますが、異なるバージョンのModが読み込まれています: {4}!",
    ),
    (
        Says::Breaks,
        "{0} {1} は {3} の {2} と互換性がないのに、そのModが存在します: {4}!",
    ),
    // Korean
    (
        Says::Missing,
        "{0}({1} 버전)은 {2}({3})이 필요하지만, 해당 모드가 빠져 있습니다!",
    ),
    (
        Says::WrongVersion,
        "{0}({1} 버전)은 {2}({3})이 필요하지만, 잘못된 버전({4})이 있습니다!",
    ),
    (
        Says::Breaks,
        "{0}({1} 버전)은 {2}({3})과 호환되지 않는데, 해당 버전({4})이 있습니다!",
    ),
    // Vietnamese
    (
        Says::Missing,
        "{0} {1} yêu cầu {3} trên {2}, hiện đang thiếu!",
    ),
    (
        Says::WrongVersion,
        "{0} {1} yêu cầu {3} của {2}, nhưng chỉ có phiên bản sai{5} có mặt: {4}!",
    ),
    (
        Says::Breaks,
        "{0} {1} không tương thích với {3} của {2}, nhưng{5} phiên bản phù hợp{5} có mặt: {4}!",
    ),
    // Simplified Chinese
    (Says::Missing, "{0} {1} 需要 {2} 的 {3}，但没有安装它！"),
    (
        Says::WrongVersion,
        "{0} {1} 需要 {2} 的 {3}，但已经安装了的版本 {4} 不对！",
    ),
    (
        Says::Breaks,
        "{0} {1} 与 {2} 的 {3} 不兼容，但已经安装了的版本是 {4}！",
    ),
    // Traditional Chinese
    (Says::Missing, "{0} {1} 需要 {3} {2}，但該版本缺失！"),
    (
        Says::WrongVersion,
        "{0} {1} 需要 {3} {2}，但只有錯誤的版本可用：{4}！",
    ),
    (
        Says::Breaks,
        "{0} {1} 與 {3} {2} 不相容，但有匹配的版本可用：{4}！",
    ),
];

static PATTERNS: LazyLock<Vec<(Says, Regex)>> = LazyLock::new(|| {
    SENTENCES
        .iter()
        .map(|(says, s)| (*says, pattern(s)))
        .collect()
});

/// The regular expression of a sentence, for text already in lowercase.
fn pattern(sentence: &str) -> Regex {
    let mut re = String::from(r"^\s*- ");
    let mut rest = sentence;
    while let Some(c) = rest.chars().next() {
        if c == '{' {
            re.push_str(match &rest[1..2] {
                "0" => r"(?P<mod>.*?'\s*\((?P<id>[a-z0-9_\-]+)\))",
                "1" => r"(?P<version>\S+)",
                // A mod that is not installed has no name, only its id.
                "2" => {
                    r"(?:(?:(?:el )?mod |모드 |模[组組] )?'.*?'\s*\((?P<other>[a-z0-9_\-]+)\)|(?P<missing>[a-z0-9_\-]+))"
                }
                "3" => "(?P<range>.+?)",
                "4" => "(?P<present>.*?)",
                _ => ".*?",
            });
            rest = &rest[3..];
        } else if matches!(c, '\u{80}'..='\u{2ff}' | '\u{1e00}'..='\u{1eff}') {
            // Accented letters: Windows writes the output of the game in its old code page and
            // they arrive broken.
            re.push_str(r"(?:[^\x00-\x7f]|\?){1,3}");
            rest = &rest[c.len_utf8()..];
        } else {
            re.push_str(&regex::escape(&c.to_lowercase().to_string()));
            rest = &rest[c.len_utf8()..];
        }
    }
    re.push_str(r"\s*$");
    Regex::new(&re).expect("valid regular expression")
}

fn read(line: &str) -> Option<(Says, Captures<'_>)> {
    // Cheap check first: these lines go in a list and quote the name of the mod.
    if !line.trim_start().starts_with("- ") || !line.contains('\'') {
        return None;
    }
    PATTERNS
        .iter()
        .find_map(|(says, re)| Some((*says, re.captures(line)?)))
}

/// Is it one of those lines, in any language? `line` in lowercase.
pub(crate) fn is_dependency_line(line: &str) -> bool {
    read(line).is_some()
}

/// `text` (in lowercase) with those lines in the current English. The versions asked for stay as
/// the loader wrote them: they are shown to the player.
pub(crate) fn in_english(text: &str) -> Cow<'_, str> {
    if !text.lines().any(is_dependency_line) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 64);
    for line in text.split_inclusive('\n') {
        let Some((says, c)) = read(line.trim_end_matches(['\n', '\r'])) else {
            out.push_str(line);
            continue;
        };
        let get = |name| c.name(name).map_or("", |m| m.as_str());
        let (who, version, range) = (get("id"), get("version"), get("range"));
        let other = c.name("other").or(c.name("missing"));
        let other = other.map_or("", |m| m.as_str());
        let present = get("present");
        let end = match says {
            Says::Missing => "which is missing!".to_owned(),
            Says::WrongVersion => format!("but only the wrong version is present: {present}!"),
            Says::Breaks => format!("yet a conflicting version is present: {present}!"),
        };
        let verb = match says {
            Says::Breaks => "is incompatible with",
            _ => "requires",
        };
        out.push_str(&format!(
            "\t - mod '{who}' ({who}) {version} {verb} {range} of mod '{other}' ({other}), {end}\n"
        ));
    }
    Cow::Owned(out)
}
