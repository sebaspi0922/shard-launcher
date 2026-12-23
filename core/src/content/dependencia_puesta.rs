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
/// What the copy only provides counts too, since the mod of a library jar is there: it is no
/// good if a downloaded mod asks for another version of it and nobody else brings one that
/// works. What the dependency itself asks for does not count there: without it, nobody does.
pub(super) fn copia_puesta<'a>(
    nuevo: &[ModMeta],
    presentes: &'a [ModMeta],
    bajados: &[ModMeta],
) -> Option<&'a ModMeta> {
    let others = || {
        bajados
            .iter()
            .filter(|b| !nuevo.iter().any(|n| n.file == b.file))
    };
    presentes.iter().find(|p| {
        let accepts = |r: &Rule, mods: &mut dyn Iterator<Item = &ModMeta>| {
            mods.flat_map(|m| std::iter::once((&m.id, &m.version)).chain(provided(m)))
                .any(|(id, version)| *id == r.id && r.matches(version) != Some(false))
        };
        nuevo.iter().any(|n| n.id == p.id)
            && bajados
                .iter()
                .flat_map(|b| &b.depends)
                .filter(|r| r.id == p.id)
                .all(|r| r.matches(&p.version) != Some(false))
            && others()
                .flat_map(|b| &b.depends)
                .filter(|r| r.id != p.id && provided(p).any(|(id, _)| *id == r.id))
                .all(|r| accepts(r, &mut presentes.iter().chain(others())))
    })
}

fn provided(m: &ModMeta) -> impl Iterator<Item = (&String, &String)> {
    m.provides.iter().map(|(id, version)| (id, version))
}
