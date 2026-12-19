//! Convierte `InstallDependency` y `UpdateMod` en cambios concretos: qué
//! versión de Modrinth instalar o por cuál cambiar un mod. Cada candidata se
//! descarga a una caché y se leen sus metadatos (la API de Modrinth no expone
//! `breaks`): solo vale si no añade problemas nuevos con el resto de mods. Si
//! una candidata choca con mods que fijan su versión (`=x.y`), esos mods se
//! cambian en bloque.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::metadata::{JarMeta, ModMeta, Target, check, is_present, read_jar};
use super::{FixAction, ModFile, Severity, list_mods};
use crate::backup::BackupEntry;
use crate::content::{
    Content, ContentKind, ContentVersion, ReleaseType, Source, UpdateAvailable, types::loader_names,
};
use crate::download::{DownloadTask, download_one};
use crate::fsutil::blocking;
use crate::instance::Instance;
use crate::{Error, Result};

/// Candidatas que se prueban por mod.
const MAX_CANDIDATES: usize = 12;
/// Las candidatas descargadas se borran pasado este tiempo.
const CANDIDATE_TTL: Duration = Duration::from_secs(24 * 3600);

/// Un cambio que aplicar.
#[derive(Debug, Clone, Serialize)]
pub struct PlannedChange {
    /// Archivo de `mods/` que se reemplaza; `None` si es una instalación nueva.
    pub replaces: Option<String>,
    pub project_id: String,
    pub version_id: String,
    pub version_number: String,
    pub file: String,
}

impl PlannedChange {
    fn new(replaces: Option<String>, v: &ContentVersion) -> Self {
        Self {
            replaces,
            project_id: v.project_id.clone(),
            version_id: v.id.clone(),
            version_number: v.version_number.clone(),
            file: v
                .primary_file()
                .map(|f| f.filename.clone())
                .unwrap_or_default(),
        }
    }

    pub fn describe(&self) -> String {
        match &self.replaces {
            Some(old) => format!("{old} → {} ({})", self.file, self.version_number),
            None => format!("install {} ({})", self.file, self.version_number),
        }
    }
}

/// Ids de mod que no coinciden con el slug de Modrinth.
fn slugs_for(mod_id: &str) -> Vec<String> {
    let id = mod_id.to_ascii_lowercase();
    let alias = match id.as_str() {
        "fabric" => Some("fabric-api"),
        "quilted_fabric_api" | "qsl" => Some("qsl"),
        "cloth_config" | "cloth-config2" => Some("cloth-config"),
        "architectury" => Some("architectury-api"),
        "owo" => Some("owo-lib"),
        "yet_another_config_lib_v3" | "yet-another-config-lib" => Some("yacl"),
        "kotlinforforge" => Some("kotlin-for-forge"),
        "puzzleslib" => Some("puzzles-lib"),
        "forgeconfigapiport" => Some("forge-config-api-port"),
        "resourcefullib" => Some("resourceful-lib"),
        "geckolib3" => Some("geckolib"),
        _ if id.starts_with("fabric-")
            && (id == "fabric-api-base"
                || id.ends_with("-v0")
                || id.ends_with("-v1")
                || id.ends_with("-v2")
                || id.ends_with("-v3")) =>
        {
            Some("fabric-api")
        }
        _ if id.starts_with("cardinal-components") => Some("cardinal-components-api"),
        _ => None,
    };
    let mut v: Vec<String> = alias.map(str::to_owned).into_iter().collect();
    for s in [id.clone(), id.replace('_', "-")] {
        if !v.contains(&s) {
            v.push(s);
        }
    }
    v
}

/// Releases primero (de la más nueva a la más vieja) y después lo demás.
fn ordered(mut versions: Vec<ContentVersion>) -> Vec<ContentVersion> {
    versions.sort_by(|a, b| {
        (a.release != ReleaseType::Release)
            .cmp(&(b.release != ReleaseType::Release))
            .then_with(|| b.date_published.cmp(&a.date_published))
    });
    versions
}

