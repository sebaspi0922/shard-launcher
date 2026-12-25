//! Client-only code on a dedicated server: the loader refuses to load a class of the
//! game's client, and the trace says which mod asked for it.

use std::sync::LazyLock;

use regex::Regex;

use super::loading;
use super::rules::{class_owner, is_platform, mod_id_of, suspected_file};
use super::{Category, Diagnosis, DoctorInput, FixAction, ModFile, Severity};

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("valid regular expression"));
    };
}

// Forge and NeoForge; Fabric and Quilt.
re!(
    CLIENT_CLASS,
    r"(?i)(?:attempted to load class (\S+) for invalid dist dedicated_server|cannot load class (\S+) in environment type server)"
);
// With or without the class loader in front (`knot//`, `TRANSFORMER/mod@1.0/`).
re!(
    CLASS_OF_FRAME,
    r"^\s*at (?:[^\s(]*/)?([\w$.]+)\.[\w$<>\-]+\("
);
// The mod that Forge was loading.
re!(
    LOADING_MOD,
    r"(?i)(?:failed to create mod instance\. modid: ([a-z0-9_\-]+)|\(([a-z0-9_\-]+)\) has failed to load correctly)"
);

/// The mod that asked for the client class, only if the trace makes it clear.
fn culprit<'m>(input: &'m DoctorInput, text: &str, trace: &[&str]) -> Option<&'m ModFile> {
    let classes: Vec<&str> = trace
        .iter()
        .filter_map(|l| CLASS_OF_FRAME.captures(l))
        .map(|c| c.get(1).map_or("", |m| m.as_str()))
        .collect();
    // While Fabric starts the mods, the frame next to the loader is the mod that starts;
    // the ones above can be from a library it uses.
    if let Some(entry) = trace.iter().position(|l| l.contains(".invokeEntrypoints(")) {
        return classes[..entry.min(classes.len())]
            .iter()
            .rfind(|c| !is_platform(c))
            .and_then(|c| class_owner(input, c));
    }
    let foreign: Vec<&str> = classes.into_iter().filter(|c| !is_platform(c)).collect();
    if foreign.is_empty() {
        // The loader names the mod it was loading, but the class can come from another one
        // that changes it: there is no code of the mod in the trace to confirm it.
        return None;
    }
    let mut owners: Vec<&ModFile> = Vec::new();
    for m in foreign.iter().filter_map(|c| class_owner(input, c)) {
        if !owners.contains(&m) {
            owners.push(m);
        }
    }
    match owners.as_slice() {
        [one] => Some(one),
        [] => {
            let c = LOADING_MOD.captures(text)?;
            let id = c.get(1).or_else(|| c.get(2))?.as_str().to_lowercase();
            suspected_file(input, &id)
        }
        _ => None,
    }
}

/// A mod uses the game's client on a dedicated server. Does nothing if there is already a
/// clear cause, if the server went on to start or if the mod is not known for sure.
pub(crate) fn client_code_on_server(input: &DoctorInput, found: &mut Vec<Diagnosis>) {
    if found.iter().any(|d| d.severity == Severity::Critical) {
        return;
    }
    let text = format!(
        "{}\n{}",
        input.crash_text.as_deref().unwrap_or(""),
        input.log_tail.as_deref().unwrap_or("")
    );
    // The report of the loader names the mod better than the trace.
    if loading::failed_mod(&text).is_some() {
        return;
    }
    for c in CLIENT_CLASS.captures_iter(&text) {
        let after = &text[c.get(0).map_or(0, |m| m.end())..];
        if input.crash_text.is_none() && after.contains("]: Done (") {
            return;
        }
        let trace: Vec<&str> = after
            .lines()
            .skip(1)
            .take_while(|l| l.trim_start().starts_with("at "))
            .collect();
        let Some(m) = culprit(input, &text, &trace) else {
            continue;
        };
        let class = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
        let id = mod_id_of(m);
        found.push(
            Diagnosis::new(
                "mod_code_crash",
                Category::ModConflict,
                Severity::Critical,
                75,
                "A mod uses client code on a server",
                format!(
                    "{} needs {class}, which only exists in the game's client and not on a dedicated server. Update the mod; if it is a client-only mod, disable it on the server.",
                    m.file_name
                ),
            )
            .culprit(id.clone())
            .param("mod_file", &m.file_name)
            .param("class", class)
            .fix(FixAction::UpdateMod {
                mod_id: id,
                file_name: Some(m.file_name.clone()),
            }),
        );
        return;
    }
}

#[cfg(test)]
mod tests;
