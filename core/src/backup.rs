//! Copias de seguridad de instancias.
//!
//! Disco: `backups/<instancia>/backup-<epoch>.zip` + `backups.json`.
//! Contenido de un backup nuevo: `instance.json`, `content.json` (si existe) y
//! `game/**`, sin `game/logs/`, `game/crash-reports/` ni `*.tmp`. De los enlaces
//! simbólicos se siguen los que van a carpetas fuera del juego (p. ej. `saves`
//! enlazado a otro disco), que entran como carpetas normales, y los de archivos
//! dentro del juego; los de archivos fuera se omiten. Los zip heredados de Roxy
//! llevan el directorio entero de la instancia en la raíz (sin `game/`).

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::events::{Event, EventBus, ProgressUnit};
use crate::fsutil::{mtime_secs, now_secs, read_json, write_json};
use crate::install::next_task_id;
use crate::instance::{BackupSettings, GameVersion, JavaSettings};
use crate::launcher::Core;
use crate::paths::{is_plain_relative, single_segment};
use crate::{Error, Result};

pub const BACKUP_SCHEMA: u32 = 1;
/// Copias automáticas que se conservan si la instancia no fija `max_count`.
pub const DEFAULT_MAX_AUTOMATIC: u32 = 5;
/// Horas entre copias automáticas si la instancia no fija `interval_hours`.
pub const DEFAULT_INTERVAL_HOURS: u32 = 24;

/// Serializa las lecturas-modificaciones de todos los `backups.json`.
static INDEX_LOCK: Mutex<()> = Mutex::const_new(());

/// Directorios y archivos que no entran en un backup (relativos a `game/`).
const EXCLUDED_TOP_LEVEL: [&str; 2] = ["logs", "crash-reports"];

// ---------------------------------------------------------------------------
// Tipos públicos
// ---------------------------------------------------------------------------

/// Entrada de `backups/<id>/backups.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupEntry {
    /// `backup-<epoch de inicio>`; el zip es `<id>.zip`.
    pub id: String,
    /// Segundos Unix en que terminó la copia.
    pub created_at: i64,
    pub size_bytes: u64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub automatic: bool,
}

/// `backups/<id>/backups.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupIndex {
    pub schema: u32,
    pub entries: Vec<BackupEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct BackupRequest {
    pub label: Option<String>,
    pub pinned: bool,
    pub automatic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    /// Sustituye todo `game/`.
    Full,
    /// Sustituye solo `saves/`.
    WorldsOnly,
    /// Sustituye de `game/` lo que el doctor puede cambiar (`mods/`, `config/`
    /// y los archivos de [`SETTINGS_FILES`]: `options.txt`, `servers.dat`,
    /// `optionsof.txt` y `optionsshaders.txt`), y aplica `instance.json` y
    /// `content.json`. El resto de `game/` (mundos, capturas…) no se toca.
    /// Es lo que usa «Deshacer» del doctor.
    ModsAndSettings,
}

/// Archivos de la raíz de `game/` que el doctor puede borrar o reescribir:
/// los mismos que `DeleteInstanceFile` acepta y que `SetShaderPack` toca.
const SETTINGS_FILES: [&str; 4] = crate::doctor::REGENERABLE_FILES;

/// Lo de `game/` que devuelve [`RestoreMode::ModsAndSettings`]: las carpetas
/// `mods/` y `config/` y los [`SETTINGS_FILES`].
fn settings_entries() -> impl Iterator<Item = &'static str> {
    ["mods", "config"].into_iter().chain(SETTINGS_FILES)
}

/// ¿Es el mismo nombre de archivo? En Windows y macOS el disco no distingue
/// mayúsculas (`Mods` es `mods`), y `swap_in_settings` busca en disco con esa
/// misma regla; si aquí se comparara exacto, apartaría una carpeta `Mods` sin
/// que la copia pudiera devolverla.
#[cfg(any(windows, target_os = "macos"))]
fn same_entry_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn same_entry_name(a: &str, b: &str) -> bool {
    a == b
}

