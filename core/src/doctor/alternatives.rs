//! What to do when the first fix is not possible or did not help. Changing the version of a mod
//! fails if Modrinth has no other one that fits, and repeating it only goes back and forth between
//! two versions: then the other mod of the pair, or taking the one that fails out, opens the game.

use super::metadata::JarMeta;
use super::{Diagnosis, DoctorInput, FixAction, ModFile, rules, settled, signatures};

fn file_of<'a>(input: &'a DoctorInput, id: &str) -> Option<&'a ModFile> {
    rules::suspected_file(input, &id.to_lowercase()).or_else(|| {
        // Several files start with that id: it is not guessed which one.
        match signatures::mods_for_id(&input.mods, id).as_slice() {
            [one] => Some(one),
            _ => None,
        }
    })
}

/// Another version of `file` and, if there is none, without it.
fn replace_or_disable(id: &str, file: &str) -> [FixAction; 2] {
    [
        FixAction::UpdateMod {
            mod_id: id.to_owned(),
            file_name: Some(file.to_owned()),
        },
        FixAction::DisableMod {
            file_name: file.to_owned(),
        },
    ]
}

/// The fixes to try after `d.fix`, in order. Only for those that depend on Modrinth.
fn after(d: &Diagnosis, input: &DoctorInput) -> Vec<FixAction> {
    let param = |k: &str| d.params.get(k).map(String::as_str);
    // The mod that asks for what is missing, or the other one of a pair that clashes.
    let asks = || {
        let ids = param("required_by")?;
        let id = ids.split(", ").next()?;
        Some((id.to_owned(), file_of(input, id)?.file_name.clone()))
    };
    match &d.fix {
        Some(FixAction::InstallDependency { .. }) => asks()
            .map(|(id, file)| replace_or_disable(&id, &file).to_vec())
            .unwrap_or_default(),
        Some(FixAction::UpdateMod { file_name, .. }) => {
            if let Some((id, file)) = asks() {
                return replace_or_disable(&id, &file).to_vec();
            }
            if let (Some(id), Some(file)) = (param("other"), param("other_file")) {
                return replace_or_disable(id, file).to_vec();
            }
            // «Another mod looks for a class in this one»: it is not known which, and taking this
            // one out leaves the other without it.
            if param("class").is_some() {
                return Vec::new();
            }
            file_name
                .iter()
                .map(|f| FixAction::DisableMod {
                    file_name: f.clone(),
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Was `fix` already tried without success, or does it bring back what was taken out?
fn useless(fix: &FixAction, input: &DoctorInput) -> bool {
    if input.tried.iter().any(|t| settled::same_fix(t, fix)) {
        return true;
    }
    let FixAction::InstallDependency { mod_id } = fix else {
        return false;
    };
    // A damaged file was taken out for that, not because the mod was in the way.
    let damaged = |name: &str| {
        (input.jars.iter().flatten()).any(|j| {
            matches!(j, JarMeta::Corrupt { file, .. } if file.trim_end_matches(".disabled") == name)
        })
    };
    input.tried.iter().chain(&input.applied).any(|t| {
        matches!(t, FixAction::DisableMod { file_name }
            if settled::is_file_of(file_name, mod_id) && !damaged(file_name))
    })
}

/// Leaves in `fix` the first one that was not tried, and the rest in `alternatives`.
pub(crate) fn choose(input: &DoctorInput, found: &mut [Diagnosis]) {
    for d in found {
        let rest = after(d, input);
        let Some(first) = d.fix.clone() else { continue };
        if !matches!(
            first,
            FixAction::InstallDependency { .. } | FixAction::UpdateMod { .. }
        ) {
            continue;
        }
        let mut left = std::iter::once(first)
            .chain(rest)
            .filter(|f| !useless(f, input));
        d.fix = left.next();
        d.alternatives = left.collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::analyze;

    fn input(log: &str, files: &[&str]) -> DoctorInput {
        DoctorInput {
            log_tail: Some(log.into()),
            mods: files
                .iter()
                .map(|f| ModFile {
                    file_name: (*f).into(),
                    enabled: true,
                })
                .collect(),
            ..DoctorInput::default()
        }
    }

    fn update(id: &str, file: &str) -> FixAction {
        replace_or_disable(id, file)[0].clone()
    }

    fn disable(file: &str) -> FixAction {
        replace_or_disable("", file)[1].clone()
    }

    /// Iris breaks with an old Distant Horizons: if no other Iris fits, it is the turn of the
    /// other one, and only then is it taken out.
    #[test]
    fn the_other_mod_of_a_pair_comes_after() {
        let (iris, dh) = (
            "iris-1.7.6+mc1.20.1.jar",
            "DistantHorizons-2.0.1-a-1.20.1.jar",
        );
        let mut i = input(
            "[main/ERROR]: Incompatible mods found!\n\t - Mod 'Iris' (iris) 1.7.6+mc1.20.1 is incompatible with version 2.0.1 or earlier of mod 'Distant Horizons' (distanthorizons), yet a conflicting version is present: 2.0.1-a!\n",
            &[iris, dh],
        );
        let d = analyze(&i).remove(0);
        assert_eq!(d.fix, Some(update("iris", iris)));
        let rest = [update("distanthorizons", dh), disable(dh)];
        assert_eq!(d.alternatives, rest);

        i.tried = vec![update("iris", iris)];
        assert_eq!(analyze(&i)[0].fix, Some(rest[0].clone()));
        i.tried.push(rest[0].clone());
        assert_eq!(analyze(&i)[0].fix, Some(rest[1].clone()));
    }

    /// Installing again a mod that was just taken out would go round in circles.
    #[test]
    fn what_was_taken_out_is_not_installed_again() {
        let mut i = input(
            "[main/ERROR]: Incompatible mods found!\n\t - Mod 'Iris' (iris) 1.8.8 requires any version of sodium, which is missing!\n",
            &["iris-1.8.8.jar"],
        );
        let install = FixAction::InstallDependency {
            mod_id: "sodium".into(),
        };
        assert_eq!(analyze(&i)[0].fix, Some(install.clone()));
        i.tried = vec![disable("sodium-fabric-0.6.0.jar")];
        assert_eq!(analyze(&i)[0].fix, Some(update("iris", "iris-1.8.8.jar")));
        // Unless it was taken out because it was damaged.
        i.jars = Some(vec![JarMeta::Corrupt {
            file: "sodium-fabric-0.6.0.jar.disabled".into(),
            enabled: false,
            error: "invalid Zip archive".into(),
        }]);
        assert_eq!(analyze(&i)[0].fix, Some(install));
    }
}
