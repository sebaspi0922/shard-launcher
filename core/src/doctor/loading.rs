//! The report that Forge and NeoForge write when a mod does not load: it has one section for each
//! mod that failed, with its file and its error. The first one is the cause; the ones after it
//! usually fail because of it.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::rules::{
    MISSING_CLASS, UNREADABLE, class_owner, declared_id, is_platform, missing_library_in,
    suspected_file, trace_owner,
};
use super::signatures::{loader_is_old, old_loader};
use super::{Category, Diagnosis, DoctorInput, FixAction, ModFile, Severity};
use crate::instance::LoaderKind;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("valid regular expression"));
    };
}

// Forge; NeoForge.
re!(
    SECTION,
    r"(?m)^-- (?:MOD|Mod loading issue for:) ([A-Za-z0-9_\-]+) --[ \t\r]*$"
);
re!(
    MOD_FILE,
    r"(?mi)^\s*Mod File: (?:.*[/\\])?([^/\\\r\n]+\.jar)"
);
re!(ERROR, r"(?m)^\s*Exception message: ([^\r\n]+)");
// Forge could not build the mod. The same error with another one around it is of the mod.
re!(
    CONSTRUCTOR,
    r"^java\.lang\.NoSuchMethodException: ([\w.$]+)\.<init>\(\)"
);
re!(
    CLIENT_CLASS,
    r"^[\w.]*(?:ClassNotFoundException|NoClassDefFoundError): (net[./]minecraft[./]client[./][\w./$]+)"
);
re!(
    CLIENT_ONLY,
    r"(?i)Attempted to load class (\S+) for invalid dist DEDICATED_SERVER"
);

// Connector starts the mods of Fabric; the error says which one failed.
re!(PROVIDED, r"provided by '([\w\-]+)'");
re!(MIXIN_OF, r"from mod ([\w\-]+)");

/// The first Forge of each line that gives its context to the constructor of a mod: one built with
/// that has no empty constructor, and an older Forge does not find it.
const GIVES_CONTEXT: [&str; 5] = ["43.4.3", "47.3.10", "49.1.6", "50.1.17", "52.0.9"];

/// The first mod that failed.
pub(crate) struct Failed<'t> {
    pub id: &'t str,
    file: Option<&'t str>,
    /// The error at the bottom of the chain.
    error: &'t str,
    section: &'t str,
}

/// The mod that the report blames first. `None` without a report, or if what failed is the game or
/// the loader.
pub(crate) fn failed_mod(text: &str) -> Option<Failed<'_>> {
    first_failure(text).filter(|f| !f.of_the_platform())
}

/// Does the report say that the game or the loader failed? Then the mods in it did nothing.
pub(crate) fn platform_failed(input: &DoctorInput) -> bool {
    let crash = input.crash_text.as_deref();
    (crash.and_then(first_failure)).is_some_and(|f| f.of_the_platform())
}

fn first_failure(text: &str) -> Option<Failed<'_>> {
    let mut all = SECTION
        .captures_iter(text)
        .filter_map(|c| section(text, &c));
    let first = all.next()?;
    // The mods load at the same time: this one found a class that had already failed for another.
    let victim = |f: &Failed| f.error.contains("Could not initialize class");
    if victim(&first)
        && let Some(cause) = all.find(|f| !f.error.is_empty() && !victim(f))
    {
        return Some(cause);
    }
    Some(first)
}

fn section<'t>(text: &'t str, c: &Captures<'t>) -> Option<Failed<'t>> {
    let id = c.get(1)?.as_str();
    let rest = &text[c.get(0)?.end()..];
    let section = &rest[..rest.find("\n-- ").unwrap_or(rest.len())];
    let error = ERROR.captures(section);
    Some(Failed {
        id,
        file: (MOD_FILE.captures(section)).map(|c| c.get(1).map_or("", |m| m.as_str())),
        error: error.map_or("", |c| c.get(1).map_or("", |m| m.as_str())),
        section,
    })
}

impl Failed<'_> {
    fn of_the_platform(&self) -> bool {
        matches!(self.id, "minecraft" | "forge" | "neoforge")
    }

    pub(crate) fn installed<'m>(&self, input: &'m DoctorInput) -> Option<&'m ModFile> {
        let named = |m: &&ModFile| m.enabled && Some(m.file_name.as_str()) == self.file;
        (input.mods.iter().find(named)).or_else(|| suspected_file(input, &self.id.to_lowercase()))
    }
}

