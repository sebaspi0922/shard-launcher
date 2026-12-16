//! Bisección: desactiva la mitad de los mods, lanza el juego hasta el menú con
//! tiempo límite y repite hasta aislar el culpable (o la pareja que choca).
//!
//! Antes de tocar nada se guarda una instantánea en
//! `instances/<id>/.doctor-bisect/` (qué mods estaban activos, `options*.txt`
//! y `config/`). Al terminar, falle lo que falle, se restaura; si el proceso
//! muere a medias, la siguiente llamada a `diagnose`, `launch` o a la bisección
//! la restaura primero. Mientras el proceso que la guardó viva (su pid va en
//! `state.json`), nadie más la toca: jugar u otra bisección dan error. Si la
//! instantánea tiene más de [`STALE_AFTER`], solo se reactivan los mods: los
//! ajustes y `config/` pueden ser cambios del usuario de después.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::metadata::{JarMeta, ModMeta};
use super::resolve::read_mods_dir;
use super::{Category, Diagnosis, FixAction, Severity, list_mods};
use crate::content::disabled_path;
use crate::events::Event;
use crate::fsutil::{blocking, read_json, write_atomic, write_json};
use crate::launch::LaunchOptions;
use crate::launcher::Core;
use crate::{Error, Result};

const SNAPSHOT_DIR: &str = ".doctor-bisect";
const SNAPSHOT_FILES: [&str; 3] = ["options.txt", "optionsof.txt", "optionsshaders.txt"];
/// Líneas del log que solo salen cuando el juego ya está en el menú (minúsculas).
const MENU_MARKERS: [&str; 2] = ["sound engine started", "openal initialized"];
/// Líneas de un error de carga de mods de Forge o NeoForge (minúsculas): su
/// pantalla de error sale después del motor de sonido.
const LOAD_ERROR_MARKERS: [&str; 2] = ["loadingerrorscreen", "failed to complete lifecycle event"];
/// Tras llegar al menú se espera esto por si se cierra enseguida.
const GRACE: Duration = Duration::from_secs(8);
/// Una instantánea más vieja que esto no pisa `config/` ni `options*.txt`.
pub const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// Qué hizo `restore_pending_bisect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingBisect {
    /// No había bisección a medias.
    None,
    /// Mods, ajustes y `config/` vuelven a como estaban.
    Restored,
    /// Instantánea vieja: solo se reactivaron los mods.
    ModsOnly,
}