/// ¿La ruta (relativa a `game/`) es una de [`settings_entries`] o está dentro?
fn is_settings_entry(rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or("");
    settings_entries().any(|n| same_entry_name(n, top))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupLayout {
    /// `instance.json` + `content.json` + `game/**`.
    Current,
    /// Directorio de instancia de Roxy en la raíz del zip.
    LegacyRoxy,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreReport {
    pub backup_id: String,
    pub mode: RestoreMode,
    pub layout: BackupLayout,
    /// Archivos extraídos.
    pub files: u64,
    /// Se aplicó el `content.json` del backup.
    pub content_restored: bool,
    /// El backup traía `instance.json`: se aplican sus ajustes de Java y, si lo
    /// trae, la versión de Minecraft y el loader; el resto de ajustes actuales se conserva.
    pub instance_settings_kept: bool,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------------------
// API sobre `Core`
// ---------------------------------------------------------------------------

impl Core {
    /// Falla con `InstanceRunning` (código de salida 7) si hay una partida
    /// de esa instancia en marcha.
    pub(crate) async fn ensure_instance_stopped(&self, instance_id: &str) -> Result<()> {
        if self.is_instance_running(instance_id).await {
            Err(Error::InstanceRunning(instance_id.to_owned()))
        } else {
            Ok(())
        }
    }

    fn backups_dir_of(&self, instance_id: &str) -> Result<PathBuf> {
        Ok(self
            .paths()
            .backups_dir()
            .join(single_segment(instance_id)?))
    }

    /// Crea un backup. Falla si la instancia tiene el juego en marcha.
    pub async fn create_backup(
        &self,
        instance_id: &str,
        request: BackupRequest,
    ) -> Result<BackupEntry> {
        self.create_backup_protegiendo(instance_id, request, None)
            .await
    }

    /// La copia del estado actual que va antes de restaurar `backup_id`: la
    /// misma que hace [`Core::restore_backup`], para quien restaura con
    /// [`Core::restore_backup_without_safety_copy`] (UI, MCP). Es automática y
    /// sin fijar (entra en la retención), pero la poda nunca toca `backup_id`,
    /// que es justo el que se va a restaurar.
    pub async fn create_backup_before_restore(
        &self,
        instance_id: &str,
        backup_id: &str,
        label: String,
    ) -> Result<BackupEntry> {
        self.create_backup_protegiendo(
            instance_id,
            BackupRequest {
                label: Some(label),
                pinned: false,
                automatic: true,
            },
            Some(backup_id),
        )
        .await
    }

    /// Como [`Core::create_backup`]; la retención no poda `protegido`.
    async fn create_backup_protegiendo(
        &self,
        instance_id: &str,
        request: BackupRequest,
        protegido: Option<&str>,
    ) -> Result<BackupEntry> {
        let instance = self.get_instance(instance_id).await?;
        self.ensure_instance_stopped(&instance.id).await?;
        let label = clean_label(request.label);

        let dir = self.backups_dir_of(&instance.id)?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?;
        let epoch = unique_epoch(&dir);
        let id = format!("backup-{epoch}");
        let final_path = dir.join(format!("{id}.zip"));
        let part_path = dir.join(format!("{id}.zip.part"));

        let job = ZipJob {
            instance_dir: self.instance_dir(&instance.id)?,
            game_dir: self.instance_game_dir(&instance.id)?,
            part: part_path,
            dest: final_path.clone(),
            task_id: next_task_id(),
            events: self.inner.events.clone(),
        };
        let task_id = job.task_id;
        if let Err(e) = blocking(move || job.run(), &final_path).await {
            self.inner.events.emit(Event::TaskFinished {
                task_id,
                ok: false,
                message: Some(e.to_string()),
            });
            return Err(e);
        }
        let size_bytes = tokio::fs::metadata(&final_path)
            .await
            .map_err(|e| Error::io(&final_path, e))?
            .len();

        let entry = BackupEntry {
            id,
            created_at: now_secs(),
            size_bytes,
            pinned: request.pinned,
            label,
            automatic: request.automatic,
        };
        {
            let _guard = INDEX_LOCK.lock().await;
            let mut entries = self.load_entries(&instance.id).await?;
            // El zip ya está en disco, así que el listado lo trae como huérfano.
            entries.retain(|e| e.id != entry.id);
            entries.push(entry.clone());
            if request.automatic {
                let max = instance
                    .backups
                    .max_count
                    .unwrap_or(DEFAULT_MAX_AUTOMATIC)
                    .max(1);
                // `now` se toma aquí, dentro del bloqueo: `entry.created_at` se fijó antes
                // de esperarlo y otra copia pudo entrar mientras tanto.
                let now = now_secs().max(entry.created_at);
                let keep: Vec<&str> = std::iter::once(entry.id.as_str())
                    .chain(protegido)
                    .collect();
                apply_retention(&dir, &mut entries, max as usize, &keep, now).await;
            }
            self.save_entries(&instance.id, entries).await?;
        }
        self.inner.events.emit(Event::TaskFinished {
            task_id,
            ok: true,
            message: None,
        });
        Ok(entry)
    }

    /// Backups de la instancia, del más reciente al más antiguo. Incluye como
    /// manuales y sin fijar los zip que están en disco pero no en `backups.json`.
    pub async fn list_backups(&self, instance_id: &str) -> Result<Vec<BackupEntry>> {
        self.load_entries(instance_id).await
    }

    pub async fn delete_backup(&self, instance_id: &str, backup_id: &str) -> Result<()> {
        let dir = self.backups_dir_of(instance_id)?;
        let zip = backup_zip(&dir, backup_id)?;
        let _guard = INDEX_LOCK.lock().await;
        let mut entries = self.load_entries(instance_id).await?;
        let before = entries.len();
        entries.retain(|e| e.id != backup_id);
        if entries.len() == before {
            return Err(no_backup(backup_id));
        }
        match tokio::fs::remove_file(&zip).await {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&zip, e)),
        }
        self.save_entries(instance_id, entries).await
    }

    pub async fn set_backup_pinned(
        &self,
        instance_id: &str,
        backup_id: &str,
        pinned: bool,
    ) -> Result<BackupEntry> {
        self.modify_entry(instance_id, backup_id, |e| e.pinned = pinned)
            .await
    }

    /// Cambia la etiqueta; `None` o vacía la quita.
    pub async fn set_backup_label(
        &self,
        instance_id: &str,
        backup_id: &str,
        label: Option<String>,
    ) -> Result<BackupEntry> {
        let label = clean_label(label);
        self.modify_entry(instance_id, backup_id, move |e| e.label = label)
            .await
    }

    /// Guarda los ajustes de backups automáticos de la instancia.
    pub async fn update_backup_settings(
        &self,
        instance_id: &str,
        settings: BackupSettings,
    ) -> Result<BackupSettings> {
        if settings.interval_hours == Some(0) {
            return Err(Error::InvalidInput(
                "the interval must be at least 1 hour".into(),
            ));
        }
        if settings.max_count == Some(0) {
            return Err(Error::InvalidInput(
                "at least 1 automatic backup must be kept".into(),
            ));
        }
        let instance = self
            .update_instance(instance_id, |i| i.backups = settings)
            .await?;
        Ok(instance.backups)
    }

    /// Restaura un backup (formato nuevo o heredado de Roxy). Falla si el juego
    /// de la instancia está en marcha.
    ///
    /// Antes guarda el estado actual en otro backup («antes de restaurar <id>»,
    /// automático y sin fijar: entra en la retención, pero no poda el que se
    /// restaura), para que restaurar siempre se pueda deshacer; su id va en las
    /// notas del informe. Cuesta una copia más de `game/`: quien ya
    /// guardó la suya, o el usuario que renuncia a ella, usa
    /// [`Core::restore_backup_without_safety_copy`].
    pub async fn restore_backup(
        &self,
        instance_id: &str,
        backup_id: &str,
        mode: RestoreMode,
    ) -> Result<RestoreReport> {
        let instance = self.get_instance(instance_id).await?;
        self.ensure_instance_stopped(&instance.id).await?;
        let zip = self.existing_backup_zip(&instance.id, backup_id).await?;
        // Antes de la copia de seguridad: si la versión guardada ya no vale, no se empieza.
        self.backup_game(&zip, mode, &instance.game).await?;
        let safety = self
            .create_backup_before_restore(
                &instance.id,
                backup_id,
                format!("antes de restaurar {backup_id}"),
            )
            .await?;
        let mut report = self
            .restore_backup_without_safety_copy(&instance.id, backup_id, mode)
            .await?;
        report.notes.push(format!(
            "the previous state was saved in backup {}",
            safety.id
        ));
        Ok(report)
    }

    /// Como [`Core::restore_backup`], pero sin guardar antes el estado actual:
    /// lo que haya ahora en `game/` (o en `saves/`) se pierde. Solo para quien
    /// ya lo guardó por su cuenta o porque el usuario lo pidió.
    pub async fn restore_backup_without_safety_copy(
        &self,
        instance_id: &str,
        backup_id: &str,
        mode: RestoreMode,
    ) -> Result<RestoreReport> {
        let instance = self.get_instance(instance_id).await?;
        self.ensure_instance_stopped(&instance.id).await?;
        let zip = self.existing_backup_zip(&instance.id, backup_id).await?;
        let game = self.backup_game(&zip, mode, &instance.game).await?;
        let job = RestoreJob {
            backup_id: backup_id.to_owned(),
            archive: zip.clone(),
            instance_dir: self.instance_dir(&instance.id)?,
            game_dir: self.instance_game_dir(&instance.id)?,
            mode,
            task_id: next_task_id(),
            events: self.inner.events.clone(),
        };
        let task_id = job.task_id;
        let report = match blocking(move || job.run(), &zip).await {
            Ok((mut report, Some(java))) => {
                // La versión y el loader vuelven con los archivos: los mods de la copia no
                // valen sobre otro Minecraft. `backup_game` ya los comprobó antes de extraer.
                if let Some(g) = &game {
                    report.notes.push(format!(
                        "restoring the Minecraft version and loader from the backup: {} {:?}",
                        g.mc, g.loader
                    ));
                }
                self.update_instance(&instance.id, |i| {
                    i.java = java;
                    if let Some(g) = game {
                        i.game = g;
                    }
                })
                .await
                .map(|_| report)
            }
            Ok((report, None)) => Ok(report),
            Err(e) => Err(e),
        };
        self.inner.events.emit(Event::TaskFinished {
            task_id,
            ok: report.is_ok(),
            message: report.as_ref().err().map(|e| e.to_string()),
        });
        report
    }

    /// La versión de Minecraft y el loader que guarda el `instance.json` de un backup
    /// completo, ya comprobados contra el loader (I14). `None` si no restaura ajustes
    /// (solo mundos, formato de Roxy), la copia no trae ese dato o es la misma que ya
    /// tiene la instancia `actual` (no cambia nada, así que no se valida, como en
    /// `update_instance`). Si la combinación guardada cambia y ya no vale, falla antes
    /// de tocar nada.
    async fn backup_game(
        &self,
        zip: &Path,
        mode: RestoreMode,
        actual: &GameVersion,
    ) -> Result<Option<GameVersion>> {
        if mode != RestoreMode::Full {
            return Ok(None);
        }
        let path = zip.to_owned();
        let Some(game) = blocking(move || read_backup_game(&path), zip).await? else {
            return Ok(None);
        };
        if game == *actual {
            return Ok(None);
        }
        match self.validate_game(&game).await {
            Ok(()) => Ok(Some(game)),
            Err(Error::InvalidInput(e)) => Err(Error::InvalidInput(format!(
                "the version saved in the backup ({} {:?}) is no longer valid: {e}; nothing was restored",
                game.mc, game.loader
            ))),
            Err(e) => Err(e),
        }
    }

    /// El zip de un backup, o `no_backup` si no está en disco.
    async fn existing_backup_zip(&self, instance_id: &str, backup_id: &str) -> Result<PathBuf> {
        let zip = backup_zip(&self.backups_dir_of(instance_id)?, backup_id)?;
        if tokio::fs::try_exists(&zip).await.unwrap_or(false) {
            Ok(zip)
        } else {
            Err(no_backup(backup_id))
        }
    }

    /// Una pasada del planificador: crea un backup automático en cada instancia
    /// con `backups.auto` cuyo último automático sea más viejo que su intervalo.
    /// Las instancias con el juego en marcha se saltan.
    pub async fn run_backup_scheduler_once(&self) -> Vec<(String, Result<BackupEntry>)> {
        let mut out = Vec::new();
        let instances = match self.list_instances().await {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!(error = %e, "backup scheduler: could not list");
                return out;
            }
        };
        for instance in instances.into_iter().filter(|i| i.backups.auto) {
            if self.ensure_instance_stopped(&instance.id).await.is_err() {
                continue;
            }
            let interval = instance
                .backups
                .interval_hours
                .unwrap_or(DEFAULT_INTERVAL_HOURS)
                .max(1) as i64
                * 3600;
            let list = match self.list_backups(&instance.id).await {
                Ok(list) => list,
                Err(e) => {
                    out.push((instance.id.clone(), Err(e)));
                    continue;
                }
            };
            // `now` se toma después de listar: así el filtro `created_at <= now` no
            // descarta como «futura» una copia que ya estaba en la lista.
            let now = now_secs();
            let newest = list
                .iter()
                // Una fecha futura (reloj adelantado, índice importado) no cuenta:
                // bloquearía las copias hasta que el reloj la alcance.
                .filter(|b| b.automatic && !es_futura(b.created_at, now))
                .map(|b| b.created_at)
                .max();
            if newest.is_some_and(|t| now - t < interval) {
                continue;
            }
            let result = self
                .create_backup(
                    &instance.id,
                    BackupRequest {
                        label: None,
                        pinned: false,
                        automatic: true,
                    },
                )
                .await;
            out.push((instance.id.clone(), result));
        }
        out
    }

    /// Lanza el planificador en segundo plano: una pasada ya y otra cada `every`.
    /// Para detenerlo, `abort()` sobre el manejador.
    pub fn spawn_backup_scheduler(&self, every: Duration) -> tokio::task::JoinHandle<()> {
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                for (id, result) in core.run_backup_scheduler_once().await {
                    match result {
                        Ok(entry) => {
                            tracing::info!(instance = %id, backup = %entry.id, "automatic backup")
                        }
                        Err(e) => {
                            tracing::warn!(instance = %id, error = %e, "automatic backup failed")
                        }
                    }
                }
                tokio::time::sleep(every).await;
            }
        })
    }

    // -- índice -----------------------------------------------------------

    /// `backups.json` combinado con lo que hay en disco, del más nuevo al más viejo.
    async fn load_entries(&self, instance_id: &str) -> Result<Vec<BackupEntry>> {
        let dir = self.backups_dir_of(instance_id)?;
        let index_path = dir.join("backups.json");
        let known = match read_json::<BackupIndex>(&index_path).await {
            Ok(index) => index.map(|i| i.entries).unwrap_or_default(),
            Err(Error::Json { .. }) => {
                // Índice corrupto: se aparta y se reconstruye desde los zip.
                let aside = dir.join(format!("backups.json.corrupto-{}", now_secs()));
                tracing::warn!(path = %index_path.display(), "unreadable backups.json; set aside");
                let _ = tokio::fs::rename(&index_path, &aside).await;
                Vec::new()
            }
            Err(e) => return Err(e),
        };
        let mut on_disk = Vec::new();
        match tokio::fs::read_dir(&dir).await {
            Ok(mut rd) => {
                while let Some(item) = rd.next_entry().await.map_err(|e| Error::io(&dir, e))? {
                    let path = item.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("zip") {
                        continue;
                    }
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    let Ok(meta) = item.metadata().await else {
                        continue;
                    };
                    if meta.is_file() {
                        on_disk.push((stem.to_owned(), meta));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&dir, e)),
        }
        let mut entries: Vec<BackupEntry> = Vec::new();
        for (stem, meta) in on_disk {
            if let Some(known) = known.iter().find(|e| e.id == stem) {
                entries.push(known.clone());
                continue;
            }
            let created_at = stem
                .strip_prefix("backup-")
                .and_then(|n| n.parse().ok())
                .or_else(|| mtime_secs(&meta))
                .unwrap_or(0);
            entries.push(BackupEntry {
                id: stem,
                created_at,
                size_bytes: meta.len(),
                pinned: false,
                label: None,
                automatic: false,
            });
        }
        entries.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(entries)
    }

    async fn save_entries(&self, instance_id: &str, entries: Vec<BackupEntry>) -> Result<()> {
        let path = self.backups_dir_of(instance_id)?.join("backups.json");
        write_json(
            &path,
            &BackupIndex {
                schema: BACKUP_SCHEMA,
                entries,
            },
        )
        .await
    }

    async fn modify_entry(
        &self,
        instance_id: &str,
        backup_id: &str,
        f: impl FnOnce(&mut BackupEntry),
    ) -> Result<BackupEntry> {
        single_segment(backup_id)?;
        let _guard = INDEX_LOCK.lock().await;
        let mut entries = self.load_entries(instance_id).await?;
        let entry = entries
            .iter_mut()
            .find(|e| e.id == backup_id)
            .ok_or_else(|| no_backup(backup_id))?;
        f(entry);
        let updated = entry.clone();
        self.save_entries(instance_id, entries).await?;
        Ok(updated)
    }
}

fn no_backup(id: &str) -> Error {
    Error::InvalidInput(format!("backup {id} does not exist"))
}

fn backup_zip(dir: &Path, backup_id: &str) -> Result<PathBuf> {
    Ok(dir.join(format!("{}.zip", single_segment(backup_id)?)))
}

fn clean_label(label: Option<String>) -> Option<String> {
    label.map(|l| l.trim().to_owned()).filter(|l| !l.is_empty())
}

/// Epoch de inicio libre en `dir`: nunca repite uno ya dado en este proceso (aunque
/// se haya borrado el backup) ni el de un zip existente.
fn unique_epoch(dir: &Path) -> i64 {
    static LAST: AtomicI64 = AtomicI64::new(0);
    let mut n = now_secs().max(LAST.load(Ordering::Relaxed) + 1);
    while dir.join(format!("backup-{n}.zip")).exists()
        || dir.join(format!("backup-{n}.zip.part")).exists()
    {
        n += 1;
    }
    LAST.fetch_max(n, Ordering::Relaxed);
    n
}

