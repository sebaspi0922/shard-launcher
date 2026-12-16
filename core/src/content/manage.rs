//! Contenido ya instalado: listar, activar/desactivar y quitar.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::types::ContentKind;
use super::{Content, SOURCE_UNKNOWN, load_index, update_index};
use crate::fsutil::blocking;
use crate::instance::LoaderKind;
use crate::paths::{safe_join, single_segment};
use crate::world::{DISABLED_DIR as DATAPACK_DISABLED_DIR, datapack_disabled_paths, datapack_off};
use crate::{Error, Result};

const DISABLED_SUFFIX: &str = ".disabled";

/// Un archivo de contenido de la instancia, mezcla de disco y `content.json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledContent {
    pub kind: ContentKind,
    /// Nombre sin `.disabled`; en los datapacks, `<mundo>/<archivo>` (una
    /// carpeta `x.disabled` o lo que hay en `.disabled/` va tal cual).
    pub file: String,
    /// Estado real en disco (manda sobre `content.json`).
    pub enabled: bool,
    /// `modrinth`, `curseforge` o `unknown`.
    pub source: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub version_id: Option<String>,
    pub version_number: Option<String>,
    pub sha1: Option<String>,
    pub url: Option<String>,
    pub size: u64,
    pub is_dir: bool,
    /// Está en `content.json`.
    pub tracked: bool,
    pub world: Option<String>,
}

/// Ruta del archivo activo (sin `.disabled`) de una entrada.
pub(crate) fn content_path(game_dir: &Path, kind: ContentKind, file: &str) -> Result<PathBuf> {
    match kind {
        ContentKind::Datapack => {
            let (world, name) = file
                .split_once('/')
                .ok_or_else(|| Error::InvalidPath(format!("datapack sin mundo: {file:?}")))?;
            Ok(game_dir
                .join("saves")
                .join(single_segment(world)?)
                .join("datapacks")
                .join(single_segment(name)?))
        }
        ContentKind::Modpack => Err(Error::InvalidInput(
            "un modpack no es un archivo de contenido".into(),
        )),
        other => {
            let folder = other.folder().expect("tiene carpeta");
            safe_join(&game_dir.join(folder), file)
        }
    }
}

pub(crate) fn disabled_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(DISABLED_SUFFIX);
    path.with_file_name(name)
}

/// Dónde puede estar desactivado `active`; el primero es donde se desactiva.
/// Los datapacks van a `datapacks/.disabled/`, como en Mundos: Minecraft
/// carga una carpeta `<nombre>.disabled`, así que esa forma no se escribe.
pub(crate) fn disabled_paths(kind: ContentKind, active: &Path) -> Vec<PathBuf> {
    match (
        kind,
        active.parent(),
        active.file_name().and_then(|n| n.to_str()),
    ) {
        (ContentKind::Datapack, Some(packs), Some(name)) => {
            datapack_disabled_paths(packs, name).to_vec()
        }
        _ => vec![disabled_path(active)],
    }
}

/// La copia desactivada de `active` que hay en disco, si la hay.
pub(crate) fn existing_off(kind: ContentKind, active: &Path) -> Option<PathBuf> {
    match (
        kind,
        active.parent(),
        active.file_name().and_then(|n| n.to_str()),
    ) {
        (ContentKind::Datapack, Some(packs), Some(name)) => datapack_off(packs, name),
        _ => Some(disabled_path(active)).filter(|p| p.symlink_metadata().is_ok()),
    }
}

/// Ruta real en disco según esté activo o no. Un datapack desactivado puede
/// estar en dos sitios: se mira cuál existe.
pub(crate) fn disk_path(
    game_dir: &Path,
    kind: ContentKind,
    file: &str,
    enabled: bool,
) -> Result<PathBuf> {
    let p = content_path(game_dir, kind, file)?;
    if enabled {
        return Ok(p);
    }
    Ok(existing_off(kind, &p).unwrap_or_else(|| disabled_paths(kind, &p).swap_remove(0)))
}

/// Entrada de la carpeta: ¿es contenido? Devuelve el nombre base y si está activo.
/// `off`: la carpeta es `datapacks/.disabled/` y todo lo que hay está desactivado.
pub(super) fn classify(
    kind: ContentKind,
    name: &str,
    is_dir: bool,
    off: bool,
) -> Option<(String, bool)> {
    if name.starts_with('.') || name.ends_with(".part") {
        return None;
    }
    // Datapacks: Minecraft carga una carpeta `x.disabled`, y en `.disabled/`
    // todo va con el nombre que tiene en disco.
    let literal = kind == ContentKind::Datapack && (is_dir || off);
    let (base, enabled) = match name.strip_suffix(DISABLED_SUFFIX) {
        Some(b) if !literal => (b, false),
        _ => (name, !off),
    };
    let ext = Path::new(base)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let ok = match kind {
        ContentKind::Mod => !is_dir && matches!(ext.as_deref(), Some("jar" | "zip" | "litemod")),
        ContentKind::ResourcePack | ContentKind::Datapack => {
            is_dir || ext.as_deref() == Some("zip")
        }
        // `.hshader`: shader packs de Horizon.
        ContentKind::Shader => is_dir || matches!(ext.as_deref(), Some("zip" | "hshader")),
        ContentKind::Modpack => false,
    };
    ok.then(|| (base.to_owned(), enabled))
}

