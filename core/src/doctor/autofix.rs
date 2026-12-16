//! «Identificar y arreglar»: identifica el contenido por hash, diagnostica,
//! convierte cada diagnóstico con arreglo en una acción concreta (con la
//! versión exacta de Modrinth cuando toca) y, si no es `dry_run`, hace un
//! backup y las aplica. El backup queda anotado para poder deshacer.

use serde::{Deserialize, Serialize};

use super::{DoctorReport, FixAction, PlannedChange, Severity};
use crate::backup::{BackupEntry, BackupRequest, RestoreMode, RestoreReport};
use crate::content::Content;
use crate::fsutil::{read_json, write_json};
use crate::{Error, Result};

const UNDO_FILE: &str = "doctor-undo.json";
const BACKUP_LABEL: &str = "Doctor: identificar y arreglar";

/// Código para localizar un error sin interpretar el mensaje del CLI.
pub type ErrorCode = (&'static str, Option<&'static str>);

#[derive(Debug, Clone, Serialize)]
pub struct PlannedAction {
    pub diagnosis_id: String,
    pub kind: String,
    pub title: String,
    pub fix: FixAction,
    pub description: String,
    /// Cambios concretos de contenido (versión exacta de Modrinth).
    pub changes: Vec<PlannedChange>,
    /// No se puede aplicar: por qué (sin red, sin versión compatible…).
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
    /// La identificación por hash no pudo consultar la red.
    pub offline: bool,
    pub actions: Vec<PlannedAction>,
    /// Backup previo (solo si se aplicó algo).
    pub backup: Option<BackupEntry>,
    pub results: Vec<ActionResult>,
}

/// `instances/<id>/doctor-undo.json`: el backup al que vuelve «Deshacer».
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoInfo {
    pub backup_id: String,
    pub created_at: i64,
    pub applied: Vec<String>,
}

/// Archivo de `mods/` sobre el que actúa un arreglo (para no pisar dos veces el mismo).
fn target_file(fix: &FixAction) -> Option<&str> {
    match fix {
        FixAction::DisableMod { file_name } => Some(file_name),
        FixAction::UpdateMod { file_name, .. } => file_name.as_deref(),
        _ => None,
    }
}

impl Content {
    /// Identifica, diagnostica y propone (y con `dry_run = false`, aplica).
    pub async fn identify_and_fix(&self, instance: &str, dry_run: bool) -> Result<FixPlan> {
        let inst = self.core.find_instance(instance).await?;
        self.core.ensure_instance_stopped(&inst.id).await?;
        let offline = match self.identify_files(&inst.id, true).await {
            Ok(i) => i.offline,
            Err(e) => {
                tracing::warn!(error = %e, "identificación por hash fallida");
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
            let (changes, error) = match fix {
                FixAction::InstallDependency { .. } | FixAction::UpdateMod { .. } => {
                    match self.resolve_content_fix(&inst.id, fix).await {
                        Ok(c) => (c, None),
                        Err(e) => (Vec::new(), Some(e)),
                    }
                }
                _ => (Vec::new(), None),
            };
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
                fix: fix.clone(),
                description,
                changes,
                error_code: error.as_ref().map(|e| (e.kind(), e.cause())),
                error: error.map(|e| e.to_string()),
            });
        }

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
        // Ya hay backup para todos: los arreglos que tocan archivos lo reutilizan.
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
    /// [`Content::identify_and_fix`] con las APIs por defecto.
    pub async fn identify_and_fix(&self, instance: &str, dry_run: bool) -> Result<FixPlan> {
        self.content().identify_and_fix(instance, dry_run).await
    }

    /// Lo que «Deshacer» devolvería, si hay algo. Si el backup al que volvería
    /// ya no existe (se borró, o lo quitó la retención), no hay nada que
    /// deshacer: se quita la anotación y da `None`.
    pub async fn doctor_undo_info(&self, instance: &str) -> Result<Option<UndoInfo>> {
        let inst = self.find_instance(instance).await?;
        let path = self.instance_dir(&inst.id)?.join(UNDO_FILE);
        let Some(info) = read_json::<UndoInfo>(&path).await? else {
            return Ok(None);
        };
        if self.has_backup(&inst.id, &info.backup_id).await? {
            return Ok(Some(info));
        }
        forget_undo(&path).await?;
        Ok(None)
    }

    /// Devuelve `mods/`, `config/`, `options.txt` y los ajustes de la instancia
    /// al backup previo al último «Identificar y arreglar». Mundos, capturas y
    /// el resto de `game/` no se tocan, por viejo que sea el backup.
    pub async fn undo_doctor_fix(&self, instance: &str) -> Result<RestoreReport> {
        let inst = self.find_instance(instance).await?;
        let path = self.instance_dir(&inst.id)?.join(UNDO_FILE);
        let info: UndoInfo = read_json(&path).await?.ok_or_else(|| {
            Error::InvalidInput("no hay ningún arreglo del doctor que deshacer".into())
        })?;
        let report = match self
            .restore_backup(&inst.id, &info.backup_id, RestoreMode::ModsAndSettings)
            .await
        {
            Ok(report) => report,
            Err(e) => {
                // Sin su backup el botón fallaría siempre: se quita. Otros
                // errores (instancia en marcha, disco…) se pueden reintentar.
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

/// Borra `doctor-undo.json`; que ya no esté no es un error.
async fn forget_undo(path: &std::path::Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}