/// Avisa en el log de lo que se restauró de una bisección a medias.
pub(crate) fn warn_restored(instance_id: &str, r: PendingBisect) {
    match r {
        PendingBisect::None => {}
        PendingBisect::Restored => {
            tracing::warn!(instance = instance_id, "bisección a medias restaurada");
        }
        PendingBisect::ModsOnly => tracing::warn!(
            instance = instance_id,
            "bisección a medias de hace más de una hora: se reactivaron los mods; \
             config/ y options*.txt se dejan como están"
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum BisectOutcome {
    /// El mod (o la pareja de mods) que hace fallar el arranque.
    Culprits { files: Vec<String> },
    /// Con todos los mods el juego llega al menú: no se reproduce el fallo.
    NotReproduced,
    /// Sin ningún mod también falla: no es cosa de mods (Java, driver, entorno).
    FailsWithoutMods,
    /// No se pudo acotar más (dependencias que obligan a probar todo junto).
    Inconclusive { suspects: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BisectStep {
    /// Mods activos en esta prueba.
    pub enabled: usize,
    pub disabled: Vec<String>,
    /// Llegó al menú.
    pub started: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BisectReport {
    pub outcome: BisectOutcome,
    pub steps: Vec<BisectStep>,
    /// Diagnóstico listo para el informe del doctor.
    pub diagnosis: Option<Diagnosis>,
}

/// Mods que un mod necesita activos (por archivo), según sus metadatos.
pub fn dependency_map(jars: &[JarMeta]) -> BTreeMap<String, Vec<String>> {
    let mods: Vec<&ModMeta> = jars
        .iter()
        .filter_map(|j| match j {
            JarMeta::Mods { mods, .. } => Some(mods),
            JarMeta::Corrupt { .. } => None,
        })
        .flatten()
        .filter(|m| m.enabled)
        .collect();
    let provider = |id: &str| -> Option<String> {
        mods.iter()
            .find(|m| m.id == id || m.provides.iter().any(|(p, _)| p == id))
            .map(|m| m.file.clone())
    };
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in &mods {
        for d in &m.depends {
            if let Some(f) = provider(&d.id)
                && f != m.file
            {
                let v = out.entry(m.file.clone()).or_default();
                if !v.contains(&f) {
                    v.push(f);
                }
            }
        }
    }
    out
}

struct Search<'a, P> {
    deps: &'a BTreeMap<String, Vec<String>>,
    all: &'a [String],
    probe: P,
    steps: Vec<BisectStep>,
}

impl<P: AsyncFnMut(&BTreeSet<String>) -> Result<bool>> Search<'_, P> {
    /// El conjunto más sus dependencias (transitivas).
    fn closure(&self, set: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = set.clone();
        let mut queue: Vec<String> = set.iter().cloned().collect();
        while let Some(f) = queue.pop() {
            for d in self.deps.get(&f).into_iter().flatten() {
                if out.insert(d.clone()) {
                    queue.push(d.clone());
                }
            }
        }
        out
    }

    /// Lanza con esos mods activos (más sus dependencias). `true` = llegó al menú.
    async fn test(&mut self, enabled: &BTreeSet<String>) -> Result<(bool, BTreeSet<String>)> {
        let set = self.closure(enabled);
        let started = (self.probe)(&set).await?;
        self.steps.push(BisectStep {
            enabled: set.len(),
            disabled: self
                .all
                .iter()
                .filter(|f| !set.contains(*f))
                .cloned()
                .collect(),
            started,
        });
        Ok((started, set))
    }

    /// Un culpable dentro de `suspects` con `fixed` siempre activo. Si el fallo
    /// necesita mods de las dos mitades, busca uno en cada una.
    async fn find(
        &mut self,
        mut suspects: Vec<String>,
        fixed: BTreeSet<String>,
    ) -> Result<std::result::Result<Vec<String>, Vec<String>>> {
        while suspects.len() > 1 {
            let (a, b) = suspects.split_at(suspects.len() / 2);
            let (a, b) = (a.to_vec(), b.to_vec());
            let mut shrunk = false;
            let mut both_ok = true;
            // Mitades que fallaron sin poder acotar (arrastran dependencias de la otra).
            let mut failed: Vec<&Vec<String>> = Vec::new();
            let mut started_any = false;
            for half in [&a, &b] {
                let mut set = fixed.clone();
                set.extend(half.iter().cloned());
                let (started, tested) = self.test(&set).await?;
                if started {
                    started_any = true;
                    continue;
                }
                both_ok = false;
                failed.push(half);
                let next: Vec<String> = suspects
                    .iter()
                    .filter(|s| tested.contains(*s))
                    .cloned()
                    .collect();
                if next.len() < suspects.len() {
                    suspects = next;
                    shrunk = true;
                    break;
                }
            }
            if shrunk {
                continue;
            }
            if !both_ok {
                // Una mitad falla (con sus dependencias) y la otra arranca sola:
                // el culpable está en la que falla, aunque arrastre librerías.
                if let ([half], true) = (failed.as_slice(), started_any) {
                    suspects = (*half).clone();
                    continue;
                }
                // Las dependencias arrastran a todos: no se puede partir más.
                return Ok(Err(suspects));
            }
            // Cada mitad sola arranca: el fallo es entre las dos.
            let mut with_b = fixed.clone();
            with_b.extend(b.iter().cloned());
            let first = match Box::pin(self.find(a, with_b)).await? {
                Ok(v) => v,
                Err(s) => return Ok(Err(s)),
            };
            let mut with_first = fixed.clone();
            with_first.extend(first.iter().cloned());
            let second = match Box::pin(self.find(b, with_first)).await? {
                Ok(v) => v,
                Err(s) => return Ok(Err(s)),
            };
            return Ok(Ok(first.into_iter().chain(second).collect()));
        }
        Ok(Ok(suspects))
    }
}

/// Algoritmo puro: `probe` recibe los mods activos y dice si el juego llegó al menú.
pub async fn bisect(
    mods: &[String],
    deps: &BTreeMap<String, Vec<String>>,
    probe: impl AsyncFnMut(&BTreeSet<String>) -> Result<bool>,
) -> Result<(BisectOutcome, Vec<BisectStep>)> {
    let mut s = Search {
        deps,
        all: mods,
        probe,
        steps: Vec::new(),
    };
    let all: BTreeSet<String> = mods.iter().cloned().collect();
    if s.test(&all).await?.0 {
        return Ok((BisectOutcome::NotReproduced, s.steps));
    }
    if !s.test(&BTreeSet::new()).await?.0 {
        return Ok((BisectOutcome::FailsWithoutMods, s.steps));
    }
    let outcome = match s.find(mods.to_vec(), BTreeSet::new()).await? {
        Ok(files) => BisectOutcome::Culprits { files },
        Err(suspects) => BisectOutcome::Inconclusive { suspects },
    };
    Ok((outcome, s.steps))
}

// --- instantánea y ejecución real ----------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    /// Mods activos al empezar (nombre sin `.disabled`).
    enabled: Vec<String>,
    created_at: i64,
    /// Proceso que hace la bisección: mientras viva, nadie más la restaura.
    #[serde(default)]
    pid: Option<u32>,
    /// Lo que no existía al empezar (`options*.txt`, `config`): lo que el
    /// juego cree durante las pruebas se borra al restaurar.
    #[serde(default)]
    absent: Vec<String>,
}

/// Marca una instancia como «en bisección» en este proceso mientras viva.
struct Activa {
    core: Core,
    instance_id: String,
}

impl Activa {
    fn marcar(core: &Core, instance_id: &str) -> Result<Self> {
        let nueva = core
            .inner
            .bisecting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(instance_id.to_owned());
        if !nueva {
            return Err(Error::InvalidInput(
                "hay una bisección en curso en esta instancia; espera a que termine o cancélala"
                    .into(),
            ));
        }
        Ok(Self {
            core: core.clone(),
            instance_id: instance_id.to_owned(),
        })
    }
}

impl Drop for Activa {
    fn drop(&mut self) {
        self.core
            .inner
            .bisecting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.instance_id);
    }
}

/// `true` si el proceso que guardó la instantánea sigue vivo (y no es otro
/// que heredó su pid: tiene que haber arrancado antes que la instantánea).
fn owner_alive(snap: &Snapshot) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let Some(pid) = snap.pid else { return false };
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(pid)
        .is_some_and(|p| p.start_time() as i64 <= snap.created_at)
}

/// Copia `from` sobre `to` sin dejar `to` a medias: lo escribe en un temporal y
/// lo renombra (como el resto de ajustes que el juego lee al arrancar).
async fn copy_atomic(from: &Path, to: &Path) -> Result<()> {
    let bytes = tokio::fs::read(from)
        .await
        .map_err(|e| Error::io(from, e))?;
    write_atomic(to, &bytes).await
}

async fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    blocking(move || copy_dir_sync(&from, &to)).await
}

