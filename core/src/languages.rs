//! The languages of the interface. This list is the only one: the settings, the command line, the
//! window's selectors and `ui/build.rs` (which includes this file with `#[path]`, so it uses
//! nothing but `std`) read it. A language here needs its texts in `ui/i18n/app_<code>.arb`.

/// How a language writes texts, numbers and dates.
pub struct Language {
    /// ISO 639-1. It is the one in `settings.json` and in the name of its `.arb`.
    pub code: &'static str,
    /// Its name in its own tongue.
    pub name: &'static str,
    pub plural: Plural,
    /// Decimal separator.
    pub decimal: &'static str,
    /// Abbreviated date: `{d}` is the day, `{m}` the name of the month and `{y}` the year.
    pub date: &'static str,
    /// Abbreviated months, as `date` needs them.
    pub months: [&'static str; 12],
    /// Bytes and its multiples of 1024.
    pub bytes: [&'static str; 4],
    /// What follows a number shortened to thousands, millions and thousands of millions.
    pub short: [&'static str; 3],
}

/// The rule of the CLDR that picks the plural form of a whole number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plural {
    /// `one` is only 1.
    One,
    /// `one` is 0 and 1.
    ZeroOne,
    Polish,
    Russian,
}

impl Plural {
    /// The forms a text needs, in the order of the `.po` catalogs. (ICU also asks for `other`,
    /// which Polish and Russian use only for fractions.)
    pub const fn forms(self) -> &'static [&'static str] {
        match self {
            Plural::One | Plural::ZeroOne => &["one", "other"],
            Plural::Polish | Plural::Russian => &["one", "few", "many"],
        }
    }

    /// Index in [`Self::forms`] of the form of `n`. [`Self::gettext`] says the same.
    pub const fn form(self, n: u64) -> usize {
        let few = matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14);
        match self {
            Plural::One => (n != 1) as usize,
            Plural::ZeroOne => (n > 1) as usize,
            Plural::Polish if n == 1 => 0,
            Plural::Russian if n % 10 == 1 && n % 100 != 11 => 0,
            _ if few => 1,
            _ => 2,
        }
    }

    /// [`Self::form`] for the `Plural-Forms` of a `.po` catalog.
    pub const fn gettext(self) -> &'static str {
        match self {
            Plural::One => "nplurals=2; plural=(n != 1);",
            Plural::ZeroOne => "nplurals=2; plural=(n > 1);",
            Plural::Polish => {
                "nplurals=3; plural=(n == 1 ? 0 : n%10 >= 2 && n%10 <= 4 && (n%100 < 12 || n%100 > 14) ? 1 : 2);"
            }
            Plural::Russian => {
                "nplurals=3; plural=(n%10 == 1 && n%100 != 11 ? 0 : n%10 >= 2 && n%10 <= 4 && (n%100 < 12 || n%100 > 14) ? 1 : 2);"
            }
        }
    }
}

const BYTES: [&str; 4] = ["B", "KB", "MB", "GB"];

/// In the order of the selectors: by name.
pub static LANGUAGES: [Language; 8] = [
    Language {
        code: "de",
        name: "Deutsch",
        plural: Plural::One,
        decimal: ",",
        date: "{d}. {m} {y}",
        months: [
            "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.",
            "Dez.",
        ],
        bytes: BYTES,
        short: ["\u{a0}Tsd.", "\u{a0}Mio.", "\u{a0}Mrd."],
    },
    Language {
        code: "en",
        name: "English",
        plural: Plural::One,
        decimal: ".",
        date: "{m} {d}, {y}",
        months: [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ],
        bytes: BYTES,
        short: ["K", "M", "B"],
    },
    Language {
        code: "es",
        name: "Español",
        plural: Plural::One,
        decimal: ",",
        date: "{d} {m} {y}",
        months: [
            "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
        ],
        bytes: BYTES,
        short: ["\u{a0}mil", "\u{a0}M", "\u{a0}mil\u{a0}M"],
    },
    Language {
        code: "fr",
        name: "Français",
        plural: Plural::ZeroOne,
        decimal: ",",
        date: "{d} {m} {y}",
        months: [
            "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.",
            "nov.", "déc.",
        ],
        bytes: ["o", "Ko", "Mo", "Go"],
        short: ["\u{a0}k", "\u{a0}M", "\u{a0}Md"],
    },
    Language {
        code: "it",
        name: "Italiano",
        plural: Plural::One,
        decimal: ",",
        date: "{d} {m} {y}",
        months: [
            "gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic",
        ],
        bytes: BYTES,
        short: ["\u{a0}mila", "\u{a0}Mln", "\u{a0}Mrd"],
    },
    Language {
        code: "pl",
        name: "Polski",
        plural: Plural::Polish,
        decimal: ",",
        date: "{d} {m} {y}",
        months: [
            "sty", "lut", "mar", "kwi", "maj", "cze", "lip", "sie", "wrz", "paź", "lis", "gru",
        ],
        bytes: BYTES,
        short: ["\u{a0}tys.", "\u{a0}mln", "\u{a0}mld"],
    },
    Language {
        code: "pt",
        name: "Português (Brasil)",
        plural: Plural::ZeroOne,
        decimal: ",",
        date: "{d} de {m} de {y}",
        months: [
            "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.",
            "dez.",
        ],
        bytes: BYTES,
        short: ["\u{a0}mil", "\u{a0}mi", "\u{a0}bi"],
    },
    Language {
        code: "ru",
        name: "Русский",
        plural: Plural::Russian,
        decimal: ",",
        date: "{d} {m} {y} г.",
        months: [
            "янв.",
            "февр.",
            "мар.",
            "апр.",
            "мая",
            "июн.",
            "июл.",
            "авг.",
            "сент.",
            "окт.",
            "нояб.",
            "дек.",
        ],
        bytes: ["Б", "КБ", "МБ", "ГБ"],
        short: ["\u{a0}тыс.", "\u{a0}млн", "\u{a0}млрд"],
    },
];

/// The language of a locale (`pt-PT`, `en_US.UTF-8`, `RU`), whatever its region.
pub fn find(locale: &str) -> Option<&'static Language> {
    let code = locale.split(['_', '.', '-', '@']).next()?;
    LANGUAGES.iter().find(|l| l.code.eq_ignore_ascii_case(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_does_not_change_the_language() {
        let code = |locale| find(locale).map(|l| l.code);
        assert_eq!(code("pt-PT"), Some("pt"));
        assert_eq!(code("pt_BR.UTF-8"), Some("pt"));
        assert_eq!(code("RU"), Some("ru"));
        assert_eq!(code("de@euro"), Some("de"));
        for other in ["", "C", "ja", "ptx", "zh-Hans"] {
            assert_eq!(code(other), None, "{other}");
        }
    }

    /// The forms of the CLDR, written by hand.
    #[test]
    fn plural_forms_of_the_cldr() {
        let forms = |rule: Plural, all: &[u64]| {
            let form = |n: &u64| rule.forms()[rule.form(*n)];
            all.iter().map(form).collect::<Vec<_>>().join(" ")
        };
        let slavic = [0, 1, 2, 5, 11, 12, 14, 21, 22, 25, 101, 111, 112];
        assert_eq!(
            forms(Plural::Russian, &slavic),
            "many one few many many many many one few many one many many"
        );
        assert_eq!(
            forms(Plural::Polish, &slavic),
            "many one few many many many many many few many many many many"
        );
        assert_eq!(
            forms(Plural::ZeroOne, &[0, 1, 2, 21]),
            "one one other other"
        );
        assert_eq!(forms(Plural::One, &[0, 1, 2, 21]), "other one other other");
    }
}