struct DiskEntry {
    kind: ContentKind,
    file: String,
    enabled: bool,
    size: u64,
    is_dir: bool,
    world: Option<String>,
}

/// Lo escaneado hasta ahora, con un índice por (tipo, archivo) para los duplicados.
#[derive(Default)]
struct Scan {
    out: Vec<DiskEntry>,
    pos: HashMap<(&'static str, String), usize>,
}

/// `off`: como en [`classify`].
fn scan_dir(
    dir: &Path,
    kind: ContentKind,
    world: Option<&str>,
    off: bool,
    scan: &mut Scan,
) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        // Un `datapacks/.disabled` que no se puede leer (un archivo, sin
        // permiso) no tumba la lista de toda la instancia: cuenta como vacío.
        Err(_) if off => return Ok(()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Sigue los enlaces simbólicos, como antes (`metadata` y no `symlink_metadata`).
        let meta = match entry.file_type() {
            Ok(t) if !t.is_symlink() => entry.metadata(),
            _ => std::fs::metadata(entry.path()),
        };
        let Ok(meta) = meta else {
            continue;
        };
        let Some((base, enabled)) = classify(kind, &name, meta.is_dir(), off) else {
            continue;
        };
        let file = match world {
            Some(w) => format!("{w}/{base}"),
            None => base,
        };
        let size = if meta.is_dir() { 0 } else { meta.len() };
        // `a.jar` y `a.jar.disabled` a la vez: se queda el activo.
        match scan.pos.entry((kind.as_str(), file)) {
            Entry::Occupied(o) => {
                let prev = &mut scan.out[*o.get()];
                if enabled && !prev.enabled {
                    prev.enabled = true;
                    prev.size = size;
                    prev.is_dir = meta.is_dir();
                }
            }
            Entry::Vacant(v) => {
                let file = v.key().1.clone();
                v.insert(scan.out.len());
                scan.out.push(DiskEntry {
                    kind,
                    file,
                    enabled,
                    size,
                    is_dir: meta.is_dir(),
                    world: world.map(str::to_owned),
                });
            }
        }
    }
    Ok(())
}

/// Un solo salto al pool de bloqueo para todo el escaneo (antes, uno por archivo).
async fn scan_disk(game_dir: &Path) -> Result<Vec<DiskEntry>> {
    let game_dir = game_dir.to_path_buf();
    blocking(move || scan_disk_sync(&game_dir)).await
}

fn scan_disk_sync(game_dir: &Path) -> Result<Vec<DiskEntry>> {
    let mut scan = Scan::default();
    for kind in [
        ContentKind::Mod,
        ContentKind::ResourcePack,
        ContentKind::Shader,
    ] {
        let dir = game_dir.join(kind.folder().expect("tiene carpeta"));
        scan_dir(&dir, kind, None, false, &mut scan)?;
    }
    let saves = game_dir.join("saves");
    if let Ok(worlds) = std::fs::read_dir(&saves) {
        for w in worlds {
            let Ok(w) = w else { break };
            let name = w.file_name().to_string_lossy().into_owned();
            if single_segment(&name).is_err() || !w.path().is_dir() {
                continue;
            }
            let dir = w.path().join("datapacks");
            // Primero `.disabled/`: entre dos copias desactivadas gana esa, como en `disk_path`.
            let off = dir.join(DATAPACK_DISABLED_DIR);
            scan_dir(&off, ContentKind::Datapack, Some(&name), true, &mut scan)?;
            scan_dir(&dir, ContentKind::Datapack, Some(&name), false, &mut scan)?;
        }
    }
    Ok(scan.out)
}

