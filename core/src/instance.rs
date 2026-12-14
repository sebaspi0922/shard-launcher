//! Instancias: `instances/<id>/{instance.json, content.json, icon.png, logs/, game/}`
//! (docs/arquitectura.md §4). Al borrar van a `trash/<id>__<epoch>/` durante 30 días.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{now_secs, read_json, write_json};
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub const INSTANCE_SCHEMA: u32 = 1;
pub const TRASH_RETENTION_SECS: i64 = 30 * 24 * 3600;
const TRASH_SEPARATOR: &str = "__";
/// Carpeta, dentro de la instancia en la papelera, con sus backups.
const TRASH_BACKUPS: &str = ".backups";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    LabyMod,
    Custom,
    /// Cliente Horizon (Rust); `loader_version` es el tag de la build.
    Horizon,
}

impl LoaderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LoaderKind::Vanilla => "vanilla",
            LoaderKind::Fabric => "fabric",
            LoaderKind::Quilt => "quilt",
            LoaderKind::Forge => "forge",
            LoaderKind::NeoForge => "neoforge",
            LoaderKind::LabyMod => "labymod",
            LoaderKind::Custom => "custom",
            LoaderKind::Horizon => "horizon",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "vanilla" => LoaderKind::Vanilla,
            "fabric" => LoaderKind::Fabric,
            "quilt" => LoaderKind::Quilt,
            "forge" => LoaderKind::Forge,
            "neoforge" => LoaderKind::NeoForge,
            "labymod" => LoaderKind::LabyMod,
            "custom" => LoaderKind::Custom,
            "horizon" => LoaderKind::Horizon,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameVersion {
    pub mc: String,
    pub loader: LoaderKind,
    #[serde(default)]
    pub loader_version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JavaSettings {
    /// Java concreta para esta instancia; `None` = automática.
    pub path: Option<PathBuf>,
    /// `None` = valor global.
    pub memory_mb: Option<u32>,
    /// `None` = argumentos globales; `Some(vec![])` = ninguno.
    pub jvm_args: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fullscreen: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    pub auto: bool,
    pub interval_hours: Option<u32>,
    pub max_count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedFrom {
    /// `roxy`, `dot-minecraft`, `prism`…
    pub kind: String,
    pub original_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub game: GameVersion,
    pub created_at: i64,
    #[serde(default)]
    pub last_played: Option<i64>,
    #[serde(default)]
    pub playtime_seconds: u64,
    #[serde(default)]
    pub java: JavaSettings,
    #[serde(default)]
    pub window: WindowSettings,
    #[serde(default)]
    pub backups: BackupSettings,
    #[serde(default)]
    pub dev_console: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ImportedFrom>,
}

/// Datos para crear una instancia.
#[derive(Debug, Clone)]
pub struct NewInstance {
    pub name: String,
    pub game: GameVersion,
}

/// Instancia en la papelera.
#[derive(Debug, Clone, Serialize)]
pub struct TrashedInstance {
    /// Nombre de la carpeta en `trash/`.
    pub trash_id: String,
    pub instance: Instance,
    pub deleted_at: i64,
}

/// Nombre → identificador de carpeta: minúsculas ASCII y guiones.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = deunicode_basic(c);
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut slug: String = out.trim_matches('-').chars().take(48).collect();
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "instancia".into()
    } else {
        slug
    }
}

/// Quita tildes de las letras latinas más comunes.
fn deunicode_basic(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => 'a',
        'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'Ó' | 'Ò' | 'Ö' | 'Ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => 'u',
        'ñ' | 'Ñ' => 'n',
        'ç' | 'Ç' => 'c',
        other => other,
    }
}

impl Instance {
    /// Memoria efectiva en MB.
    pub fn memory_mb(&self, default_mb: u32) -> u32 {
        self.java.memory_mb.unwrap_or(default_mb)
    }
}

impl Core {
    pub fn instance_dir(&self, id: &str) -> Result<PathBuf> {
        self.paths().instance_dir(id)
    }