fn copy_dir_sync(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from, e))? {
        let entry = entry.map_err(|e| Error::io(from, e))?;
        let dest = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        if kind.is_dir() {
            copy_dir_sync(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest).map_err(|e| Error::io(&dest, e))?;
        } else if kind.is_symlink() {
            copy_symlink(&entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// Copia el enlace tal cual (no lo que apunta).
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    let target = std::fs::read_link(from).map_err(|e| Error::io(from, e))?;
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, to);
    #[cfg(windows)]
    let made = if from.is_dir() {
        std::os::windows::fs::symlink_dir(&target, to)
    } else {
        std::os::windows::fs::symlink_file(&target, to)
    };
    made.map_err(|e| Error::io(to, e))
}

async fn remove_dir_if_exists(dir: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(dir).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(dir, e)),
    }
}

/// Activa exactamente los mods de `enabled` entre los de `universe` (renombra).
async fn set_enabled(
    mods_dir: &Path,
    universe: &[String],
    enabled: &BTreeSet<String>,
) -> Result<()> {
    for f in universe {
        let on = mods_dir.join(f);
        let off = disabled_path(&on);
        let (from, to) = if enabled.contains(f) {
            (&off, &on)
        } else {
            (&on, &off)
        };
        if tokio::fs::try_exists(from).await.unwrap_or(false)
            && !tokio::fs::try_exists(to).await.unwrap_or(false)
        {
            tokio::fs::rename(from, to)
                .await
                .map_err(|e| Error::io(from, e))?;
        }
    }
    Ok(())
}

