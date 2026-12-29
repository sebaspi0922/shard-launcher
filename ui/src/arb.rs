//! ARB (the `.arb` files in `ui/i18n`, Flutter's format) → gettext `.po` catalogs that
//! Slint bundles with `@tr`. Used by `build.rs` (with `#[path]`) and the tests; it
//! does not depend on anything in the app.
//!
//! Convention: the `msgid` is the ARB key (`@tr("instancesTitle")`).
//! - `{nombre}` becomes `{0}`, `{1}`... in the order in which it first appears in the
//!   template (`app_es.arb`, same as `l10n.yaml`). In Slint the arguments go in that
//!   order: `@tr("createDone", name)`.
//! - `{n, plural, one{…} few{…} many{…} other{…}}` becomes a plural entry; the plural variable
//!   is `{n}`: `@tr("instancesCount" | "instancesCount" % total)`. The forms are those of the
//!   language ([`Plural::forms`]): in Russian `one` is also 21 and 101.
//! - `=1{…}` is exactly 1. gettext has no such form: where `one` is only 1 it does as `one`, and
//!   elsewhere it comes out as another key, `<key>.one`. The same with `=0{…}`: `<key>.zero`.

use std::collections::HashMap;

use serde_json::Value;

use crate::languages::Plural;

/// A message already converted to the `@tr` syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    Simple(String),
    /// The forms of the language, in its order.
    Plural(Vec<String>),
}

/// `(key, ICU message)` in file order, without metadata (`@…`).
pub fn parse_arb(json: &str) -> Result<Vec<(String, String)>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let obj = v.as_object().ok_or("el ARB no es un objeto")?;
    Ok(obj
        .iter()
        .filter(|(k, _)| !k.starts_with('@'))
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
        .collect())
}

/// Un trozo de un mensaje ICU de primer nivel.
#[derive(Debug)]
enum Part<'a> {
    Text(&'a str),
    Arg(&'a str),
    /// (variable, [(selector, texto)])
    Plural(&'a str, Vec<(&'a str, &'a str)>),
}

/// Index of the `}` that closes the `{` at `s[open]`.
pub(crate) fn matching(s: &str, open: usize) -> Result<usize, String> {
    let mut depth = 0;
    for (i, ch) in s[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(open + i);
                }
            }
            _ => {}
        }
    }
    Err(format!("llave sin cerrar en «{s}»"))
}

fn parts(msg: &str) -> Result<Vec<Part<'_>>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = msg[pos..].find('{') {
        let open = pos + rel;
        if open > pos {
            out.push(Part::Text(&msg[pos..open]));
        }
        let close = matching(msg, open)?;
        let inner = &msg[open + 1..close];
        let mut fields = inner.splitn(3, ',');
        let var = fields.next().unwrap_or("").trim();
        match (fields.next().map(str::trim), fields.next()) {
            (None, _) => out.push(Part::Arg(var)),
            (Some("plural"), Some(cases)) => out.push(Part::Plural(var, plural_cases(cases)?)),
            (Some(kind), _) => return Err(format!("formato ICU no soportado: {kind} en «{msg}»")),
        }
        pos = close + 1;
    }
    if pos < msg.len() {
        out.push(Part::Text(&msg[pos..]));
    }
    Ok(out)
}

fn plural_cases(s: &str) -> Result<Vec<(&str, &str)>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = s[pos..].find('{') {
        let open = pos + rel;
        let selector = s[pos..open].trim();
        let close = matching(s, open)?;
        out.push((selector, &s[open + 1..close]));
        pos = close + 1;
    }
    Ok(out)
}