/// Margen, en segundos, antes de tratar una fecha como «futura». Cubre una carrera
/// entre dos procesos (CLI y UI), dos copias que cruzan un segundo o un salto del
/// reloj (NTP) de unos segundos: esas copias son reales y recientes.
const TOLERANCIA_FUTURO_SECS: i64 = 300;

/// Una fecha posterior a `now` más la tolerancia (reloj adelantado, `createdAt` de
/// Roxy) no es fiable.
fn es_futura(created_at: i64, now: i64) -> bool {
    created_at > now.saturating_add(TOLERANCIA_FUTURO_SECS)
}

/// Deja como mucho `max` automáticos sin fijar (los más nuevos). Manuales y
/// fijados no se tocan jamás, ni tampoco los de `keep` (la copia recién hecha y,
/// si la hay, el backup que se va a restaurar). Una
/// fecha futura (ver `es_futura`) cuenta como la más vieja: así no hace pasar por
/// vieja a la recién hecha ni ocupa para siempre uno de los `max` sitios.
async fn apply_retention(
    dir: &Path,
    entries: &mut Vec<BackupEntry>,
    max: usize,
    keep: &[&str],
    now: i64,
) {
    let mut candidates: Vec<&BackupEntry> = entries
        .iter()
        .filter(|e| e.automatic && !e.pinned && !keep.contains(&e.id.as_str()))
        .collect();
    // Los de `keep` que cuentan como automáticos sin fijar ocupan sitios de los `max`.
    let keep_cuenta = entries
        .iter()
        .filter(|e| keep.contains(&e.id.as_str()) && e.automatic && !e.pinned)
        .count();
    let max = max.saturating_sub(keep_cuenta);
    if candidates.len() <= max {
        return;
    }
    let edad = |e: &BackupEntry| {
        if es_futura(e.created_at, now) {
            i64::MIN
        } else {
            e.created_at
        }
    };
    candidates.sort_by(|a, b| (edad(a), &a.id).cmp(&(edad(b), &b.id)));
    let doomed: Vec<String> = candidates[..candidates.len() - max]
        .iter()
        .map(|e| e.id.clone())
        .collect();
    for id in &doomed {
        let path = dir.join(format!("{id}.zip"));
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "could not delete an old backup");
            }
        }
    }
    entries.retain(|e| !doomed.contains(&e.id));
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
    path: &Path,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::io(path, io::Error::other(format!("task interrupted: {e}"))))?
}

fn zip_error(path: &Path, e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(e) => Error::io(path, e),
        other => Error::InvalidInput(format!("{}: {other}", path.display())),
    }
}

/// Emite `Progress` cada 32 archivos y al terminar.
struct Ticker {
    events: EventBus,
    task_id: u64,
    stage: &'static str,
    total: u64,
    done: u64,
}

