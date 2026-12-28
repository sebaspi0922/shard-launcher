//! "Identificar y arreglar" (Identify and fix): identifies the content by hash,
//! diagnoses, turns each diagnosis that has a fix into a concrete action (with the
//! exact Modrinth version when needed) and, if not `dry_run`, makes a backup and
//! applies them. The backup is recorded so it can be undone.

use serde::{Deserialize, Serialize};

use super::{DoctorReport, FixAction, PlannedChange, Severity};
use crate::backup::{BackupEntry, BackupRequest, RestoreMode, RestoreReport};
use crate::content::Content;
use crate::fsutil::{now_secs, read_json, write_json};
use crate::{Error, Result};

pub(crate) const UNDO_FILE: &str = "doctor-undo.json";
const BACKUP_LABEL: &str = "Doctor: identificar y arreglar";

/// Code to locate an error without parsing the CLI message.
pub type ErrorCode = (&'static str, Option<&'static str>);

#[derive(Debug, Clone, Serialize)]
pub struct PlannedAction {
    pub diagnosis_id: String,
    pub kind: String,
    pub title: String,
    pub fix: FixAction,
    pub description: String,
    /// Concrete content changes (exact Modrinth version).
    pub changes: Vec<PlannedChange>,
    /// It cannot be applied: why (no network, no compatible version…).
    pub error: Option<String>,
    #[serde(skip)]
    pub error_code: Option<ErrorCode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionResult {
    pub diagnosis_id: String,
    pub ok: bool,
    pub message: String,
    #[serde(skip)]
    pub error_code: Option<ErrorCode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FixPlan {
    pub instance_id: String,
    pub dry_run: bool,
    pub report: DoctorReport,
    /// The identification by hash could not query the network.
    pub offline: bool,
    pub actions: Vec<PlannedAction>,
    /// Previous backup (only if something was applied).
    pub backup: Option<BackupEntry>,
    pub results: Vec<ActionResult>,
}

/// `instances/<id>/doctor-undo.json`: the backup that "Deshacer" (Undo) goes back to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoInfo {
    pub backup_id: String,
    pub created_at: i64,
    pub applied: Vec<String>,
}

/// File in `mods/` that a fix acts on (so the same one is not overwritten twice).
fn target_file(fix: &FixAction) -> Option<&str> {
    match fix {
        FixAction::DisableMod { file_name } => Some(file_name),
        FixAction::UpdateMod { file_name, .. } => file_name.as_deref(),
        _ => None,
    }
}

impl Content {
    /// Identifies, diagnoses and proposes (and with `dry_run = false`, applies).
    pub async fn identify_and_fix(&self, instance: &str, dry_run: bool) -> Result<FixPlan> {
        let inst = self.core.find_instance(instance).await?;
        self.core.ensure_instance_stopped(&inst.id).await?;
        let offline = match self.identify_files(&inst.id, true).await {
            Ok(i) => i.offline,
            Err(e) => {
                tracing::warn!(error = %e, "identification by hash failed");
                true
            }
        };
        let report = self.core.diagnose(&inst.id).await?;

        let mut actions: Vec<PlannedAction> = Vec::new();
        for d in &report.diagnoses {
            let Some(fix) = &d.fix else { continue };
            if d.severity == Severity::Info {
                continue;
            }
            let same_target = target_file(fix)
                .is_some_and(|f| actions.iter().any(|a| target_file(&a.fix) == Some(f)));
            if same_target || actions.iter().any(|a| &a.fix == fix) {
                continue;
            }
            // If there is no version that fits, the next way out; without a network, none is tried.
            let mut chosen = (fix.clone(), Vec::new(), None);
            for (i, fix) in std::iter::once(fix).chain(&d.alternatives).enumerate() {
                let result = if fix.needs_modrinth() {
                    self.resolve_content_fix(&inst.id, fix).await
                } else {
                    Ok(Vec::new())
                };
                match result {
                    Ok(changes) => {
                        chosen = (fix.clone(), changes, None);
                        break;
                    }
                    Err(e) => {
                        let no_version = matches!(e, Error::InvalidInput(_));
                        if i == 0 {
                            chosen.2 = Some(e);
                        }
                        if !no_version {
                            break;
                        }
                    }
                }
            }
            let (fix, changes, error) = chosen;
            let same_target = target_file(&fix)
                .is_some_and(|f| actions.iter().any(|a| target_file(&a.fix) == Some(f)));
            if same_target || actions.iter().any(|a| a.fix == fix) {
                continue;
            }
            let description = if changes.is_empty() {
                fix.describe()
            } else {
                changes
                    .iter()
                    .map(PlannedChange::describe)
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            actions.push(PlannedAction {
                diagnosis_id: d.id.clone(),
                kind: d.kind.clone(),
                title: d.title.clone(),
                fix,
                description,
                changes,
                error_code: error.as_ref().map(|e| (e.kind(), e.cause())),
                error: error.map(|e| e.to_string()),
            });
        }

        // What another action replaces is not disabled as well.
        let replaced: Vec<String> = (actions.iter().flat_map(|a| &a.changes))
            .filter_map(|c| c.replaces.clone())
            .collect();
        actions.retain(
            |a| !matches!(&a.fix, FixAction::DisableMod { file_name } if replaced.contains(file_name)),
        );

        let mut plan = FixPlan {
            instance_id: inst.id.clone(),
            dry_run,
            report,
            offline,
            actions,
            backup: None,
            results: Vec::new(),
        };
        let runnable: Vec<PlannedAction> = plan
            .actions
            .iter()
            .filter(|a| a.error.is_none())
            .cloned()
            .collect();
        if dry_run || runnable.is_empty() {
            return Ok(plan);
        }

        let backup = self
            .core
            .create_backup(
                &inst.id,
                BackupRequest {
                    label: Some(BACKUP_LABEL.into()),
                    pinned: false,
                    automatic: false,
                },
            )
            .await?;
        // There is already a backup for all: the fixes that touch files reuse it.
        let mut shared = Some(backup.clone());
        for a in &runnable {
            let result = self
                .core
                .apply_fix_with(self, &inst.id, &a.fix, &mut shared)
                .await;
            plan.results.push(match result {
                Ok(message) => ActionResult {
                    diagnosis_id: a.diagnosis_id.clone(),
                    ok: true,
                    error_code: None,
                    message,
                },
                Err(e) => ActionResult {
                    diagnosis_id: a.diagnosis_id.clone(),
                    ok: false,
                    error_code: Some((e.kind(), e.cause())),
                    message: e.to_string(),
                },
            });
        }
        let applied: Vec<String> = plan
            .results
            .iter()
            .filter(|r| r.ok)
            .map(|r| r.message.clone())
            .collect();
        write_json(
            &self.core.instance_dir(&inst.id)?.join(UNDO_FILE),
            &UndoInfo {
                backup_id: backup.id.clone(),
                created_at: backup.created_at,
                applied,
            },
        )
        .await?;
        plan.backup = Some(backup);
        Ok(plan)
    }
}

impl crate::launcher::Core {
    /// [`Content::identify_and_fix`] with the default APIs.
    pub async fn identify_and_fix(&self, instance: &str, dry_run: bool) -> Result<FixPlan> {
        self.content().identify_and_fix(instance, dry_run).await
    }

