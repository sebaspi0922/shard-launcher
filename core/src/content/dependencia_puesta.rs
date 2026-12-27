//! A dependency that the user already put by hand in `mods/` is not installed again with
//! another file name: the loader would complain about «Duplicate mod».
//! The mod is recognized by the id its jar declares, not by the name.

use crate::doctor::metadata::{ModMeta, Rule};

/// The copy already in `mods/` of any of the mods of the just-downloaded dependency
/// (`nuevo`), if it works for what the downloaded mods ask for (`bajados`, dependency
/// included).
///
/// `presentes` are the mods of the active jars in `mods/` that were not just downloaded: a
/// disabled one is not loaded by the game and does not count. A copy whose version fails
/// what some downloaded mod asks for is no good: then the dependency is not skipped (the
/// usual behavior is kept, installing it). If the rule cannot be decided, the copy is good.
///
/// The mod of a library jar is among what the jar provides, so what is asked of it counts too.
/// Of an ordinary mod it does not: another jar, or the loader, can bring that.
pub(super) fn copia_puesta<'a>(
    nuevo: &[ModMeta],
    presentes: &'a [ModMeta],
    bajados: &[ModMeta],
) -> Option<&'a ModMeta> {
    presentes.iter().find(|p| {
        let carried = p.provides.iter().filter(|_| p.is_library());
        nuevo.iter().any(|n| n.id == p.id)
            && bajados.iter().flat_map(|b| &b.depends).all(|r| {
                (r.id != p.id || r.matches(&p.version) != Some(false))
                    && carried
                        .clone()
                        .filter(|(id, _)| *id == r.id)
                        .all(|(_, version)| r.matches(version) != Some(false))
            })
    })
}

/// The mod already in `mods/` that the just-downloaded dependency (`new`) replaces: it declares the
/// id of that mod as its own (`own_provides`), as Quilted Fabric API does with Fabric API, and the
/// loader does not start with both. The one that is there is enough if `present` brings all that
/// the other mods (`asking`) want from the new one.
pub(super) fn replaced_by<'a>(
    new: &[ModMeta],
    own_provides: &[(String, String)],
    present: &'a [ModMeta],
    asking: &[&ModMeta],
) -> Option<&'a ModMeta> {
    let gives = |m: &ModMeta, rule: &Rule| {
        (m.id == rule.id && rule.matches(&m.version) != Some(false))
            || (m.provides.iter())
                .any(|(id, version)| *id == rule.id && rule.matches(version) != Some(false))
    };
    let enough = asking
        .iter()
        .flat_map(|m| &m.depends)
        .all(|rule| !new.iter().any(|m| gives(m, rule)) || present.iter().any(|m| gives(m, rule)));
    let mut replaced = (present.iter()).filter(|p| own_provides.iter().any(|(id, _)| *id == p.id));
    replaced.next().filter(|_| enough)
}