/// Names of the arguments (without the plural variable) in order of appearance. It is
/// taken from the template so that all languages share the same argument order.
pub fn arg_order(msg: &str) -> Result<Vec<String>, String> {
    fn walk(msg: &str, plural_var: Option<&str>, out: &mut Vec<String>) -> Result<(), String> {
        for p in parts(msg)? {
            match p {
                Part::Text(_) => {}
                Part::Arg(a) => {
                    if Some(a) != plural_var && !out.iter().any(|o| o == a) {
                        out.push(a.to_owned());
                    }
                }
                Part::Plural(var, cases) => {
                    for (_, text) in cases {
                        walk(text, Some(var), out)?;
                    }
                }
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(msg, None, &mut out)?;
    Ok(out)
}

/// Replaces `{arg}` with `{i}` (or `{n}` if it is the plural variable).
fn render(msg: &str, order: &[String], plural_var: Option<&str>) -> Result<String, String> {
    let mut out = String::new();
    for p in parts(msg)? {
        match p {
            Part::Text(t) => out.push_str(t),
            Part::Arg(a) if Some(a) == plural_var => out.push_str("{n}"),
            Part::Arg(a) => {
                let i = order
                    .iter()
                    .position(|o| o == a)
                    .ok_or_else(|| format!("argumento «{a}» que no está en la plantilla"))?;
                out.push_str(&format!("{{{i}}}"));
            }
            Part::Plural(..) => return Err(format!("plural anidado en «{msg}»")),
        }
    }
    Ok(out)
}

/// Converts a message. Returns `(key suffix, message)`: `""` for the key, `".zero"` for the `=0`
/// case and `".one"` for exactly 1.
pub fn convert(
    msg: &str,
    order: &[String],
    rule: Plural,
) -> Result<Vec<(&'static str, Msg)>, String> {
    let ps = parts(msg)?;
    let Some(pi) = ps.iter().position(|p| matches!(p, Part::Plural(..))) else {
        return Ok(vec![("", Msg::Simple(render(msg, order, None)?))]);
    };
    let Part::Plural(var, cases) = &ps[pi] else {
        unreachable!()
    };
    // The text outside the plural (prefix and suffix) is copied into each form.
    let piece = |range: std::ops::Range<usize>| -> String {
        ps[range]
            .iter()
            .map(|p| match p {
                Part::Text(t) => (*t).to_owned(),
                Part::Arg(a) => format!("{{{a}}}"),
                Part::Plural(..) => String::new(),
            })
            .collect()
    };
    let (pre, post) = (piece(0..pi), piece(pi + 1..ps.len()));
    let render_case = |text: &str| render(&format!("{pre}{text}{post}"), order, Some(var));
    let mut forms = Vec::new();
    for name in rule.forms() {
        // The Slint side cannot tell 1 from 21: `=1` is only for the languages where `one` is 1.
        let exact = *name == "one" && matches!(rule, Plural::One | Plural::Polish);
        let text = case(cases, name)
            .or_else(|| case(cases, "=1").filter(|_| exact))
            .or_else(|| case(cases, "other"))
            .ok_or_else(|| format!("plural sin «other» en «{msg}»"))?;
        forms.push(render_case(text)?);
    }
    let one = match case(cases, "=1") {
        Some(text) => render_case(text)?,
        None => forms[rule.form(1)].clone(),
    };
    let mut out = vec![("", Msg::Plural(forms)), (".one", Msg::Simple(one))];
    if let Some(zero) = case(cases, "=0") {
        out.push((".zero", Msg::Simple(render_case(zero)?)));
    }
    Ok(out)
}

fn case<'a>(cases: &[(&str, &'a str)], selector: &str) -> Option<&'a str> {
    let found = cases.iter().find(|(s, _)| *s == selector);
    found.map(|(_, text)| *text)
}

/// The text of a message with its arguments and, if it has a plural, the case of its number:
/// `=n`, the form of the language or `other`. What the window writes from Rust; an argument that
/// is missing leaves nothing.
pub fn format(msg: &str, rule: Plural, args: &[(&str, &str)]) -> String {
    let value = |name: &str| {
        let found = args.iter().find(|(k, _)| *k == name);
        found.map_or("", |(_, v)| *v)
    };
    let Ok(parts) = parts(msg) else {
        return msg.to_owned();
    };
    let mut out = String::new();
    for part in parts {
        match part {
            Part::Text(t) => out.push_str(t),
            Part::Arg(a) => out.push_str(value(a)),
            Part::Plural(var, cases) => {
                let n = value(var).parse().unwrap_or(0);
                let text = case(&cases, &format!("={n}"))
                    .or_else(|| case(&cases, rule.forms()[rule.form(n)]))
                    .or_else(|| case(&cases, "other"))
                    .unwrap_or("");
                out.push_str(&format(text, rule, args));
            }
        }
    }
    out
}