/// Los problemas graves, como claves comparables: tipo, mod afectado y la
/// otra parte (dependencia o mod con el que choca).
fn critical_keys(jars: &[JarMeta], t: &Target) -> BTreeSet<String> {
    check(jars, t, &[])
        .into_iter()
        .filter(|d| d.severity == Severity::Critical)
        .map(|d| {
            format!(
                "{}|{}|{}",
                d.kind,
                d.params
                    .get("required_by")
                    .or(d.params.get("mod_id"))
                    .or(d.culprit.as_ref())
                    .map_or("", String::as_str),
                d.params
                    .get("dependency")
                    .or(d.params.get("other"))
                    .map_or("", String::as_str)
            )
        })
        .collect()
}

fn jar_mods(j: &JarMeta) -> &[ModMeta] {
    match j {
        JarMeta::Mods { mods, .. } => mods,
        JarMeta::Corrupt { .. } => &[],
    }
}

fn jar_file(j: &JarMeta) -> &str {
    match j {
        JarMeta::Mods { mods, .. } => mods.first().map_or("", |m| m.file.as_str()),
        JarMeta::Corrupt { file, .. } => file,
    }
}

/// Hilos como máximo al leer jars: cada uno puede llegar a tener descomprimidos
/// hasta `MAX_NESTED_BYTES` de jars anidados, así que el pico de memoria crece
/// con este tope.
const MAX_READ_THREADS: usize = 4;

/// Lee los metadatos de todos los jars de `mods/`.
pub(crate) async fn read_mods_dir(dir: &Path) -> Result<Vec<JarMeta>> {
    let mods = list_mods(dir).await?;
    read_jars(dir, mods).await
}

/// Lee los metadatos de `mods` (ya listados) en `dir`, en el mismo orden.
pub(crate) async fn read_jars(dir: &Path, mods: Vec<ModFile>) -> Result<Vec<JarMeta>> {
    let dir = dir.to_path_buf();
    blocking(move || Ok(read_jars_sync(&dir, &mods))).await
}

/// Reparte los jars entre unos pocos hilos (cada hilo toma el siguiente que
/// falte, porque unos jars pesan mucho más que otros) y devuelve el resultado
/// en el orden de `mods`.
fn read_jars_sync(dir: &Path, mods: &[ModFile]) -> Vec<JarMeta> {
    let read = |m: &ModFile| read_jar(&dir.join(&m.file_name), &m.file_name, m.enabled);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(MAX_READ_THREADS)
        .min(mods.len());
    if threads <= 1 {
        return mods.iter().map(read).collect();
    }
    let next = AtomicUsize::new(0);
    let parts: Vec<Vec<(usize, JarMeta)>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(m) = mods.get(i) else { break };
                        done.push((i, read(m)));
                    }
                    done
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    let mut all: Vec<(usize, JarMeta)> = parts.into_iter().flatten().collect();
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, j)| j).collect()
}

struct Ctx<'a> {
    inst: &'a Instance,
    loaders: Vec<String>,
}

impl Content {
    fn candidates_dir(&self) -> PathBuf {
        self.core
            .paths()
            .root()
            .join("cache")
            .join("doctor-candidates")
    }

    /// Borra las candidatas descargadas hace más de [`CANDIDATE_TTL`].
    async fn prune_candidates(&self) {
        let Ok(mut dir) = tokio::fs::read_dir(self.candidates_dir()).await else {
            return;
        };
        while let Ok(Some(e)) = dir.next_entry().await {
            let old = e
                .metadata()
                .await
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_some_and(|age| age > CANDIDATE_TTL);
            if old && let Err(err) = tokio::fs::remove_file(e.path()).await {
                tracing::debug!(error = %err, path = %e.path().display(), "could not delete the candidate");
            }
        }
    }

    /// Descarga (o toma de la caché) el archivo de una versión y lee sus metadatos.
    async fn candidate_meta(&self, v: &ContentVersion) -> Result<Option<JarMeta>> {
        let Some(f) = v.primary_file() else {
            return Ok(None);
        };
        let Some(sha1) = f.sha1.clone() else {
            return Ok(None);
        };
        if let Err(motivo) = self.check_origin(v.source, &f.url) {
            tracing::warn!(version = %v.id, "candidate skipped: {motivo}");
            return Ok(None);
        }
        let dest = self.candidates_dir().join(format!("{sha1}.jar"));
        if !tokio::fs::try_exists(&dest).await.unwrap_or(false) {
            download_one(
                self.core.http(),
                &DownloadTask {
                    url: f.url.clone(),
                    dest: dest.clone(),
                    sha1: Some(sha1),
                    size: (f.size > 0).then_some(f.size),
                },
            )
            .await?;
        }
        let name = f.filename.clone();
        let meta = blocking(move || Ok(read_jar(&dest, &name, true))).await?;
        Ok(Some(meta))
    }