impl Ticker {
    fn tick(&mut self) {
        self.done += 1;
        if self.done.is_multiple_of(32) || self.done >= self.total {
            self.events.emit(Event::Progress {
                task_id: self.task_id,
                owner: None,
                stage: self.stage.into(),
                done: self.done,
                total: self.total.max(self.done),
                unit: ProgressUnit::Files,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Crear el zip
// ---------------------------------------------------------------------------

struct ZipJob {
    instance_dir: PathBuf,
    game_dir: PathBuf,
    part: PathBuf,
    dest: PathBuf,
    task_id: u64,
    events: EventBus,
}

enum ItemKind {
    Dir,
    File { size: u64, mode: u32 },
}

struct Item {
    abs: PathBuf,
    /// Nombre dentro del zip (con `/`).
    name: String,
    kind: ItemKind,
}

impl ZipJob {
    fn run(self) -> Result<()> {
        let result = self.build();
        if result.is_err() {
            let _ = fs::remove_file(&self.part);
        }
        result
    }

    fn build(&self) -> Result<()> {
        let mut items = Vec::new();
        // Metadatos de la instancia.
        for file in ["instance.json", "content.json"] {
            let abs = self.instance_dir.join(file);
            match fs::metadata(&abs) {
                Ok(meta) if meta.is_file() => items.push(Item {
                    abs,
                    name: file.to_owned(),
                    kind: ItemKind::File {
                        size: meta.len(),
                        mode: mode_of(&meta),
                    },
                }),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound && file == "content.json" => {}
                Err(e) => return Err(Error::io(&abs, e)),
            }
        }
        items.push(Item {
            abs: self.game_dir.clone(),
            name: "game/".into(),
            kind: ItemKind::Dir,
        });
        collect_game_items(&self.game_dir, &mut items)?;

        let file = fs::File::create(&self.part).map_err(|e| Error::io(&self.part, e))?;
        let mut zip = zip::ZipWriter::new(io::BufWriter::new(file));
        let mut ticker = Ticker {
            events: self.events.clone(),
            task_id: self.task_id,
            stage: "backup",
            total: items.len() as u64,
            done: 0,
        };
        let base = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for item in &items {
            match item.kind {
                ItemKind::Dir => {
                    zip.add_directory(item.name.as_str(), base)
                        .map_err(|e| zip_error(&self.part, e))?;
                }
                ItemKind::File { size, mode } => {
                    let mut src = match fs::File::open(&item.abs) {
                        Ok(f) => f,
                        // Desapareció entre el listado y la copia.
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(Error::io(&item.abs, e)),
                    };
                    let opts = base
                        .unix_permissions(mode)
                        .large_file(size >= u64::from(u32::MAX));
                    zip.start_file(item.name.as_str(), opts)
                        .map_err(|e| zip_error(&self.part, e))?;
                    io::copy(&mut src, &mut zip).map_err(|e| Error::io(&item.abs, e))?;
                }
            }
            ticker.tick();
        }
        let mut writer = zip.finish().map_err(|e| zip_error(&self.part, e))?;
        writer.flush().map_err(|e| Error::io(&self.part, e))?;
        let file = writer
            .into_inner()
            .map_err(|e| Error::io(&self.part, e.into_error()))?;
        file.sync_all().map_err(|e| Error::io(&self.part, e))?;
        drop(file);
        fs::rename(&self.part, &self.dest).map_err(|e| Error::io(&self.dest, e))
    }
}

#[cfg(unix)]
fn mode_of(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o777
}

#[cfg(not(unix))]
fn mode_of(_meta: &fs::Metadata) -> u32 {
    0o644
}

/// Lista ordenada de lo que entra en el backup bajo `game/`. Devuelve lo que
/// deja fuera y está de verdad bajo `game/` (no tras un enlace), con su ruta.
fn collect_game_items(game_dir: &Path, items: &mut Vec<Item>) -> Result<Vec<PathBuf>> {
    let root = match fs::canonicalize(game_dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(game_dir, e)),
    };
    let mut walk = Walk {
        root: &root,
        visited: HashSet::from([root.clone()]),
        items,
        omitted: Vec::new(),
    };
    walk.dir(game_dir, "", false)?;
    Ok(walk.omitted)
}

/// Si el backup deja fuera esta entrada de `game/` (con lo que tenga dentro).
/// Es el único criterio: lo usan el backup y la restauración completa, que
/// devuelve a su sitio lo omitido en vez de borrarlo. `visited` (carpetas
/// canónicas ya recorridas) gana las carpetas de fuera enlazadas que entran,
/// para no entrar en bucles por enlaces que apuntan a un antecesor.
fn omitted_by_backup(
    name: &OsStr,
    top_level: bool,
    path: &Path,
    meta: &fs::Metadata,
    root: &Path,
    visited: &mut HashSet<PathBuf>,
) -> bool {
    let Some(name) = name.to_str() else {
        tracing::warn!(path = %path.display(), "non-UTF-8 name: left out of the backup");
        return true;
    };
    if (top_level && EXCLUDED_TOP_LEVEL.contains(&name)) || name.ends_with(".tmp") {
        return true;
    }
    if !meta.file_type().is_symlink() {
        // Tuberías, sockets y dispositivos no entran.
        return !meta.is_dir() && !meta.is_file();
    }
    // Enlace roto.
    let (Ok(target), Ok(tmeta)) = (fs::canonicalize(path), fs::metadata(path)) else {
        return true;
    };
    if tmeta.is_dir() {
        // Dentro del juego su contenido ya entra por su ruta real.
        if target.starts_with(root) {
            return true;
        }
        if root.starts_with(&target) || !visited.insert(target) {
            tracing::warn!(path = %path.display(), "repeated or looping link: left out of the backup");
            return true;
        }
        false
    } else if tmeta.is_file() {
        if !target.starts_with(root) {
            tracing::warn!(path = %path.display(), "link to a file outside game/: left out of the backup");
            return true;
        }
        false
    } else {
        true
    }
}

struct Walk<'a> {
    root: &'a Path,
    visited: HashSet<PathBuf>,
    items: &'a mut Vec<Item>,
    omitted: Vec<PathBuf>,
}

impl Walk<'_> {
    /// `via_link`: se llegó a `dir` por un enlace a una carpeta de fuera; lo
    /// omitido ahí dentro no es de `game/` y no se apunta.
    fn dir(&mut self, dir: &Path, prefix: &str, via_link: bool) -> Result<()> {
        let mut children = fs::read_dir(dir)
            .map_err(|e| Error::io(dir, e))?
            .collect::<io::Result<Vec<_>>>()
            .map_err(|e| Error::io(dir, e))?;
        children.sort_by_key(|c| c.file_name());
        for child in children {
            let path = child.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(Error::io(&path, e)),
            };
            let file_name = child.file_name();
            if omitted_by_backup(
                &file_name,
                prefix.is_empty(),
                &path,
                &meta,
                self.root,
                &mut self.visited,
            ) {
                if !via_link {
                    self.omitted.push(path);
                }
                continue;
            }
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            let zip_name = format!("game/{rel}");
            let is_link = meta.file_type().is_symlink();
            let meta = if is_link {
                // Lo que hay al otro lado; si desapareció, nada.
                match fs::metadata(&path) {
                    Ok(m) => m,
                    Err(_) => continue,
                }
            } else {
                meta
            };
            if meta.is_dir() {
                self.items.push(Item {
                    abs: path.clone(),
                    name: format!("{zip_name}/"),
                    kind: ItemKind::Dir,
                });
                self.dir(&path, &rel, via_link || is_link)?;
            } else if meta.is_file() {
                self.items.push(Item {
                    abs: path,
                    name: zip_name,
                    kind: ItemKind::File {
                        size: meta.len(),
                        mode: mode_of(&meta),
                    },
                });
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Restaurar
// ---------------------------------------------------------------------------

struct RestoreJob {
    backup_id: String,
    archive: PathBuf,
    instance_dir: PathBuf,
    game_dir: PathBuf,
    mode: RestoreMode,
    task_id: u64,
    events: EventBus,
}

struct Extracted {
    files: u64,
    /// Había alguna entrada bajo el prefijo (aunque fuera solo el directorio).
    matched: bool,
}

impl RestoreJob {
    /// Devuelve también los ajustes de Java del `instance.json` del backup, si los trae.
    fn run(self) -> Result<(RestoreReport, Option<JavaSettings>)> {
        let open = || -> Result<zip::ZipArchive<fs::File>> {
            let file = fs::File::open(&self.archive).map_err(|e| Error::io(&self.archive, e))?;
            zip::ZipArchive::new(file).map_err(|e| zip_error(&self.archive, e))
        };
        // Primera pasada: nombres seguros y formato.
        let mut zip = open()?;
        let mut layout = BackupLayout::LegacyRoxy;
        let mut has_instance_json = false;
        let mut has_content = false;
        let mut total = 0u64;
        for i in 0..zip.len() {
            let entry = zip
                .by_index_raw(i)
                .map_err(|e| zip_error(&self.archive, e))?;
            let Some(rel) = entry.enclosed_name().filter(|r| is_plain_relative(r)) else {
                return Err(Error::InvalidInput(format!(
                    "the backup contains an unsafe path ({:?}); not restored",
                    String::from_utf8_lossy(entry.name_raw())
                )));
            };
            let rel = path_to_slash(&rel);
            if rel == "game" || rel.starts_with("game/") {
                layout = BackupLayout::Current;
            }
            has_instance_json |= rel == "instance.json";
            has_content |= rel == "content.json";
            total += 1;
        }
        drop(zip);

        let epoch = now_secs();
        let mut notes = Vec::new();
        let mut ticker = Ticker {
            events: self.events.clone(),
            task_id: self.task_id,
            stage: "restore",
            total,
            done: 0,
        };
        let strip = match (layout, self.mode) {
            (BackupLayout::Current, RestoreMode::Full) => "game/",
            (BackupLayout::Current, RestoreMode::WorldsOnly) => "game/saves/",
            (BackupLayout::Current, RestoreMode::ModsAndSettings) => "game/",
            (BackupLayout::LegacyRoxy, RestoreMode::Full | RestoreMode::ModsAndSettings) => "",
            (BackupLayout::LegacyRoxy, RestoreMode::WorldsOnly) => "saves/",
        };
        let legacy_filter = layout == BackupLayout::LegacyRoxy && self.mode == RestoreMode::Full;

        // Dónde se extrae y qué se sustituye.
        let (target, parent) = match self.mode {
            RestoreMode::Full | RestoreMode::ModsAndSettings => {
                (self.game_dir.clone(), self.instance_dir.clone())
            }
            RestoreMode::WorldsOnly => (self.game_dir.join("saves"), self.game_dir.clone()),
        };
        fs::create_dir_all(&parent).map_err(|e| Error::io(&parent, e))?;
        let target_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::InvalidPath(target.display().to_string()))?
            .to_owned();
        let staging = parent.join(format!("{target_name}.new-{epoch}"));
        remove_any(&staging)?;
        fs::create_dir_all(&staging).map_err(|e| Error::io(&staging, e))?;

        // Lo extraído, más `content.json` e `instance.json` del backup.
        type Extras = (Extracted, Option<Vec<u8>>, Option<Vec<u8>>);
        let extracted = (|| -> Result<Extras> {
            let mut zip = open()?;
            let extracted = extract_filtered(
                &mut zip,
                &self.archive,
                &staging,
                strip,
                |rel| match self.mode {
                    RestoreMode::ModsAndSettings => is_settings_entry(rel),
                    _ => !legacy_filter || !legacy_excluded(rel),
                },
                &mut ticker,
            )?;
            // `content.json` e `instance.json` solo en formato nuevo y restauración completa.
            let full = layout == BackupLayout::Current
                && matches!(self.mode, RestoreMode::Full | RestoreMode::ModsAndSettings);
            let mut read = |name: &str| -> Result<Vec<u8>> {
                let mut entry = zip.by_name(name).map_err(|e| zip_error(&self.archive, e))?;
                let mut buf = Vec::new();
                entry
                    .read_to_end(&mut buf)
                    .map_err(|e| Error::io(&self.archive, e))?;
                Ok(buf)
            };
            let content = if full && has_content {
                Some(read("content.json")?)
            } else {
                None
            };
            let instance = if full && has_instance_json {
                Some(read("instance.json")?)
            } else {
                None
            };
            Ok((extracted, content, instance))
        })();
        let (extracted, content, instance_json) = match extracted {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(e);
            }
        };
        if self.mode == RestoreMode::WorldsOnly && !extracted.matched {
            let _ = fs::remove_dir_all(&staging);
            return Err(Error::InvalidInput(
                "the backup contains no worlds (saves/)".into(),
            ));
        }

        // Lo que el backup nunca guarda (logs, `*.tmp`, enlaces omitidos…) se
        // mira antes del intercambio, con el mismo criterio que el backup. Si
        // no se puede ver, no se restaura: tampoco se podría hacer un backup.
        let omitted = match self.mode {
            RestoreMode::Full | RestoreMode::ModsAndSettings => {
                collect_game_items(&self.game_dir, &mut Vec::new()).inspect_err(|_| {
                    let _ = fs::remove_dir_all(&staging);
                })?
            }
            RestoreMode::WorldsOnly => Vec::new(),
        };
        // En «mods y ajustes» solo importa lo omitido dentro de lo que se sustituye.
        let omitted: Vec<PathBuf> = if self.mode == RestoreMode::ModsAndSettings {
            omitted
                .into_iter()
                .filter(|p| {
                    p.strip_prefix(&self.game_dir)
                        .is_ok_and(|rel| is_settings_entry(&path_to_slash(rel)))
                })
                .collect()
        } else {
            omitted
        };

        // Intercambio: lo actual se aparta, lo restaurado entra y solo después se borra lo viejo.
        let (old, placed) = if self.mode == RestoreMode::ModsAndSettings {
            swap_in_settings(&target, &staging, epoch)
        } else {
            swap_in(&target, &staging, epoch).map(|old| (old, Vec::new()))
        }
        .inspect_err(|_| {
            let _ = fs::remove_dir_all(&staging);
        })?;
        let rollback = || {
            if self.mode == RestoreMode::ModsAndSettings {
                rollback_swap_settings(&target, old.as_deref(), &placed);
            } else {
                rollback_swap(&target, old.as_deref());
            }
        };
        let mut content_restored = false;
        if let Some(bytes) = content {
            let dest = self.instance_dir.join("content.json");
            if let Err(e) = write_atomic_std(&dest, &bytes) {
                rollback();
                return Err(e);
            }
            content_restored = true;
        }
        if let Some(old) = &old {
            // Lo que el backup nunca guarda se conserva. Si algo no vuelve a su
            // sitio, la copia previa se queda para no perderlo.
            let failed = bring_back_omitted(old, &target, &self.game_dir, &omitted);
            if !failed.is_empty() {
                notes.extend(failed);
                notes.push(format!("the previous copy is kept at {}", old.display()));
            } else if let Err(e) = fs::remove_dir_all(old) {
                notes.push(format!(
                    "could not delete the previous copy {}: {e}",
                    old.display()
                ));
            }
        }

        let instance_settings_kept = layout == BackupLayout::Current && has_instance_json;
        // Los arreglos del doctor cambian `java` (memoria, argumentos JVM): el
        // backup tiene que poder deshacerlos.
        let java = match instance_json.map(|b| backup_java(&b)) {
            Some(Ok(java)) => Some(java),
            Some(Err(e)) => {
                notes.push(format!(
                    "could not read the Java settings from the backup: {e}; keeping the current ones"
                ));
                None
            }
            None => None,
        };
        match (layout, self.mode) {
            (BackupLayout::Current, RestoreMode::Full) => {
                if java.is_some() {
                    notes.push(
                        "restoring the Java settings from the backup; the rest of the instance settings are kept"
                            .into(),
                    );
                }
                if !content_restored {
                    notes.push("the backup has no content.json: keeping the current one".into());
                }
            }
            (BackupLayout::Current, RestoreMode::ModsAndSettings) => {
                if java.is_some() {
                    notes.push(
                        "restoring the Java settings from the backup; the rest of the instance settings are kept"
                            .into(),
                    );
                }
                if !content_restored {
                    notes.push("the backup has no content.json: keeping the current one".into());
                }
                notes.push(
                    "only mods/, config/, options.txt, servers.dat, optionsof.txt, optionsshaders.txt and the instance settings were restored; worlds and the other files are unchanged"
                        .into(),
                );
            }
            (BackupLayout::LegacyRoxy, RestoreMode::Full | RestoreMode::ModsAndSettings) => notes.push(
                "legacy Roxy backup: instance.json, .modrinth_sources.json and launch records are not applied"
                    .into(),
            ),
            (_, RestoreMode::WorldsOnly) => {
                notes.push("only saves/ was restored; the rest of the instance is unchanged".into());
            }
        }
        Ok((
            RestoreReport {
                backup_id: self.backup_id,
                mode: self.mode,
                layout,
                files: extracted.files,
                content_restored,
                instance_settings_kept,
                notes,
            },
            java,
        ))
    }
}

/// Devuelve de `old` (el `game/` apartado) a `target` lo que el backup dejó
/// fuera: `omitted` son rutas bajo `game_dir`, vistas antes del intercambio.
/// Devuelve los fallos: lo que no vuelve se queda en `old`.
fn bring_back_omitted(
    old: &Path,
    target: &Path,
    game_dir: &Path,
    omitted: &[PathBuf],
) -> Vec<String> {
    let mut failed = Vec::new();
    for path in omitted {
        if let Ok(rel) = path.strip_prefix(game_dir) {
            bring_back(&old.join(rel), &target.join(rel), &mut failed);
        }
    }
    failed
}

/// Mueve `src` a `dst` (creando las carpetas que falten). Si el backup ya
/// trae algo en `dst` gana lo restaurado: dos carpetas se juntan, con lo que
/// falte dentro, y cualquier otro choque cuenta como fallo.
fn bring_back(src: &Path, dst: &Path, failed: &mut Vec<String>) {
    let Ok(src_meta) = fs::symlink_metadata(src) else {
        return;
    };
    let moved = match fs::symlink_metadata(dst) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => match dst.parent() {
            Some(parent) => fs::create_dir_all(parent).and_then(|()| fs::rename(src, dst)),
            None => Ok(()),
        },
        Err(e) => Err(e),
        Ok(dst_meta) if src_meta.is_dir() && dst_meta.is_dir() => fs::read_dir(src)
            .and_then(|d| d.collect::<io::Result<Vec<_>>>())
            .map(|children| {
                for child in children {
                    bring_back(&child.path(), &dst.join(child.file_name()), failed);
                }
            }),
        Ok(_) => {
            failed.push(format!(
                "{} was already in the backup: keeping the backup's",
                dst.display()
            ));
            Ok(())
        }
    };
    if let Err(e) = moved {
        failed.push(format!(
            "could not move {} back into place: {e}",
            dst.display()
        ));
    }
}

/// El `game` del `instance.json` de un backup en formato nuevo; `None` si no hay
/// `instance.json`, no trae `game` o no se puede leer (se queda lo actual).
fn read_backup_game(archive: &Path) -> Result<Option<GameVersion>> {
    #[derive(Deserialize)]
    struct OnlyGame {
        #[serde(default)]
        game: Option<GameVersion>,
    }
    let file = fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| zip_error(archive, e))?;
    let mut nuevo = false;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|e| zip_error(archive, e))?;
        nuevo |= entry
            .enclosed_name()
            .is_some_and(|r| path_to_slash(&r).split('/').next() == Some("game"));
    }
    if !nuevo {
        return Ok(None);
    }
    let mut buf = Vec::new();
    match zip.by_name("instance.json") {
        Ok(mut entry) => {
            entry
                .read_to_end(&mut buf)
                .map_err(|e| Error::io(archive, e))?;
        }
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(zip_error(archive, e)),
    }
    Ok(serde_json::from_slice::<OnlyGame>(&buf)
        .ok()
        .and_then(|o| o.game))
}