impl Core {
    fn bisect_dir(&self, instance_id: &str) -> Result<PathBuf> {
        Ok(self.instance_dir(instance_id)?.join(SNAPSHOT_DIR))
    }

    /// Si quedó una bisección a medias, deja la instancia como estaba (solo
    /// los mods si la instantánea es de hace más de [`STALE_AFTER`]). Si la
    /// bisección sigue en curso (su proceso vive), no toca nada y devuelve un error.
    pub async fn restore_pending_bisect(&self, instance_id: &str) -> Result<PendingBisect> {
        let dir = self.bisect_dir(instance_id)?;
        let Some(snap) = read_json::<Snapshot>(&dir.join("state.json")).await? else {
            return Ok(PendingBisect::None);
        };
        // Si la guardó este mismo proceso, solo está en curso mientras su
        // bisección viva: si no pudo restaurarse (un jar bloqueado, por
        // ejemplo), la app, que sigue viva, no puede quedarse sin lanzar.
        let en_curso = if snap.pid == Some(std::process::id()) {
            self.inner
                .bisecting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(instance_id)
        } else {
            owner_alive(&snap)
        };
        if en_curso {
            return Err(Error::InvalidInput(format!(
                "hay una bisección en curso en esta instancia (proceso {}); espera a que termine o cancélala",
                snap.pid.unwrap_or_default()
            )));
        }
        let age = crate::fsutil::now_secs().saturating_sub(snap.created_at);
        if age > STALE_AFTER.as_secs() as i64 {
            let mods_dir = self.instance_game_dir(instance_id)?.join("mods");
            let enabled: BTreeSet<String> = snap.enabled.iter().cloned().collect();
            set_enabled(&mods_dir, &snap.enabled, &enabled).await?;
            remove_dir_if_exists(&dir).await?;
            return Ok(PendingBisect::ModsOnly);
        }
        self.restore_bisect_snapshot(instance_id, snap).await?;
        Ok(PendingBisect::Restored)
    }

    /// Restaura la instantánea sin mirar el candado (la usa quien la guardó).
    async fn restore_own_bisect(&self, instance_id: &str) -> Result<bool> {
        let dir = self.bisect_dir(instance_id)?;
        match read_json::<Snapshot>(&dir.join("state.json")).await? {
            Some(snap) => self.restore_bisect_snapshot(instance_id, snap).await,
            None => Ok(false),
        }
    }