    /// Directorio del juego (`--gameDir`).
    pub fn instance_game_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(self.instance_dir(id)?.join("game"))
    }

    pub async fn list_instances(&self) -> Result<Vec<Instance>> {
        let dir = self.paths().instances_dir();
        let mut out = Vec::new();
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(Error::io(&dir, e)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(&dir, e))? {
            let path = entry.path().join("instance.json");
            match read_json::<Instance>(&path).await {
                Ok(Some(mut i)) => {
                    // El id es el nombre de la carpeta, diga lo que diga el JSON
                    // (una carpeta copiada a mano trae el id de la original).
                    let Ok(folder) = entry.file_name().into_string() else {
                        tracing::warn!(path = %path.display(), "carpeta con nombre no UTF-8; se omite");
                        continue;
                    };
                    i.id = folder;
                    out.push(i);
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "instancia ilegible"),
            }
        }
        out.sort_by(|a, b| {
            b.last_played
                .cmp(&a.last_played)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(out)
    }

    /// El id de la instancia es el nombre real de su carpeta, no el que diga su
    /// `instance.json`. Con `Mismo` en un disco que no distingue mayúsculas se abre la
    /// carpeta `mismo` y el id es `mismo` (`find_instance` lo usa para no aceptar `Mismo`);
    /// en Linux `survival` y `SURVIVAL` son carpetas distintas y cada una es su id.
    pub async fn get_instance(&self, id: &str) -> Result<Instance> {
        let mut i: Instance = read_json(&self.instance_dir(id)?.join("instance.json"))
            .await?
            .ok_or_else(|| Error::InstanceNotFound(id.to_owned()))?;
        i.id = self.folder_name(id).await.unwrap_or_else(|| id.to_owned());
        Ok(i)
    }

    /// Nombre con el que está la carpeta de `id` en `instances/`: el idéntico si existe
    /// y si no el que solo difiere en mayúsculas (discos que no las distinguen).
    async fn folder_name(&self, id: &str) -> Option<String> {
        let mut entries = tokio::fs::read_dir(self.paths().instances_dir())
            .await
            .ok()?;
        let mut similar = None;
        while let Ok(Some(entry)) = entries.next_entry().await {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name == id {
                return Some(name);
            }
            if similar.is_none() && name.eq_ignore_ascii_case(id) {
                similar = Some(name);
            }
        }
        similar
    }

    /// Busca por id exacto, nombre (sin distinguir mayúsculas) o prefijo único de id.
    pub async fn find_instance(&self, query: &str) -> Result<Instance> {
        // En discos que no distinguen mayúsculas (Windows, macOS) `Mismo` abre
        // la carpeta de `mismo`: solo cuenta como id si coincide tal cual.
        if single_segment(query).is_ok()
            && let Ok(i) = self.get_instance(query).await
            && i.id == query
        {
            return Ok(i);
        }
        let all = self.list_instances().await?;
        let by_name: Vec<_> = all
            .iter()
            .filter(|i| i.name.eq_ignore_ascii_case(query))
            .collect();
        let matches = if by_name.is_empty() {
            all.iter().filter(|i| i.id.starts_with(query)).collect()
        } else {
            by_name
        };
        match matches.as_slice() {
            [] => Err(Error::InstanceNotFound(query.to_owned())),
            [one] => Ok((*one).clone()),
            many => Err(Error::AmbiguousInstance {
                query: query.to_owned(),
                candidates: many.iter().map(|i| i.id.clone()).collect(),
            }),
        }
    }

    /// Id libre a partir de un nombre (`slug`, `slug-2`…).
    /// Id libre a partir de un nombre (`slug`, `slug-2`…). Un id está ocupado si
    /// existe su instancia o su carpeta de backups (para no heredar backups ajenos).
    pub async fn unique_instance_id(&self, name: &str) -> Result<String> {
        self.free_id(&slugify(name), 1).await
    }

    async fn free_id(&self, base: &str, mut n: u32) -> Result<String> {
        loop {
            let candidate = if n <= 1 {
                base.to_owned()
            } else {
                format!("{base}-{n}")
            };
            // Un error al mirar (permisos, E/S) se devuelve: contarlo como
            // «ocupado» hacía que el bucle no terminara nunca.
            let dir = self.instance_dir(&candidate)?;
            let backups = self.paths().backups_dir().join(&candidate);
            let taken = tokio::fs::try_exists(&dir).await.map_err(|e| Error::io(&dir, e))?
                || tokio::fs::try_exists(&backups).await.map_err(|e| Error::io(&backups, e))?;
            if !taken {
                return Ok(candidate);
            }
            n = n.max(1) + 1;
        }
    }

    /// Reserva un id creando su carpeta (atómico: dos creaciones a la vez no comparten carpeta).
    async fn reserve_instance_id(&self, name: &str) -> Result<String> {
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        let base = slugify(name);
        let mut n = 1;
        loop {
            let candidate = self.free_id(&base, n).await?;
            let dir = self.instance_dir(&candidate)?;
            match tokio::fs::create_dir(&dir).await {
                Ok(()) => return Ok(candidate),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    n = candidate
                        .rsplit_once('-')
                        .and_then(|(_, k)| k.parse::<u32>().ok())
                        .unwrap_or(1)
                        + 1;
                }
                Err(e) => return Err(Error::io(&dir, e)),
            }
        }
    }

    pub async fn create_instance(&self, new: NewInstance) -> Result<Instance> {
        let name = new.name.trim();
        if name.is_empty() {
            return Err(Error::InvalidInput("el nombre no puede estar vacío".into()));
        }
        if new.game.loader == LoaderKind::Horizon {
            // Una instancia Horizon apunta siempre a una build instalada.
            let tag = new.game.loader_version.as_deref().ok_or_else(|| {
                Error::InvalidInput(
                    "una instancia Horizon necesita la build: usa `shard horizon create`".into(),
                )
            })?;
            self.horizon_build(tag).await?;
        }
        let id = self.reserve_instance_id(name).await?;
        let instance = Instance {
            schema: INSTANCE_SCHEMA,
            id: id.clone(),
            name: name.to_owned(),
            game: new.game,
            created_at: now_secs(),
            last_played: None,
            playtime_seconds: 0,
            java: JavaSettings::default(),
            window: WindowSettings::default(),
            backups: BackupSettings::default(),
            dev_console: false,
            imported_from: None,
        };
        let game_dir = self.instance_game_dir(&id)?;
        tokio::fs::create_dir_all(&game_dir)
            .await
            .map_err(|e| Error::io(&game_dir, e))?;
        self.save_instance(&instance).await?;
        Ok(instance)
    }

    pub async fn save_instance(&self, instance: &Instance) -> Result<()> {
        write_json(
            &self.instance_dir(&instance.id)?.join("instance.json"),
            instance,
        )
        .await
    }

    /// Lee, modifica y guarda una instancia.
    pub async fn update_instance(
        &self,
        id: &str,
        f: impl FnOnce(&mut Instance),
    ) -> Result<Instance> {
        let _guard = self.inner.instances_lock.lock().await;
        let mut instance = self.get_instance(id).await?;
        // `get_instance` ya devuelve el id de la carpeta (en discos que no distinguen
        // mayúsculas `Survival` abre `survival`); `f` no lo cambia.
        let id_carpeta = instance.id.clone();
        f(&mut instance);
        instance.id = id_carpeta;
        instance.schema = INSTANCE_SCHEMA;
        self.save_instance(&instance).await?;
        Ok(instance)
    }

    /// Suma una sesión de juego al contador.
    pub async fn record_play_session(&self, id: &str, seconds: u64) -> Result<Instance> {
        self.update_instance(id, |i| {
            i.playtime_seconds += seconds;
            i.last_played = Some(now_secs());
        })
        .await
    }

    /// Manda la instancia a la papelera.
    /// Sus backups van con ella (`trash/<trash_id>/.backups`).
    pub async fn delete_instance(&self, id: &str) -> Result<TrashedInstance> {
        let instance = self.get_instance(id).await?;
        self.ensure_instance_stopped(id).await?;
        let now = now_secs();
        let trash = self.paths().trash_dir();
        tokio::fs::create_dir_all(&trash)
            .await
            .map_err(|e| Error::io(&trash, e))?;
        let from = self.instance_dir(id)?;
        // El JSON de la papelera lleva el id de la carpeta (el de una copia a mano
        // trae el de la original) para que `restore_instance` la devuelva con el suyo.
        // Se escribe antes de mover: si falla, no se movió nada.
        write_json(&from.join("instance.json"), &instance).await?;
        // Borrar el mismo id dos veces en el mismo segundo choca en el nombre: se numera
        // (`<id>-2__<epoch>`). La fecha sigue al final y `instance.json` guarda el id real.
        let mut trash_id = format!("{id}{TRASH_SEPARATOR}{now}");
        let mut n = 1;
        // Si no se puede comprobar el nombre (permisos, E/S) se devuelve el error: tratarlo
        // como ocupado dejaría el bucle girando para siempre.
        while tokio::fs::try_exists(trash.join(&trash_id))
            .await
            .map_err(|e| Error::io(&trash, e))?
        {
            n += 1;
            trash_id = format!("{id}-{n}{TRASH_SEPARATOR}{now}");
        }
        let to = trash.join(&trash_id);
        tokio::fs::rename(&from, &to)
            .await
            .map_err(|e| Error::io(&from, e))?;
        let backups = self.paths().backups_dir().join(single_segment(id)?);
        if tokio::fs::try_exists(&backups).await.unwrap_or(false) {
            tokio::fs::rename(&backups, to.join(TRASH_BACKUPS))
                .await
                .map_err(|e| Error::io(&backups, e))?;
        }
        Ok(TrashedInstance {
            trash_id,
            instance,
            deleted_at: now,
        })
    }

    pub async fn list_trash(&self) -> Result<Vec<TrashedInstance>> {
        let dir = self.paths().trash_dir();
        let mut out = Vec::new();
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(Error::io(&dir, e)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(&dir, e))? {
            let trash_id = entry.file_name().to_string_lossy().into_owned();
            let Some(deleted_at) = trash_deleted_at(&trash_id) else {
                continue;
            };
            if let Ok(Some(instance)) =
                read_json::<Instance>(&entry.path().join("instance.json")).await
            {
                out.push(TrashedInstance {
                    trash_id,
                    instance,
                    deleted_at,
                });
            }
        }
        out.sort_by_key(|t| std::cmp::Reverse(t.deleted_at));
        Ok(out)
    }

    /// Recupera una instancia de la papelera (con otro id si el original está ocupado).
    pub async fn restore_instance(&self, trash_id: &str) -> Result<Instance> {
        let from = self.paths().trash_dir().join(single_segment(trash_id)?);
        let instance: Instance = read_json(&from.join("instance.json"))
            .await?
            .ok_or_else(|| Error::InstanceNotFound(trash_id.to_owned()))?;
        // Ocupado también si hay backups con ese id (huérfanos): la instancia no los hereda.
        let carpeta = self.instance_dir(&instance.id)?;
        let backups = self
            .paths()
            .backups_dir()
            .join(single_segment(&instance.id)?);
        let ocupado = tokio::fs::try_exists(&carpeta).await.unwrap_or(true)
            || tokio::fs::try_exists(&backups).await.unwrap_or(true);
        let id = if ocupado {
            self.unique_instance_id(&instance.id).await?
        } else {
            instance.id.clone()
        };
        let to = self.instance_dir(&id)?;
        tokio::fs::create_dir_all(self.paths().instances_dir())
            .await
            .map_err(|e| Error::io(self.paths().instances_dir(), e))?;
        tokio::fs::rename(&from, &to)
            .await
            .map_err(|e| Error::io(&from, e))?;
        // Si algo falla después, se deshace todo: la instancia vuelve a la papelera
        // en vez de quedar restaurada a medias (carpeta aquí y backups allí).
        match self.terminar_restauracion(&to, &id, instance).await {
            Ok(instance) => Ok(instance),
            Err(e) => {
                if let Err(undo) = tokio::fs::rename(&to, &from).await {
                    tracing::warn!(error = %undo, "no se pudo devolver la instancia a la papelera");
                }
                Err(e)
            }
        }
    }

    /// Mueve los backups de una instancia ya restaurada en `to` y guarda su id nuevo.
    /// Si falla, deja la papelera como estaba salvo la carpeta (la deshace quien llama).
    async fn terminar_restauracion(
        &self,
        to: &Path,
        id: &str,
        mut instance: Instance,
    ) -> Result<Instance> {
        let trashed_backups = to.join(TRASH_BACKUPS);
        let mut dest = None;
        if tokio::fs::try_exists(&trashed_backups)
            .await
            .unwrap_or(false)
        {
            let d = self.paths().backups_dir().join(single_segment(id)?);
            tokio::fs::create_dir_all(self.paths().backups_dir())
                .await
                .map_err(|e| Error::io(self.paths().backups_dir(), e))?;
            tokio::fs::rename(&trashed_backups, &d)
                .await
                .map_err(|e| Error::io(&trashed_backups, e))?;
            dest = Some(d);
        }
        instance.id = id.to_owned();
        if let Err(e) = self.save_instance(&instance).await {
            if let Some(d) = dest
                && let Err(undo) = tokio::fs::rename(&d, &trashed_backups).await
            {
                tracing::warn!(error = %undo, "no se pudieron devolver los backups a la papelera");
            }
            return Err(e);
        }
        Ok(instance)
    }

    /// Borra definitivamente una instancia de la papelera.
    pub async fn purge_instance(&self, trash_id: &str) -> Result<()> {
        let dir = self.paths().trash_dir().join(single_segment(trash_id)?);
        tokio::fs::remove_dir_all(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))
    }

    /// Borra lo que lleve más de 30 días en la papelera. Devuelve cuántas.
    ///
    /// Mira las carpetas, no `list_trash`: una entrada con `instance.json` ilegible no se
    /// lista (no se puede mostrar ni recuperar), pero su nombre `<id>__<epoch>` prueba que la
    /// puso ahí `delete_instance` y cuándo, así que caduca igual. Lo que no tenga ese nombre
    /// no se sabe de dónde salió y no se toca.
    ///
    /// Pendiente: todavía no la llama nadie fuera de los tests, así que hoy la papelera no
    /// caduca sola. Falta conectarla (al arrancar el Core o la app).
    pub async fn purge_expired_trash(&self) -> Result<usize> {
        let dir = self.paths().trash_dir();
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(Error::io(&dir, e)),
        };
        let now = now_secs();
        let mut n = 0;
        while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(&dir, e))? {
            let trash_id = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().await.is_ok_and(|t| t.is_dir());
            if is_dir
                && trash_deleted_at(&trash_id).is_some_and(|t| now - t >= TRASH_RETENTION_SECS)
            {
                self.purge_instance(&trash_id).await?;
                n += 1;
            }
        }
        Ok(n)
    }
}