/// Busca `query` (con o sin `.disabled`, con o sin prefijo `tipo/`) en la lista.
/// Primero tal cual: un datapack puede llamarse `x.disabled`.
pub(crate) fn resolve_one<'a>(
    list: &'a [InstalledContent],
    query: &str,
) -> Result<&'a InstalledContent> {
    let find = |q: &str| -> Vec<_> {
        list.iter()
            .filter(|c| c.file == q || format!("{}/{}", c.kind.as_str(), c.file) == q)
            .collect()
    };
    let mut q = query;
    let mut found = find(q);
    if let (true, Some(base)) = (found.is_empty(), query.strip_suffix(DISABLED_SUFFIX)) {
        q = base;
        found = find(q);
    }
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(Error::InvalidInput(format!(
            "no hay contenido llamado «{query}» en la instancia"
        ))),
        _ => Err(Error::InvalidInput(format!(
            "«{query}» es ambiguo: indica el tipo (p. ej. mod/{q})"
        ))),
    }
}

impl Content {
    /// Archivos de `mods/`, `resourcepacks/`, `shaderpacks/` y los datapacks de
    /// cada mundo, con la procedencia de `content.json` cuando la hay.
    ///
    /// En Horizon «activo» es solo el shader elegido: es para mostrar. Quien
    /// busca el archivo en disco usa [`Content::list_disk`].
    pub async fn list(&self, instance: &str) -> Result<Vec<InstalledContent>> {
        let inst = self.core.find_instance(instance).await?;
        let mut out = self.list_disk(&inst.id).await?;
        // Horizon carga un solo shader: «activo» es el elegido en horizon-graphics.txt.
        if inst.game.loader == LoaderKind::Horizon {
            let picked = self.core.horizon_shader(&inst).await?;
            for c in out.iter_mut().filter(|c| c.kind == ContentKind::Shader) {
                c.enabled = c.enabled && picked.as_deref() == Some(c.file.as_str());
            }
        }
        Ok(out)
    }

    /// Como [`Content::list`], pero `enabled` es el estado real del archivo en
    /// disco (con `x.zip` activo o `x.zip.disabled`), también en Horizon. Es lo
    /// que hay que usar para llegar al archivo con `disk_path`.
    pub(crate) async fn list_disk(&self, instance: &str) -> Result<Vec<InstalledContent>> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let index = load_index(&self.index_path(&inst.id)?).await?;
        let disk = scan_disk(&game_dir).await?;
        // Primera entrada por (tipo, archivo), como `ContentIndex::find`, sin recorrer la lista por cada archivo.
        let mut by_file: HashMap<(&str, &str), &super::ContentFile> =
            HashMap::with_capacity(index.files.len());
        for f in &index.files {
            by_file
                .entry((f.kind.as_str(), f.file.as_str()))
                .or_insert(f);
        }
        let mut out: Vec<InstalledContent> = disk
            .into_iter()
            .map(|d| {
                let entry = by_file.get(&(d.kind.as_str(), d.file.as_str())).copied();
                InstalledContent {
                    kind: d.kind,
                    enabled: d.enabled,
                    source: entry
                        .map(|e| e.source.clone())
                        .unwrap_or_else(|| SOURCE_UNKNOWN.into()),
                    project_id: entry.and_then(|e| e.project_id.clone()),
                    project_name: entry.and_then(|e| e.project_name.clone()),
                    version_id: entry.and_then(|e| e.version_id.clone()),
                    version_number: entry.and_then(|e| e.version_number.clone()),
                    sha1: entry.and_then(|e| e.sha1.clone()),
                    url: entry.and_then(|e| e.url.clone()),
                    size: d.size,
                    is_dir: d.is_dir,
                    tracked: entry.is_some(),
                    world: d.world,
                    file: d.file,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            (a.kind.as_str(), a.file.to_lowercase()).cmp(&(b.kind.as_str(), b.file.to_lowercase()))
        });
        Ok(out)
    }

    /// El archivo de contenido con ese nombre (o `tipo/nombre`).
    pub async fn find(&self, instance: &str, file: &str) -> Result<InstalledContent> {
        let list = self.list(instance).await?;
        resolve_one(&list, file).cloned()
    }

