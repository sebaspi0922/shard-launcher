//! Colours come from the tokens in `theme.slint` (`Palette`, `Theme`), not from literals
//! scattered over the screens: a literal does not follow the style the user picks, and
//! changing a style should only touch values.
//!
//! A literal outside `theme.slint` is allowed only with its reason next to it:
//! `// color-ok: <reason>` at the end of the line, or a block between
//! `// color-ok-begin: <reason>` and `// color-ok-end`.
//!
//! Text is never smaller than 12 px, in `theme.slint` or anywhere else.
//!
//! An edge or a divider of 1 px is `Theme.hairline`: in a small window a bare `1px` is less than
//! one physical pixel, and the software renderer paints nothing.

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

/// Smallest text of the app, in px.
const MIN_TEXT_PX: f32 = 12.0;

/// Text sizes in a line of code (already without strings and comments) that are under
/// 12 px or can be: a `…px` literal below it, or a size scaled with `*` without a
/// `max(12px, …)`. A bare `size:` is a text size only inside a `TextStyle` (it carries a
/// `weight:`); elsewhere it is the size of an icon or a spinner.
fn small_text(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    for (i, key) in code.match_indices("size:") {
        let prefix = &code[code[..i].rfind(|c| !ident(c)).map_or(0, |p| p + 1)..i];
        let style = prefix.is_empty() && code[i..].contains("weight:");
        if !(style || matches!(prefix, "font-" | "text-")) {
            continue;
        }
        let rest = &code[i + key.len()..];
        let mut depth = 0;
        let end = rest.find(|c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            c == ';' || c == '}' || (c == ',' && depth == 0)
        });
        let value = rest[..end.unwrap_or(rest.len())].trim();
        let small = value.match_indices("px").any(|(at, _)| {
            let from = value[..at].rfind(|c: char| !c.is_ascii_digit() && c != '.');
            let n = &value[from.map_or(0, |p| p + 1)..at];
            n.parse::<f32>().is_ok_and(|n| n < MIN_TEXT_PX)
        });
        if small || (value.contains('*') && !value.starts_with("max(12px,")) {
            found.push(value.to_owned());
        }
    }
    found
}

/// What is one physical pixel at 0.8, the smallest scale of the app (`ui_scale_for`).
const MIN_LINE_PX: f32 = 1.25;

/// For a border, more: a screen set below 100 % takes the total lower, and there 1.5 px is also
/// less than a pixel.
const MIN_BORDER_PX: f32 = 2.0;

/// Borders and lines in a line of code (already without strings and comments) that a small
/// window would lose: a `border-width`, `width` or `height` that is, or can be, a literal
/// under 1.25 px (a border, under 2 px). Inside a sum or a `max(…)` it is not a thickness.
fn thin_lines(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    for key in ["width:", "height:"] {
        for (i, _) in code.match_indices(key) {
            let prefix = &code[code[..i].rfind(|c| !ident(c)).map_or(0, |p| p + 1)..i];
            if !matches!(prefix, "" | "border-") {
                continue;
            }
            let min = if prefix.is_empty() {
                MIN_LINE_PX
            } else {
                MIN_BORDER_PX
            };
            let rest = &code[i + key.len()..];
            let value = rest[..rest.find([';', '}']).unwrap_or(rest.len())].trim();
            // Each branch of `a ? 1px : (b ? 2px : 1px)`.
            let thin = value.split(['?', ':']).any(|b| {
                b.trim_matches([' ', '(', ')'])
                    .strip_suffix("px")
                    .and_then(|n| n.parse::<f32>().ok())
                    .is_some_and(|n| n > 0.0 && n < min)
            });
            if thin {
                found.push(value.to_owned());
            }
        }
    }
    found
}

/// Each `.slint` file with its path from `ui/slint`.
fn sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("slint");
    let mut files = Vec::new();
    slints(&root, &mut files);
    files.sort();
    // If the walk does not see the screens, the test proves nothing.
    assert!(files.len() > 30, "only {} .slint files", files.len());
    let rel = |p: &Path| {
        p.strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    };
    files
        .iter()
        .map(|p| (rel(p), std::fs::read_to_string(p).unwrap()))
        .collect()
}

