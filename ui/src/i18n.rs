//! UI language. Slint's texts go with `@tr` and catalogs generated from the ARBs
//! (build.rs); here the language is only chosen and the few strings that are needed in
//! Rust are read (search, errors).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::SelectOption;
use crate::languages::{self, LANGUAGES, Language};

/// Codes of the languages with a translation.
pub const LANGS: [&str; LANGUAGES.len()] = {
    let mut codes = [""; LANGUAGES.len()];
    let mut i = 0;
    while i < codes.len() {
        codes[i] = LANGUAGES[i].code;
        i += 1;
    }
    codes
};

/// The language when neither the setting nor the system give one of ours (like `app.dart`).
const FALLBACK: &str = "es";

/// The window's language, shared with the tasks that write an error when it happens: a change in
/// Settings reaches them all.
#[derive(Clone)]
pub struct Lang(Arc<Mutex<String>>);

impl Lang {
    pub fn get(&self) -> String {
        self.0.lock().expect("language").clone()
    }

    pub fn set(&self, lang: &str) {
        *self.0.lock().expect("language") = lang.to_owned();
    }
}

impl From<&str> for Lang {
    fn from(lang: &str) -> Self {
        Self(Arc::new(Mutex::new(lang.to_owned())))
    }
}

/// A code of [`LANGS`] from the core's setting or, without one, the first of the system's languages
/// that has a translation.
pub fn resolve(setting: Option<&str>, system: &[String]) -> &'static str {
    let pick = |s: &str| languages::find(s).map(|l| l.code);
    setting
        .and_then(pick)
        .or_else(|| system.iter().find_map(|s| pick(s)))
        .unwrap_or(FALLBACK)
}

/// Languages of the system, the preferred one first. The POSIX variables go before what Windows and
/// macOS say: they are rarely set there, and whoever sets them asks this process for that language.
pub fn system_locales() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .into_iter()
        .chain(interface_languages())
        .collect()
}

/// The languages Windows shows its interface in (not the regional format); empty if it fails.
#[cfg(windows)]
fn interface_languages() -> Vec<String> {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let (mut count, mut len) = (0, 0);
    // SAFETY: without a buffer and with `len` at 0, it only writes the length it needs.
    let sized = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if sized == 0 {
        return Vec::new();
    }
    let mut names = vec![0u16; len as usize];
    // SAFETY: `len` is the size of `names`; if the list no longer fits, it returns 0.
    let read = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, names.as_mut_ptr(), &mut len)
    };
    if read == 0 {
        return Vec::new();
    }
    // Each name ends in zero, and the list in another one.
    names
        .split(|c| *c == 0)
        .filter(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// The preferred languages of macOS (not the region).
#[cfg(target_os = "macos")]
fn interface_languages() -> Vec<String> {
    objc2_foundation::NSLocale::preferredLanguages()
        .iter()
        .map(|name| name.to_string())
        .collect()
}

/// On Linux the variables already are the language of the desktop.
#[cfg(target_os = "linux")]
fn interface_languages() -> Vec<String> {
    Vec::new()
}

/// Changes the language of all the UI's `@tr`.
pub fn select(lang: &str) {
    if let Err(e) = slint::select_bundled_translation(lang) {
        tracing::warn!(lang, error = %e, "no se pudo elegir el idioma");
    }
}

/// Options of the language selectors: the system's, with the text `system`, and each one with its
/// own name.
pub fn options(lang: &str, system: &str) -> Vec<SelectOption> {
    let option = |value: &str, label: &str| SelectOption {
        value: value.into(),
        label: label.into(),
        ..Default::default()
    };
    let own = LANGUAGES.iter().map(|l| option(l.code, l.name));
    std::iter::once(option("", &text(lang, system)))
        .chain(own)
        .collect()
}

/// What a selector shows chosen for a setting: a language Shard does not have is the system's.
pub fn option_of(setting: Option<&str>) -> &'static str {
    setting.and_then(languages::find).map_or("", |l| l.code)
}

/// How `lang` writes plurals, numbers and dates.
pub fn language(lang: &str) -> &'static Language {
    languages::find(lang).unwrap_or_else(|| language(FALLBACK))
}

// `KEYS` and `TEXTS`: every text, in the order of `LANGUAGES` (build.rs).
include!(concat!(env!("OUT_DIR"), "/texts.rs"));

fn table(lang: &str) -> &'static HashMap<&'static str, &'static str> {
    static TABLES: [OnceLock<HashMap<&str, &str>>; LANGUAGES.len()] =
        [const { OnceLock::new() }; LANGUAGES.len()];
    let code = language(lang).code;
    let i = LANGS.iter().position(|l| *l == code).unwrap_or_default();
    TABLES[i].get_or_init(|| KEYS.split('\u{1f}').zip(TEXTS[i].split('\u{1f}')).collect())
}

/// Simple text (no arguments or plurals) of an ARB key.
pub fn text(lang: &str, key: &str) -> String {
    table(lang).get(key).copied().unwrap_or(key).to_owned()
}

/// Decimal separator of the language (intl's `NumberFormat`).
pub fn decimal(lang: &str) -> &'static str {
    language(lang).decimal
}

/// Abbreviated date (`DateFormat.yMMMd`): «7 oct 2026», «Oct 7, 2026», «7. Okt. 2026».
/// `month` goes from 1 to 12.
pub fn date(lang: &str, year: i64, month: u32, day: u32) -> String {
    let l = language(lang);
    l.date
        .replace("{d}", &day.to_string())
        .replace("{m}", l.months[month as usize - 1])
        .replace("{y}", &year.to_string())
}

/// (year, month 1-12, day) of day `days` counted from 1970-01-01 (H. Hinnant's
/// `civil_from_days` algorithm).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `formatBytes`: «512 B», «12 KB», «2,8 MB», «1,5 GB» (one decimal at most, with the
/// language's separator).
pub fn format_bytes(lang: &str, bytes: u64) -> String {
    let b = bytes as f64;
    let one = |v: f64| {
        let t = (v * 10.0).round() / 10.0;
        let s = if t.fract() == 0.0 {
            format!("{}", t as u64)
        } else {
            format!("{t:.1}")
        };
        s.replace('.', decimal(lang))
    };
    let [byte, kb, mb, gb] = language(lang).bytes;
    if b < 1024.0 {
        format!("{bytes} {byte}")
    } else if b < 1024.0 * 1024.0 {
        format!("{} {kb}", (b / 1024.0).round() as u64)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{} {mb}", one(b / (1024.0 * 1024.0)))
    } else {
        format!("{} {gb}", one(b / (1024.0 * 1024.0 * 1024.0)))
    }
}