/// The variable of the plural of a message.
pub fn plural_var(msg: &str) -> Option<&str> {
    parts(msg).ok()?.into_iter().find_map(|p| match p {
        Part::Plural(var, _) => Some(var),
        _ => None,
    })
}

/// Shape of a message, to compare languages in the tests: top-level arguments and, for
/// each plural, its variable and its cases (selector → arguments of the case, without
/// the variable).
#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Firma {
    pub args: std::collections::BTreeSet<String>,
    pub plurales: Vec<(
        String,
        std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    )>,
}

#[cfg(test)]
pub(crate) fn firma(msg: &str) -> Result<Firma, String> {
    let mut f = Firma {
        args: Default::default(),
        plurales: Vec::new(),
    };
    for p in parts(msg)? {
        match p {
            Part::Text(_) => {}
            Part::Arg(a) => {
                f.args.insert(a.to_owned());
            }
            Part::Plural(var, cases) => {
                let mut casos = std::collections::BTreeMap::new();
                for (sel, text) in cases {
                    let args = arg_order(text)?.into_iter().filter(|a| a != var).collect();
                    casos.insert(sel.to_owned(), args);
                }
                f.plurales.push((var.to_owned(), casos));
            }
        }
    }
    Ok(f)
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A language's messages, with the English one where it has none yet: a new text never shows as a
/// key.
pub fn complete(lang_arb: &str, english_arb: &str) -> Result<Vec<(String, String)>, String> {
    let own: HashMap<_, _> = parse_arb(lang_arb)?.into_iter().collect();
    let english = parse_arb(english_arb)?.into_iter();
    Ok(english
        .map(|(key, en)| {
            let msg = own.get(&key).cloned().unwrap_or(en);
            (key, msg)
        })
        .collect())
}

/// `.po` catalog of a language. `template` fixes the argument order.
pub fn to_po(
    msgs: &[(String, String)],
    template: &[(String, String)],
    rule: Plural,
) -> Result<String, String> {
    let mut po = format!(
        "msgid \"\"\nmsgstr \"\"\n\"Content-Type: text/plain; charset=UTF-8\\n\"\n\
         \"Plural-Forms: {}\\n\"\n",
        rule.gettext()
    );
    for (key, msg) in msgs {
        let order = match template.iter().find(|(k, _)| k == key) {
            Some((_, t)) => arg_order(t)?,
            None => arg_order(msg)?,
        };
        for (suffix, m) in convert(msg, &order, rule).map_err(|e| format!("{key}: {e}"))? {
            let id = quote(&format!("{key}{suffix}"));
            match m {
                Msg::Simple(s) => po.push_str(&format!("\nmsgid {id}\nmsgstr {}\n", quote(&s))),
                Msg::Plural(forms) => {
                    po.push_str(&format!("\nmsgid {id}\nmsgid_plural {id}\n"));
                    for (i, form) in forms.iter().enumerate() {
                        po.push_str(&format!("msgstr[{i}] {}\n", quote(form)));
                    }
                }
            }
        }
    }
    Ok(po)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(msg: &str) -> Vec<(&'static str, Msg)> {
        convert(msg, &arg_order(msg).unwrap(), Plural::One).unwrap()
    }

    #[test]
    fn simple_y_argumentos() {
        assert_eq!(conv("Instancias"), [("", Msg::Simple("Instancias".into()))]);
        assert_eq!(
            conv("Instancia «{name}» creada"),
            [("", Msg::Simple("Instancia «{0}» creada".into()))]
        );
        assert_eq!(
            conv("{a} y {b} y {a}"),
            [("", Msg::Simple("{0} y {1} y {0}".into()))]
        );
    }

    #[test]
    fn firma_sin_confundir_las_palabras_de_los_casos() {
        let f = firma(
            "{count, plural, =0{Nada} one{1 día · {size}} other{{count} días · {size}}} en {name}",
        )
        .unwrap();
        assert_eq!(f.args, ["name".to_owned()].into());
        let (var, casos) = &f.plurales[0];
        assert_eq!(var, "count");
        assert_eq!(casos.keys().collect::<Vec<_>>(), ["=0", "one", "other"]);
        assert!(casos["=0"].is_empty());
        assert_eq!(casos["other"], ["size".to_owned()].into());
    }

    #[test]
    fn plural_con_cero_y_texto_alrededor() {
        let m = "{count, plural, =0{Nada} =1{1 instancia · {size}} other{{count} instancias · {size}}} · usa {shared}";
        assert_eq!(arg_order(m).unwrap(), ["size", "shared"]);
        assert_eq!(
            conv(m),
            [
                (
                    "",
                    Msg::Plural(vec![
                        "1 instancia · {0} · usa {1}".into(),
                        "{n} instancias · {0} · usa {1}".into()
                    ])
                ),
                (".one", Msg::Simple("1 instancia · {0} · usa {1}".into())),
                (".zero", Msg::Simple("Nada · usa {1}".into())),
            ]
        );
    }

    #[test]
    fn orden_de_argumentos_de_la_plantilla() {
        // In English the order changes, but the indices come from the template.
        let es = r#"{"k": "{count, plural, other{{count} omitidas}} al instalar {name}"}"#;
        let en = r#"{"k": "{name} installed, but {count, plural, =1{1 was} other{{count} were}} skipped"}"#;
        let [en, es] = [en, es].map(|a| parse_arb(a).unwrap());
        let po = to_po(&en, &es, Plural::One).unwrap();
        assert!(
            po.contains("msgstr[0] \"{0} installed, but 1 was skipped\""),
            "{po}"
        );
        assert!(
            po.contains("msgstr[1] \"{0} installed, but {n} were skipped\""),
            "{po}"
        );
    }

    /// The number written in Russian: `one` is also 21, and exactly 1 has its own text.
    #[test]
    fn russian_forms_and_exactly_one() {
        let m = "{n, plural, =1{вчера} one{{n} день} few{{n} дня} many{{n} дней} other{{n} дня}}";
        assert_eq!(
            convert(m, &[], Plural::Russian).unwrap(),
            [
                (
                    "",
                    Msg::Plural(vec!["{n} день".into(), "{n} дня".into(), "{n} дней".into()])
                ),
                (".one", Msg::Simple("вчера".into())),
            ]
        );
        for (n, text) in [
            ("1", "вчера"),
            ("21", "21 день"),
            ("22", "22 дня"),
            ("111", "111 дней"),
        ] {
            assert_eq!(format(m, Plural::Russian, &[("n", n)]), text);
        }
    }

    /// A text that is not translated yet comes out in English, also where `one` is not only 1.
    #[test]
    fn a_missing_text_is_the_english_one() {
        let en = r#"{"a": "Play", "b": "{n, plural, =1{1 file} other{{n} files}}"}"#;
        let ru = complete(r#"{"a": "Играть"}"#, en).unwrap();
        assert_eq!(ru[0], ("a".into(), "Играть".into()));
        let po = to_po(&ru, &parse_arb(en).unwrap(), Plural::Russian).unwrap();
        assert!(
            po.contains("msgstr[0] \"{n} files\"\nmsgstr[1] \"{n} files\""),
            "{po}"
        );
        assert!(po.contains("msgid \"b.one\"\nmsgstr \"1 file\""), "{po}");
        assert_eq!(
            format(&ru[1].1, Plural::Russian, &[("n", "21")]),
            "21 files"
        );
        assert_eq!(format(&ru[1].1, Plural::Russian, &[("n", "1")]), "1 file");
    }

    /// A value with braces is written as it is.
    #[test]
    fn format_does_not_read_the_values_again() {
        let args = [("name", "{count}"), ("count", "2")];
        let m = "{name}: {count, plural, =1{1 mod} other{{count} mods de {name}}}";
        assert_eq!(format(m, Plural::One, &args), "{count}: 2 mods de {count}");
    }

    #[test]
    fn los_arb_reales_se_convierten_enteros() {
        let es = parse_arb(include_str!("../i18n/app_es.arb")).unwrap();
        for lang in &crate::languages::LANGUAGES {
            let po = to_po(&crate::i18n::arb(lang.code), &es, lang.plural).unwrap();
            assert!(po.contains("msgid \"instancesTitle\""));
        }
        // Whether keys, arguments and plurals match is checked by the `i18n` tests, with file
        // and line.
    }
}