#[test]
fn colours_outside_the_theme_come_from_tokens() {
    let mut found = Vec::new();
    for (rel, text) in sources() {
        if rel != "theme.slint" {
            found.extend(unexplained(&rel, &text));
        }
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

/// What floats over the page keeps its line in every style: dialogs, menus, panels and toasts,
/// and the first run. How many there are in each file.
const FLOATING: [(&str, usize); 6] = [
    // Snackbar and FormDialog.
    ("components/feedback.slint", 2),
    ("components/menu.slint", 1),
    ("screens/accounts.slint", 1),
    ("screens/first_run.slint", 1),
    ("screens/home.slint", 1),
    ("screens/servers.slint", 1),
];

/// Lines with a `border-width: Theme.hairline;` whose next line is
/// `border-color: Palette.border;`. The edge of a control is `border-strong`, and is not here.
fn fixed_edges(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    lines
        .windows(2)
        .enumerate()
        .filter(|(_, w)| {
            **w == [
                "border-width: Theme.hairline;",
                "border-color: Palette.border;",
            ]
        })
        .map(|(n, _)| n + 1)
        .collect()
}

#[test]
fn cards_take_their_edge_from_the_theme() {
    let mut found = Vec::new();
    for (rel, text) in sources() {
        let floating = FLOATING.iter().find(|(f, _)| *f == rel).map_or(0, |f| f.1);
        let edges = fixed_edges(&text);
        if edges.len() != floating {
            found.push(format!("{rel}: {floating} expected, at {edges:?}"));
        }
    }
    assert!(
        found.is_empty(),
        "a card or a panel with a fixed line: use `border-width: Theme.card-edge;` (in Shard \
         surfaces separate by tone), or update FLOATING:\n{}",
        found.join("\n")
    );
}

#[test]
fn no_text_is_smaller_than_12_px() {
    let mut found = Vec::new();
    for (rel, text) in sources() {
        let mut in_block = false;
        for (n, line) in text.lines().enumerate() {
            let small = small_text(&code(line, &mut in_block));
            found.extend(small.into_iter().map(|v| format!("{rel}:{}: {v}", n + 1)));
        }
    }
    assert!(
        found.is_empty(),
        "text under 12 px: use a role of Type (or `max(12px, …)` for a size that scales):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_size_check_sees_text_and_skips_icons() {
    for (line, expected) in [
        ("font-size: 11.5px;", &["11.5px"][..]),
        ("text-size: on ? 14px : 9px;", &["on ? 14px : 9px"]),
        ("style: { size: 11px, weight: 600 };", &["11px"]),
        (
            "a: { size: T.x.size * 0.75, weight: 400 }; font-size: 26px * 0.36;",
            &["T.x.size * 0.75", "26px * 0.36"],
        ),
        ("font-size: max(12px, root.size * 0.36);", &[]),
        (
            "style: { size: 12px, weight: 400 }; font-size: 12.5px;",
            &[],
        ),
        ("Icon { size: 11px; } icon-size: 10px;", &[]),
        ("font-size: root.size;", &[]),
    ] {
        assert_eq!(small_text(line), expected, "{line}");
    }
}

#[test]
fn thin_edges_and_dividers_come_from_the_theme() {
    let mut found = Vec::new();
    for (rel, text) in sources() {
        let mut in_block = false;
        for (n, line) in text.lines().enumerate() {
            let thin = thin_lines(&code(line, &mut in_block));
            found.extend(thin.into_iter().map(|v| format!("{rel}:{}: {v}", n + 1)));
        }
    }
    assert!(
        found.is_empty(),
        "lines that vanish in a small window: use `Theme.hairline` (or `max(…, Theme.hairline)` \
         for one a little thicker than 1 px):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_line_check_sees_edges_and_skips_sizes() {
    for (line, expected) in [
        ("border-width: 1px;", &["1px"][..]),
        (
            "border-width: on ? 0 : (hot ? 1.5px : 1.2px);",
            &["on ? 0 : (hot ? 1.5px : 1.2px)"],
        ),
        ("Rectangle { y: 0; height: 1px; }", &["1px"]),
        ("Rectangle { x: 0; width: 1px }", &["1px"]),
        ("border-width: Theme.hairline; height: 1.55px;", &[]),
        ("border-width: on ? 0 : 1.5px;", &["on ? 0 : 1.5px"]),
        ("border-width: on ? 2px : max(1.5px, Theme.hairline);", &[]),
        ("width: parent.width - 1px; stroke-width: 1px;", &[]),
        ("width: max(1px, root.width); border-width: 0px;", &[]),
    ] {
        assert_eq!(thin_lines(line), expected, "{line}");
    }
}
