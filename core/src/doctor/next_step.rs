//! What to try when the cause is not known. An honest «not sure, try this» is better than blaming
//! a mod or saying nothing: the text names what was added last and never proposes a fix that
//! `--auto` could apply.

use std::path::Path;
use std::time::{Duration, SystemTime};

use super::{Diagnosis, DoctorInput, ModFile};

/// They say that something failed, but not what.
const UNSURE: [&str; 6] = [
    "unknown_crash",
    "mixin_crash_unknown",
    "verify_error",
    "world_tick_crash_unknown",
    "incompatible_mod_set_fabric",
    "forge_mod_resolution_failed",
];
/// Files that arrived this close to the last one were added with it.
const TOGETHER: Duration = Duration::from_secs(30 * 60);
/// With more than this, «the last you added» no longer narrows anything.
const MAX_RECENT: usize = 3;

/// The enabled mods that arrived last, if they are few and there are older ones.
pub(crate) fn last_added(mut files: Vec<(SystemTime, String)>) -> Vec<String> {
    let total = files.len();
    files.sort_by(|a, b| b.cmp(a));
    let Some(newest) = files.first().map(|f| f.0) else {
        return Vec::new();
    };
    files.retain(|f| {
        newest
            .duration_since(f.0)
            .is_ok_and(|apart| apart <= TOGETHER)
    });
    if files.len() == total || files.len() > MAX_RECENT {
        return Vec::new();
    }
    files.into_iter().map(|f| f.1).collect()
}

/// [`last_added`] of the `mods` folder.
pub(crate) async fn last_added_in(dir: &Path, mods: &[ModFile]) -> Vec<String> {
    let mut files = Vec::new();
    for m in mods.iter().filter(|m| m.enabled) {
        let meta = tokio::fs::metadata(dir.join(&m.file_name)).await;
        if let Ok(when) = meta.and_then(|m| m.modified()) {
            files.push((when, m.file_name.clone()));
        }
    }
    last_added(files)
}

/// Adds what to try to the diagnoses that do not know the cause.
pub(crate) fn add(input: &DoctorInput, found: &mut [Diagnosis]) {
    let mods = input.mods.iter().filter(|m| m.enabled).count();
    let recent = input.last_added.join(", ");
    for d in found.iter_mut() {
        if !UNSURE.contains(&d.kind.as_str()) || d.fix.is_some() {
            continue;
        }
        if !recent.is_empty() {
            d.explanation.push_str(&format!(
                " Try this: disable the last you added ({recent}) and play again. If the game opens, that was it."
            ));
            d.params.insert("last_added".into(), recent.clone());
        } else if mods > 1 {
            d.explanation.push_str(
                " Try this: disable half of your mods and play again. If the game opens, the one that fails is among the ones you disabled. Repeat with that half.",
            );
            d.params.insert("halve".into(), mods.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minutes: u64, name: &str) -> (SystemTime, String) {
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(minutes * 60);
        (when, name.to_owned())
    }

    #[test]
    fn the_last_added_are_few_and_newer_than_the_rest() {
        let old = [at(0, "a.jar"), at(5, "b.jar"), at(9, "c.jar")];
        let with = |new: &[(SystemTime, String)]| last_added([&old, new].concat());
        assert_eq!(with(&[at(900, "new.jar")]), ["new.jar"]);
        assert_eq!(
            with(&[at(900, "new.jar"), at(910, "its-library.jar")]),
            ["its-library.jar", "new.jar"]
        );
        // All at once (a pack), or too many: nothing is narrowed.
        assert!(with(&[]).is_empty());
        let many: Vec<_> = (0..4).map(|i| at(900 + i, &format!("{i}.jar"))).collect();
        assert!(with(&many).is_empty());
        assert!(last_added(Vec::new()).is_empty());
    }

    #[test]
    fn an_unknown_crash_says_what_to_try_without_blaming() {
        let file = |name: &str| ModFile {
            file_name: name.into(),
            enabled: true,
        };
        let mut input = DoctorInput {
            crash_text: Some("---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.IllegalStateException: nope\n\tat net.minecraft.class_310.<init>(class_310.java:1)\n".into()),
            mods: vec![file("sodium.jar"), file("lithium.jar")],
            last_added: vec!["lithium.jar".into()],
            ..DoctorInput::default()
        };
        let d = super::super::analyze(&input).remove(0);
        assert_eq!(d.kind, "unknown_crash");
        assert_eq!(d.params["last_added"], "lithium.jar");
        assert!(d.explanation.contains("(lithium.jar)"), "{}", d.explanation);
        assert!(d.culprit.is_none() && d.fix.is_none());

        input.last_added.clear();
        let d = super::super::analyze(&input).remove(0);
        assert!(d.explanation.contains("half of your mods"));

        // With one mod or none there is nothing to halve.
        input.mods.clear();
        let d = super::super::analyze(&input).remove(0);
        assert!(!d.explanation.contains("Try this"), "{}", d.explanation);
    }
}