/// El bloque `java` de un `instance.json`.
fn backup_java(bytes: &[u8]) -> serde_json::Result<JavaSettings> {
    #[derive(Deserialize)]
    struct OnlyJava {
        #[serde(default)]
        java: JavaSettings,
    }
    serde_json::from_slice::<OnlyJava>(bytes).map(|o| o.java)
}

/// Lo que un zip heredado de Roxy lleva y no es del juego.
fn legacy_excluded(rel: &str) -> bool {
    if rel == "instance.json"
        || rel == ".modrinth_sources.json"
        || rel == "backups"
        || rel.starts_with("backups/")
    {
        return true;
    }
    rel.rsplit('/')
        .next()
        .is_some_and(|name| name.starts_with("latest_launch.log"))
}

fn path_to_slash(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Extrae en `dest` las entradas bajo `strip` (sin ese prefijo) que cumplan `select`.
/// Una ruta insegura aborta toda la extracción.
fn extract_filtered(
    zip: &mut zip::ZipArchive<fs::File>,
    archive: &Path,
    dest: &Path,
    strip: &str,
    select: impl Fn(&str) -> bool,
    ticker: &mut Ticker,
) -> Result<Extracted> {
    let mut out = Extracted {
        files: 0,
        matched: false,
    };
    let strip_dir = strip.trim_end_matches('/');
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| zip_error(archive, e))?;
        let Some(rel) = entry.enclosed_name().filter(|r| is_plain_relative(r)) else {
            return Err(Error::InvalidInput(
                "the backup contains an unsafe path; not restored".into(),
            ));
        };
        let rel = path_to_slash(&rel);
        ticker.tick();
        let rest = if strip.is_empty() {
            rel.as_str()
        } else if rel == strip_dir {
            out.matched = true;
            continue;
        } else if let Some(rest) = rel.strip_prefix(strip) {
            rest
        } else {
            continue;
        };
        out.matched = true;
        if rest.is_empty() || !select(rest) {
            continue;
        }
        if entry.is_symlink() {
            tracing::warn!(entry = %rel, "symbolic link in the backup skipped");
            continue;
        }
        let target = dest.join(rest);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| Error::io(&target, e))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let mut file = fs::File::create(&target).map_err(|e| Error::io(&target, e))?;
        io::copy(&mut entry, &mut file).map_err(|e| Error::io(&target, e))?;
        drop(file);
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                fs::set_permissions(&target, fs::Permissions::from_mode((mode & 0o777) | 0o600));
        }
        out.files += 1;
    }
    Ok(out)
}

/// Gancho de `core/fuzz`: `extract_filtered` sobre un zip en disco, sin filtro.
#[cfg(fuzzing)]
pub(crate) fn extraer_para_fuzz(archive: &Path, dest: &Path, strip: &str) {
    let Ok(file) = fs::File::open(archive) else {
        return;
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return;
    };
    let mut ticker = Ticker {
        events: EventBus::new(),
        task_id: 0,
        stage: "restore",
        total: 0,
        done: 0,
    };
    let _ = extract_filtered(&mut zip, archive, dest, strip, |_| true, &mut ticker);
}