    /// What "Deshacer" (Undo) would restore, if there is anything. If the backup it
    /// would go back to no longer exists (it was deleted, or retention removed it),
    /// there is nothing to undo: the record is removed and it gives `None`.
    pub async fn doctor_undo_info(&self, instance: &str) -> Result<Option<UndoInfo>> {
        let inst = self.find_instance(instance).await?;
        let path = self.instance_dir(&inst.id)?.join(UNDO_FILE);
        let Some(info) = read_undo(&path).await? else {
            return Ok(None);
        };
        if self.has_backup(&inst.id, &info.backup_id).await? {
            return Ok(Some(info));
        }
        forget_undo(&path).await?;
        Ok(None)
    }

    /// Puts back `mods/`, `config/`, the root files the doctor deletes or rewrites
    /// (`options.txt`, `servers.dat`, `optionsof.txt`, `optionsshaders.txt`) and the instance
    /// settings from the backup made before the last "Identificar y arreglar" (Identify and
    /// fix). Worlds, screenshots and the rest of `game/` are not touched, however old the
    /// backup is. The current state is saved in another backup first.
    pub async fn undo_doctor_fix(&self, instance: &str) -> Result<RestoreReport> {
        let inst = self.find_instance(instance).await?;
        let path = self.instance_dir(&inst.id)?.join(UNDO_FILE);
        let info: UndoInfo = read_undo(&path)
            .await?
            .ok_or_else(|| Error::InvalidInput("there is no doctor fix to undo".into()))?;
        let report = match self
            .restore_backup(&inst.id, &info.backup_id, RestoreMode::ModsAndSettings)
            .await
        {
            Ok(report) => report,
            Err(e) => {
                // Without its backup the button would always fail: it is removed. Other errors
                // (running instance, disk…) can be retried.
                if !self.has_backup(&inst.id, &info.backup_id).await? {
                    forget_undo(&path).await?;
                }
                return Err(e);
            }
        };
        forget_undo(&path).await?;
        Ok(report)
    }

    async fn has_backup(&self, instance_id: &str, backup_id: &str) -> Result<bool> {
        Ok(self
            .list_backups(instance_id)
            .await?
            .iter()
            .any(|b| b.id == backup_id))
    }
}

/// The undo note, if there is one. An unreadable one (a crash mid-write, a hand edit) is set
/// aside like an unreadable `backups.json`, and there is nothing to undo.
async fn read_undo(path: &std::path::Path) -> Result<Option<UndoInfo>> {
    match read_json::<UndoInfo>(path).await {
        Err(Error::Json { .. }) => {
            let aside = path.with_extension(format!("json.corrupto-{}", now_secs()));
            tracing::warn!(path = %path.display(), "unreadable doctor-undo.json; set aside");
            let _ = tokio::fs::rename(path, &aside).await;
            Ok(None)
        }
        other => other,
    }
}

/// Deletes `doctor-undo.json`; it not being there is not an error.
async fn forget_undo(path: &std::path::Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}
