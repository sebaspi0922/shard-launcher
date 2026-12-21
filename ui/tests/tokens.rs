//! Colours come from the tokens in `theme.slint` (`Palette`, `Theme`), not from literals
//! scattered over the screens: a literal does not follow the style the user picks, and
//! changing a style should only touch values.
//!
//! A literal outside `theme.slint` is allowed only with its reason next to it:
//! `// color-ok: <reason>` at the end of the line, or a block between
//! `// color-ok-begin: <reason>` and `// color-ok-end`.

use std::path::{Path, PathBuf};

fn slints(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            slints(&p, out);
        } else if p.extension().is_some_and(|x| x == "slint") {
            out.push(p);
        }
    }
}

/// The code of a line without its string literals and its `//` comment. `in_block` carries
/// a `/* … */` comment over to the next line.
fn code(line: &str, in_block: &mut bool) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if *in_block {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                *in_block = false;
            }
        } else if in_str {
            if c == '\\' {
                chars.next();
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(' ');
        } else if c == '/' && chars.peek() == Some(&'/') {
            break;
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            *in_block = true;
        } else {
            out.push(c);
        }
    }
    out
}

/// CSS colour names that Slint accepts as a colour (`white`, `black`…). Not every one:
/// the ones a hand is likely to write.
const NAMED: &[&str] = &[
    "white", "black", "red", "green", "blue", "gray", "grey", "yellow", "orange", "purple", "pink",
    "cyan", "magenta", "silver", "maroon", "navy", "olive", "teal", "lime", "aqua", "fuchsia",
    "brown", "gold",
];

/// Colour literals in a line of code (already without strings and comments).
fn literals(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    let b = code.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'#' {
            let n = b[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .count();
            if matches!(n, 3 | 4 | 6 | 8) && !b.get(i + 1 + n).is_some_and(|&c| ident(c)) {
                found.push(code[i..=i + n].to_owned());
            }
            i += 1 + n;
            continue;
        }
        if ident(b[i]) && (i == 0 || !(ident(b[i - 1]) || b[i - 1] == b'.')) {
            let n = b[i..].iter().take_while(|&&c| ident(c)).count();
            let word = &code[i..i + n];
            let after = &code[i + n..];
            let call = after.trim_start().starts_with('(');
            // `gold: …` names a property; `ok ? white : …` uses a colour.
            let declared = after.starts_with(':');
            if (call && matches!(word, "rgb" | "rgba" | "hsv"))
                || word == "Colors"
                || (!call && !declared && NAMED.contains(&word))
            {
                found.push(word.to_owned());
            }
            i += n;
            continue;
        }
        i += 1;
    }
    found
}

/// `file:line: literal` for each colour literal without a `color-ok` reason.
fn unexplained(rel: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_block = false;
    let mut allowed_block = false;
    for (n, line) in text.lines().enumerate() {
        let at = format!("{rel}:{}", n + 1);
        if let Some(reason) = line.trim().strip_prefix("// color-ok-begin:") {
            assert!(!allowed_block, "{at}: color-ok-begin inside another one");
            assert!(
                !reason.trim().is_empty(),
                "{at}: color-ok-begin without a reason"
            );
            allowed_block = true;
            continue;
        }
        if line.trim() == "// color-ok-end" {
            assert!(allowed_block, "{at}: color-ok-end without color-ok-begin");
            allowed_block = false;
            continue;
        }
        let reason = line.split_once("// color-ok:").map(|(_, r)| r.trim());
        assert!(reason != Some(""), "{at}: color-ok without a reason");
        let lits = literals(&code(line, &mut in_block));
        if !allowed_block && reason.is_none() {
            out.extend(lits.into_iter().map(|l| format!("{at}: {l}")));
        }
    }
    assert!(!allowed_block, "{rel}: color-ok-begin without color-ok-end");
    out
}

#[test]
fn colours_outside_the_theme_come_from_tokens() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("slint");
    let mut files = Vec::new();
    slints(&root, &mut files);
    files.sort();
    // If the walk does not see the screens, the test proves nothing.
    assert!(files.len() > 30, "only {} .slint files", files.len());
    let mut found = Vec::new();
    for p in files {
        let rel = p
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "theme.slint" {
            continue;
        }
        found.extend(unexplained(&rel, &std::fs::read_to_string(&p).unwrap()));
    }
    assert!(
        found.is_empty(),
        "colour literals outside theme.slint: use a token from Palette or Theme (or add one \
         there), or say why with `// color-ok: <reason>`:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_sees_literals_and_skips_strings_comments_and_reasons() {
    let src = r##"
        background: #FFFFFF24;
        color: ok ? white : Palette.text;
        fill: rgba(0, 0, 0, 50%);
        text: "#1 of 3, white";
        // a #FFF comment
        border-color: c.red > 0 ? Palette.hairline : transparent; /* #000 */
        color: #101010;  // color-ok: on the swatch
        // color-ok-begin: data hue
        if id == "vanilla" { return #6CCB5F; }
        // color-ok-end
        x: #ABC;
    "##;
    let found: Vec<String> = unexplained("t.slint", src)
        .into_iter()
        .map(|l| l.rsplit(": ").next().unwrap().to_owned())
        .collect();
    assert_eq!(found, ["#FFFFFF24", "white", "rgba", "#ABC"]);
}