/// The messages of an ARB as they are in the repository, without the English that fills them in.
#[cfg(test)]
pub(crate) fn arb(lang: &str) -> Vec<(String, String)> {
    let file = format!("{}/i18n/app_{lang}.arb", env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
    crate::arb::parse_arb(&src).unwrap_or_else(|e| panic!("app_{lang}.arb: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages::Plural;

    #[test]
    fn tamanos_como_format_bytes() {
        const MB: u64 = 1024 * 1024;
        const GB: u64 = 1024 * MB;
        assert_eq!(format_bytes("es", 0), "0 B");
        assert_eq!(format_bytes("es", 512), "512 B");
        assert_eq!(format_bytes("es", 12_400), "12 KB");
        assert_eq!(format_bytes("es", 1536), "2 KB");
        assert_eq!(format_bytes("es", 410_000), "400 KB");
        assert_eq!(format_bytes("es", 870 * MB), "870 MB");
        assert_eq!(format_bytes("es", 1_200_000), "1,1 MB");
        assert_eq!(format_bytes("en", 1_200_000), "1.1 MB");
        assert_eq!(format_bytes("es", 2_900_000), "2,8 MB");
        assert_eq!(format_bytes("en", 2_900_000), "2.8 MB");
        // '0.#': no decimal if it is round.
        assert_eq!(format_bytes("es", 1_080_000), "1 MB");
        assert_eq!(format_bytes("es", 2 * MB), "2 MB");
        assert_eq!(format_bytes("es", 1240 * MB), "1,2 GB");
        assert_eq!(format_bytes("en", 1240 * MB), "1.2 GB");
        assert_eq!(format_bytes("es", 3 * GB / 2), "1,5 GB");
        assert_eq!(format_bytes("es", GB), "1 GB");
        // Limits: rounding does not change the unit.
        assert_eq!(format_bytes("es", 1023), "1023 B");
        assert_eq!(format_bytes("es", 1024), "1 KB");
        assert_eq!(format_bytes("es", MB - 1), "1024 KB");
        assert_eq!(format_bytes("es", MB), "1 MB");
        assert_eq!(format_bytes("es", GB - 1), "1024 MB");
        assert_eq!(format_bytes("es", 1023 * MB + MB / 10 * 9), "1023,9 MB");
        assert_eq!(format_bytes("en", 1023 * MB + MB / 10 * 9), "1023.9 MB");
    }

    /// Numbers, sizes and dates as each language writes them (CLDR).
    #[test]
    fn numeros_y_fechas_de_cada_idioma() {
        let n = |lang| {
            let short = crate::home::compact;
            [
                date(lang, 2026, 10, 7),
                format_bytes(lang, 1240 * 1024 * 1024),
                short(lang, 31_800),
                short(lang, 98_400_021),
                short(lang, 1_090_000_000),
            ]
            .join(" | ")
            .replace('\u{a0}', "_")
        };
        for (lang, written) in [
            (
                "de",
                "7. Okt. 2026 | 1,2 GB | 31,8_Tsd. | 98,4_Mio. | 1,09_Mrd.",
            ),
            ("en", "Oct 7, 2026 | 1.2 GB | 31.8K | 98.4M | 1.09B"),
            ("es", "7 oct 2026 | 1,2 GB | 31,8_mil | 98,4_M | 1,09_mil_M"),
            ("fr", "7 oct. 2026 | 1,2 Go | 31,8_k | 98,4_M | 1,09_Md"),
            (
                "it",
                "7 ott 2026 | 1,2 GB | 31,8_mila | 98,4_Mln | 1,09_Mrd",
            ),
            (
                "pl",
                "7 paź 2026 | 1,2 GB | 31,8_tys. | 98,4_mln | 1,09_mld",
            ),
            (
                "pt",
                "7 de out. de 2026 | 1,2 GB | 31,8_mil | 98,4_mi | 1,09_bi",
            ),
            (
                "ru",
                "7 окт. 2026 г. | 1,2 ГБ | 31,8_тыс. | 98,4_млн | 1,09_млрд",
            ),
        ] {
            assert_eq!(n(lang), written, "{lang}");
        }
    }

    #[test]
    fn dias_a_fecha_civil() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(20_372), (2025, 10, 11));
    }

    #[test]
    fn idioma_del_ajuste_luego_sistema_luego_espanol() {
        let resolve = |setting, system: &[&str]| {
            let system: Vec<String> = system.iter().map(|s| s.to_string()).collect();
            super::resolve(setting, &system)
        };
        assert_eq!(resolve(Some("en"), &["es_ES.UTF-8"]), "en");
        assert_eq!(resolve(Some("es"), &["en-US"]), "es");
        assert_eq!(resolve(Some("de"), &[]), "de");
        assert_eq!(resolve(None, &["en_US.UTF-8"]), "en");
        assert_eq!(resolve(None, &["en-US"]), "en");
        assert_eq!(resolve(None, &["EN_us"]), "en");
        assert_eq!(resolve(None, &["es-419", "en-US"]), "es");
        assert_eq!(resolve(None, &["fr-FR", "en-US", "es-ES"]), "fr");
        assert_eq!(resolve(None, &["fr_FR.UTF-8"]), "fr");
        assert_eq!(resolve(None, &["pt_PT.UTF-8"]), "pt");
        assert_eq!(resolve(None, &["ja-JP", "en-US", "es-ES"]), "en");
        assert_eq!(resolve(None, &["ja_JP.UTF-8"]), "es");
        assert_eq!(resolve(None, &["", "ja"]), "es");
        assert_eq!(resolve(None, &[]), "es");
        // A language of a newer Shard: the setting is not one of ours, and the system decides.
        assert_eq!(resolve(Some("ja"), &["en_US.UTF-8"]), "en");
        assert_eq!(option_of(Some("ja")), "");
    }

    /// Windows and macOS always have an interface language, also without the POSIX variables.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn the_system_says_its_interface_languages() {
        let found = interface_languages();
        assert!(!found.is_empty());
        assert!(
            found.iter().all(|l| l.starts_with(char::is_alphabetic)),
            "{found:?}"
        );
    }

    /// `(file:line, key)` of each `@tr("…")` in the .slint files (plural ones appear twice with
    /// the same key).
    fn tr_keys() -> Vec<(String, String)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        slint_files(&root.join("slint"), &mut files);
        let mut out = Vec::new();
        for p in files {
            let src = std::fs::read_to_string(&p).unwrap();
            let shown = p
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            for (i, _) in src.match_indices("@tr(\"") {
                let rest = &src[i + 5..];
                let key = &rest[..rest.find('"').unwrap()];
                let line = src[..i].matches('\n').count() + 1;
                out.push((format!("{shown}:{line}"), key.to_owned()));
            }
        }
        out
    }

    /// The languages every text is written in from the start. The rest may lag behind: the
    /// English one shows meanwhile, and `tools/translations.py` lists what is missing.
    const OBLIGATORIOS: [&str; 2] = ["es", "en"];

    /// Why `key`, used at `at`, is not valid in `lang` (if it is not valid).
    /// `<key>.zero` is the `=0` case of a plural, and `<key>.one` exactly 1.
    fn falta(tabla: &HashMap<String, String>, lang: &str, at: &str, key: &str) -> Option<String> {
        let base = key.strip_suffix(".zero").unwrap_or(key);
        match tabla.get(base.strip_suffix(".one").unwrap_or(base)) {
            None => Some(format!("{at}: «{key}» no está en app_{lang}.arb")),
            Some(m) if key.ends_with(".zero") && !m.contains("=0{") => {
                Some(format!("{at}: «{base}» no tiene caso =0 en app_{lang}.arb"))
            }
            Some(_) => None,
        }
    }

    #[test]
    fn toda_clave_de_la_ui_existe_en_los_dos_arb() {
        let keys = tr_keys();
        assert!(
            keys.len() > 30,
            "solo {} claves: ¿cambió la ruta?",
            keys.len()
        );
        let mut errs = Vec::new();
        for (lang, tabla) in obligatorios() {
            for (at, key) in &keys {
                errs.extend(falta(&tabla, lang, at, key));
            }
        }
        sin_errores("claves de @tr que faltan", errs);
    }

    #[test]
    fn textos_de_rust() {
        assert_eq!(text("es", "loaderCustom"), "Personalizado");
        assert_eq!(text("en", "loaderCustom"), "Custom");
    }

    // --- Consistency of the ARBs and of what uses them ---------------------------
    // If a key is missing in English, the app shows the key. That is why the failures below give
    // file:line and key.

    fn tabla(lang: &str) -> HashMap<String, String> {
        arb(lang).into_iter().collect()
    }

    fn obligatorios() -> Vec<(&'static str, HashMap<String, String>)> {
        OBLIGATORIOS.map(|l| (l, tabla(l))).into()
    }

    /// `ui/i18n/app_<lang>.arb:<line>` of a key.
    fn donde(lang: &str, key: &str) -> String {
        let pat = format!("\"{key}\":");
        let file = format!("{}/i18n/app_{lang}.arb", env!("CARGO_MANIFEST_DIR"));
        let src = std::fs::read_to_string(file).unwrap();
        let line = src
            .lines()
            .position(|l| l.trim_start().starts_with(&pat))
            .map_or(0, |i| i + 1);
        format!("ui/i18n/app_{lang}.arb:{line}")
    }

    /// Fails with all the problems at once, one per line.
    fn sin_errores(what: &str, errs: Vec<String>) {
        assert!(
            errs.is_empty(),
            "{what} ({}):\n{}",
            errs.len(),
            errs.join("\n")
        );
    }

    #[test]
    fn los_dos_arb_tienen_las_mismas_claves_y_ninguna_vacia() {
        let mut errs = Vec::new();
        // The other languages may lack a key, but not have one that English does not.
        let pairs = LANGS.map(|l| (l, if l == "en" { "es" } else { "en" }));
        for (lang, other) in pairs {
            let theirs = tabla(other);
            for (key, msg) in arb(lang) {
                if !theirs.contains_key(&key) {
                    errs.push(format!(
                        "{}: «{key}» no está en app_{other}.arb",
                        donde(lang, &key)
                    ));
                }
                if msg.trim().is_empty() {
                    errs.push(format!("{}: «{key}» está vacía", donde(lang, &key)));
                }
            }
        }
        sin_errores("claves de los ARB", errs);
    }

    /// Every language takes the arguments of the English text and has all the forms its plurals
    /// need.
    #[test]
    fn argumentos_y_plurales_de_cada_idioma() {
        let en = tabla("en");
        let mut errs = Vec::new();
        for lang in LANGS {
            for (key, msg) in arb(lang) {
                let Some(en) = en.get(&key) else { continue }; // the key test counts it
                errs.extend(
                    problemas(lang, &msg, en)
                        .into_iter()
                        .map(|e| format!("{}: «{key}»: {e}\n    {msg}", donde(lang, &key))),
                );
            }
        }
        sin_errores("argumentos o plurales mal", errs);
    }

    /// What is wrong in `msg` of `lang` for the English text `en`.
    fn problemas(lang: &str, msg: &str, en: &str) -> Vec<String> {
        let (f, en) = match (crate::arb::firma(msg), crate::arb::firma(en)) {
            (Ok(f), Ok(en)) => (f, en),
            (Err(e), _) | (_, Err(e)) => return vec![e],
        };
        let mut out = Vec::new();
        if f.args != en.args {
            out.push(format!("argumentos {:?}, no {:?}", f.args, en.args));
        }
        let vars =
            |f: &crate::arb::Firma| f.plurales.iter().map(|p| p.0.clone()).collect::<Vec<_>>();
        if vars(&f) != vars(&en) {
            out.push(format!("plurales de {:?}, no de {:?}", vars(&f), vars(&en)));
            return out;
        }
        let rule = language(lang).plural;
        for ((var, casos), (_, en)) in f.plurales.iter().zip(&en.plurales) {
            let mut faltan: Vec<&str> = rule.forms().to_vec();
            faltan.push("other");
            // Exactly 1 is all there is of `one` in English, Spanish, German and Italian.
            if rule == Plural::One && casos.contains_key("=1") {
                faltan.retain(|c| *c != "one");
            }
            if en.contains_key("=0") {
                faltan.push("=0");
            }
            faltan.retain(|c| !casos.contains_key(*c));
            if !faltan.is_empty() {
                out.push(format!("faltan los casos {faltan:?}"));
            }
            for caso in casos.keys() {
                let conocido = ["=0", "=1", "other"].contains(&caso.as_str())
                    || rule.forms().contains(&caso.as_str());
                if !conocido {
                    out.push(format!("el caso {caso} no existe en {lang}"));
                }
            }
            let sabe = &en["other"];
            for (caso, args) in casos {
                if !args.is_subset(sabe) {
                    out.push(format!("argumentos {args:?} en {caso}, no {sabe:?}"));
                }
            }
            // Where `one` is also 0, 21 or 101, a written «1» would be a lie.
            if matches!(rule, Plural::ZeroOne | Plural::Russian)
                && !caso_con_numero(msg, "one", var, sabe)
            {
                out.push("«one» no dice el número".into());
            }
        }
        out
    }

    /// Does the case say its number (or the argument that has it shortened)?
    fn caso_con_numero(
        msg: &str,
        caso: &str,
        var: &str,
        args: &std::collections::BTreeSet<String>,
    ) -> bool {
        let Some(i) = msg.find(&format!("{caso}{{")) else {
            return true; // counted as missing
        };
        let open = i + caso.len();
        let close = crate::arb::matching(msg, open).unwrap();
        let texto = &msg[open..close];
        texto.contains(&format!("{{{var}}}")) || args.contains("short") && texto.contains("{short}")
    }

    #[test]
    fn problemas_encuentra_cada_fallo() {
        let en = "{n, plural, =0{None} =1{1 file} other{{n} files}} in {name}";
        let bien = "{n, plural, =0{Нет} one{{n} файл} few{{n} файла} many{{n} файлов} other{{n} файла}} в {name}";
        assert_eq!(problemas("ru", bien, en), Vec::<String>::new());
        for (lang, mal, dice) in [
            (
                "ru",
                "{n, plural, =0{Нет} one{{n} файл} many{{n} файлов} other{{n}}} в {name}",
                "few",
            ),
            (
                "ru",
                "{n, plural, =0{Нет} one{1 файл} few{{n}} many{{n}} other{{n}}} в {name}",
                "número",
            ),
            (
                "fr",
                "{n, plural, one{{n} fichier} other{{n} fichiers}} dans {name}",
                "=0",
            ),
            (
                "fr",
                "{n, plural, =0{Rien} =1{1 fichier} other{{n} fichiers}} dans {name}",
                "one",
            ),
            (
                "de",
                "{n, plural, =0{Keine} =1{1 Datei} other{{n} Dateien}}",
                "argumentos",
            ),
            (
                "de",
                "{n, plural, =0{Keine} =1{1 Datei} few{{n}} other{{n}}} in {name}",
                "few",
            ),
            ("de", "{n} Dateien in {name}", "plurales"),
        ] {
            let e = problemas(lang, mal, en).join(" ");
            assert!(e.contains(dice), "{mal}: {e}");
        }
    }

    #[test]
    fn ninguna_raya_larga() {
        let errs = LANGS
            .iter()
            .flat_map(|l| arb(l).into_iter().map(move |(k, v)| (l, k, v)))
            .filter(|(_, _, v)| v.contains('—'))
            .map(|(l, k, v)| format!("{}: «{k}» = «{v}»", donde(l, &k)))
            .collect();
        sin_errores("rayas largas", errs);
    }

    /// Keys with the same text in es and en on purpose.
    const IGUALES_EN_ES: &[&str] = &[
        // Marcas y nombres propios.
        "accountMicrosoft",
        "firstRunTlauncher",
        "firstRunSklauncher",
        "settingsCurseforge",
        "firstRunRoxy",
        "styleShard",
        "styleSebaspi",
        "appearanceAurora",
        "loaderVanilla",
        "settingsJava",
        "editionJava",
        "editionBedrock",
        "editionHorizon",
        "kindAddon",
        "kindAddons",
        "bedrockFilterPacks",
        "doctorTitle",
        // Minecraft terms that are used as is in Spanish.
        "navSkins",
        "skinsTitle",
        "kindMod",
        "kindMods",
        "kindShader",
        "kindShaders",
        "kindDatapack",
        "kindDatapacks",
        "kindModpack",
        "kindModpacks",
        "modpackFiles",
        "sectionMods",
        "sectionShaderpacks",
        "createSnapshots",
        "createLoader",
        "filterLoader",
        "createHorizonBuild",
        "worldHardcore",
        "releaseBeta",
        "accountOffline",
        "logLevelInfo",
        // Words that are the same in both languages.
        "settingsGeneral",
        "isGlobalValue",
        "diffNormal",
        "modpackFromUrl",
        "skinsFromUrl",
        "updateChannelBeta",
        // Only numbers and units.
        "playtimeHours",
        "playtimeMinutes",
        "playtimeHoursMinutes",
        "playtimeNone",
        "memoryGb",
        "backupKeepCount",
        "serverPing",
        "serverPlayersText",
    ];

    #[test]
    fn en_no_copia_el_texto_en_espanol() {
        let es: HashMap<_, _> = arb("es").into_iter().collect();
        let errs = arb("en")
            .into_iter()
            .filter(|(k, v)| es.get(k) == Some(v) && !IGUALES_EN_ES.contains(&k.as_str()))
            .map(|(k, v)| format!("{}: «{k}» = «{v}», igual que en es (tradúcelo o añádelo a IGUALES_EN_ES con su motivo)", donde("en", &k)))
            .collect();
        sin_errores("textos de en copiados de es", errs);
    }

    /// Keys whose text is the English one on purpose, per language (besides [`IGUALES_EN_ES`]).
    /// They are words of that language spelled the same, or the English ones its players use.
    #[rustfmt::skip]
    const IGUALES_EN: &[(&str, &[&str])] = &[
        ("de", &[
            // German: Name, System, Version, Details, Diagnose, Alpha, Import.
            "createName", "isName", "serverName", "languageSystem", "filterVersion",
            "createBedrockVersion", "details", "doctorDiagnose", "releaseAlpha",
            "firstRunStepImport",
            // Used as they are.
            "tabScreenshots", "sectionScreenshots", "tabBackups", "backupsTitle", "tabLogs",
            "logLevelDebug", "settingsDownloads", "sortDownloads", "settingsUpdates",
            "createBedrockEngine",
        ]),
        ("fr", &[
            // French: instance, version, texture, image, style, graphite, note, option, cape,
            // signal, stable, alpha.
            "navInstances", "instancesTitle", "filterVersion", "createBedrockVersion",
            "kindTextures", "kindTexture", "appearanceImages", "appearanceStyle", "styleGraphite",
            "doctorSeverityNote", "sectionOptions", "skinsCapes", "skinsCape",
            "crashBannerSignal", "updateChannelStable", "releaseAlpha",
            // Used as it is.
            "tabLogs",
        ]),
        ("it", &[
            // Used as they are.
            "navHome", "kindTexture", "logLevelDebug", "modpackFromFile", "serverAccount",
            "firstRunStepAccount",
        ]),
        // Polish: folder, import, model.
        ("pl", &["worldFolder", "firstRunStepImport", "skinsModel"]),
        ("pt", &[
            // Used as they are; Slim is the name of the skin model.
            "tabBackups", "backupsTitle", "tabLogs", "settingsDownloads", "sortDownloads",
            "skinsSlim",
        ]),
    ];

    #[test]
    fn los_demas_idiomas_no_copian_el_ingles() {
        let en = tabla("en");
        let mut errs = Vec::new();
        for lang in LANGS.into_iter().filter(|l| !OBLIGATORIOS.contains(l)) {
            let ok = IGUALES_EN.iter().find(|(l, _)| *l == lang);
            let ok = ok.map_or(&[][..], |(_, keys)| keys);
            for (k, v) in arb(lang) {
                let a_proposito = ok.contains(&k.as_str()) || IGUALES_EN_ES.contains(&k.as_str());
                if en.get(&k) == Some(&v) && !a_proposito {
                    errs.push(format!(
                        "{}: «{k}» = «{v}», igual que en inglés (tradúcelo, quítalo o añádelo a IGUALES_EN con su motivo)",
                        donde(lang, &k)
                    ));
                }
            }
        }
        sin_errores("textos copiados del inglés", errs);
    }

    /// `.rs` files in `ui/src` without the sample data.
    fn rust_sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.file_stem().is_some_and(|s| s == "fixtures") {
                continue;
            }
            if p.is_dir() {
                rust_sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Call that receives the literal: name of the function of the nearest unclosed `(`
    /// before it (`text` in `i18n::text(&s.lang(), "copied")`).
    fn callee(before: &str) -> &str {
        let mut depth = 0;
        for (i, c) in before.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' if depth > 0 => depth -= 1,
                '(' => {
                    let name = &before[..i];
                    let start = name
                        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .map_or(0, |j| j + 1);
                    return &name[start..];
                }
                _ => {}
            }
        }
        ""
    }

    /// Literals shaped like an ARB key in Rust code: `(line, key)`. It counts every
    /// `"camelCase"` (with optional `.zero`) and single-word keys (`"copied"`) when they go to
    /// `text`, `t`, `message` or `toast`.
    fn rust_keys(src: &str) -> Vec<(usize, String)> {
        let is_camel = |k: &str| {
            let k = k.strip_suffix(".zero").unwrap_or(k);
            k.starts_with(|c: char| c.is_ascii_lowercase())
                && k.chars().all(|c| c.is_ascii_alphanumeric())
                && k.chars().any(|c| c.is_ascii_uppercase())
        };
        let mut out = Vec::new();
        // The test module (always at the end of the file) uses made-up keys. Without `\r`: on
        // Windows git may leave the .rs files with CRLF.
        let src = src.replace("\r\n", "\n");
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        for (n, line) in code.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            let mut rest = line;
            while let Some(i) = rest.find('"') {
                let after = &rest[i + 1..];
                let Some(j) = after.find('"') else { break };
                let lit = &after[..j];
                let word =
                    !lit.is_empty() && lit.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
                let before = &line[..line.len() - rest.len() + i];
                let single = lit.chars().all(|c| c.is_ascii_lowercase());
                if word
                    && (is_camel(lit)
                        || (single && matches!(callee(before), "text" | "t" | "message" | "toast")))
                {
                    out.push((n + 1, lit.to_owned()));
                }
                // If it was not a single-word literal, this `"` closed another one.
                rest = if word { &after[j + 1..] } else { after };
            }
        }
        out
    }

    #[test]
    fn toda_clave_de_rust_existe_en_los_dos_arb() {
        // Literals shaped like a key that are not.
        const NO_SON_CLAVES: [&str; 5] = [
            // System packages in the libraries notice (libs_linux.rs).
            "libX11",
            "libXcursor",
            "libXcursor1",
            "libXi",
            "libXi6",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        rust_sources(&root.join("src"), &mut files);
        let tablas = obligatorios();
        let (mut errs, mut seen) = (Vec::new(), 0);
        for file in files {
            let src = std::fs::read_to_string(&file).unwrap();
            let shown = file
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            for (line, key) in rust_keys(&src) {
                if NO_SON_CLAVES.contains(&key.as_str()) {
                    continue;
                }
                seen += 1;
                for (lang, tabla) in &tablas {
                    errs.extend(falta(tabla, lang, &format!("{shown}:{line}"), &key));
                }
            }
        }
        assert!(
            seen > 100,
            "solo {seen} claves desde Rust: ¿cambió la ruta o la forma de llamar?"
        );
        sin_errores("claves usadas desde Rust que faltan", errs);
    }

    #[test]
    fn rust_keys_reconoce_las_formas_de_uso() {
        let src = "let a = i18n::text(&s.shell.lang(), \"copied\");\n\
                   let b = t(\"settingsJava\"); let c = \"no es clave\";\n\
                   // \"comentarioIgnorado\"\n\
                   x.toast(\"saved\", false); let d = \"plain\"; let e = \"trashDaysLeft.zero\";\n\
                   #[cfg(test)]\nmod tests { \"claveDeMentira\" }";
        let keys: Vec<_> = rust_keys(src)
            .into_iter()
            .map(|(l, k)| format!("{l}:{k}"))
            .collect();
        assert_eq!(
            keys,
            [
                "1:copied",
                "2:settingsJava",
                "4:saved",
                "4:trashDaysLeft.zero"
            ]
        );
    }

    // --- Arguments Rust passes to each text -----------------------------------

    /// Names the code passes to the key that ends at `after` (right after its literal):
    /// `("name", …)` of `fill(…, &[…])` and `.replace("{nombre}", …)`. It follows the chain
    /// (`text(…).replace(…)`) and the `fill(…)` that wraps it; it stops at `;` or at the next
    /// key.
    fn args_pasados(after: &str) -> Vec<String> {
        let mut end = after.len();
        let (mut depth, mut chars) = (0i32, after.char_indices().peekable());
        while let Some((i, c)) = chars.next() {
            match c {
                ';' => end = i,
                '"' => {
                    // A literal: if it is another key, the piece ends here.
                    let lit: String = chars
                        .by_ref()
                        .map(|(_, c)| c)
                        .take_while(|c| *c != '"')
                        .collect();
                    if lit.starts_with(|c: char| c.is_ascii_lowercase())
                        && lit.chars().any(|c| c.is_ascii_uppercase())
                        && lit.chars().all(char::is_alphanumeric)
                    {
                        end = i;
                    }
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    let next = chars.clone().map(|(_, c)| c).find(|c| !c.is_whitespace());
                    if depth < -1 || (depth == -1 && !matches!(next, Some('.' | ','))) {
                        end = i;
                    }
                }
                _ => {}
            }
            if end != after.len() {
                break;
            }
        }
        let span = &after[..end];
        let mut out = Vec::new();
        // The tuples `("name", …)` count only inside `&[…]`: before that they are those of the
        // `match` next to it.
        let lista = span.find("&[").unwrap_or(span.len());
        for (i, _) in span.match_indices("(\"").filter(|(i, _)| *i > lista) {
            let rest = &span[i + 2..];
            if let Some(j) = rest.find("\",")
                && rest[..j].chars().all(|c| c.is_ascii_alphanumeric())
                && j > 0
            {
                out.push(rest[..j].to_owned());
            }
        }
        for (i, _) in span.match_indices("replace(\"{") {
            let rest = &span[i + 10..];
            if let Some(j) = rest.find("}\"") {
                out.push(rest[..j].to_owned());
            }
        }
        out
    }

    #[test]
    fn args_pasados_reconoce_las_formas_de_uso() {
        assert_eq!(
            args_pasados("), &[(\"code\", &c.to_string())]);\nlet x = 1;"),
            ["code"]
        );
        assert_eq!(
            args_pasados(").replace(\"{a}\", x).replace(\"{b}\", y);\nz(\"{c}\")"),
            ["a", "b"]
        );
        assert_eq!(args_pasados("), &[(\"n\", &v)]), other: 1,"), ["n"]);
        // The tuples of a `match` next to it are not arguments.
        assert_eq!(
            args_pasados(",\n(\"network\", \"dns\") => \"errNetDns\","),
            Vec::<String>::new()
        );
        assert_eq!(
            args_pasados("), x: text(l, \"otraClave\").replace(\"{ajeno}\", y)"),
            Vec::<String>::new()
        );
    }

    /// Arguments that `src` passes to a text and that the text does not have, in `(lines with
    /// arguments, errors)`.
    fn argumentos_de_mas(
        src: &str,
        shown: &str,
        tablas: &[(&str, HashMap<String, String>)],
    ) -> (usize, Vec<String>) {
        let src = src.replace("\r\n", "\n");
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        let (mut errs, mut con_args, mut offset) = (Vec::new(), 0, 0);
        for (n, line) in code.lines().enumerate() {
            let start = offset;
            offset += line.len() + 1;
            if line.trim_start().starts_with("//") {
                continue;
            }
            for (i, _) in line.match_indices('"') {
                // Only if this `"` opens the literal (and does not close it).
                if line[..i].matches('"').count() % 2 == 1 {
                    continue;
                }
                let after = &code[start + i + 1..];
                let Some(j) = after.find('"') else { continue };
                let key = &after[..j];
                if !(key.starts_with(|c: char| c.is_ascii_lowercase())
                    && key.chars().any(|c| c.is_ascii_uppercase())
                    && key.chars().all(char::is_alphanumeric))
                {
                    continue;
                }
                let args = args_pasados(&after[j + 1..]);
                con_args += args.len().min(1);
                for (lang, t) in tablas {
                    let Some(msg) = t.get(key) else { continue }; // another test counts it
                    let f = crate::arb::firma(msg).unwrap();
                    let conoce = |a: &String| {
                        f.args.contains(a)
                            || f.plurales
                                .iter()
                                .any(|(v, casos)| v == a || casos.values().any(|s| s.contains(a)))
                    };
                    for a in args.iter().filter(|a| !conoce(a)) {
                        errs.push(format!("{shown}:{}: «{key}» recibe «{a}» y app_{lang}.arb ({}) no lo tiene: {msg}", n + 1, donde(lang, key)));
                    }
                }
            }
        }
        (con_args, errs)
    }

    fn tablas() -> Vec<(&'static str, HashMap<String, String>)> {
        LANGS.iter().map(|l| (*l, tabla(l))).collect()
    }

    #[test]
    fn argumentos_de_mas_encuentra_un_marcador_que_no_existe() {
        // `createDone` carries `{name}`; with `{nombre}` the screen would show «{name}».
        let mal = "x.toast(&fill(i18n::text(l, \"createDone\"), &[(\"nombre\", &n)]));\n";
        let bien = "x.toast(&fill(i18n::text(l, \"createDone\"), &[(\"name\", &n)]));\n";
        let (usos, errs) = argumentos_de_mas(mal, "mal.rs", &tablas());
        assert_eq!(usos, 1);
        assert_eq!(errs.len(), LANGS.len(), "uno por idioma: {errs:?}");
        assert!(
            errs[0].starts_with("mal.rs:1: «createDone» recibe «nombre»"),
            "{}",
            errs[0]
        );
        assert_eq!(argumentos_de_mas(bien, "bien.rs", &tablas()), (1, vec![]));
    }

    /// Every argument that Rust passes to a text exists as a placeholder in that text, in both
    /// languages: otherwise the screen would show «{name}» as is.
    #[test]
    fn rust_pasa_solo_los_argumentos_que_tiene_cada_texto() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        rust_sources(&root.join("src"), &mut files);
        let tablas = tablas();
        let (mut errs, mut con_args) = (Vec::new(), 0);
        for file in files {
            let src = std::fs::read_to_string(&file).unwrap();
            let shown = file
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            let (usos, e) = argumentos_de_mas(&src, &shown, &tablas);
            con_args += usos;
            errs.extend(e);
        }
        assert!(
            con_args > 30,
            "solo {con_args} usos con argumentos: ¿cambió la forma de llamar?"
        );
        sin_errores("argumentos que el texto no tiene", errs);
    }

    // --- Hard-coded text in the .slint files ------------------------------------------

    /// Literals with letters that are left in the .slint files on purpose.
    const SLINT_EN_DURO_OK: &[&str] = &[
        // Brands and proper names.
        "Shard",
        "Shard ", // before its version
        "Horizon",
        "Modrinth",
        "CurseForge",
        "Marketplace",
        // Technical terms and examples of fields.
        "URL",
        "Java ",
        "-XX:+UseG1GC",
        "play.example.net:25565",
        "quiet-otter.cl.e4mc.link",
        "https://cdn.modrinth.com/…/pack.mrpack",
        "https://…/skin.png",
    ];

    /// Is it a property that ends up as visible text or text read by the screen reader? Those
    /// that translate in some .slint file are added in `slint_tr_props`.
    fn visible_prop(name: &str) -> bool {
        const PROPS: [&str; 18] = [
            "text",
            "title",
            "label",
            "placeholder",
            "tip",
            "tooltip",
            "hint",
            "helper",
            "body",
            "subtitle",
            "message",
            "action",
            "caption",
            "description",
            "primary",
            "eyebrow",
            "prefix",
            "detail",
        ];
        PROPS.contains(&name)
            || [
                "-text",
                "-label",
                "-title",
                "-description",
                "-hint",
                "-tooltip",
                "-message",
            ]
            .iter()
            .any(|s| name.ends_with(s))
    }

    #[derive(Debug, PartialEq)]
    enum Tok {
        Ident(String),
        Str(String),
        Punct(char),
    }

    /// Tokens of a .slint file with their line (without `//` comments).
    fn slint_tokens(src: &str) -> Vec<(usize, Tok)> {
        let mut out = Vec::new();
        let mut it = src.chars().peekable();
        let mut line = 1;
        while let Some(c) = it.next() {
            match c {
                '\n' => line += 1,
                '/' if it.peek() == Some(&'/') => {
                    while it.peek().is_some_and(|c| *c != '\n') {
                        it.next();
                    }
                }
                '"' => {
                    let (start, mut s) = (line, String::new());
                    while let Some(c) = it.next() {
                        match c {
                            '"' => break,
                            '\\' => {
                                s.push(c);
                                s.extend(it.next());
                            }
                            '\n' => {
                                line += 1;
                                s.push(c);
                            }
                            _ => s.push(c),
                        }
                    }
                    out.push((start, Tok::Str(s)));
                }
                c if c.is_alphanumeric() || c == '_' => {
                    let mut s = String::from(c);
                    while let Some(&c) = it
                        .peek()
                        .filter(|c| c.is_alphanumeric() || **c == '_' || **c == '-')
                    {
                        s.push(c);
                        it.next();
                    }
                    out.push((line, Tok::Ident(s)));
                }
                c if c.is_whitespace() => {}
                c => out.push((line, Tok::Punct(c))),
            }
        }
        out
    }

    /// Does a Slint literal have letters, not counting `\u{…}` (icons)?
    fn has_letters(lit: &str) -> bool {
        let mut rest = lit;
        let mut plain = String::new();
        while let Some(i) = rest.find("\\u{") {
            plain.push_str(&rest[..i]);
            rest = rest[i..].find('}').map_or("", |j| &rest[i + j + 1..]);
        }
        plain.push_str(rest);
        plain.chars().any(char::is_alphabetic)
    }

    /// `prop: expr` bindings of a .slint file: `(index, property, end of the expression, field
    /// of a struct literal?)`.
    fn slint_bindings(toks: &[(usize, Tok)]) -> Vec<(usize, &str, usize, bool)> {
        use Tok::*;
        // Stack of openings: `{` of a struct literal if it comes after `[`, `(` or `,`, or if it
        // is the value of a declared property (`property <T> x: { field: …`).
        let (mut stack, mut in_struct) = (Vec::new(), vec![false; toks.len()]);
        for i in 0..toks.len() {
            in_struct[i] = stack.last() == Some(&true);
            match &toks[i].1 {
                Punct('{') => stack.push(
                    i > 0 && matches!(toks[i - 1].1, Punct('[' | '(' | ','))
                        || i > 2
                            && matches!(
                                (&toks[i - 3].1, &toks[i - 2].1, &toks[i - 1].1),
                                (Punct('>'), Ident(_), Punct(':'))
                            )
                            && matches!(toks.get(i + 1), Some((_, Ident(_))))
                            && matches!(toks.get(i + 2), Some((_, Punct(':')))),
                ),
                Punct('[' | '(') => stack.push(false),
                Punct('}' | ']' | ')') => drop(stack.pop()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for i in 0..toks.len() {
            let (Ident(name), Some((_, Punct(':'))), next) =
                (&toks[i].1, toks.get(i + 1), toks.get(i + 2))
            else {
                continue;
            };
            // `x := Elem` is not a binding, nor is `c ? a : b` (after `?`, `(`, `!`...) nor `if n >
            // 0: Elem`; `>` only counts if it closes `property <type>`.
            let start = i == 0
                || matches!(toks[i - 1].1, Punct(';' | '{' | '}' | ','))
                || (toks[i - 1].1 == Punct('>')
                    && toks[i.saturating_sub(8)..i]
                        .iter()
                        .any(|t| t.1 == Ident("property".into())));
            if !start
                || !name.starts_with(char::is_alphabetic)
                || matches!(next, Some((_, Punct('='))))
            {
                continue;
            }
            // The expression ends at `;` or `,` of its level, or when the block closes.
            let (mut depth, mut end) = (0, toks.len());
            for (j, (_, tok)) in toks.iter().enumerate().skip(i + 2) {
                match tok {
                    Punct('(' | '[' | '{') => depth += 1,
                    Punct(')' | ']' | '}' | ';' | ',') if depth == 0 => {
                        end = j;
                        break;
                    }
                    Punct(')' | ']' | '}') => depth -= 1,
                    _ => {}
                }
            }
            out.push((i, name.as_str(), end, in_struct[i]));
        }
        out
    }

    /// Properties that receive `@tr(` in some binding: if one translates, it paints text, even
    /// if it is not in `visible_prop` (`primary`, `eyebrow`...). It does not count the `@tr`
    /// inside `[…]` or `{…}` (`items: [{ label: @tr(…) }]`).
    fn slint_tr_props(src: &str) -> std::collections::HashSet<String> {
        use Tok::*;
        let toks = slint_tokens(src);
        let tr_arriba = |expr: &[(usize, Tok)]| {
            let mut depth = 0;
            (0..expr.len()).any(|k| {
                match expr[k].1 {
                    Punct('[' | '{') => depth += 1,
                    Punct(']' | '}') => depth -= 1,
                    _ => {}
                }
                depth == 0
                    && expr[k].1 == Punct('@')
                    && expr.get(k + 1).is_some_and(|t| t.1 == Ident("tr".into()))
            })
        };
        slint_bindings(&toks)
            .into_iter()
            .filter(|&(i, _, end, _)| tr_arriba(&toks[i + 2..end]))
            .map(|(_, name, _, _)| name.to_string())
            .collect()
    }

    /// Literals with letters in visible-text properties (those of `visible_prop` and those of
    /// `tr_props`) and outside the `@tr` msgid: `(line, property, literal)`. For `tr_props`,
    /// the fields of a struct literal are not examined (`{ value: "mod", label: … }`: `value`
    /// is an id).
    fn slint_hardcoded(
        src: &str,
        tr_props: &std::collections::HashSet<String>,
    ) -> Vec<(usize, String, String)> {
        use Tok::*;
        let toks = slint_tokens(src);
        let mut out = Vec::new();
        for (i, name, end, in_struct) in slint_bindings(&toks) {
            if !visible_prop(name) && (in_struct || !tr_props.contains(name)) {
                continue;
            }
            for j in i + 2..end {
                let Str(s) = &toks[j].1 else { continue };
                let prev = |k: usize| toks.get(j.wrapping_sub(k)).map(|t| &t.1);
                // msgid de `@tr("k")` o de su plural `@tr("k" | "k" % n)`.
                let msgid = matches!((prev(3), prev(2), prev(1)), (Some(Punct('@')), Some(Ident(t)), Some(Punct('('))) if t == "tr")
                    || matches!(prev(1), Some(Punct('|')));
                // Comparaciones: `kind == "mod" ? … : …`.
                let cmp = matches!(prev(1), Some(Punct('=')))
                    || matches!(toks.get(j + 1).map(|t| &t.1), Some(Punct('=' | '!')));
                if !msgid && !cmp && has_letters(s) {
                    out.push((toks[j].0, name.to_string(), s.clone()));
                }
            }
        }
        out
    }

    #[test]
    fn slint_hardcoded_reconoce_los_casos() {
        let src = r#"
            Txt { text: "Hola"; }  // text: "comentario"
            Txt { text: @tr("navHome"); title: @tr("k" | "k" % n); }
            Txt { text: kind == "mod" ? @tr("kindMod") : "Otro"; }
            Icon { glyph: "\u{e873}"; label: "\u{e893}"; }
            Pills { items: [{ value: "mod", label: "Mods" }]; }
            Row { accessible-label: @tr("x", "Shard"); in property <string> placeholder-text: "Buscar"; }
            Num { text: "1.21.4"; }
        "#;
        let got: Vec<_> = slint_hardcoded(src, &slint_tr_props(src))
            .into_iter()
            .map(|(l, p, s)| format!("{l}:{p}:{s}"))
            .collect();
        assert_eq!(
            got,
            [
                "2:text:Hola",
                "4:text:Otro",
                "6:label:Mods",
                "7:accessible-label:Shard",
                "7:placeholder-text:Buscar"
            ]
        );
    }

    #[test]
    fn slint_hardcoded_mira_las_propiedades_que_traducen_en_otro_sitio() {
        // `primary`, `eyebrow` and `value` are not in `visible_prop`, but they receive `@tr` in
        // some binding: a literal in them is hard-coded text.
        let src = r#"
            A { primary: @tr("firstRunStart"); eyebrow: cond ? @tr("k") : ""; }
            B { primary: "Empezar"; eyebrow: "Bienvenida"; }
            C { value: @tr("k"); }
            D { value: "Versión"; options: [{ value: "modrinth", label: "Modrinth" }]; }
            E { kind: "mod"; items: [{ id: "mod", label: @tr("k") }]; }
            F { items: [{ id: "shader", label: @tr("k") }]; }
            if n > 0: G { kind: c ? primary : "pill"; }
            H { property <Item> one: { value: "mod", label: "Mods" }; }
            I { property <string> value: "Loader"; in property <string> two: { return "x"; } }
        "#;
        let props = slint_tr_props(src);
        let got: Vec<_> = slint_hardcoded(src, &props)
            .into_iter()
            .map(|(l, p, s)| format!("{l}:{p}:{s}"))
            .collect();
        assert_eq!(
            got,
            [
                "3:primary:Empezar",
                "3:eyebrow:Bienvenida",
                "5:value:Versión",
                "5:label:Modrinth",
                "9:label:Mods",
                "10:value:Loader"
            ]
        );
    }

    fn slint_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                slint_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "slint") {
                out.push(p);
            }
        }
    }

    #[test]
    fn ningun_slint_lleva_texto_visible_en_duro() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        slint_files(&root.join("slint"), &mut files);
        assert!(
            files.len() > 10,
            "solo {} .slint: ¿cambió la ruta?",
            files.len()
        );
        let srcs: Vec<_> = files
            .iter()
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect();
        // Every property that translates in some .slint file counts as visible in all of them.
        let tr_props = srcs.iter().flat_map(|s| slint_tr_props(s)).collect();
        let mut errs = Vec::new();
        for (file, src) in files.iter().zip(&srcs) {
            let shown = file
                .strip_prefix(root.parent().unwrap())
                .unwrap()
                .display()
                .to_string();
            for (line, prop, lit) in slint_hardcoded(src, &tr_props) {
                if !SLINT_EN_DURO_OK.contains(&lit.as_str()) {
                    errs.push(format!("{shown}:{line}: {prop}: \"{lit}\" (usa @tr con una clave del ARB o añádelo a SLINT_EN_DURO_OK con su motivo)"));
                }
            }
        }
        sin_errores("texto en duro en los .slint", errs);
    }
}