    /// Copia un archivo local (`.zip`, `.hshader`) a la carpeta de su tipo.
    /// Sin `kind`, `.hshader` es shader y `.zip` paquete de recursos.
    pub async fn add_file(
        &self,
        instance: &str,
        source: &Path,
        kind: Option<ContentKind>,
    ) -> Result<InstalledContent> {
        let inst = self.core.find_instance(instance).await?;
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::InvalidPath(format!("nombre no válido: {}", source.display())))?;
        let name = single_segment(name)?.to_owned();
        let kind = match kind {
            Some(k) => k,
            None if name.to_ascii_lowercase().ends_with(".hshader") => ContentKind::Shader,
            None => ContentKind::ResourcePack,
        };
        if !matches!(
            kind,
            ContentKind::ResourcePack | ContentKind::Shader | ContentKind::Mod
        ) || classify(kind, &name, false, false).is_none_or(|(_, enabled)| !enabled)
        {
            return Err(Error::InvalidInput(format!(
                "{name} no es un archivo de {}",
                kind.as_str()
            )));
        }
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let dest = content_path(&game_dir, kind, &name)?;
        for p in [&dest, &disabled_path(&dest)] {
            if tokio::fs::try_exists(p).await.unwrap_or(false) {
                return Err(Error::InvalidInput(format!("ya existe {name}")));
            }
        }
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| Error::io(dir, e))?;
        }
        tokio::fs::copy(source, &dest)
            .await
            .map_err(|e| Error::io(source, e))?;
        let list = self.list(&inst.id).await?;
        Ok(resolve_one(&list, &format!("{}/{name}", kind.as_str()))?.clone())
    }

    /// Activa o desactiva un archivo (`<f>` ↔ `<f>.disabled`).
    ///
    /// Excepción a propósito de la invariante «backup antes de tocar `mods/`»:
    /// no hace backup ni exige el juego cerrado. Es un renombrado reversible y
    /// sin pérdida de datos, y es la acción más frecuente: un backup completo
    /// (con mundos, varios GB) por clic llenaría el disco. Actualizar, instalar
    /// y los arreglos del doctor, que sí pueden perder datos, siguen haciéndolo.
    pub async fn set_enabled(
        &self,
        instance: &str,
        file: &str,
        enabled: bool,
    ) -> Result<InstalledContent> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let list = self.list(&inst.id).await?;
        let mut item = resolve_one(&list, file)?.clone();
        if item.enabled == enabled {
            return Ok(item);
        }
        if inst.game.loader == LoaderKind::Horizon && item.kind == ContentKind::Shader {
            return self
                .set_horizon_shader_enabled(&inst, &game_dir, item, enabled)
                .await;
        }
        let active = content_path(&game_dir, item.kind, &item.file)?;
        let (from, to, taken) = if enabled {
            let from = disk_path(&game_dir, item.kind, &item.file, false)?;
            let taken = Some(active.clone()).filter(|p| p.symlink_metadata().is_ok());
            (from, active, taken)
        } else {
            // Ninguna otra copia desactivada: no se pisa ni se duplica.
            let to = disabled_paths(item.kind, &active).swap_remove(0);
            let taken = existing_off(item.kind, &active);
            (active, to, taken)
        };
        if let Some(p) = taken {
            return Err(Error::InvalidInput(format!(
                "no se puede renombrar: ya existe {}",
                p.display()
            )));
        }
        if let Some(dir) = to.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| Error::io(dir, e))?;
        }
        tokio::fs::rename(&from, &to)
            .await
            .map_err(|e| Error::io(&from, e))?;
        item.enabled = enabled;
        let (kind, name) = (item.kind.as_str(), item.file.clone());
        update_index(&self.index_path(&inst.id)?, |idx| {
            if let Some(e) = idx
                .files
                .iter_mut()
                .find(|f| f.kind == kind && f.file == name)
            {
                e.enabled = enabled;
            }
            Ok(())
        })
        .await?;
        Ok(item)
    }

    /// Horizon: activar un shader es elegirlo (y sacarlo de `.disabled` si
    /// hace falta); desactivarlo deja la instancia sin shader.
    async fn set_horizon_shader_enabled(
        &self,
        inst: &crate::instance::Instance,
        game_dir: &Path,
        mut item: InstalledContent,
        enabled: bool,
    ) -> Result<InstalledContent> {
        if enabled {
            let active = content_path(game_dir, item.kind, &item.file)?;
            let disabled = disabled_path(&active);
            if !tokio::fs::try_exists(&active).await.unwrap_or(false)
                && tokio::fs::try_exists(&disabled).await.unwrap_or(false)
            {
                tokio::fs::rename(&disabled, &active)
                    .await
                    .map_err(|e| Error::io(&disabled, e))?;
            }
            self.core.set_horizon_shader(inst, Some(&item.file)).await?;
        } else {
            self.core.set_horizon_shader(inst, None).await?;
        }
        item.enabled = enabled;
        Ok(item)
    }

    /// Borra el archivo y su entrada de `content.json`.
    pub async fn remove(&self, instance: &str, file: &str) -> Result<InstalledContent> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let list = self.list_disk(&inst.id).await?;
        let item = resolve_one(&list, file)?.clone();
        let path = disk_path(&game_dir, item.kind, &item.file, item.enabled)?;
        let result = if item.is_dir {
            tokio::fs::remove_dir_all(&path).await
        } else {
            tokio::fs::remove_file(&path).await
        };
        result.map_err(|e| Error::io(&path, e))?;
        let (kind, name) = (item.kind.as_str(), item.file.clone());
        update_index(&self.index_path(&inst.id)?, |idx| {
            idx.remove(kind, &name);
            Ok(())
        })
        .await?;
        Ok(item)
    }
}
