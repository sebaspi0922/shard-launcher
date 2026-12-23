//! What was already solved since the last game. The log and the crash report stay the same until
//! the game is played again, so without this the doctor repeats a finding that was just fixed.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::metadata::{Now, Target};
use super::{Category, Diagnosis, DoctorInput, FixAction, ModFile, Severity, signatures};
use crate::error::Result;
use crate::fsutil::{now_secs, read_json, write_json};
use crate::launcher::Core;

/// Fixes applied to the instance (`instances/<id>/doctor-applied.json`).
pub(crate) const APPLIED_FILE: &str = "doctor-applied.json";
/// How many are remembered.
const MAX_APPLIED: usize = 64;

/// For this long, a fix that did not help is not proposed again.
const TRIED_SECS: i64 = 24 * 60 * 60;
const DEPENDENCIES: [&str; 4] = [
    "missing_dependency",
    "dependency_version_mismatch",
    "forge_dependency_version_mismatch",
    "loader_too_old",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Applied {
    at: i64,
    fix: FixAction,
    /// It could not be applied (there is no version that fits).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    failed: bool,
}

/// The fixes of the doctor in an instance, seen from its last game.
#[derive(Debug, Default)]
pub(crate) struct Fixes {
    /// Applied since then: it is not known yet if they helped.
    pub applied: Vec<FixAction>,
    /// Applied before it, or not possible: the same problem needs another one.
    pub tried: Vec<FixAction>,
}

/// Does fixing it with `done` settle what asked for `fix`?
pub(crate) fn same_fix(done: &FixAction, fix: &FixAction) -> bool {
    use FixAction::{InstallDependency, SetMemory, UpdateMod};
    match (done, fix) {
        // The amount proposed changes with the one it has, and the file with the version.
        (SetMemory { .. }, SetMemory { .. }) => true,
        (UpdateMod { mod_id: a, .. }, UpdateMod { mod_id: b, .. })
        | (InstallDependency { mod_id: a }, InstallDependency { mod_id: b }) => a == b,
        _ => done == fix,
    }
}

/// Is `file_name` a file of the mod `id`, going by its name?
pub(crate) fn is_file_of(file_name: &str, id: &str) -> bool {
    let file = [ModFile {
        file_name: file_name.to_owned(),
        enabled: true,
    }];
    file_name == id || !signatures::mods_for_id(&file, id).is_empty()
}

/// Was the cause of `d`, a finding of the log, solved after that game? The dependencies are looked
/// at one by one in [`dependency`].
pub(crate) fn finding(d: &Diagnosis, input: &DoctorInput) -> bool {
    if DEPENDENCIES.contains(&d.kind.as_str()) {
        return false;
    }
    input.applied.iter().any(|done| {
        if d.fix.as_ref().is_some_and(|fix| same_fix(done, fix)) {
            return true;
        }
        let Some(culprit) = &d.culprit else {
            return false;
        };
        match done {
            FixAction::DisableMod { file_name } => is_file_of(file_name, culprit),
            FixAction::UpdateMod { mod_id, file_name } => {
                culprit == mod_id || file_name.as_ref() == Some(culprit)
            }
            _ => false,
        }
    })
}

/// Does the mod `by` have the `dependency` that the loader asked for in the last game?
pub(crate) fn dependency(
    input: &DoctorInput,
    now: Option<&Now>,
    by: Option<&str>,
    dependency: &str,
) -> bool {
    let fixed = input.applied.iter().any(|f| match f {
        FixAction::InstallDependency { mod_id } | FixAction::UpdateMod { mod_id, .. } => {
            mod_id == dependency
        }
        FixAction::DisableMod { file_name } => by.is_some_and(|by| is_file_of(file_name, by)),
        _ => false,
    });
    // If nothing was touched, the loader knows better than the metadata what it lacked.
    fixed || (input.mods_changed && now.is_some_and(|n| n.solves(by, dependency)))
}

pub(crate) fn now(input: &DoctorInput) -> Option<Now<'_>> {
    let (jars, mc) = (input.jars.as_deref()?, input.mc.as_deref()?);
    Some(Now::new(
        jars,
        Target {
            mc,
            loader: input.loader,
            loader_version: input.loader_version.as_deref(),
        },
    ))
}

/// What to say when nothing of the last game is left to solve.
pub(crate) fn play_again() -> Diagnosis {
    Diagnosis::new(
        "fixed_since_last_game",
        Category::Unknown,
        Severity::Info,
        90,
        "Fixed: play again",
        "Since the last game you fixed what closed it. Play again to check it.",
    )
}

impl Core {
    fn applied_file(&self, instance_id: &str) -> Result<PathBuf> {
        Ok(self.instance_dir(instance_id)?.join(APPLIED_FILE))
    }

    /// The fixes of the instance, with the last game started at `since`. One of that same second
    /// came before it: to apply one after, the game has to have closed first.
    pub(crate) async fn doctor_fixes(&self, instance_id: &str, since: i64) -> Fixes {
        let recent = now_secs() - TRIED_SECS;
        let mut out = Fixes::default();
        for a in self.read_applied(instance_id).await {
            if !a.failed && a.at > since {
                out.applied.push(a.fix);
            } else if a.at >= recent {
                out.tried.push(a.fix);
            }
        }
        out
    }

    async fn read_applied(&self, instance_id: &str) -> Vec<Applied> {
        let Ok(path) = self.applied_file(instance_id) else {
            return Vec::new();
        };
        match read_json::<Vec<Applied>>(&path).await {
            Ok(list) => list.unwrap_or_default(),
            Err(e) => {
                tracing::debug!(error = %e, "unreadable list of applied fixes");
                Vec::new()
            }
        }
    }

    /// Notes down a fix. Failing to do so only means that the doctor repeats itself.
    pub(crate) async fn note_fix(&self, instance_id: &str, fix: &FixAction, failed: bool) {
        let mut list = self.read_applied(instance_id).await;
        list.push(Applied {
            at: now_secs(),
            fix: fix.clone(),
            failed,
        });
        let extra = list.len().saturating_sub(MAX_APPLIED);
        list.drain(..extra);
        let written = match self.applied_file(instance_id) {
            Ok(path) => write_json(&path, &list).await,
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            tracing::warn!(error = %e, "could not note down the applied fix");
        }
    }

    /// The instance went back to a backup: its fixes are no longer there.
    pub(crate) async fn forget_applied_fixes(&self, instance_id: &str) {
        if let Ok(path) = self.applied_file(instance_id) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}