    async fn versions_of(&self, ctx: &Ctx<'_>, project: &str) -> Result<Vec<ContentVersion>> {
        let v = self
            .modrinth
            .project_versions(project, Some(&ctx.inst.game.mc), &ctx.loaders)
            .await?;
        Ok(ordered(v))
    }

    /// Qué cambios hacen falta para aplicar `fix` (sin tocar nada).
    pub async fn resolve_content_fix(
        &self,
        instance: &str,
        fix: &FixAction,
    ) -> Result<Vec<PlannedChange>> {
        let inst = self.core.find_instance(instance).await?;
        self.prune_candidates().await;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let jars = read_mods_dir(&game_dir.join("mods")).await?;
        let ctx = Ctx {
            inst: &inst,
            loaders: loader_names(inst.game.loader)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        match fix {
            FixAction::InstallDependency { mod_id } => {
                self.resolve_install(&ctx, &jars, mod_id).await
            }
            FixAction::UpdateMod { mod_id, file_name } => {
                self.resolve_update(&ctx, &jars, mod_id, file_name.as_deref())
                    .await
            }
            _ => Ok(Vec::new()),
        }
    }

    async fn resolve_install(
        &self,
        ctx: &Ctx<'_>,
        jars: &[JarMeta],
        mod_id: &str,
    ) -> Result<Vec<PlannedChange>> {
        let t = target(ctx.inst);
        // Lo que piden los mods instalados de ese id.
        let rules: Vec<_> = jars
            .iter()
            .flat_map(jar_mods)
            .filter(|m| m.enabled)
            .flat_map(|m| m.depends.iter())
            .filter(|r| r.id == mod_id)
            .cloned()
            .collect();
        for slug in slugs_for(mod_id) {
            let versions = match self.versions_of(ctx, &slug).await {
                Ok(v) => v,
                Err(Error::HttpStatus { status: 404, .. }) => continue,
                Err(e) => return Err(e),
            };
            let baseline = critical_keys(jars, &t);
            for v in versions.iter().take(MAX_CANDIDATES) {
                let Some(meta) = self.candidate_meta(v).await? else {
                    continue;
                };
                let provided: Vec<(String, String)> = jar_mods(&meta)
                    .iter()
                    .flat_map(|m| {
                        std::iter::once((m.id.clone(), m.version.clone()))
                            .chain(m.provides.iter().cloned())
                    })
                    .collect();
                // Sin metadatos legibles no se puede comprobar: se acepta la primera.
                if !provided.is_empty() {
                    let Some((_, ver)) = provided.iter().find(|(id, _)| id == mod_id) else {
                        // Este proyecto no es ese mod.
                        break;
                    };
                    if rules.iter().any(|r| r.matches(ver) == Some(false)) {
                        continue;
                    }
                    let mut all = jars.to_vec();
                    all.push(meta);
                    if !critical_keys(&all, &t).is_subset(&baseline) {
                        continue;
                    }
                }
                return Ok(vec![PlannedChange::new(None, v)]);
            }
        }
        Err(Error::InvalidInput(format!(
            "no version of '{mod_id}' for Minecraft {} with {} found on Modrinth",
            ctx.inst.game.mc,
            ctx.inst.game.loader.as_str()
        )))
    }

    async fn resolve_update(
        &self,
        ctx: &Ctx<'_>,
        jars: &[JarMeta],
        mod_id: &str,
        file_name: Option<&str>,
    ) -> Result<Vec<PlannedChange>> {
        let file = match file_name {
            Some(f) => f.to_owned(),
            None => jars
                .iter()
                .find(|j| {
                    jar_mods(j).iter().any(|m| {
                        m.enabled && (m.id == mod_id || m.provides.iter().any(|(p, _)| p == mod_id))
                    })
                })
                .map(|j| jar_file(j).to_owned())
                .ok_or_else(|| {
                    Error::InvalidInput(format!("there is no mod '{mod_id}' in the instance"))
                })?,
        };
        let others: Vec<JarMeta> = jars
            .iter()
            .filter(|j| jar_file(j) != file)
            .cloned()
            .collect();
        match self.find_replacement(ctx, &others, &file, 1).await? {
            Some(changes) => Ok(changes),
            None => Err(Error::InvalidInput(format!(
                "no version of {file} on Modrinth for Minecraft {} fits the rest of the mods",
                ctx.inst.game.mc
            ))),
        }
    }

    /// Busca una versión para `file` que no añada problemas a `others`. Si solo
    /// choca con mods que dependen de él, intenta cambiarlos también
    /// (`depth` niveles).
    async fn find_replacement(
        &self,
        ctx: &Ctx<'_>,
        others: &[JarMeta],
        file: &str,
        depth: u32,
    ) -> Result<Option<Vec<PlannedChange>>> {
        let ident = self.identify_files(&ctx.inst.id, true).await?;
        let current = ident
            .by_file(file)
            .ok_or_else(|| Error::InvalidInput(format!("{file} is not in the mods folder")))?;
        let origin = match &current.origin {
            Some(o) if o.source == Source::Modrinth => o.clone(),
            _ => {
                return Err(Error::InvalidInput(format!(
                    "{file} was not found on Modrinth: cannot look for another version"
                )));
            }
        };
        let t = target(ctx.inst);
        let baseline = critical_keys(others, &t);
        let versions = self.versions_of(ctx, &origin.project_id).await?;
        let current_sha = current.sha1.clone();
        for v in versions
            .iter()
            .filter(|v| {
                !v.files
                    .iter()
                    .any(|f| f.sha1.as_deref() == Some(current_sha.as_str()))
            })
            .take(MAX_CANDIDATES)
        {
            let Some(meta) = self.candidate_meta(v).await? else {
                continue;
            };
            let mut all = others.to_vec();
            all.push(meta.clone());
            let now = critical_keys(&all, &t);
            let new: Vec<&String> = now.difference(&baseline).collect();
            let change = PlannedChange::new(Some(file.to_owned()), v);
            if new.is_empty() {
                return Ok(Some(vec![change]));
            }
            if depth == 0 {
                continue;
            }
            // ¿Solo fallan mods que piden otra versión de este? Se cambian en bloque.
            let ids: Vec<String> = jar_mods(&meta).iter().map(|m| m.id.clone()).collect();
            let dependents: Vec<String> = check(&all, &t, &[])
                .into_iter()
                .filter(|d| d.severity == Severity::Critical)
                .filter(|d| {
                    d.kind == "dependency_version_mismatch"
                        && d.params
                            .get("dependency")
                            .is_some_and(|dep| ids.contains(dep))
                })
                .filter_map(|d| d.params.get("required_by").cloned())
                .collect();
            if dependents.is_empty() || dependents.len() != new.len() {
                continue;
            }
            let mut extra = Vec::new();
            let mut ok = true;
            for dep_id in dependents {
                let Some(dep_file) = all
                    .iter()
                    .find(|j| jar_mods(j).iter().any(|m| m.id == dep_id))
                    .map(|j| jar_file(j).to_owned())
                else {
                    ok = false;
                    break;
                };
                let rest: Vec<JarMeta> = all
                    .iter()
                    .filter(|j| jar_file(j) != dep_file)
                    .cloned()
                    .collect();
                match Box::pin(self.find_replacement(ctx, &rest, &dep_file, depth - 1)).await {
                    Ok(Some(c)) => extra.extend(c),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                let mut changes = vec![change];
                changes.extend(extra);
                return Ok(Some(changes));
            }
        }
        Ok(None)
    }

    /// Resuelve y aplica `InstallDependency` o `UpdateMod`, con un backup
    /// («antes del doctor») entre resolver y aplicar: si no hay versión que
    /// instalar o no hay red, falla sin dejar un zip de la instancia. Si
    /// `backup` ya trae uno, se usa ese; si no, el nuevo queda en `backup`
    /// aunque aplicar falle después, para que quien llama pueda decir cómo
    /// volver atrás.
    pub async fn apply_content_fix_with_backup(
        &self,
        instance: &str,
        fix: &FixAction,
        backup: &mut Option<BackupEntry>,
    ) -> Result<String> {
        let inst = self.core.find_instance(instance).await?;
        let changes = self.resolve_content_fix(&inst.id, fix).await?;
        if backup.is_none() && !changes.is_empty() {
            *backup = Some(self.backup_before(&inst.id, "antes del doctor").await?);
        }
        let mod_id = match fix {
            FixAction::InstallDependency { mod_id } | FixAction::UpdateMod { mod_id, .. } => mod_id,
            _ => "",
        };
        self.apply_changes(&inst.id, mod_id, &changes).await
    }

    async fn apply_changes(
        &self,
        instance: &str,
        mod_id: &str,
        changes: &[PlannedChange],
    ) -> Result<String> {
        let inst = self.core.find_instance(instance).await?;
        let mut done = Vec::new();
        for c in changes {
            let version = self.modrinth.version(&c.version_id).await?;
            match &c.replaces {
                Some(old) => {
                    let (file, enabled) = match old.strip_suffix(".disabled") {
                        Some(f) => (f.to_owned(), false),
                        None => (old.clone(), true),
                    };
                    self.apply_update(
                        &inst.id,
                        &UpdateAvailable {
                            kind: ContentKind::Mod,
                            file,
                            enabled,
                            project_id: c.project_id.clone(),
                            project_name: None,
                            current_version: None,
                            latest: version,
                        },
                    )
                    .await?;
                }
                None => {
                    let outcome = self
                        .install(
                            &inst.id,
                            Source::Modrinth,
                            &c.project_id,
                            Some(&c.version_id),
                            None,
                        )
                        .await?;
                    let omitido = outcome.skipped.iter().any(|s| s.project_id == c.project_id);
                    self.activate_installed(&inst.id, mod_id, c, omitido)
                        .await?;
                }
            }
            done.push(c.describe());
        }
        Ok(format!("Done: {}.", done.join("; ")))
    }
}

impl Content {
    /// `install` da por instalado un proyecto con su archivo `.disabled`
    /// (lo omite, o registra el idéntico que ya había desactivado), pero el
    /// diagnóstico solo cuenta los mods activos: si el proyecto no tiene
    /// ninguna copia activa, se activa la desactivada de la versión pedida.
    /// Una desactivada de otra versión no se toca: nadie ha comprobado que
    /// arregle nada. Es un renombrado sin backup propio: ya lo cubre el del
    /// arreglo. Si no queda la dependencia (`mod_id`) entre los mods activos
    /// (se omitió o se instaló, da igual), el arreglo no ha resuelto nada y no
    /// puede decir «Hecho».
    async fn activate_installed(
        &self,
        instance: &str,
        mod_id: &str,
        change: &PlannedChange,
        omitido: bool,
    ) -> Result<()> {
        let copies: Vec<_> = self
            .list(instance)
            .await?
            .into_iter()
            .filter(|f| {
                f.kind == ContentKind::Mod
                    && f.source == Source::Modrinth.as_str()
                    && f.project_id.as_deref() == Some(change.project_id.as_str())
            })
            .collect();
        if copies.iter().any(|f| f.enabled) {
            // Dos dependencias del mismo proyecto (p. ej. dos módulos de
            // Fabric API): la primera instala y la segunda se omite, pero ya
            // está cubierta. Se comprueba siempre, también tras instalar un
            // archivo nuevo: otra copia activa (p. ej. suelta y para otra
            // versión de Minecraft) puede quitarle el sitio.
            if self.dependency_is_active(instance, mod_id).await? {
                return Ok(());
            }
            return Err(Error::InvalidInput(if omitido {
                format!(
                    "'{}' is enabled but does not provide '{mod_id}' (is it for another Minecraft version?): update it or disable it",
                    change.file
                )
            } else {
                format!(
                    "'{}' was installed, but '{mod_id}' still does not load: another enabled copy is for another Minecraft version and takes priority, or this version does not provide it; disable or update that copy",
                    change.file
                )
            }));
        }
        let Some(off) = copies
            .iter()
            .find(|f| f.version_id.as_deref() == Some(change.version_id.as_str()))
        else {
            return match (omitido, copies.is_empty()) {
                (false, _) => Ok(()),
                (true, true) => Err(Error::InvalidInput(format!(
                    "'{}' was skipped on install and there is no copy to enable",
                    change.file
                ))),
                (true, false) => Err(Error::InvalidInput(format!(
                    "another version of '{}' is disabled: enable or update it",
                    change.file
                ))),
            };
        };
        self.set_enabled(instance, &format!("mod/{}", off.file), true)
            .await?;
        Ok(())
    }

    /// ¿Algún mod activo es `mod_id` o lo provee, contando los mods como lo
    /// hace el diagnóstico (`metadata::is_present`)?
    async fn dependency_is_active(&self, instance: &str, mod_id: &str) -> Result<bool> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(instance)?;
        let jars = read_mods_dir(&game_dir.join("mods")).await?;
        Ok(is_present(&jars, &target(&inst), mod_id))
    }
}

fn target(inst: &Instance) -> Target<'_> {
    Target {
        mc: &inst.game.mc,
        loader: inst.game.loader,
        loader_version: inst.game.loader_version.as_deref(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::json;

    use super::*;
    use crate::doctor::metadata::{read_archive, tests::fabric_jar};
    use crate::instance::LoaderKind;

    fn for_mc(file: &str, id: &str, mc: &str) -> JarMeta {
        let meta = json!({"id": id, "version": "1.0", "depends": {"minecraft": mc}});
        read_archive(Cursor::new(fabric_jar(meta)), file, true)
    }

    /// B ya está roto para esta versión de Minecraft: una candidata de A igual
    /// de rota sí añade un problema nuevo.
    #[test]
    fn el_mismo_problema_en_otro_mod_cuenta_como_nuevo() {
        let t = Target {
            mc: "26.3",
            loader: LoaderKind::Fabric,
            loader_version: Some("0.20.1"),
        };
        let b = for_mc("b.jar", "b", "26.1");
        let baseline = critical_keys(std::slice::from_ref(&b), &t);
        let with_a = critical_keys(&[b, for_mc("a.jar", "a", "26.1")], &t);
        assert!(!with_a.is_subset(&baseline));
    }

    /// Con muchos jars (y uno roto, uno desactivado) el resultado es el de leerlos
    /// uno a uno: mismo orden, mismos metadatos.
    #[tokio::test]
    async fn leer_muchos_jars_da_lo_mismo_que_leerlos_uno_a_uno() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..37 {
            let meta = json!({"id": format!("mod{i:02}"), "version": "1.0"});
            std::fs::write(dir.path().join(format!("mod{i:02}.jar")), fabric_jar(meta)).unwrap();
        }
        std::fs::write(dir.path().join("roto.jar"), b"no es un zip").unwrap();
        let meta = json!({"id": "apagado", "version": "2.0"});
        std::fs::write(dir.path().join("apagado.jar.disabled"), fabric_jar(meta)).unwrap();

        let esperado: Vec<JarMeta> = list_mods(dir.path())
            .await
            .unwrap()
            .iter()
            .map(|m| read_jar(&dir.path().join(&m.file_name), &m.file_name, m.enabled))
            .collect();
        let leido = read_mods_dir(dir.path()).await.unwrap();
        assert_eq!(leido.len(), 39);
        assert_eq!(leido, esperado);
        let archivos: Vec<&str> = leido.iter().map(jar_file).collect();
        assert_eq!(archivos[0], "apagado.jar.disabled");
        assert_eq!(archivos[38], "roto.jar");
        assert!(matches!(leido[38], JarMeta::Corrupt { .. }));
    }

    #[tokio::test]
    async fn leer_una_carpeta_sin_jars_o_inexistente_da_lista_vacia() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_mods_dir(dir.path()).await.unwrap().is_empty());
        assert!(
            read_mods_dir(&dir.path().join("no-existe"))
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod props;