    async fn restore_bisect_snapshot(&self, instance_id: &str, snap: Snapshot) -> Result<bool> {
        let dir = self.bisect_dir(instance_id)?;
        let game_dir = self.instance_game_dir(instance_id)?;
        let enabled: BTreeSet<String> = snap.enabled.iter().cloned().collect();
        set_enabled(&game_dir.join("mods"), &snap.enabled, &enabled).await?;
        for f in SNAPSHOT_FILES {
            let saved = dir.join(f);
            if tokio::fs::try_exists(&saved).await.unwrap_or(false) {
                copy_atomic(&saved, &game_dir.join(f)).await?;
            }
        }
        let saved_config = dir.join("config");
        if tokio::fs::try_exists(&saved_config).await.unwrap_or(false) {
            remove_dir_if_exists(&game_dir.join("config")).await?;
            copy_dir(&saved_config, &game_dir.join("config")).await?;
        }
        for f in &snap.absent {
            // Solo los nombres que se guardan: nada de rutas del estado en disco.
            if f == "config" {
                remove_dir_if_exists(&game_dir.join("config")).await?;
            } else if SNAPSHOT_FILES.contains(&f.as_str()) {
                match tokio::fs::remove_file(game_dir.join(f)).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(Error::io(game_dir.join(f), e)),
                }
            }
        }
        remove_dir_if_exists(&dir).await?;
        Ok(true)
    }

    async fn take_bisect_snapshot(&self, instance_id: &str, enabled: &[String]) -> Result<()> {
        let dir = self.bisect_dir(instance_id)?;
        let game_dir = self.instance_game_dir(instance_id)?;
        remove_dir_if_exists(&dir).await?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?;
        let mut absent = Vec::new();
        for f in SNAPSHOT_FILES {
            let src = game_dir.join(f);
            if tokio::fs::try_exists(&src).await.unwrap_or(false) {
                tokio::fs::copy(&src, dir.join(f))
                    .await
                    .map_err(|e| Error::io(&src, e))?;
            } else {
                absent.push(f.to_owned());
            }
        }
        let config = game_dir.join("config");
        if tokio::fs::try_exists(&config).await.unwrap_or(false) {
            copy_dir(&config, &dir.join("config")).await?;
        } else {
            absent.push("config".to_owned());
        }
        // El estado se escribe al final: si existe, la instantánea está completa.
        write_json(
            &dir.join("state.json"),
            &Snapshot {
                enabled: enabled.to_vec(),
                created_at: crate::fsutil::now_secs(),
                pid: Some(std::process::id()),
                absent,
            },
        )
        .await
    }

    /// Bisección con una sonda dada (las pruebas usan una falsa). La sonda se
    /// llama con los mods ya activados o desactivados en disco.
    pub async fn bisect_with(
        &self,
        instance_id: &str,
        mut probe: impl AsyncFnMut(&BTreeSet<String>) -> Result<bool>,
    ) -> Result<BisectReport> {
        let inst = self.find_instance(instance_id).await?;
        self.restore_pending_bisect(&inst.id).await?;
        let game_dir = self.instance_game_dir(&inst.id)?;
        let mods_dir = game_dir.join("mods");
        let enabled: Vec<String> = list_mods(&mods_dir)
            .await?
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.file_name)
            .collect();
        if enabled.is_empty() {
            return Err(Error::InvalidInput(
                "la instancia no tiene mods activos que probar".into(),
            ));
        }
        // Si ya existe `x.jar.disabled`, `x.jar` no se podría desactivar.
        let clashes: Vec<&String> = enabled
            .iter()
            .filter(|f| mods_dir.join(format!("{f}.disabled")).exists())
            .collect();
        if !clashes.is_empty() {
            return Err(Error::InvalidInput(format!(
                "estos mods tienen también una copia .disabled y no se podrían desactivar; borra una de las dos: {}",
                clashes
                    .iter()
                    .map(|f| f.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let deps = dependency_map(&read_mods_dir(&mods_dir).await?);
        let _activa = Activa::marcar(self, &inst.id)?;
        self.take_bisect_snapshot(&inst.id, &enabled).await?;

        let snap_dir = self.bisect_dir(&inst.id)?;
        let result = bisect(&enabled, &deps, async |set: &BTreeSet<String>| {
            // Cada prueba parte de los mismos ajustes (el juego reescribe options.txt).
            for f in SNAPSHOT_FILES {
                let saved = snap_dir.join(f);
                if tokio::fs::try_exists(&saved).await.unwrap_or(false) {
                    copy_atomic(&saved, &game_dir.join(f)).await?;
                }
            }
            set_enabled(&mods_dir, &enabled, set).await?;
            probe(set).await
        })
        .await;
        // Pase lo que pase, la instancia vuelve a como estaba.
        let restored = self.restore_own_bisect(&inst.id).await;
        let (outcome, steps) = result?;
        restored?;
        let diagnosis = outcome_diagnosis(&outcome);
        Ok(BisectReport {
            outcome,
            steps,
            diagnosis,
        })
    }

    /// Bisección real: cada prueba lanza el juego y espera a que llegue al
    /// menú (o se cierre) con `timeout` como máximo.
    pub async fn bisect_mods(&self, instance_id: &str, timeout: Duration) -> Result<BisectReport> {
        let inst = self.find_instance(instance_id).await?;
        let id = inst.id.clone();
        self.bisect_with(&id, async |_set: &BTreeSet<String>| {
            self.probe_launch(&id, timeout).await
        })
        .await
    }

    /// Corta una bisección en curso: cierra el juego de la prueba y deja la
    /// instancia como estaba.
    pub async fn abort_bisect(&self, instance_id: &str) -> Result<bool> {
        for game in self.running_games().await {
            if game.instance_id == instance_id {
                terminate(game.pid);
            }
        }
        // El juego suelta sus archivos al salir.
        for _ in 0..40 {
            if !self.is_instance_running(instance_id).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        self.restore_own_bisect(instance_id).await
    }

    /// Lanza, espera al menú y cierra el juego. `true` si llegó al menú.
    async fn probe_launch(&self, instance_id: &str, timeout: Duration) -> Result<bool> {
        let mut events = self.subscribe();
        let info = self
            .launch_now(instance_id, LaunchOptions::default())
            .await?;
        let started = watch_probe(&mut events, info.game_id, timeout).await;
        terminate(info.pid);
        // Espera a que salga del todo antes de tocar los archivos.
        let wait = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            match tokio::time::timeout_at(wait, events.recv()).await {
                Ok(Ok(Event::GameExited { game_id, .. })) if game_id == info.game_id => break,
                Ok(Ok(_)) | Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                _ => break,
            }
        }
        started
    }
}

/// Espera a que el juego `game_id` llegue al menú (`true`) o se cierre antes
/// (`false`), con `timeout` como máximo.
async fn watch_probe(
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    game_id: u64,
    timeout: Duration,
) -> Result<bool> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut menu_at: Option<tokio::time::Instant> = None;
    let started = loop {
        let until = match menu_at {
            Some(t) => (t + GRACE).min(deadline),
            None => deadline,
        };
        match tokio::time::timeout_at(until, events.recv()).await {
            Err(_) if menu_at.is_some() => break true,
            // Tardar no es fallar: un pack lento no debe culpar a ningún mod.
            Err(_) => {
                return Err(Error::InvalidInput(format!(
                    "el juego no llegó al menú en {} s; prueba con un --timeout mayor",
                    timeout.as_secs()
                )));
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) => break false,
            Ok(Ok(Event::GameLog {
                game_id: id, line, ..
            })) if id == game_id => {
                let l = line.to_lowercase();
                if LOAD_ERROR_MARKERS.iter().any(|m| l.contains(m)) {
                    break false;
                }
                if menu_at.is_none() && MENU_MARKERS.iter().any(|m| l.contains(m)) {
                    menu_at = Some(tokio::time::Instant::now());
                }
            }
            Ok(Ok(Event::GameExited { game_id: id, .. })) if id == game_id => {
                return Ok(false);
            }
            Ok(Ok(_)) => {}
        }
    };
    Ok(started)
}

/// Cierra el juego (y su grupo de procesos).
fn terminate(pid: Option<u32>) {
    let Some(pid) = pid else { return };
    #[cfg(unix)]
    unsafe {
        // El juego se lanza en su propio grupo: se cierra entero.
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status();
    }
}

fn outcome_diagnosis(outcome: &BisectOutcome) -> Option<Diagnosis> {
    match outcome {
        BisectOutcome::Culprits { files } => {
            let first = files.first()?;
            let (title, expl) = if files.len() == 1 {
                (
                    "La bisección encontró el mod que impide arrancar",
                    format!("Con {first} desactivado el juego llega al menú; con él, no."),
                )
            } else {
                (
                    "La bisección encontró dos mods que chocan",
                    format!(
                        "Cada uno arranca por separado, pero juntos no: {}.",
                        files.join(" y ")
                    ),
                )
            };
            Some(
                Diagnosis::new(
                    "bisect_culprit",
                    Category::ModConflict,
                    Severity::Critical,
                    95,
                    title,
                    expl,
                )
                .culprit(first.clone())
                .param("files", files.join(", "))
                .fix(FixAction::DisableMod {
                    file_name: first.clone(),
                }),
            )
        }
        BisectOutcome::FailsWithoutMods => Some(Diagnosis::new(
            "bisect_fails_without_mods",
            Category::System,
            Severity::Critical,
            90,
            "Falla también sin mods",
            "El juego no llega al menú ni con todos los mods desactivados: el problema es de Java, del driver gráfico o del entorno, no de un mod.",
        )),
        BisectOutcome::Inconclusive { suspects } => Some(
            Diagnosis::new(
                "bisect_inconclusive",
                Category::ModConflict,
                Severity::Warning,
                50,
                "La bisección no pudo acotar más",
                format!(
                    "El fallo está entre estos mods, que dependen unos de otros: {}.",
                    suspects.join(", ")
                ),
            )
            .param("files", suspects.join(", ")),
        ),
        BisectOutcome::NotReproduced => None,
    }
}

#[cfg(test)]
mod ida_y_vuelta;
#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