fn remove_any(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path).map_err(|e| Error::io(path, e)),
        Ok(_) => fs::remove_file(path).map_err(|e| Error::io(path, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// Un `<current>.old-<epoch>` que no exista todavía.
fn free_old_path(current: &Path, epoch: i64) -> Result<PathBuf> {
    let name = current
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::InvalidPath(current.display().to_string()))?;
    let parent = current
        .parent()
        .ok_or_else(|| Error::InvalidPath(current.display().to_string()))?;
    let mut dest = parent.join(format!("{name}.old-{epoch}"));
    let mut n = 2;
    while fs::symlink_metadata(&dest).is_ok() {
        dest = parent.join(format!("{name}.old-{epoch}-{n}"));
        n += 1;
    }
    Ok(dest)
}

/// Aparta `current` a `<current>.old-<epoch>` y pone `new` en su sitio.
/// Devuelve dónde quedó lo anterior (si existía). Si falla, deja todo como estaba.
fn swap_in(current: &Path, new: &Path, epoch: i64) -> Result<Option<PathBuf>> {
    let mut old = None;
    if fs::symlink_metadata(current).is_ok() {
        let dest = free_old_path(current, epoch)?;
        fs::rename(current, &dest).map_err(|e| Error::io(current, e))?;
        old = Some(dest);
    }
    if let Err(e) = fs::rename(new, current) {
        if let Some(old) = &old {
            let _ = fs::rename(old, current);
        }
        return Err(Error::io(current, e));
    }
    Ok(old)
}

/// Como [`swap_in`], pero solo con las [`settings_entries`] de `game`: lo que
/// hay ahora se aparta a `<game>.old-<epoch>/<nombre>` y lo de `new` (con lo
/// que traiga la copia) entra en su sitio; lo que la copia no trae se quita.
/// Lo demás de `game` no se mueve. Devuelve la carpeta de lo apartado y los
/// nombres puestos. Si falla, deja todo como estaba. `new` queda vacía y se borra.
fn swap_in_settings(
    game: &Path,
    new: &Path,
    epoch: i64,
) -> Result<(Option<PathBuf>, Vec<&'static str>)> {
    fs::create_dir_all(game).map_err(|e| Error::io(game, e))?;
    let mut old: Option<PathBuf> = None;
    let mut placed = Vec::new();
    let moved = (|| -> Result<()> {
        for name in settings_entries() {
            let current = game.join(name);
            if fs::symlink_metadata(&current).is_ok() {
                let dir = match &old {
                    Some(dir) => dir.clone(),
                    None => {
                        let dir = free_old_path(game, epoch)?;
                        fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
                        old = Some(dir.clone());
                        dir
                    }
                };
                fs::rename(&current, dir.join(name)).map_err(|e| Error::io(&current, e))?;
            }
            let incoming = new.join(name);
            if fs::symlink_metadata(&incoming).is_ok() {
                fs::rename(&incoming, &current).map_err(|e| Error::io(&current, e))?;
                placed.push(name);
            }
        }
        Ok(())
    })();
    if let Err(e) = moved {
        rollback_swap_settings(game, old.as_deref(), &placed);
        return Err(e);
    }
    let _ = fs::remove_dir_all(new);
    Ok((old, placed))
}

/// Deshace [`swap_in_settings`]: quita lo puesto y devuelve lo apartado.
fn rollback_swap_settings(game: &Path, old: Option<&Path>, placed: &[&str]) {
    for name in placed {
        let _ = remove_any(&game.join(name));
    }
    if let Some(old) = old {
        for name in settings_entries() {
            let _ = fs::rename(old.join(name), game.join(name));
        }
        let _ = fs::remove_dir(old);
    }
}

/// Deshace [`swap_in`] cuando algo posterior falla.
fn rollback_swap(current: &Path, old: Option<&Path>) {
    let _ = remove_any(current);
    if let Some(old) = old {
        let _ = fs::rename(old, current);
    }
}

fn write_atomic_std(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
    let tmp = dir.join(format!(".content.{:08x}.tmp", fastrand::u32(..)));
    let result = (|| {
        let mut f = fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
        f.write_all(bytes).map_err(|e| Error::io(&tmp, e))?;
        f.sync_all().map_err(|e| Error::io(&tmp, e))?;
        fs::rename(&tmp, path).map_err(|e| Error::io(path, e))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

// ---------------------------------------------------------------------------
// Pruebas
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::{GameVersion, LoaderKind, NewInstance};
    use crate::launch::GameInfo;
    use crate::testutil::{core, instance};
    use std::collections::BTreeMap;

    fn put(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// Contenido de un árbol como mapa ruta → texto (`None` = directorio).
    fn snapshot(dir: &Path) -> BTreeMap<String, Option<String>> {
        fn go(base: &Path, dir: &Path, out: &mut BTreeMap<String, Option<String>>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let rel = path_to_slash(p.strip_prefix(base).unwrap());
                if p.is_dir() {
                    out.insert(rel, None);
                    go(base, &p, out);
                } else {
                    out.insert(rel, Some(fs::read_to_string(&p).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        go(dir, dir, &mut out);
        out
    }

    fn fake_game(core: &Core, id: &str, instance_id: &str) {
        core.inner.games.try_lock().unwrap().insert(
            id.parse().unwrap(),
            GameInfo {
                game_id: id.parse().unwrap(),
                instance_id: instance_id.to_owned(),
                pid: None,
                started_at: 0,
            },
        );
    }

    fn write_zip(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, body) in files {
            if name.ends_with('/') {
                zip.add_directory(*name, SimpleFileOptions::default())
                    .unwrap();
            } else {
                zip.start_file(*name, SimpleFileOptions::default()).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    fn zip_names(path: &Path) -> Vec<String> {
        let mut zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        (0..zip.len())
            .map(|i| zip.by_index_raw(i).unwrap().name().unwrap().into_owned())
            .collect()
    }

    #[tokio::test]
    async fn crear_excluye_logs_tmp_y_enlaces_externos() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("options.txt"), "fov:70");
        put(&game.join("saves/Mundo/level.dat"), "nbt");
        put(&game.join("logs/latest.log"), "log");
        put(&game.join("crash-reports/c.txt"), "crash");
        put(&game.join("config/x.tmp"), "tmp");
        put(&game.join("config/x.toml"), "ok");
        put(
            &game.join("saves/Mundo/logs/keep.txt"),
            "no es el logs raíz",
        );
        let outside = tmp.path().join("fuera.txt");
        fs::write(&outside, "secreto").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, game.join("enlace-fuera")).unwrap();
            std::os::unix::fs::symlink(game.join("options.txt"), game.join("enlace-dentro"))
                .unwrap();
            // Carpeta de mundos en otro sitio, con un enlace de vuelta a sí misma.
            let mundos = tmp.path().join("mundos-fuera");
            put(&mundos.join("Otro/level.dat"), "nbt");
            std::os::unix::fs::symlink(&mundos, mundos.join("bucle")).unwrap();
            std::os::unix::fs::symlink(&mundos, game.join("saves-externo")).unwrap();
            std::os::unix::fs::symlink(&game, game.join("raiz")).unwrap();
        }

        let mut rx = core.subscribe();
        let entry = core
            .create_backup(
                &id,
                BackupRequest {
                    label: Some("  antes de mods ".into()),
                    pinned: true,
                    automatic: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(entry.label.as_deref(), Some("antes de mods"));
        assert!(entry.pinned && !entry.automatic);
        let zip_path = core
            .paths()
            .backups_dir()
            .join(&id)
            .join(format!("{}.zip", entry.id));
        assert_eq!(entry.size_bytes, fs::metadata(&zip_path).unwrap().len());
        let names = zip_names(&zip_path);
        for expected in [
            "instance.json",
            "game/options.txt",
            "game/saves/Mundo/level.dat",
            "game/config/x.toml",
            "game/saves/Mundo/logs/keep.txt",
        ] {
            assert!(names.contains(&expected.to_owned()), "falta {expected}");
        }
        for bad in ["game/logs/latest.log", "game/crash-reports/c.txt"] {
            assert!(!names.contains(&bad.to_owned()), "sobra {bad}");
        }
        assert!(!names.iter().any(|n| n.ends_with(".tmp")));
        assert!(!names.iter().any(|n| n.contains("enlace-fuera")));
        #[cfg(unix)]
        {
            assert!(names.contains(&"game/enlace-dentro".to_owned()));
            assert!(names.contains(&"game/saves-externo/Otro/level.dat".to_owned()));
            assert!(
                !names
                    .iter()
                    .any(|n| n.contains("/bucle") || n.contains("game/raiz"))
            );
        }
        // Sin restos .part.
        let leftovers: Vec<_> = fs::read_dir(zip_path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty());
        // Eventos de progreso y fin.
        let mut progress = false;
        let mut finished = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                Event::Progress { stage, .. } if stage == "backup" => progress = true,
                Event::TaskFinished { ok: true, .. } => finished = true,
                _ => {}
            }
        }
        assert!(progress && finished);
        // Se lista.
        let list = core.list_backups(&id).await.unwrap();
        assert_eq!(list, vec![entry]);
    }

    #[tokio::test]
    async fn ida_y_vuelta_completa_y_solo_mundos() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("options.txt"), "v1");
        put(&game.join("mods/a.jar"), "jar-a");
        put(&game.join("saves/Uno/level.dat"), "uno");
        put(&game.join("saves/Uno/region/r.0.0.mca"), "region");
        put(
            &core.instance_dir(&id).unwrap().join("content.json"),
            "{\"v\":1}",
        );
        let before = snapshot(&game);
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();

        // Se modifica todo.
        put(&game.join("options.txt"), "v2");
        fs::remove_file(game.join("mods/a.jar")).unwrap();
        put(&game.join("mods/b.jar"), "jar-b");
        put(&game.join("saves/Uno/level.dat"), "roto");
        put(&game.join("saves/Dos/level.dat"), "dos");
        put(&game.join("logs/latest.log"), "mi log");
        put(
            &core.instance_dir(&id).unwrap().join("content.json"),
            "{\"v\":2}",
        );
        let mut inst = core.get_instance(&id).await.unwrap();
        inst.name = "Renombrada".into();
        core.save_instance(&inst).await.unwrap();

        // Solo mundos.
        let report = core
            .restore_backup(&id, &backup.id, RestoreMode::WorldsOnly)
            .await
            .unwrap();
        assert_eq!(report.layout, BackupLayout::Current);
        assert_eq!(fs::read_to_string(game.join("options.txt")).unwrap(), "v2");
        assert_eq!(
            fs::read_to_string(game.join("saves/Uno/level.dat")).unwrap(),
            "uno"
        );
        assert!(!game.join("saves/Dos").exists());
        assert!(game.join("mods/b.jar").exists());
        let leftovers: Vec<_> = fs::read_dir(&game)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".old-") || n.contains(".new-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // Completa.
        let report = core
            .restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap();
        assert!(report.content_restored && report.instance_settings_kept);
        let mut after = snapshot(&game);
        // Los logs actuales se conservan; fuera de eso, el árbol es idéntico al original.
        assert_eq!(
            after.remove("logs/latest.log"),
            Some(Some("mi log".to_owned()))
        );
        after.remove("logs");
        assert_eq!(after, before);
        let inst_dir = core.instance_dir(&id).unwrap();
        assert_eq!(
            fs::read_to_string(inst_dir.join("content.json")).unwrap(),
            "{\"v\":1}"
        );
        // Los ajustes actuales no se tocan.
        assert_eq!(core.get_instance(&id).await.unwrap().name, "Renombrada");
        let stray: Vec<_> = fs::read_dir(&inst_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".old-") || n.contains(".new-"))
            .collect();
        assert!(stray.is_empty(), "{stray:?}");
    }

    #[tokio::test]
    async fn restaurar_deshace_los_arreglos_de_ajustes_de_java() {
        use crate::doctor::FixAction;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        core.update_instance(&id, |i| {
            i.java.memory_mb = Some(3072);
            i.java.jvm_args = Some(vec!["-XX:+UseG1GC".into()]);
        })
        .await
        .unwrap();
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        core.apply_fix(&id, &FixAction::ClearJvmArgs).await.unwrap();
        core.apply_fix(&id, &FixAction::SetMemory { mb: 6144 })
            .await
            .unwrap();
        core.update_instance(&id, |i| i.name = "Renombrada".into())
            .await
            .unwrap();

        core.restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap();
        let inst = core.get_instance(&id).await.unwrap();
        assert_eq!(inst.java.jvm_args, Some(vec!["-XX:+UseG1GC".to_owned()]));
        assert_eq!(inst.java.memory_mb, Some(3072));
        // El resto de ajustes sigue siendo el actual.
        assert_eq!(inst.name, "Renombrada");
    }

    fn game(mc: &str, loader: LoaderKind, lv: Option<&str>) -> GameVersion {
        GameVersion {
            mc: mc.into(),
            loader,
            loader_version: lv.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn restaurar_devuelve_la_version_y_el_loader() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let vieja = game("1.20.1", LoaderKind::Fabric, Some("0.15.11"));
        let v = vieja.clone();
        core.update_instance(&id, move |i| i.game = v)
            .await
            .unwrap();
        let gamedir = core.instance_game_dir(&id).unwrap();
        put(&gamedir.join("mods/viejo.jar"), "jar");
        let backup = core
            .create_backup(
                &id,
                BackupRequest {
                    label: Some("Antes de cambiar desde 1.20.1 · Fabric".into()),
                    ..BackupRequest::default()
                },
            )
            .await
            .unwrap();
        core.update_instance(&id, |i| i.game = game("1.21.4", LoaderKind::Fabric, None))
            .await
            .unwrap();

        let rep = core
            .restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap();
        let inst = core.get_instance(&id).await.unwrap();
        assert_eq!(inst.game, vieja);
        assert!(gamedir.join("mods/viejo.jar").exists());
        assert!(
            rep.notes.iter().any(|n| n.contains("Minecraft version")),
            "el informe debe decir que volvió la versión: {:?}",
            rep.notes
        );
    }

    #[tokio::test]
    async fn restaurar_solo_mundos_no_toca_la_version() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        put(
            &core
                .instance_game_dir(&id)
                .unwrap()
                .join("saves/Mundo/level.dat"),
            "nbt",
        );
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let nueva = game("1.21.4", LoaderKind::Fabric, None);
        let n = nueva.clone();
        core.update_instance(&id, move |i| i.game = n)
            .await
            .unwrap();

        core.restore_backup(&id, &backup.id, RestoreMode::WorldsOnly)
            .await
            .unwrap();
        assert_eq!(core.get_instance(&id).await.unwrap().game, nueva);
    }

    #[tokio::test]
    async fn restaurar_una_copia_sin_version_deja_la_actual() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let nueva = game("1.21.4", LoaderKind::Fabric, None);
        let n = nueva.clone();
        core.update_instance(&id, move |i| i.game = n)
            .await
            .unwrap();
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[
                ("instance.json", r#"{"java":{"memory_mb":3072}}"#),
                ("game/", ""),
                ("game/options.txt", "fov:90"),
            ],
        );

        let rep = core
            .restore_backup(&id, "backup-1700000000", RestoreMode::Full)
            .await
            .unwrap();
        let inst = core.get_instance(&id).await.unwrap();
        assert_eq!(inst.game, nueva);
        assert_eq!(inst.java.memory_mb, Some(3072));
        // La versión no volvió: el informe no puede decir que sí.
        assert!(
            !rep.notes
                .iter()
                .any(|n| n.contains("version") || n.contains("loader")),
            "notas: {:?}",
            rep.notes
        );
        assert!(
            core.instance_game_dir(&id)
                .unwrap()
                .join("options.txt")
                .exists()
        );
    }

    #[tokio::test]
    async fn restaurar_una_combinacion_no_valida_falla_sin_tocar_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let gamedir = core.instance_game_dir(&id).unwrap();
        put(&gamedir.join("options.txt"), "actual");
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        // NeoForge 47.x no es de Minecraft 1.21.4.
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[
                (
                    "instance.json",
                    r#"{"game":{"mc":"1.21.4","loader":"neoforge","loader_version":"47.1.0"},"java":{"memory_mb":3072}}"#,
                ),
                ("game/", ""),
                ("game/options.txt", "de la copia"),
            ],
        );
        let antes = core.get_instance(&id).await.unwrap();

        for sin_copia in [false, true] {
            let r = if sin_copia {
                core.restore_backup_without_safety_copy(&id, "backup-1700000000", RestoreMode::Full)
                    .await
            } else {
                core.restore_backup(&id, "backup-1700000000", RestoreMode::Full)
                    .await
            };
            assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
        }
        assert_eq!(core.get_instance(&id).await.unwrap(), antes);
        assert_eq!(
            fs::read_to_string(gamedir.join("options.txt")).unwrap(),
            "actual"
        );
        // Ni siquiera la copia de seguridad: no se llegó a empezar.
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn restaurar_la_misma_combinacion_no_valida_sigue_funcionando() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        // La instancia ya estaba en una combinación que hoy no vale (guardada sin validar).
        let mut inst = core.get_instance(&id).await.unwrap();
        inst.game = GameVersion {
            mc: "1.21.4".into(),
            loader: LoaderKind::NeoForge,
            loader_version: Some("47.1.0".into()),
        };
        core.save_instance(&inst).await.unwrap();
        let gamedir = core.instance_game_dir(&id).unwrap();
        put(&gamedir.join("options.txt"), "de la copia");
        let guardado = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        for sin_copia in [false, true] {
            put(&gamedir.join("options.txt"), "actual");
            let r = if sin_copia {
                core.restore_backup_without_safety_copy(&id, &guardado.id, RestoreMode::Full)
                    .await
            } else {
                core.restore_backup(&id, &guardado.id, RestoreMode::Full)
                    .await
            };
            let r = r.unwrap();
            // No cambia la versión, así que no hay nota de versión.
            assert!(
                !r.notes
                    .iter()
                    .any(|n| n.contains("restoring the Minecraft version")),
                "{:?}",
                r.notes
            );
            assert_eq!(core.get_instance(&id).await.unwrap().game, inst.game);
            assert_eq!(
                fs::read_to_string(gamedir.join("options.txt")).unwrap(),
                "de la copia"
            );
        }
    }

    #[tokio::test]
    async fn restaura_formato_heredado_de_roxy() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("old.txt"), "viejo");
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-1700000000.zip"),
            &[
                ("instance.json", "{\"token\":\"x\"}"),
                (".modrinth_sources.json", "{}"),
                ("latest_launch.log", "TOKEN"),
                ("logs/latest_launch.log.1", "TOKEN"),
                ("backups/backup-1.zip", "recursivo"),
                ("options.txt", "fov:90"),
                ("saves/", ""),
                ("saves/Mundo/level.dat", "nbt"),
                ("mods/m.jar", "jar"),
            ],
        );
        // Sin entrada en backups.json: aparece como manual.
        let list = core.list_backups(&id).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].created_at, 1_700_000_000);
        assert!(!list[0].automatic && !list[0].pinned);

        let report = core
            .restore_backup(&id, "backup-1700000000", RestoreMode::Full)
            .await
            .unwrap();
        assert_eq!(report.layout, BackupLayout::LegacyRoxy);
        assert!(!report.content_restored);
        assert!(game.join("options.txt").exists());
        assert!(game.join("saves/Mundo/level.dat").exists());
        assert!(game.join("mods/m.jar").exists());
        assert!(!game.join("old.txt").exists());
        for bad in [
            "instance.json",
            ".modrinth_sources.json",
            "latest_launch.log",
            "logs/latest_launch.log.1",
            "backups",
        ] {
            assert!(!game.join(bad).exists(), "{bad} no debería estar en game/");
        }

        // Solo mundos desde formato heredado.
        put(&game.join("saves/Mundo/level.dat"), "cambiado");
        core.restore_backup(&id, "backup-1700000000", RestoreMode::WorldsOnly)
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(game.join("saves/Mundo/level.dat")).unwrap(),
            "nbt"
        );
    }

    #[tokio::test]
    async fn rechaza_zip_slip_sin_tocar_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let game = core.instance_game_dir(&id).unwrap();
        put(&game.join("intacto.txt"), "sigue");
        let dir = core.paths().backups_dir().join(&id);
        fs::create_dir_all(&dir).unwrap();
        write_zip(
            &dir.join("backup-5.zip"),
            &[("game/ok.txt", "x"), ("game/../../../escape.txt", "mal")],
        );
        for mode in [RestoreMode::Full, RestoreMode::WorldsOnly] {
            let err = core
                .restore_backup(&id, "backup-5", mode)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("unsafe"), "{err}");
        }
        assert_eq!(
            fs::read_to_string(game.join("intacto.txt")).unwrap(),
            "sigue"
        );
        assert!(!tmp.path().join("escape.txt").exists());
        assert!(!core.instance_dir(&id).unwrap().join("escape.txt").exists());
        assert!(
            core.restore_backup(&id, "../x", RestoreMode::Full)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn se_niega_con_el_juego_en_marcha() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let backup = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        fake_game(&core, "7", &id);
        // `instance_running` es el código de salida 7 de la CLI.
        let e = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "instance_running", "{e}");
        let e = core
            .restore_backup(&id, &backup.id, RestoreMode::Full)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "instance_running", "{e}");
        let e = core.delete_instance(&id).await.unwrap_err();
        assert_eq!(e.kind(), "instance_running", "{e}");
        // Otra instancia no se ve afectada.
        let other = core
            .create_instance(NewInstance {
                name: "Otra".into(),
                game: GameVersion {
                    mc: "1.21".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                },
            })
            .await
            .unwrap();
        core.create_backup(&other.id, BackupRequest::default())
            .await
            .unwrap();
    }

    fn auto() -> BackupRequest {
        BackupRequest {
            automatic: true,
            ..BackupRequest::default()
        }
    }

    #[tokio::test]
    async fn retencion_solo_toca_automaticos_sin_fijar() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        core.update_backup_settings(
            &id,
            BackupSettings {
                auto: true,
                interval_hours: None,
                max_count: Some(2),
            },
        )
        .await
        .unwrap();
        let manual = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let fijado = core
            .create_backup(
                &id,
                BackupRequest {
                    pinned: true,
                    automatic: true,
                    ..BackupRequest::default()
                },
            )
            .await
            .unwrap();
        let mut autos = Vec::new();
        for n in 0..4 {
            let e = core.create_backup(&id, auto()).await.unwrap();
            // Se espacian en el tiempo para que el orden sea determinista.
            let _guard = INDEX_LOCK.lock().await;
            let mut entries = core.load_entries(&id).await.unwrap();
            entries
                .iter_mut()
                .find(|x| x.id == e.id)
                .unwrap()
                .created_at = 1_000 + n;
            core.save_entries(&id, entries).await.unwrap();
            autos.push(e.id);
        }
        let ids: Vec<String> = core
            .list_backups(&id)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert!(ids.contains(&manual.id) && ids.contains(&fijado.id));
        assert!(ids.contains(&autos[2]) && ids.contains(&autos[3]));
        assert!(!ids.contains(&autos[0]) && !ids.contains(&autos[1]));
        let dir = core.paths().backups_dir().join(&id);
        assert!(!dir.join(format!("{}.zip", autos[0])).exists());
        assert!(dir.join(format!("{}.zip", manual.id)).exists());
        assert_eq!(ids.len(), 4);
        // Fijar uno automático lo salva de la próxima poda.
        core.set_backup_pinned(&id, &autos[2], true).await.unwrap();
        core.create_backup(&id, auto()).await.unwrap();
        core.create_backup(&id, auto()).await.unwrap();
        let ids: Vec<String> = core
            .list_backups(&id)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert!(ids.contains(&autos[2]));
        assert!(!ids.contains(&autos[3]));
    }

    #[tokio::test]
    async fn etiquetas_fijado_y_borrado() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let b = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let b2 = core.set_backup_pinned(&id, &b.id, true).await.unwrap();
        assert!(b2.pinned);
        let b3 = core
            .set_backup_label(&id, &b.id, Some(" hito ".into()))
            .await
            .unwrap();
        assert_eq!(b3.label.as_deref(), Some("hito"));
        let b4 = core
            .set_backup_label(&id, &b.id, Some("  ".into()))
            .await
            .unwrap();
        assert_eq!(b4.label, None);
        assert!(core.set_backup_pinned(&id, "backup-0", true).await.is_err());
        core.delete_backup(&id, &b.id).await.unwrap();
        assert!(core.list_backups(&id).await.unwrap().is_empty());
        assert!(core.delete_backup(&id, &b.id).await.is_err());
        assert!(
            core.update_backup_settings(
                &id,
                BackupSettings {
                    auto: true,
                    interval_hours: Some(0),
                    max_count: None
                }
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn indice_corrupto_se_reconstruye() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let b = core
            .create_backup(&id, BackupRequest::default())
            .await
            .unwrap();
        let dir = core.paths().backups_dir().join(&id);
        fs::write(dir.join("backups.json"), "{no es json").unwrap();
        let list = core.list_backups(&id).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, b.id);
        assert!(fs::read_dir(&dir).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains("corrupto")
        }));
    }

    #[tokio::test]
    async fn planificador_respeta_intervalo_y_juego_en_marcha() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let a = instance(&core, "Pruebas").await;
        let b = core
            .create_instance(NewInstance {
                name: "Segunda".into(),
                game: GameVersion {
                    mc: "1.21".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                },
            })
            .await
            .unwrap()
            .id;
        // Ninguna tiene backups activados.
        assert!(core.run_backup_scheduler_once().await.is_empty());
        for id in [&a, &b] {
            core.update_backup_settings(
                id,
                BackupSettings {
                    auto: true,
                    interval_hours: Some(6),
                    max_count: None,
                },
            )
            .await
            .unwrap();
        }
        // Primera pasada: ambas sin copia previa.
        let first = core.run_backup_scheduler_once().await;
        assert_eq!(first.len(), 2);
        assert!(
            first
                .iter()
                .all(|(_, r)| r.as_ref().is_ok_and(|e| e.automatic))
        );
        // Inmediatamente después, nada que hacer.
        assert!(core.run_backup_scheduler_once().await.is_empty());

        // Se envejece el de `a` 5 h (aún dentro del intervalo) y el de `b` 7 h.
        {
            let _g = INDEX_LOCK.lock().await;
            for (id, hours) in [(&a, 5), (&b, 7)] {
                let mut entries = core.load_entries(id).await.unwrap();
                entries[0].created_at = now_secs() - hours * 3600;
                core.save_entries(id, entries).await.unwrap();
            }
        }
        let second = core.run_backup_scheduler_once().await;
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].0, b);

        // Con el juego de `a` en marcha se salta aunque le toque.
        {
            let _g = INDEX_LOCK.lock().await;
            let mut entries = core.load_entries(&a).await.unwrap();
            entries[0].created_at = now_secs() - 48 * 3600;
            core.save_entries(&a, entries).await.unwrap();
        }
        fake_game(&core, "9", &a);
        assert!(core.run_backup_scheduler_once().await.is_empty());
    }

    #[tokio::test]
    async fn planificador_en_segundo_plano_se_puede_abortar() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        core.update_backup_settings(
            &id,
            BackupSettings {
                auto: true,
                ..BackupSettings::default()
            },
        )
        .await
        .unwrap();
        let handle = core.spawn_backup_scheduler(Duration::from_secs(3600));
        for _ in 0..100 {
            if !core.list_backups(&id).await.unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        handle.abort();
        assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);
    }

    #[test]
    fn formato_del_indice_es_compatible() {
        let json = r#"{"schema":1,"entries":[{"id":"backup-1","created_at":2,"size_bytes":3,"pinned":false,"label":null,"automatic":true}]}"#;
        let idx: BackupIndex = serde_json::from_str(json).unwrap();
        assert_eq!(idx.entries[0].created_at, 2);
        assert!(idx.entries[0].automatic);
        assert!(legacy_excluded("latest_launch.log.2"));
        assert!(legacy_excluded("logs/latest_launch.log"));
        assert!(!legacy_excluded("saves/instance.json"));
    }

    // --- Helpers de restauración y retención ---

    fn leer(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    /// Carpeta `name` dentro de `base` con un `marca.txt` que dice `contenido`.
    fn carpeta(base: &Path, name: &str, contenido: &str) -> PathBuf {
        let dir = base.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("marca.txt"), contenido).unwrap();
        dir
    }

    /// Nombres de `dir` que empiezan por `prefijo`, ordenados.
    fn nombres(dir: &Path, prefijo: &str) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(prefijo))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn swap_in_sin_actual_solo_mueve_lo_nuevo() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("game");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        assert_eq!(swap_in(&current, &new, 7).unwrap(), None);
        assert_eq!(leer(&current.join("marca.txt")), "nuevo");
        assert!(!new.exists());
        assert_eq!(nombres(tmp.path(), "game.old"), Vec::<String>::new());
    }

    #[test]
    fn swap_in_aparta_lo_actual() {
        let tmp = tempfile::tempdir().unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap().unwrap();
        assert_eq!(old, tmp.path().join("game.old-7"));
        assert_eq!(leer(&old.join("marca.txt")), "viejo");
        assert_eq!(leer(&current.join("marca.txt")), "nuevo");
        assert!(!new.exists());
    }

    /// El filtro de lo que se saca de la copia usa la misma regla de nombres
    /// que el disco: sin mayúsculas en Windows y macOS, exacta en el resto.
    #[test]
    fn is_settings_entry_sigue_la_regla_de_nombres_del_disco() {
        assert!(is_settings_entry("mods/a.jar"));
        assert!(is_settings_entry("config"));
        assert!(is_settings_entry("options.txt"));
        assert!(!is_settings_entry("mods-extra/x.txt"));
        assert!(!is_settings_entry("saves/m/level.dat"));
        assert_eq!(
            is_settings_entry("Mods/a.jar"),
            cfg!(any(windows, target_os = "macos"))
        );
        assert_eq!(
            is_settings_entry("OPTIONS.TXT"),
            cfg!(any(windows, target_os = "macos"))
        );
    }

    #[test]
    fn swap_in_settings_solo_mueve_lo_suyo() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        carpeta(&game, "mods", "viejo");
        carpeta(&game, "saves", "mundo");
        carpeta(&game, "config", "ajustes");
        let new = tmp.path().join("staging");
        carpeta(&new, "mods", "nuevo");

        let (old, placed) = swap_in_settings(&game, &new, 7).unwrap();

        let old = old.unwrap();
        assert_eq!(old, tmp.path().join("game.old-7"));
        assert_eq!(placed, ["mods"]);
        assert_eq!(leer(&game.join("mods/marca.txt")), "nuevo");
        assert_eq!(leer(&old.join("mods/marca.txt")), "viejo");
        // `config/` no estaba en la copia: se aparta. `saves/` no se mueve.
        assert!(!game.join("config").exists());
        assert_eq!(leer(&old.join("config/marca.txt")), "ajustes");
        assert_eq!(leer(&game.join("saves/marca.txt")), "mundo");
        assert!(!new.exists());
    }

    #[test]
    fn rollback_swap_settings_devuelve_lo_anterior() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("game");
        carpeta(&game, "mods", "viejo");
        carpeta(&game, "config", "ajustes");
        let new = tmp.path().join("staging");
        carpeta(&new, "mods", "nuevo");
        let (old, placed) = swap_in_settings(&game, &new, 7).unwrap();

        rollback_swap_settings(&game, old.as_deref(), &placed);

        assert_eq!(leer(&game.join("mods/marca.txt")), "viejo");
        assert_eq!(leer(&game.join("config/marca.txt")), "ajustes");
        assert!(!tmp.path().join("game.old-7").exists());
    }

    #[test]
    fn swap_in_no_pisa_un_old_que_ya_existe() {
        let tmp = tempfile::tempdir().unwrap();
        carpeta(tmp.path(), "game.old-7", "previo");
        fs::write(tmp.path().join("game.old-7-2"), "archivo previo").unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap().unwrap();
        assert_eq!(old, tmp.path().join("game.old-7-3"));
        assert_eq!(leer(&old.join("marca.txt")), "viejo");
        assert_eq!(leer(&current.join("marca.txt")), "nuevo");
        // Lo que ya estaba apartado sigue intacto.
        assert_eq!(leer(&tmp.path().join("game.old-7/marca.txt")), "previo");
        assert_eq!(leer(&tmp.path().join("game.old-7-2")), "archivo previo");
    }

    #[test]
    fn swap_in_si_falla_lo_nuevo_devuelve_lo_actual() {
        let tmp = tempfile::tempdir().unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        // `new` no existe: el segundo rename falla después de apartar `current`.
        let new = tmp.path().join("staging");
        assert!(swap_in(&current, &new, 7).is_err());
        assert_eq!(leer(&current.join("marca.txt")), "viejo");
        assert_eq!(nombres(tmp.path(), "game.old"), Vec::<String>::new());
    }

    #[test]
    fn swap_in_si_falla_sin_actual_no_crea_nada() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("game");
        assert!(swap_in(&current, &tmp.path().join("staging"), 7).is_err());
        assert!(fs::symlink_metadata(&current).is_err());
        assert_eq!(nombres(tmp.path(), "game"), Vec::<String>::new());
    }

    #[test]
    fn rollback_swap_devuelve_lo_anterior() {
        let tmp = tempfile::tempdir().unwrap();
        let current = carpeta(tmp.path(), "game", "viejo");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap();
        assert!(old.is_some());
        rollback_swap(&current, old.as_deref());
        assert_eq!(leer(&current.join("marca.txt")), "viejo");
        assert_eq!(nombres(tmp.path(), "game"), vec!["game".to_owned()]);
    }

    #[test]
    fn rollback_swap_sin_anterior_quita_lo_restaurado() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("game");
        let new = carpeta(tmp.path(), "staging", "nuevo");
        let old = swap_in(&current, &new, 7).unwrap();
        assert_eq!(old, None);
        rollback_swap(&current, None);
        assert!(fs::symlink_metadata(&current).is_err());
        // También con un archivo suelto en lugar de carpeta.
        fs::write(&current, "x").unwrap();
        rollback_swap(&current, None);
        assert!(fs::symlink_metadata(&current).is_err());
    }

    #[test]
    fn unique_epoch_salta_zips_y_parciales_ocupados() {
        let tmp = tempfile::tempdir().unwrap();
        let a = unique_epoch(tmp.path());
        fs::write(tmp.path().join(format!("backup-{}.zip", a + 1)), "").unwrap();
        fs::write(tmp.path().join(format!("backup-{}.zip.part", a + 2)), "").unwrap();
        let b = unique_epoch(tmp.path());
        // Nunca repite (aunque `a` no llegó a usarse) ni pisa lo que hay en disco.
        assert!(b >= a + 3, "a={a} b={b}");
        assert!(!tmp.path().join(format!("backup-{b}.zip")).exists());
        // Una carpeta que no existe no deja el bucle colgado.
        assert!(unique_epoch(&tmp.path().join("no-existe")) > b);
    }

    fn entrada(id: &str, created_at: i64, automatic: bool, pinned: bool) -> BackupEntry {
        BackupEntry {
            id: id.into(),
            created_at,
            size_bytes: 0,
            pinned,
            label: None,
            automatic,
        }
    }

    fn ids(entries: &[BackupEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.id.as_str()).collect()
    }

    #[tokio::test]
    async fn retencion_con_empates_borra_el_de_id_menor() {
        let tmp = tempfile::tempdir().unwrap();
        let mut entries = vec![
            entrada("backup-1700000003", 50, true, false),
            entrada("backup-1700000001", 50, true, false),
            entrada("backup-1700000002", 50, true, false),
        ];
        for e in &entries {
            fs::write(tmp.path().join(format!("{}.zip", e.id)), "").unwrap();
        }
        apply_retention(tmp.path(), &mut entries, 1, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-1700000003"]);
        assert_eq!(nombres(tmp.path(), "backup-"), ["backup-1700000003.zip"]);
    }

    #[tokio::test]
    async fn retencion_con_zips_ya_borrados_limpia_el_indice() {
        let tmp = tempfile::tempdir().unwrap();
        let mut entries = vec![
            entrada("backup-1", 10, true, false),
            entrada("backup-2", 20, true, false),
            entrada("backup-3", 30, true, false),
        ];
        // Solo queda en disco el más nuevo: los otros dos dan NotFound al borrarlos.
        fs::write(tmp.path().join("backup-3.zip"), "").unwrap();
        apply_retention(tmp.path(), &mut entries, 1, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-3"]);
        assert!(tmp.path().join("backup-3.zip").exists());
    }

    #[tokio::test]
    async fn retencion_limite_cero_y_uno_respeta_manuales_y_fijados() {
        let tmp = tempfile::tempdir().unwrap();
        let base = vec![
            entrada("backup-1", 10, false, false),
            entrada("backup-2", 20, true, true),
            entrada("backup-3", 30, true, false),
            entrada("backup-4", 40, true, false),
        ];
        for e in &base {
            fs::write(tmp.path().join(format!("{}.zip", e.id)), "").unwrap();
        }
        let mut entries = base.clone();
        apply_retention(tmp.path(), &mut entries, 1, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-1", "backup-2", "backup-4"]);
        assert!(!tmp.path().join("backup-3.zip").exists());
        apply_retention(tmp.path(), &mut entries, 0, &[], i64::MAX).await;
        assert_eq!(ids(&entries), ["backup-1", "backup-2"]);
        assert_eq!(
            nombres(tmp.path(), "backup-"),
            ["backup-1.zip", "backup-2.zip"]
        );
        // Con sitio de sobra no se toca nada.
        let mut entries = base.clone();
        apply_retention(tmp.path(), &mut entries, 5, &[], i64::MAX).await;
        assert_eq!(entries, base);
    }
}

#[cfg(test)]
mod props {
    use std::io::Write;

    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, tricky_path};

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            out.push(e.path());
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), out);
            }
        }
    }

    /// Escribe un backup con esas entradas (`true`: carpeta) y lo extrae en
    /// `<tmp>/dest`. Devuelve el resultado, la carpeta temporal y el zip.
    fn extract(
        entries: &[(&str, bool)],
        strip: &str,
    ) -> (Result<Extracted>, tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("backup.zip");
        {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for (name, dir) in entries {
                if *dir {
                    let _ = zip.add_directory(*name, opts);
                } else if zip.start_file(*name, opts).is_ok() {
                    zip.write_all(b"x").unwrap();
                }
            }
            zip.finish().unwrap();
        }
        let dest = tmp.path().join("dest");
        fs::create_dir(&dest).unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
        let mut ticker = Ticker {
            events: EventBus::new(),
            task_id: 0,
            stage: "restore",
            total: 0,
            done: 0,
        };
        let r = extract_filtered(&mut zip, &archive, &dest, strip, |_| true, &mut ticker);
        (r, tmp, archive)
    }

    /// En Windows, zip 9.0 da `C:prueba` como nombre «seguro» de
    /// `a/C:/prueba`, y `dest.join` lo dejaba en la unidad C:.
    #[cfg(windows)]
    #[test]
    fn restaurar_no_sigue_una_unidad_de_windows() {
        let outside = Path::new("C:shard-zip-slip-backup");
        let _ = fs::remove_file(outside);
        let (r, _tmp, _) = extract(&[("a/C:/shard-zip-slip-backup", false)], "");
        let escaped = outside.exists();
        let _ = fs::remove_file(outside);
        assert!(!escaped);
        assert!(r.is_err());
    }

    proptest! {
        #![proptest_config(config(64))]

        /// Zip-slip: restaurar un backup con cualquier nombre de entrada no
        /// escribe nada fuera del destino (o falla entero).
        #[test]
        fn restaurar_no_sale_del_destino(
            names in prop::collection::btree_set(
                prop_oneof![
                    3 => tricky_path().prop_map(|p| format!("game/{p}")),
                    1 => tricky_path(),
                ],
                1..8,
            ),
            dirs in prop::collection::vec(any::<bool>(), 8),
            strip in prop_oneof![Just("game/".to_owned()), Just(String::new())],
        ) {
            let entries: Vec<(&str, bool)> =
                names.iter().map(String::as_str).zip(dirs.iter().copied()).collect();
            let (_, tmp, archive) = extract(&entries, &strip);
            let dest = tmp.path().join("dest");
            let mut all = Vec::new();
            walk(tmp.path(), &mut all);
            for p in all {
                prop_assert!(p == archive || p.starts_with(&dest), "fuera: {}", p.display());
            }
        }
    }
}

#[cfg(test)]
mod propiedades;