/// Why the first mod of the report did not load.
pub(crate) fn diagnose(input: &DoctorInput) -> Option<Diagnosis> {
    let text = [&input.crash_text, &input.log_tail]
        .into_iter()
        .flatten()
        .find(|t| SECTION.is_match(t))?;
    let failed = failed_mod(text)?;
    let own = failed.installed(input);
    let id = failed.id;
    let name = own.map_or(failed.id, |m| &m.file_name);

    // Another mod changed the class that this one was loading, or it is one of Fabric.
    let mixin = failed.section.contains("MixinTransformerError")
        || failed.section.contains("MixinApplyError")
        || failed.section.contains("InvalidInjectionException");
    let other = if mixin { &*MIXIN_OF } else { &*PROVIDED };
    let connector = matches!(id, "connector" | "connectormod");
    match other.captures(failed.section) {
        Some(c) if &c[1] != id => {
            if let Some(d) = missing_library_in(input, failed.section) {
                return Some(d.param("required_by", &c[1]));
            }
            let own = suspected_file(input, &c[1].to_lowercase());
            return Some(inside(own, &c[1]));
        }
        None if mixin || connector => return None,
        _ => {}
    }

    // The loader was reading what a class of the mod has, and another mod can have added that.
    let added = failed
        .section
        .contains("java.lang.Class.getDeclaredMethods0(")
        && trace_owner(input, failed.section).is_none();
    if on_server(text) && added {
        return None;
    }
    if let Some(c) = CLIENT_ONLY.captures(failed.section).or_else(|| {
        CLIENT_CLASS
            .captures(failed.error)
            .filter(|_| on_server(text))
    }) {
        return Some(blame(
            own,
            id,
            80,
            "A mod uses client code on a server",
            format!(
                "{name} needs {}, which only exists in the game's client and not on a dedicated server. Update the mod; if it is a client-only mod, disable it on the server.",
                &c[1]
            ),
        ).param("class", &c[1]));
    }
    if CONSTRUCTOR.is_match(failed.error)
        && input.loader == LoaderKind::Forge
        && let Some(actual) = input.loader_version.as_deref()
        && let Some(needed) = (GIVES_CONTEXT.iter()).find(|v| loader_is_old("forge", v, actual))
    {
        return Some(old_loader(85, "forge", name, needed, actual));
    }
    if let Some(d) = missing_library_in(input, failed.section) {
        return Some(d.param("required_by", failed.id));
    }
    // The class of another mod: that one is not the version that this one was built for.
    if let Some(c) = MISSING_CLASS.captures(failed.error)
        && !is_platform(&c[1].replace('/', "."))
        && let Some(other) = class_owner(input, &c[1])
        && own.is_some_and(|m| m.file_name != other.file_name)
        // A server removes the parts of the mods that are only for the client.
        && !on_server(text)
    {
        let of = declared_id(input, other);
        return Some(
            Diagnosis::new(
                "dependency_version_mismatch",
                Category::MissingDependency,
                Severity::Critical,
                75,
                "Wrong dependency version",
                format!(
                    "{name} looks for {} in {} and it is missing: they are not versions of the same time. Update both.",
                    &c[1], other.file_name
                ),
            )
            .culprit(of.clone())
            .param("dependency", &of)
            .param("mod_file", &other.file_name)
            .param("class", &c[1])
            .param("required_by", failed.id)
            .fix(FixAction::UpdateMod {
                mod_id: of,
                file_name: Some(other.file_name.clone()),
            }),
        );
    }
    // The mod itself says what is wrong, for example that it does not work with another one.
    if matches!(failed.error, "" | "MISSING EXCEPTION MESSAGE") {
        return None;
    }
    let error = failed.error.to_lowercase();
    if UNREADABLE.iter().any(|w| error.contains(w)) {
        let mut d = blame(
            own,
            id,
            70,
            "A mod cannot read one of its files",
            format!(
                "{name} cannot read one of its files. Look in config/ for the one with its name and delete it: the mod writes it again."
            ),
        )
        .param("settings", "config");
        d.fix = None;
        return Some(d);
    }
    Some(inside(own, id))
}

fn inside(own: Option<&ModFile>, id: &str) -> Diagnosis {
    let name = own.map_or(id, |m| &m.file_name);
    let explanation = format!(
        "{name} failed while the game was loading it. A newer version of the mod usually fixes it; if not, disable it."
    );
    blame(own, id, 70, "Error inside a mod", explanation)
}

fn blame(
    own: Option<&ModFile>,
    id: &str,
    confidence: u8,
    title: &str,
    explanation: String,
) -> Diagnosis {
    let d = Diagnosis::new(
        "mod_code_crash",
        Category::ModConflict,
        Severity::Critical,
        confidence,
        title,
        explanation,
    )
    .culprit(id)
    .param("mod_file", own.map_or(id, |m| &m.file_name));
    d.fix(FixAction::UpdateMod {
        mod_id: id.to_owned(),
        file_name: own.map(|m| m.file_name.clone()),
    })
}

fn on_server(text: &str) -> bool {
    [
        "net.minecraft.server.Main.main(",
        "DEDICATED_SERVER",
        "Server brand",
    ]
    .iter()
    .any(|s| text.contains(s))
}