/// Fecha de borrado que lleva el nombre de una carpeta de la papelera (`<id>__<epoch>`).
fn trash_deleted_at(trash_id: &str) -> Option<i64> {
    trash_id
        .rsplit_once(TRASH_SEPARATOR)
        .and_then(|(_, t)| t.parse::<i64>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;
    use crate::secrets::MemoryStore;
    use std::sync::Arc;

    #[test]
    fn slugs() {
        assert_eq!(slugify("Fabulously Optimized"), "fabulously-optimized");
        assert_eq!(slugify("  Técnico   ñandú!! "), "tecnico-nandu");
        assert_eq!(slugify("¿?"), "instancia");
        assert_eq!(slugify(&"a".repeat(100)).len(), 48);
    }

    async fn core(dir: &std::path::Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap()
    }

    fn fabric() -> GameVersion {
        GameVersion {
            mc: "26.2".into(),
            loader: LoaderKind::Fabric,
            loader_version: Some("0.19.3".into()),
        }
    }

    #[tokio::test]
    async fn ciclo_de_vida() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Mi mundo".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let b = core
            .create_instance(NewInstance {
                name: "mi MUNDO".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        assert_eq!(a.id, "mi-mundo");
        assert_eq!(b.id, "mi-mundo-2");
        assert!(core.instance_game_dir(&a.id).unwrap().is_dir());
        assert_eq!(core.list_instances().await.unwrap().len(), 2);
        assert_eq!(
            core.find_instance("mi-mundo-2").await.unwrap().id,
            "mi-mundo-2"
        );
        match core.find_instance("mi mundo").await {
            Err(Error::AmbiguousInstance { candidates, .. }) => {
                assert_eq!(candidates.len(), 2);
                assert!(candidates.contains(&"mi-mundo".to_owned()));
                assert!(candidates.contains(&"mi-mundo-2".to_owned()));
            }
            other => panic!("se esperaba ambigua: {other:?}"),
        }
        // Prefijo de id compartido por las dos: también ambiguo.
        assert!(matches!(
            core.find_instance("mi-mun").await,
            Err(Error::AmbiguousInstance { .. })
        ));
        assert!(matches!(
            core.find_instance("nada").await,
            Err(Error::InstanceNotFound(_))
        ));

        let a = core.record_play_session(&a.id, 120).await.unwrap();
        assert_eq!(a.playtime_seconds, 120);
        assert!(a.last_played.is_some());
        assert_eq!(core.list_instances().await.unwrap()[0].id, "mi-mundo");

        let t = core.delete_instance("mi-mundo").await.unwrap();
        assert_eq!(core.list_instances().await.unwrap().len(), 1);
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
        // Mientras, otra instancia ocupa el id.
        core.create_instance(NewInstance {
            name: "Mi mundo".into(),
            game: fabric(),
        })
        .await
        .unwrap();
        let restored = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(restored.id, "mi-mundo-3");
        assert_eq!(restored.playtime_seconds, 120);
        assert!(core.list_trash().await.unwrap().is_empty());

        let t = core.delete_instance("mi-mundo-2").await.unwrap();
        assert_eq!(core.purge_expired_trash().await.unwrap(), 0);
        core.purge_instance(&t.trash_id).await.unwrap();
        assert!(core.list_trash().await.unwrap().is_empty());
        assert!(core.get_instance("../x").await.is_err());
    }

    #[tokio::test]
    async fn backups_acompanan_a_la_instancia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();

        let t = core.delete_instance(&a.id).await.unwrap();
        assert!(!backups.exists());
        // Una instancia nueva con el mismo nombre no hereda nada.
        let b = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        assert_eq!(b.id, "survival");
        assert!(!core.paths().backups_dir().join("survival").exists());

        // Al recuperarla cambia de id y sus backups la siguen.
        let restored = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(restored.id, "survival-2");
        assert!(
            core.paths()
                .backups_dir()
                .join("survival-2/backup-1.zip")
                .exists()
        );

        // Un id con backups huérfanos no se reutiliza.
        std::fs::create_dir_all(core.paths().backups_dir().join("otra")).unwrap();
        let c = core
            .create_instance(NewInstance {
                name: "Otra".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        assert_eq!(c.id, "otra-2");
    }

    #[tokio::test]
    async fn creaciones_simultaneas_no_comparten_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let core = core.clone();
            tasks.push(tokio::spawn(async move {
                core.create_instance(NewInstance {
                    name: "Pack".into(),
                    game: fabric(),
                })
                .await
                .unwrap()
                .id
            }));
        }
        let mut ids = Vec::new();
        for t in tasks {
            ids.push(t.await.unwrap());
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 6, "{ids:?}");
    }

    async fn nueva(core: &Core, name: &str) -> Instance {
        core.create_instance(NewInstance {
            name: name.into(),
            game: fabric(),
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn purga_lo_caducado_y_deja_lo_reciente() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let vieja = nueva(&core, "Vieja").await;
        let reciente = nueva(&core, "Reciente").await;
        let t = core.delete_instance(&vieja.id).await.unwrap();
        core.delete_instance(&reciente.id).await.unwrap();
        // Se borró hace más de 30 días: la fecha va en el nombre de la carpeta.
        let trash = core.paths().trash_dir();
        let caducada = trash.join(format!("{}__{}", vieja.id, now_secs() - TRASH_RETENTION_SECS));
        std::fs::rename(trash.join(&t.trash_id), &caducada).unwrap();

        assert_eq!(core.purge_expired_trash().await.unwrap(), 1);
        assert!(!caducada.exists());
        let quedan = core.list_trash().await.unwrap();
        assert_eq!(quedan.len(), 1);
        assert_eq!(quedan[0].instance.id, reciente.id);
        assert_eq!(core.purge_expired_trash().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn recuperar_devuelve_instancia_y_backups() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Creativo").await;
        let game = core.instance_game_dir(&a.id).unwrap();
        std::fs::write(game.join("options.txt"), "fov:90").unwrap();
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();

        let t = core.delete_instance(&a.id).await.unwrap();
        assert!(core.paths().trash_dir().join(&t.trash_id).join(".backups/backup-1.zip").exists());
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, a.id);
        assert_eq!(std::fs::read_to_string(game.join("options.txt")).unwrap(), "fov:90");
        assert_eq!(std::fs::read_to_string(backups.join("backup-1.zip")).unwrap(), "zip");
        assert!(!core.instance_dir(&a.id).unwrap().join(".backups").exists());
        assert!(core.list_trash().await.unwrap().is_empty());
        assert_eq!(core.get_instance(&a.id).await.unwrap().id, a.id);
    }

    #[tokio::test]
    async fn recuperar_con_id_ocupado_no_toca_los_backups_del_otro() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Hardcore").await;
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("viejo.zip"), "viejo").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();

        let b = nueva(&core, "Hardcore").await;
        assert_eq!(b.id, a.id);
        std::fs::create_dir_all(backups.join(&b.id)).unwrap();
        std::fs::write(backups.join(&b.id).join("nuevo.zip"), "nuevo").unwrap();

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "hardcore-2");
        assert_eq!(core.get_instance("hardcore-2").await.unwrap().id, "hardcore-2");
        assert_eq!(std::fs::read_to_string(backups.join("hardcore-2/viejo.zip")).unwrap(), "viejo");
        assert_eq!(std::fs::read_to_string(backups.join("hardcore/nuevo.zip")).unwrap(), "nuevo");
        assert!(!backups.join("hardcore/viejo.zip").exists());
    }

    #[tokio::test]
    async fn borrar_recuperar_y_borrar_en_el_mismo_segundo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Rapida").await;
        std::fs::write(core.instance_game_dir(&a.id).unwrap().join("mundo.dat"), "1").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        core.restore_instance(&t.trash_id).await.unwrap();
        let t2 = core.delete_instance(&a.id).await.unwrap();
        let papelera = core.list_trash().await.unwrap();
        assert_eq!(papelera.len(), 1);
        assert_eq!(papelera[0].trash_id, t2.trash_id);
        let dat = core.paths().trash_dir().join(&t2.trash_id).join("game/mundo.dat");
        assert_eq!(std::fs::read_to_string(dat).unwrap(), "1");
    }

    #[tokio::test]
    async fn borrar_el_mismo_id_dos_veces_en_el_mismo_segundo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Doble").await;
        std::fs::write(core.instance_game_dir(&a.id).unwrap().join("mundo.dat"), "primera").unwrap();
        core.delete_instance(&a.id).await.unwrap();
        // Ocupa en la papelera los nombres de los próximos segundos para que el choque
        // sea seguro aunque el reloj avance durante el test.
        let trash = core.paths().trash_dir();
        let ahora = now_secs();
        for s in ahora..ahora + 5 {
            let d = trash.join(format!("{}__{s}", a.id));
            if !d.exists() {
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("ocupada"), "x").unwrap();
            }
        }
        let b = nueva(&core, "Doble").await;
        assert_eq!(b.id, a.id);
        std::fs::write(core.instance_game_dir(&b.id).unwrap().join("mundo.dat"), "segunda").unwrap();

        let t = core.delete_instance(&b.id).await.unwrap();
        let dat = trash.join(&t.trash_id).join("game/mundo.dat");
        assert_eq!(std::fs::read_to_string(dat).unwrap(), "segunda");
        let mut datos: Vec<String> = core
            .list_trash()
            .await
            .unwrap()
            .iter()
            .map(|t| std::fs::read_to_string(trash.join(&t.trash_id).join("game/mundo.dat")).unwrap())
            .collect();
        datos.sort();
        assert_eq!(datos, ["primera", "segunda"]);
        // Las carpetas que ocupaban el nombre siguen intactas.
        for s in ahora..ahora + 5 {
            let d = trash.join(format!("{}__{s}", a.id));
            assert!(d.exists());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn borrar_con_papelera_inaccesible_falla_sin_colgarse() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Bloqueada").await;
        let trash = core.paths().trash_dir();
        std::fs::create_dir_all(&trash).unwrap();
        // Sin permiso de paso no se puede comprobar si un nombre está libre.
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o600)).unwrap();
        let r = tokio::time::timeout(std::time::Duration::from_secs(5), core.delete_instance(&a.id)).await;
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.expect("delete_instance se colgó").is_err());
        // La instancia sigue donde estaba.
        assert_eq!(core.get_instance(&a.id).await.unwrap().id, a.id);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn id_libre_con_instancias_inaccesibles_falla_sin_colgarse() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let instances = core.paths().instances_dir();
        std::fs::create_dir_all(&instances).unwrap();
        // Sin permiso de paso no se puede comprobar si un id está libre.
        std::fs::set_permissions(&instances, std::fs::Permissions::from_mode(0o600)).unwrap();
        let r = tokio::time::timeout(std::time::Duration::from_secs(5), core.unique_instance_id("Bloqueada")).await;
        std::fs::set_permissions(&instances, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.expect("unique_instance_id se colgó").is_err());
    }

    #[tokio::test]
    async fn papelera_con_instance_json_corrupto() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let trash = core.paths().trash_dir();
        let caducada = trash.join("rota__0");
        let reciente = trash.join(format!("rota-2__{}", now_secs()));
        let sin_fecha = trash.join("algo-del-usuario");
        let viejo_sin_fecha = trash.join("otra__no-es-fecha");
        for d in [&caducada, &reciente, &sin_fecha, &viejo_sin_fecha] {
            std::fs::create_dir_all(d.join("game")).unwrap();
            std::fs::write(d.join("instance.json"), "{ no es json").unwrap();
            std::fs::write(d.join("game/mundo.dat"), "datos").unwrap();
        }
        // Sin instance.json legible no se puede mostrar ni recuperar.
        assert!(core.list_trash().await.unwrap().is_empty());
        assert!(core.restore_instance("rota__0").await.is_err());
        // Pero la fecha del nombre basta para purgarla cuando caduca.
        assert_eq!(core.purge_expired_trash().await.unwrap(), 1);
        assert!(!caducada.exists());
        assert!(reciente.join("game/mundo.dat").exists());
        assert!(sin_fecha.join("game/mundo.dat").exists());
        assert!(viejo_sin_fecha.join("game/mundo.dat").exists());
    }

    // --- Invariante: el id de cada instancia es el nombre de su carpeta y no se repite ---

    fn copiar_carpeta(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let dest = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copiar_carpeta(&e.path(), &dest);
            } else {
                std::fs::copy(e.path(), dest).unwrap();
            }
        }
    }

    /// Nombres de las carpetas de `instances/` que tienen `instance.json`.
    fn carpetas(core: &Core) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(core.paths().instances_dir())
            .map(|rd| {
                rd.map(|e| e.unwrap())
                    .filter(|e| e.path().join("instance.json").is_file())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }

    /// El id de cada instancia listada es el de su carpeta, sin repetidos,
    /// `get_instance` devuelve la misma y es un id válido. Que `survival` y
    /// `SURVIVAL` sean dos instancias solo lo permiten los discos que distinguen
    /// mayúsculas; en los demás ni siquiera pueden existir las dos carpetas.
    async fn comprobar_ids(core: &Core) {
        let listadas = core.list_instances().await.unwrap();
        let mut ids: Vec<String> = listadas.iter().map(|i| i.id.clone()).collect();
        ids.sort();
        assert_eq!(
            ids,
            carpetas(core),
            "ids listados distintos de las carpetas"
        );
        let mut unicos = ids.clone();
        unicos.dedup();
        assert_eq!(unicos.len(), ids.len(), "ids repetidos: {ids:?}");
        for i in &listadas {
            assert!(single_segment(&i.id).is_ok());
            assert!(
                slugify(&i.id).eq_ignore_ascii_case(&i.id),
                "id que no es un slug"
            );
            let otra = core.get_instance(&i.id).await.unwrap();
            assert_eq!(otra.id, i.id);
            assert_eq!(otra.name, i.name);
            assert_eq!(core.find_instance(&i.id).await.unwrap().id, i.id);
        }
    }

    #[tokio::test]
    async fn carpeta_copiada_a_mano_tiene_su_propio_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));

        comprobar_ids(&core).await;
        let copia = core.get_instance("survival-copia").await.unwrap();
        assert_eq!(copia.id, "survival-copia");
        assert_eq!(copia.name, "Survival");
        // Borrar la copia no toca la original.
        core.delete_instance("survival-copia").await.unwrap();
        assert!(instances.join("survival/instance.json").is_file());
        assert!(!instances.join("survival-copia").exists());
        comprobar_ids(&core).await;
    }

    /// Una copia hecha a mano se restaura con el id de su carpeta, no con el de la
    /// original que trae su `instance.json`, y sus backups van con ella.
    #[tokio::test]
    async fn copia_a_mano_se_restaura_con_su_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join("survival-copia")).unwrap();
        std::fs::write(backups.join("survival-copia/b.zip"), "zip").unwrap();

        let t = core.delete_instance("survival-copia").await.unwrap();
        assert_eq!(t.instance.id, "survival-copia");
        // Lo que se lee de la papelera ya trae el id de la carpeta.
        let en_papelera = core.list_trash().await.unwrap();
        assert_eq!(en_papelera[0].instance.id, "survival-copia");

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "survival-copia");
        assert!(instances.join("survival-copia/instance.json").is_file());
        assert!(backups.join("survival-copia/b.zip").is_file());
        assert!(!backups.join("survival").exists());
        comprobar_ids(&core).await;
    }

    /// Un fallo al mover los backups deja todo en la papelera, sin restauración a medias.
    #[cfg(unix)]
    #[tokio::test]
    async fn restauracion_que_falla_no_deja_nada_a_medias() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let make = |name: &str| NewInstance {
            name: name.into(),
            game: fabric(),
        };
        let a = core.create_instance(make("Mundo")).await.unwrap();
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("b.zip"), "zip").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        // El id original se ocupa: al restaurar toca `mundo-2` y hay que mover los backups.
        core.create_instance(make("Mundo")).await.unwrap();
        std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o555)).unwrap();
        let r = core.restore_instance(&t.trash_id).await;
        std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o755)).unwrap();
        if r.is_ok() {
            return; // Con root los permisos no frenan el rename.
        }
        // Sigue en la papelera y no hay carpeta `mundo-2`.
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
        assert_eq!(carpetas(&core), ["mundo"]);
        comprobar_ids(&core).await;
        // Y con los permisos de vuelta se restaura entera.
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "mundo-2");
        assert!(backups.join("mundo-2/b.zip").is_file());
        assert!(core.list_trash().await.unwrap().is_empty());
        comprobar_ids(&core).await;
    }

    /// En discos que distinguen mayúsculas `survival` y `SURVIVAL` son dos instancias:
    /// cada una es su id y listar, buscar, respaldar y borrar actúan sobre la suya.
    #[tokio::test]
    async fn carpetas_con_otras_mayusculas_son_otras_instancias() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        if instances.join("SURVIVAL").exists() {
            return; // Disco que no distingue mayúsculas (Windows, macOS): no caben las dos.
        }
        copiar_carpeta(&instances.join(&a.id), &instances.join("SURVIVAL"));

        assert_eq!(core.get_instance("SURVIVAL").await.unwrap().id, "SURVIVAL");
        assert_eq!(core.get_instance("survival").await.unwrap().id, "survival");
        assert_eq!(core.find_instance("SURVIVAL").await.unwrap().id, "SURVIVAL");
        assert_eq!(core.find_instance("survival").await.unwrap().id, "survival");
        comprobar_ids(&core).await;

        // El backup de una no cae en la carpeta de la otra.
        core.create_backup("SURVIVAL", Default::default())
            .await
            .unwrap();
        let backups = core.paths().backups_dir();
        assert!(backups.join("SURVIVAL").is_dir());
        assert!(!backups.join("survival").exists());
        assert_eq!(core.list_backups("SURVIVAL").await.unwrap().len(), 1);
        assert!(core.list_backups("survival").await.unwrap().is_empty());

        // Borrar una deja la otra, con sus backups.
        let t = core.delete_instance("SURVIVAL").await.unwrap();
        assert_eq!(t.instance.id, "SURVIVAL");
        assert_eq!(carpetas(&core), ["survival"]);
        comprobar_ids(&core).await;
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "SURVIVAL");
        assert!(backups.join("SURVIVAL").is_dir());
        assert_eq!(carpetas(&core), ["SURVIVAL", "survival"]);
    }

    /// En discos que no distinguen mayúsculas (Windows, macOS) `update_instance("SURVIVAL")`
    /// abre la carpeta `survival`: lo guardado y lo devuelto llevan el id de la carpeta.
    /// En Linux `SURVIVAL` no existe y no hay nada que comprobar.
    #[tokio::test]
    async fn actualizar_con_otras_mayusculas_conserva_el_id_de_la_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        if !instances.join("SURVIVAL").exists() {
            return; // Disco que distingue mayúsculas: `SURVIVAL` no es esa carpeta.
        }
        let u = core
            .update_instance("SURVIVAL", |i| i.name = "Otro".into())
            .await
            .unwrap();
        assert_eq!(u.id, "survival");
        let p = core.record_play_session("SURVIVAL", 5).await.unwrap();
        assert_eq!(p.id, "survival");
        assert_eq!(p.playtime_seconds, 5);
        assert_eq!(carpetas(&core), ["survival"]);
        assert_eq!(core.get_instance("survival").await.unwrap().name, "Otro");
        comprobar_ids(&core).await;
    }

    /// Si no se puede borrar (carpeta de solo lectura: no se puede ni escribir su JSON ni
    /// moverla), todo queda donde estaba: nada en la papelera, ninguna carpeta a medias.
    #[cfg(unix)]
    #[tokio::test]
    async fn borrar_una_carpeta_de_solo_lectura_no_deja_nada_a_medias() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let copia = instances.join("survival-copia");
        std::fs::set_permissions(&copia, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(copia.join("sonda"), "x").is_ok() {
            std::fs::set_permissions(&copia, std::fs::Permissions::from_mode(0o755)).unwrap();
            return; // Con root los permisos no frenan la escritura.
        }
        let r = core.delete_instance("survival-copia").await;
        std::fs::set_permissions(&copia, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.is_err(), "borró una carpeta que no se podía tocar");
        assert!(core.list_trash().await.unwrap().is_empty());
        assert_eq!(carpetas(&core), ["survival", "survival-copia"]);
        comprobar_ids(&core).await;
        // Con los permisos de vuelta se borra y se restaura con su id.
        let t = core.delete_instance("survival-copia").await.unwrap();
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "survival-copia");
    }

    /// Con el id libre pero backups huérfanos con ese nombre, se restaura con otro id
    /// en vez de fallar o heredarlos.
    #[tokio::test]
    async fn restaurar_con_backups_huerfanos_toma_otro_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Mundo").await;
        let t = core.delete_instance(&a.id).await.unwrap();
        let huerfanos = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&huerfanos).unwrap();
        std::fs::write(huerfanos.join("ajeno.zip"), "zip").unwrap();

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "mundo-2");
        assert!(huerfanos.join("ajeno.zip").is_file());
        assert!(!core.paths().backups_dir().join("mundo-2").exists());
        assert!(core.list_trash().await.unwrap().is_empty());
        comprobar_ids(&core).await;
    }

    /// Una carpeta con nombre que no es UTF-8 no puede ser un id: no se lista.
    #[cfg(unix)]
    #[tokio::test]
    async fn carpeta_con_nombre_no_utf8_no_se_lista() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Normal".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        let rara = instances.join(std::ffi::OsStr::from_bytes(b"rara-\xff"));
        if std::fs::create_dir(&rara).is_err() {
            return; // El sistema de archivos no admite nombres que no sean UTF-8.
        }
        std::fs::copy(
            instances.join(&a.id).join("instance.json"),
            rara.join("instance.json"),
        )
        .unwrap();
        let ids: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, ["normal"]);
    }

    #[derive(Debug, Clone)]
    enum Op {
        Crear(String),
        /// Copia la carpeta n-ésima a un nombre libre; con `true`, en mayúsculas.
        CopiarCarpeta(usize, bool),
        Borrar(usize),
        Restaurar(usize),
    }

    fn op() -> impl proptest::strategy::Strategy<Value = Op> {
        use proptest::prelude::*;
        prop_oneof![
            3 => crate::proptest_util::weird_string().prop_map(Op::Crear),
            2 => (any::<usize>(), any::<bool>()).prop_map(|(n, m)| Op::CopiarCarpeta(n, m)),
            2 => any::<usize>().prop_map(Op::Borrar),
            2 => any::<usize>().prop_map(Op::Restaurar),
        ]
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(24))]

        /// Con cualquier secuencia de crear, copiar la carpeta a mano, borrar y restaurar,
        /// el id de cada instancia es el nombre de su carpeta y no se repite.
        #[test]
        fn ids_siguen_a_las_carpetas(ops in proptest::collection::vec(op(), 1..10)) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let instances = core.paths().instances_dir();
                let mut copias = 0;
                for op in ops {
                    match op {
                        Op::Crear(nombre) => {
                            if let Ok(i) = core.create_instance(NewInstance { name: nombre, game: fabric() }).await {
                                assert_eq!(i.id, i.id.to_lowercase());
                            }
                        }
                        Op::CopiarCarpeta(n, mayusculas) => {
                            let todas = carpetas(&core);
                            if todas.is_empty() { continue; }
                            let origen = &todas[n % todas.len()];
                            // Destino libre: copiar sobre una carpeta que existe la mezclaría.
                            // En discos que no distinguen mayúsculas la versión en mayúsculas
                            // es la propia carpeta y se salta.
                            let destino = if mayusculas {
                                origen.to_uppercase()
                            } else {
                                copias += 1;
                                while instances.join(format!("copia-{copias}")).exists() { copias += 1; }
                                format!("copia-{copias}")
                            };
                            if instances.join(&destino).exists() { continue; }
                            copiar_carpeta(&instances.join(origen), &instances.join(destino));
                        }
                        Op::Borrar(n) => {
                            let todas = core.list_instances().await.unwrap();
                            if todas.is_empty() { continue; }
                            let id = todas[n % todas.len()].id.clone();
                            let antes = carpetas(&core);
                            core.delete_instance(&id).await.unwrap();
                            // Solo desaparece la carpeta de ese id.
                            let esperadas: Vec<_> = antes.into_iter().filter(|c| *c != id).collect();
                            assert_eq!(carpetas(&core), esperadas);
                        }
                        Op::Restaurar(n) => {
                            let papelera = core.list_trash().await.unwrap();
                            if papelera.is_empty() { continue; }
                            let t = &papelera[n % papelera.len()];
                            let i = core.restore_instance(&t.trash_id).await.unwrap();
                            assert!(carpetas(&core).contains(&i.id));
                        }
                    }
                    comprobar_ids(&core).await;
                }
            });
        }

        /// `slugify` da siempre un id válido, estable y corto.
        #[test]
        fn slugify_da_ids_validos(nombre in crate::proptest_util::weird_string()) {
            let s = slugify(&nombre);
            proptest::prop_assert!(single_segment(&s).is_ok());
            proptest::prop_assert_eq!(slugify(&s), s.clone());
            proptest::prop_assert!(s.len() <= 48);
            proptest::prop_assert!(s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
            proptest::prop_assert!(!s.starts_with('-') && !s.ends_with('-'));
        }
    }
}
