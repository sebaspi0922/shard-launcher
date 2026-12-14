//! Instancias: `instances/<id>/{instance.json, content.json, icon.png, logs/, game/}`
//! (docs/arquitectura.md §4). Al borrar van a `trash/<id>__<epoch>/` durante 30 días.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{now_secs, read_json, write_atomic, write_json};
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub const INSTANCE_SCHEMA: u32 = 1;
pub const TRASH_RETENTION_SECS: i64 = 30 * 24 * 3600;
const TRASH_SEPARATOR: &str = "__";
/// Sufijo de la carpeta que hace de candado de una recuperación (`trash/<trash_id>.recuperando/`).
/// No acaba en fecha, así que ni `list_trash` ni `purge_expired_trash` la tratan como entrada.
const TRASH_LOCK: &str = ".recuperando";
/// Dentro del candado: el id de la carpeta de `instances/` que reservó la recuperación.
const LOCK_TARGET: &str = "destino";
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
                Ok(Some(i)) => out.push(i),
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

    pub async fn get_instance(&self, id: &str) -> Result<Instance> {
        read_json(&self.instance_dir(id)?.join("instance.json"))
            .await?
            .ok_or_else(|| Error::InstanceNotFound(id.to_owned()))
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
            n = siguiente_n(n.max(1))?;
        }
    }

    /// Reserva un id creando su carpeta (atómico: dos creaciones a la vez no comparten carpeta).
    async fn reserve_instance_id(&self, name: &str) -> Result<String> {
        self.reserve_free_id(&slugify(name), 1).await
    }

    /// Reserva `planned` (el id que previó un plan de importación o de restauración) creando
    /// su carpeta de forma atómica. Si entre el plan y ahora lo ocupó otro (su carpeta, o
    /// `backups/<id>`), reserva el siguiente libre: nunca se escribe en una carpeta ajena.
    ///
    /// `base` es el id del que salió `planned` (el slug del nombre en los importadores, el
    /// `instance.id` tal cual al recuperar): `planned` es `base` o `base-N`, y el siguiente
    /// libre sigue desde ahí (`base-2`, `base-3`…), como al crear. La base no se deduce del
    /// texto: `survival-2024` es una base entera, no `survival` en la entrega 2024.
    pub(crate) async fn reserve_planned_id(&self, planned: &str, base: &str) -> Result<String> {
        let dir = self.instance_dir(planned)?;
        let backups = self.paths().backups_dir().join(planned);
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        if !tokio::fs::try_exists(&backups)
            .await
            .map_err(|e| Error::io(&backups, e))?
        {
            match tokio::fs::create_dir(&dir).await {
                Ok(()) => return Ok(planned.to_owned()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Error::io(&dir, e)),
            }
        }
        // `base-N` -> se sigue desde `N + 1`; `base` (o cualquier otra cosa) -> desde 2.
        let desde = planned
            .strip_prefix(base)
            .and_then(|resto| resto.strip_prefix('-'))
            .and_then(|k| k.parse::<u32>().ok())
            .filter(|k| *k >= 2)
            .and_then(|k| k.checked_add(1))
            .unwrap_or(2);
        self.reserve_free_id(base, desde).await
    }

    async fn reserve_free_id(&self, base: &str, mut n: u32) -> Result<String> {
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        loop {
            let candidate = self.free_id(base, n).await?;
            let dir = self.instance_dir(&candidate)?;
            match tokio::fs::create_dir(&dir).await {
                Ok(()) => return Ok(candidate),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    n = siguiente_n(
                        candidate
                            .strip_prefix(base)
                            .and_then(|resto| resto.strip_prefix('-'))
                            .and_then(|k| k.parse::<u32>().ok())
                            .unwrap_or(1),
                    )?;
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
        f(&mut instance);
        instance.id = id.to_owned();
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
        // Borrar el mismo id dos veces en el mismo segundo choca en el nombre: se numera
        // (`<id>-2__<epoch>`). La fecha sigue al final y `instance.json` guarda el id real.
        let mut trash_id = format!("{id}{TRASH_SEPARATOR}{now}");
        let mut n = 1;
        // Si no se puede comprobar el nombre (permisos, E/S) se devuelve el error: tratarlo
        // como ocupado dejaría el bucle girando para siempre. También cuenta como ocupado si
        // queda el candado de una recuperación que murió: no debe heredarlo otra entrada.
        while tokio::fs::try_exists(trash.join(&trash_id))
            .await
            .map_err(|e| Error::io(&trash, e))?
            || tokio::fs::try_exists(trash.join(format!("{trash_id}{TRASH_LOCK}")))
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
    ///
    /// Primero toma el candado `trash/<trash_id>.recuperando/` con `create_dir`, que es
    /// exclusivo en los tres sistemas. Con el candado reserva el id (`create_dir`), anota en
    /// él cuál es (`destino`) y mueve dentro el contenido: nunca sustituye ni mezcla una
    /// carpeta que haya creado otro. `instance.json` no se mueve: se escribe nuevo en el
    /// destino al final, así la instancia solo aparece en `list_instances` cuando está entera
    /// y, hasta entonces, la entrada sigue en `list_trash`. Si algo falla, lo movido vuelve a
    /// la entrada y se quita el candado.
    ///
    /// Dentro de este proceso solo corre una recuperación por entrada: la segunda recibe
    /// `InstanceNotFound` sin haber movido nada. El trabajo corre en una tarea propia: si quien
    /// llama cancela (suelta el futuro) la recuperación termina o se deshace igual.
    ///
    /// Si el proceso murió a medias, el candado se queda con su `destino`. Como ninguna
    /// recuperación viva de este proceso lo tiene, la siguiente llamada para esa entrada lo
    /// reanuda: mueve lo que falte al `destino` (ya es propio según el candado) y escribe la
    /// instancia, sin deshacer nada. Solo vale con un único proceso sobre la carpeta de datos:
    /// el candado no dice de quién es, y una recuperación viva de otro proceso (la CLI y la app a
    /// la vez) se tomaría por muerta.
    pub async fn restore_instance(&self, trash_id: &str) -> Result<Instance> {
        let trash = self.paths().trash_dir();
        let entrada = trash.join(single_segment(trash_id)?);
        let lock = trash.join(format!("{trash_id}{TRASH_LOCK}"));
        let core = self.clone();
        let trash_id = trash_id.to_owned();
        tokio::spawn(async move { core.restore_with_lock(&trash_id, &entrada, &lock).await })
            .await
            .map_err(|e| Error::InvalidInput(format!("tarea interrumpida: {e}")))?
    }

    /// Toma el candado (o reanuda el que dejó un proceso muerto) y recupera; si falla,
    /// devuelve lo movido y lo quita.
    async fn restore_with_lock(
        &self,
        trash_id: &str,
        entrada: &Path,
        lock: &Path,
    ) -> Result<Instance> {
        // Mientras viva esta marca, el candado que haya en disco es de esta recuperación.
        let Some(_viva) = RecuperacionViva::tomar(self, trash_id) else {
            return Err(Error::InstanceNotFound(trash_id.to_owned()));
        };
        let retomada = match tokio::fs::create_dir(lock).await {
            Ok(()) => false,
            // Nadie más lo tiene en este proceso: es de una recuperación que murió.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => true,
            // Sin papelera: nada que recuperar.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::InstanceNotFound(trash_id.to_owned()));
            }
            Err(e) => return Err(Error::io(lock, e)),
        };
        let instance = match read_json::<Instance>(&entrada.join("instance.json")).await {
            Ok(Some(i)) => i,
            otra => {
                // Nada reservado ni movido por nosotros. El candado de otra vida solo se
                // quita si ya no hay entrada a la que reanudar.
                if !retomada || !tokio::fs::try_exists(entrada).await.unwrap_or(true) {
                    let _ = tokio::fs::remove_dir_all(lock).await;
                }
                return otra.and_then(|_| Err(Error::InstanceNotFound(trash_id.to_owned())));
            }
        };
        let result = self.restore_locked(instance, entrada, lock).await;
        if result.is_err() && self.undo_restore(entrada, lock).await.is_err() {
            // No se pudo devolver todo: el candado se queda con el id reservado para que
            // nadie más escriba encima de lo que quedó a medias.
            return result;
        }
        let _ = tokio::fs::remove_dir_all(lock).await;
        result
    }

    /// Cuerpo de `restore_instance`, ya con el candado tomado: reserva el id (o sigue con el
    /// que anotó una recuperación anterior), mueve lo que quede en la entrada y escribe la
    /// instancia.
    async fn restore_locked(
        &self,
        mut instance: Instance,
        entrada: &Path,
        lock: &Path,
    ) -> Result<Instance> {
        let id = match self.reserved_target(lock).await? {
            Some(id) => id,
            None => {
                // La base del sufijo es el slug del id (como antes): `Foo` ocupado pasa a `foo-2`.
                let id = self
                    .reserve_planned_id(&instance.id, &slugify(&instance.id))
                    .await?;
                let to = self.instance_dir(&id)?;
                if let Err(e) = write_atomic(&lock.join(LOCK_TARGET), id.as_bytes()).await {
                    // Nada movido aún: la carpeta reservada está vacía y es nuestra.
                    let _ = tokio::fs::remove_dir(&to).await;
                    return Err(e);
                }
                id
            }
        };
        let to = self.instance_dir(&id)?;
        self.move_from_trash(entrada, &to, &id).await?;
        // Si una recuperación anterior ya la escribió, esa es la buena: puede haberla
        // cambiado el usuario desde entonces.
        let instance = match read_json::<Instance>(&to.join("instance.json")).await? {
            Some(escrita) => escrita,
            None => {
                instance.id = id;
                self.save_instance(&instance).await?;
                instance
            }
        };
        // Desde aquí no se deshace nada: la instancia ya está entera.
        let _ = tokio::fs::remove_file(entrada.join("instance.json")).await;
        let _ = tokio::fs::remove_dir(entrada).await;
        Ok(instance)
    }

    /// El id que reservó una recuperación anterior (`destino` del candado), si su carpeta
    /// sigue ahí. Sin él no hay nada que reanudar y se reserva uno nuevo.
    async fn reserved_target(&self, lock: &Path) -> Result<Option<String>> {
        let marca = lock.join(LOCK_TARGET);
        let id = match tokio::fs::read_to_string(&marca).await {
            Ok(id) => id,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io(&marca, e)),
        };
        let id = single_segment(id.trim())?;
        let to = self.instance_dir(id)?;
        let es_carpeta = tokio::fs::metadata(&to)
            .await
            .map(|m| m.is_dir())
            .unwrap_or(false);
        Ok(es_carpeta.then(|| id.to_owned()))
    }

    /// Mueve el contenido de `from` (papelera), salvo `instance.json`, a `to` (carpeta ya
    /// reservada) y sus backups a `backups/<id>`. Si falla no deshace nada: lo hace
    /// `undo_restore`. Se puede repetir: solo mueve lo que aún esté en `from`.
    async fn move_from_trash(&self, from: &Path, to: &Path, id: &str) -> Result<()> {
        let trashed_backups = from.join(TRASH_BACKUPS);
        if tokio::fs::try_exists(&trashed_backups)
            .await
            .unwrap_or(false)
        {
            let backups_dir = self.paths().backups_dir();
            tokio::fs::create_dir_all(&backups_dir)
                .await
                .map_err(|e| Error::io(&backups_dir, e))?;
            let dest = backups_dir.join(single_segment(id)?);
            tokio::fs::rename(&trashed_backups, &dest)
                .await
                .map_err(|e| Error::io(&trashed_backups, e))?;
        }
        for name in dir_names(from).await? {
            if name == "instance.json" {
                continue;
            }
            let src = from.join(&name);
            tokio::fs::rename(&src, to.join(&name))
                .await
                .map_err(|e| Error::io(&src, e))?;
        }
        Ok(())
    }

    /// Devuelve a la entrada de la papelera lo que una recuperación que falló ya movió a
    /// `instances/<id>` y `backups/<id>`, y libera ese id. Sin `destino` en el candado no se
    /// llegó a reservar nada y no hay que mover.
    async fn undo_restore(&self, entrada: &Path, lock: &Path) -> Result<()> {
        let marca = lock.join(LOCK_TARGET);
        let id = match tokio::fs::read_to_string(&marca).await {
            Ok(id) => id,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(Error::io(&marca, e)),
        };
        let id = single_segment(id.trim())?;
        let to = self.instance_dir(id)?;
        tokio::fs::create_dir_all(entrada)
            .await
            .map_err(|e| Error::io(entrada, e))?;
        let backups = self.paths().backups_dir().join(id);
        let trashed_backups = entrada.join(TRASH_BACKUPS);
        if tokio::fs::try_exists(&backups).await.unwrap_or(false)
            && !tokio::fs::try_exists(&trashed_backups).await.unwrap_or(false)
        {
            tokio::fs::rename(&backups, &trashed_backups)
                .await
                .map_err(|e| Error::io(&backups, e))?;
        }
        // `to` puede no existir (la reserva ya se había deshecho): no hay nada que devolver.
        let en_destino = if tokio::fs::try_exists(&to).await.map_err(|e| Error::io(&to, e))? {
            dir_names(&to).await?
        } else {
            Vec::new()
        };
        for name in en_destino {
            let (src, dst) = (to.join(&name), entrada.join(&name));
            if tokio::fs::try_exists(&dst).await.unwrap_or(true) {
                return Err(Error::InvalidInput(format!(
                    "no se puede devolver {} a la papelera: ya existe {}",
                    src.display(),
                    dst.display()
                )));
            }
            tokio::fs::rename(&src, &dst)
                .await
                .map_err(|e| Error::io(&src, e))?;
        }
        // Vacía y nuestra (la reservamos nosotros): se libera el id.
        let _ = tokio::fs::remove_dir(&to).await;
        Ok(())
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

/// Nombres de lo que hay dentro de `dir`.
async fn dir_names(dir: &Path) -> Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    let mut rd = tokio::fs::read_dir(dir).await.map_err(|e| Error::io(dir, e))?;
    while let Some(e) = rd.next_entry().await.map_err(|e| Error::io(dir, e))? {
        names.push(e.file_name());
    }
    Ok(names)
}

/// Marca que este proceso está recuperando `trash_id`; se quita sola al soltarla (también si
/// la tarea se cancela o el runtime se apaga).
struct RecuperacionViva {
    core: Core,
    trash_id: String,
}

impl RecuperacionViva {
    /// `None` si este proceso ya está recuperando esa entrada.
    fn tomar(core: &Core, trash_id: &str) -> Option<Self> {
        let nueva = core
            .inner
            .restoring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(trash_id.to_owned());
        nueva.then(|| Self {
            core: core.clone(),
            trash_id: trash_id.to_owned(),
        })
    }
}

impl Drop for RecuperacionViva {
    fn drop(&mut self) {
        self.core
            .inner
            .restoring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.trash_id);
    }
}

/// El número que sigue a `n` en `base-N`; en el tope de `u32` es un error, no un desbordamiento.
fn siguiente_n(n: u32) -> Result<u32> {
    n.checked_add(1)
        .ok_or_else(|| Error::InvalidInput("no quedan ids libres para esa base".into()))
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

    /// Con el id original libre pero `backups/<id>` ocupado (restos de un borrado a medias,
    /// o de otra instancia), recuperar no mezcla ni deja la instancia a medias: va a otro id.
    #[tokio::test]
    async fn recuperar_con_backups_ajenos_en_el_id_libre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Hardcore").await;
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("propio.zip"), "propio").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        // Quedan backups sueltos en el id que la instancia dejó libre.
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("ajeno.zip"), "ajeno").unwrap();

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "hardcore-2");
        assert_eq!(
            core.get_instance("hardcore-2").await.unwrap().id,
            "hardcore-2"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore-2/propio.zip")).unwrap(),
            "propio"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore/ajeno.zip")).unwrap(),
            "ajeno"
        );
        assert!(!backups.join("hardcore/propio.zip").exists());
        assert!(!core.instance_dir("hardcore").unwrap().exists());
        assert!(core.list_trash().await.unwrap().is_empty());
    }

    /// Una carpeta vacía en el id (otra creación que aún no escribió su `instance.json`) no se
    /// sustituye: la recuperada va a otro id y la carpeta sigue siendo de quien la reservó.
    #[tokio::test]
    async fn recuperar_no_ocupa_un_id_reservado_por_otro() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Hardcore").await;
        let t = core.delete_instance(&a.id).await.unwrap();
        let reservada = core.instance_dir(&a.id).unwrap();
        std::fs::create_dir_all(&reservada).unwrap();

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "hardcore-2");
        assert_eq!(std::fs::read_dir(&reservada).unwrap().count(), 0);
        assert!(
            core.instance_dir("hardcore-2")
                .unwrap()
                .join("instance.json")
                .exists()
        );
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

    /// Dos recuperaciones a la vez de la misma entrada: una se queda con la instancia entera
    /// y la otra no mueve nada (antes cada una reservaba su id y se repartían los archivos).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn dos_recuperaciones_a_la_vez_no_parten_la_instancia() {
        for ronda in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let a = nueva(&core, "Hardcore").await;
            let game = core.instance_game_dir(&a.id).unwrap();
            for i in 0..40 {
                std::fs::write(game.join(format!("mundo{i}.dat")), format!("{i}")).unwrap();
            }
            let backups = core.paths().backups_dir().join(&a.id);
            std::fs::create_dir_all(&backups).unwrap();
            std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();
            let t = core.delete_instance(&a.id).await.unwrap();

            let lanzar = |core: &Core| {
                let (core, trash_id) = (core.clone(), t.trash_id.clone());
                tokio::spawn(async move { core.restore_instance(&trash_id).await })
            };
            let (r1, r2) = (lanzar(&core), lanzar(&core));
            let (r1, r2) = (r1.await.unwrap(), r2.await.unwrap());

            let (ganadora, perdedora) = match (r1, r2) {
                (Ok(i), Err(e)) | (Err(e), Ok(i)) => (i, e),
                (r1, r2) => panic!("ronda {ronda}: debía ganar exactamente una: {r1:?} / {r2:?}"),
            };
            assert!(matches!(perdedora, Error::InstanceNotFound(_)), "{perdedora:?}");
            assert_eq!(ganadora.id, "hardcore");
            let game = core.instance_game_dir("hardcore").unwrap();
            for i in 0..40 {
                let dat = std::fs::read_to_string(game.join(format!("mundo{i}.dat")));
                assert_eq!(dat.unwrap(), format!("{i}"), "ronda {ronda}");
            }
            assert!(backups.join("backup-1.zip").exists());
            let ids: Vec<_> = core.list_instances().await.unwrap().into_iter().map(|i| i.id).collect();
            assert_eq!(ids, ["hardcore"]);
            // Ni la entrada ni un nombre de trabajo quedan en la papelera.
            assert_eq!(std::fs::read_dir(core.paths().trash_dir()).unwrap().count(), 0);
        }
    }

    /// El id ocupado sigue contando desde su propia base: `survival-2024` pasa a
    /// `survival-2024-2` (como `create_instance`), no a `survival-2025`.
    #[tokio::test]
    async fn recuperar_con_id_ocupado_que_acaba_en_numero() {
        let casos = [
            ("Survival 2024", "survival-2024-2"),
            ("1.20.1", "1-20-1-2"),
            ("Mundo 2", "mundo-2-2"),
            ("Pack 4294967295", "pack-4294967295-2"),
        ];
        for (nombre, esperado) in casos {
            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let a = nueva(&core, nombre).await;
            let t = core.delete_instance(&a.id).await.unwrap();
            let b = nueva(&core, nombre).await;
            assert_eq!(b.id, a.id);
            // Lo que daría crear otra con ese nombre.
            let otra = core.unique_instance_id(nombre).await.unwrap();
            assert_eq!(otra, esperado, "{nombre}");
            let r = core.restore_instance(&t.trash_id).await.unwrap();
            assert_eq!(r.id, esperado, "{nombre}");
            assert_eq!(core.get_instance(esperado).await.unwrap().id, esperado);
        }
    }

    /// Con `base-2` ocupado se sigue en `base-3`.
    #[tokio::test]
    async fn recuperar_sigue_tras_el_ultimo_sufijo_ocupado() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Mundo").await;
        let t = core.delete_instance(&a.id).await.unwrap();
        assert_eq!(nueva(&core, "Mundo").await.id, "mundo");
        assert_eq!(nueva(&core, "Mundo").await.id, "mundo-2");
        assert_eq!(core.restore_instance(&t.trash_id).await.unwrap().id, "mundo-3");
    }

    /// Un sufijo en el tope de `u32` no desborda (antes: panic en debug, vuelta a 0 en release).
    #[tokio::test]
    async fn reservar_con_sufijo_en_el_tope_de_u32_no_desborda() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let previsto = "pack-4294967295";
        std::fs::create_dir_all(core.instance_dir(previsto).unwrap()).unwrap();
        // Previsto como `pack-N` de la base `pack`.
        assert_eq!(core.reserve_planned_id(previsto, "pack").await.unwrap(), "pack-2");
        // Previsto como base entera.
        let id = core.reserve_planned_id(previsto, previsto).await.unwrap();
        assert_eq!(id, "pack-4294967295-2");
    }

    /// Si falla a mitad del movimiento, `undo_restore` devuelve lo ya movido a la papelera y
    /// no queda nada en `backups/<id>`.
    #[tokio::test]
    async fn fallo_a_mitad_del_movimiento_deja_la_entrada_entera() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let entrada = core.paths().trash_dir().join("x__1");
        let lock = core.paths().trash_dir().join(format!("x__1{TRASH_LOCK}"));
        std::fs::create_dir_all(entrada.join("game")).unwrap();
        std::fs::create_dir_all(entrada.join(TRASH_BACKUPS)).unwrap();
        std::fs::create_dir_all(&lock).unwrap();
        std::fs::write(lock.join(LOCK_TARGET), "x").unwrap();
        std::fs::write(entrada.join("instance.json"), "{}").unwrap();
        std::fs::write(entrada.join("game/mundo.dat"), "1").unwrap();
        std::fs::write(entrada.join(TRASH_BACKUPS).join("b.zip"), "zip").unwrap();

        // Los backups se mueven primero; el destino no existe, así que lo siguiente falla.
        let destino = core.paths().instances_dir().join("x");
        let r = core.move_from_trash(&entrada, &destino, "x").await;
        assert!(r.is_err());
        core.undo_restore(&entrada, &lock).await.unwrap();

        assert!(!core.paths().backups_dir().join("x").exists());
        assert!(!destino.exists());
        assert_eq!(std::fs::read_to_string(entrada.join("instance.json")).unwrap(), "{}");
        assert_eq!(std::fs::read_to_string(entrada.join("game/mundo.dat")).unwrap(), "1");
        assert_eq!(std::fs::read_to_string(entrada.join(TRASH_BACKUPS).join("b.zip")).unwrap(), "zip");
    }

    /// Papelera con `Hardcore` (mundos y backups).
    async fn hardcore_en_la_papelera(core: &Core) -> String {
        let a = nueva(core, "Hardcore").await;
        let game = core.instance_game_dir(&a.id).unwrap();
        std::fs::write(game.join("mundo1.dat"), "1").unwrap();
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();
        core.delete_instance(&a.id).await.unwrap().trash_id
    }

    /// Con otra recuperación viva de la misma entrada, recuperar da `InstanceNotFound` y no
    /// mueve nada. Es la prueba determinista de la exclusión, sin depender de los hilos.
    #[tokio::test]
    async fn con_otra_recuperacion_viva_recuperar_no_mueve_nada() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let trash_id = hardcore_en_la_papelera(&core).await;
        let lock = core.paths().trash_dir().join(format!("{trash_id}{TRASH_LOCK}"));
        std::fs::create_dir_all(&lock).unwrap();
        let _viva = RecuperacionViva::tomar(&core, &trash_id).unwrap();

        let r = core.restore_instance(&trash_id).await;

        assert!(matches!(r, Err(Error::InstanceNotFound(_))), "{r:?}");
        assert!(lock.exists());
        assert!(!core.instance_dir("hardcore").unwrap().exists());
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
    }

    /// Deja la papelera como la dejaría un proceso que murió a mitad de recuperar: el
    /// candado con su `destino`, `content.json` y los backups ya movidos, y `game` y el
    /// icono todavía en la entrada (con `instance.json`, que no se mueve). Devuelve el candado.
    fn recuperacion_muerta_a_medias(core: &Core, trash_id: &str) -> PathBuf {
        let entrada = core.paths().trash_dir().join(trash_id);
        let lock = core.paths().trash_dir().join(format!("{trash_id}{TRASH_LOCK}"));
        let destino = core.instance_dir("hardcore").unwrap();
        std::fs::create_dir_all(&lock).unwrap();
        std::fs::create_dir_all(&destino).unwrap();
        std::fs::write(lock.join(LOCK_TARGET), "hardcore").unwrap();
        std::fs::write(entrada.join("content.json"), "contenido").unwrap();
        std::fs::write(entrada.join("icon.png"), "icono").unwrap();
        std::fs::rename(entrada.join("content.json"), destino.join("content.json")).unwrap();
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::rename(entrada.join(TRASH_BACKUPS), backups.join("hardcore")).unwrap();
        lock
    }

    /// Si el proceso murió a mitad de recuperar, la instancia no aparece a medias y la
    /// siguiente recuperación de esa entrada la termina: mueve lo que faltaba al mismo id,
    /// no deja candado ni entrada y no pierde nada.
    #[tokio::test]
    async fn recuperar_retoma_la_que_murio_a_medias() {
        let dir = tempfile::tempdir().unwrap();
        let antes = core(dir.path()).await;
        let trash_id = hardcore_en_la_papelera(&antes).await;
        let lock = recuperacion_muerta_a_medias(&antes, &trash_id);
        drop(antes);

        // Proceso nuevo sobre la misma carpeta de datos.
        let core = core(dir.path()).await;
        assert!(core.list_instances().await.unwrap().is_empty());
        assert_eq!(core.list_trash().await.unwrap().len(), 1);

        let r = core.restore_instance(&trash_id).await.unwrap();

        assert_eq!(r.id, "hardcore");
        let ids: Vec<_> = core.list_instances().await.unwrap().into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["hardcore"]);
        let carpeta = core.instance_dir("hardcore").unwrap();
        assert_eq!(std::fs::read_to_string(carpeta.join("game/mundo1.dat")).unwrap(), "1");
        assert_eq!(std::fs::read_to_string(carpeta.join("content.json")).unwrap(), "contenido");
        assert_eq!(std::fs::read_to_string(carpeta.join("icon.png")).unwrap(), "icono");
        let zip = core.paths().backups_dir().join("hardcore/backup-1.zip");
        assert_eq!(std::fs::read_to_string(zip).unwrap(), "zip");
        assert!(!lock.exists());
        assert!(core.list_trash().await.unwrap().is_empty());
        assert_eq!(std::fs::read_dir(core.paths().trash_dir()).unwrap().count(), 0);
    }

    /// Si murió después de escribir la instancia pero antes de limpiar la papelera, retomar
    /// no pisa lo que el usuario haya cambiado entretanto.
    #[tokio::test]
    async fn retomar_una_ya_escrita_no_pisa_los_cambios() {
        let dir = tempfile::tempdir().unwrap();
        let antes = core(dir.path()).await;
        let trash_id = hardcore_en_la_papelera(&antes).await;
        let lock = recuperacion_muerta_a_medias(&antes, &trash_id);
        let entrada = antes.paths().trash_dir().join(&trash_id);
        let destino = antes.instance_dir("hardcore").unwrap();
        std::fs::rename(entrada.join("game"), destino.join("game")).unwrap();
        std::fs::rename(entrada.join("icon.png"), destino.join("icon.png")).unwrap();
        let mut editada: Instance = read_json(&entrada.join("instance.json")).await.unwrap().unwrap();
        editada.name = "Editada".into();
        antes.save_instance(&editada).await.unwrap();
        drop(antes);

        let core = core(dir.path()).await;
        let r = core.restore_instance(&trash_id).await.unwrap();

        assert_eq!((r.id.as_str(), r.name.as_str()), ("hardcore", "Editada"));
        assert_eq!(core.get_instance("hardcore").await.unwrap().name, "Editada");
        assert!(!lock.exists());
        assert_eq!(std::fs::read_dir(core.paths().trash_dir()).unwrap().count(), 0);
    }

    /// Un candado viejo sin `destino` (murió antes de reservar) no bloquea la entrada: la
    /// recuperación sigue desde cero.
    #[tokio::test]
    async fn candado_viejo_sin_destino_no_bloquea_la_entrada() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let trash_id = hardcore_en_la_papelera(&core).await;
        let lock = core.paths().trash_dir().join(format!("{trash_id}{TRASH_LOCK}"));
        std::fs::create_dir_all(&lock).unwrap();

        let r = core.restore_instance(&trash_id).await.unwrap();

        assert_eq!(r.id, "hardcore");
        assert!(!lock.exists());
        assert!(core.list_trash().await.unwrap().is_empty());
    }

    /// Un candado que quedó sin su entrada (murió justo al final) no deja a nadie reanudando
    /// algo que ya está hecho: recuperar da `InstanceNotFound`, quita el candado y no toca
    /// la instancia que ya existe en el id anotado.
    #[tokio::test]
    async fn candado_sin_entrada_se_quita_sin_tocar_la_instancia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let viva = nueva(&core, "Hardcore").await;
        let lock = core.paths().trash_dir().join("hardcore__1.recuperando");
        std::fs::create_dir_all(&lock).unwrap();
        std::fs::write(lock.join(LOCK_TARGET), "hardcore").unwrap();

        let r = core.restore_instance("hardcore__1").await;

        assert!(matches!(r, Err(Error::InstanceNotFound(_))), "{r:?}");
        assert!(!lock.exists());
        assert_eq!(core.get_instance("hardcore").await.unwrap().id, viva.id);
        assert!(core.list_trash().await.unwrap().is_empty());
    }

    /// Borrar no hereda el nombre de una entrada con el candado de una recuperación muerta:
    /// un retomar posterior de esa entrada no puede acabar en la papelera de otra.
    #[tokio::test]
    async fn borrar_no_reusa_un_nombre_con_candado() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Rapida").await;
        let trash = core.paths().trash_dir();
        std::fs::create_dir_all(&trash).unwrap();
        // Los nombres de los próximos segundos, con candado y sin entrada.
        let ahora = now_secs();
        for s in ahora..ahora + 5 {
            std::fs::create_dir_all(trash.join(format!("{}__{s}{TRASH_LOCK}", a.id))).unwrap();
        }

        let t = core.delete_instance(&a.id).await.unwrap();

        assert!(!trash.join(format!("{}{TRASH_LOCK}", t.trash_id)).exists());
        assert!(trash.join(&t.trash_id).join("instance.json").exists());
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
    }

    /// Cancelar la recuperación (soltar el futuro tras el primer sondeo) no la deja a medias
    /// con el candado puesto: termina sola, con la instancia entera y sin restos.
    #[tokio::test]
    async fn cancelar_la_recuperacion_no_la_deja_a_medias() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let trash_id = hardcore_en_la_papelera(&core).await;

        // `timeout` con duración cero sondea el futuro una vez y lo suelta.
        let r = tokio::time::timeout(
            std::time::Duration::ZERO,
            core.restore_instance(&trash_id),
        )
        .await;
        assert!(r.is_err(), "la recuperación no debía acabar en el primer sondeo");

        // Termina cuando no queda nada en la papelera (ni entrada ni candado): sin
        // depender de cuánto tarde la tarea.
        let json = core.instance_dir("hardcore").unwrap().join("instance.json");
        let trash = core.paths().trash_dir();
        let mut quedan = usize::MAX;
        for _ in 0..1000 {
            quedan = std::fs::read_dir(&trash).map_or(0, Iterator::count);
            if json.exists() && quedan == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(quedan, 0, "la recuperación cancelada no terminó");
        let game = core.instance_game_dir("hardcore").unwrap();
        assert_eq!(std::fs::read_to_string(game.join("mundo1.dat")).unwrap(), "1");
        let zip = core.paths().backups_dir().join("hardcore/backup-1.zip");
        assert_eq!(std::fs::read_to_string(zip).unwrap(), "zip");
        assert!(core.list_trash().await.unwrap().is_empty());
    }

    /// Un id de la papelera que no es slug (`Foo`, editado a mano) sigue contando desde el
    /// slug cuando está ocupado: `foo-2`, no `Foo-2`.
    #[tokio::test]
    async fn id_no_slug_ocupado_sigue_desde_el_slug() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Foo").await;
        let t = core.delete_instance(&a.id).await.unwrap();
        let json = core.paths().trash_dir().join(&t.trash_id).join("instance.json");
        let editado = std::fs::read_to_string(&json).unwrap().replace("\"foo\"", "\"Foo\"");
        std::fs::write(&json, editado).unwrap();
        // Ocupa `Foo` (en Windows y macOS, además, `foo`).
        std::fs::create_dir_all(core.instance_dir("Foo").unwrap()).unwrap();

        let r = core.restore_instance(&t.trash_id).await.unwrap();

        assert_eq!(r.id, "foo-2");
    }

    /// Una recuperación que falla deja la entrada entera y en la lista, y libera el id.
    #[cfg(unix)]
    #[tokio::test]
    async fn recuperacion_fallida_libera_el_id_y_deja_la_entrada() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Hardcore").await;
        std::fs::write(core.instance_game_dir(&a.id).unwrap().join("mundo.dat"), "1").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        let entrada = core.paths().trash_dir().join(&t.trash_id);
        // Sin permiso de escritura no se puede sacar nada de la entrada.
        std::fs::set_permissions(&entrada, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(entrada.join("sonda"), "").is_ok() {
            // Con permisos de administrador el candado no vale: no hay fallo que probar.
            std::fs::remove_file(entrada.join("sonda")).unwrap();
            std::fs::set_permissions(&entrada, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let r = core.restore_instance(&t.trash_id).await;
        std::fs::set_permissions(&entrada, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(r.is_err());
        assert!(!core.instance_dir("hardcore").unwrap().exists());
        let papelera = core.list_trash().await.unwrap();
        assert_eq!(papelera.len(), 1);
        assert_eq!(papelera[0].trash_id, t.trash_id);
        assert!(entrada.join("game/mundo.dat").exists());
        // Y se puede recuperar después, con su id de siempre.
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "hardcore");
    }

    /// Propiedades de resolución de ids, papelera y purga (B027, B059, B090-B092).
    mod props {
        use std::collections::{BTreeMap, BTreeSet};

        use proptest::prelude::*;

        use super::*;
        use crate::proptest_util::config;

        fn run<F: std::future::Future>(f: F) -> F::Output {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(f)
        }

        /// Nombres que chocan al pasar a id: mayúsculas, signos y números. Con
        /// frecuencia salen tres que son el mismo nombre (`mismo`, `MISMO`, `Mismo`).
        fn nombre() -> impl Strategy<Value = String> {
            let variado = (
                prop::sample::select(vec!["mismo", "mi pack", "otro", "ñandú", "mi"]),
                0usize..6,
            )
                .prop_map(|(base, forma)| match forma {
                    0 => base.to_owned(),
                    1 => base.to_uppercase(),
                    2 => base.replace(' ', "-"),
                    3 => format!("{base} 2"),
                    4 => format!("{base}!"),
                    _ => {
                        let mut c = base.chars();
                        let primera = c.next().unwrap();
                        format!("{}{}", primera.to_uppercase(), c.as_str())
                    }
                });
            let triple =
                prop::sample::select(vec!["mismo", "MISMO", "Mismo"]).prop_map(String::from);
            prop_oneof![3 => variado, 2 => triple]
        }

        /// Nombres nuevos para renombrar: algunos son justo el comienzo del id de otra
        /// instancia (`mi` frente a `mi-pack`), para que el nombre y el prefijo choquen.
        fn renombres() -> impl Strategy<Value = Vec<(usize, &'static str)>> {
            prop::collection::vec(
                (
                    0usize..8,
                    prop::sample::select(vec!["mi", "mis", "ot", "mi-pa", "nan", "Otro", "pack"]),
                ),
                0..3,
            )
        }

        /// Alterna mayúsculas según la máscara (se repite si es corta).
        fn con_mascara(s: &str, mascara: &[bool]) -> String {
            s.chars()
                .enumerate()
                .map(|(i, c)| {
                    if mascara[i % mascara.len()] {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                })
                .collect()
        }

        async fn crear_todas(core: &Core, nombres: &[String]) -> Vec<(String, String)> {
            let mut out = Vec::new();
            for n in nombres {
                let i = nueva(core, n).await;
                out.push((i.id, i.name));
            }
            out
        }

        #[derive(Debug, PartialEq)]
        enum Salida {
            Una(String),
            Ambigua(BTreeSet<String>),
            Nada,
        }

        fn observada(r: Result<Instance>) -> Salida {
            match r {
                Ok(i) => Salida::Una(i.id),
                Err(Error::AmbiguousInstance { candidates, .. }) => {
                    Salida::Ambigua(candidates.into_iter().collect())
                }
                Err(Error::InstanceNotFound(_)) => Salida::Nada,
                Err(e) => panic!("error inesperado: {e:?}"),
            }
        }

        fn por_nombre(todas: &[(String, String)], q: &str) -> Vec<String> {
            todas
                .iter()
                .filter(|(_, n)| n.eq_ignore_ascii_case(q))
                .map(|(id, _)| id.clone())
                .collect()
        }

        fn de_lista(mut c: Vec<String>) -> Salida {
            match c.len() {
                0 => Salida::Nada,
                1 => Salida::Una(c.remove(0)),
                _ => Salida::Ambigua(c.into_iter().collect()),
            }
        }

        /// Lo que debe devolver `find_instance`: el id exacto gana; si no, el nombre
        /// (sin distinguir mayúsculas); si ningún nombre encaja, el prefijo de id.
        fn esperada(todas: &[(String, String)], q: &str) -> Salida {
            if todas.iter().any(|(id, _)| id == q) {
                return Salida::Una(q.to_owned());
            }
            let nombres = por_nombre(todas, q);
            if !nombres.is_empty() {
                return de_lista(nombres);
            }
            de_lista(
                todas
                    .iter()
                    .filter(|(id, _)| id.starts_with(q))
                    .map(|(id, _)| id.clone())
                    .collect(),
            )
        }

        #[derive(Debug, Clone)]
        enum Consulta {
            Id(usize),
            Nombre(usize, Vec<bool>),
            Prefijo(usize, usize),
            /// Un trozo del medio del id (no empieza en el principio).
            Medio(usize, usize, usize),
            Texto(&'static str),
        }

        fn consulta() -> impl Strategy<Value = Consulta> {
            prop_oneof![
                (0usize..8).prop_map(Consulta::Id),
                ((0usize..8), prop::collection::vec(any::<bool>(), 1..8))
                    .prop_map(|(i, m)| Consulta::Nombre(i, m)),
                ((0usize..8), 1usize..8).prop_map(|(i, n)| Consulta::Prefijo(i, n)),
                ((0usize..8), 1usize..6, 1usize..5).prop_map(|(i, a, n)| Consulta::Medio(i, a, n)),
                prop::sample::select(vec![
                    "nada", "zzz", "mi", "m", "mismo", "Mismo", "MISMO", "otro", "../x", "a/b",
                    "mi pack", "Mi-Pack", "pack", "ro-2", "ismo", "mis", "ot", "mi-pa", "nan",
                    "Otro",
                ])
                .prop_map(Consulta::Texto),
            ]
        }

        fn texto(c: &Consulta, todas: &[(String, String)]) -> String {
            let elige = |i: &usize| (!todas.is_empty()).then(|| &todas[i % todas.len()]);
            match c {
                Consulta::Id(i) => elige(i).map_or("nada".into(), |(id, _)| id.clone()),
                Consulta::Nombre(i, m) => {
                    elige(i).map_or("nada".into(), |(_, n)| con_mascara(n, m))
                }
                Consulta::Prefijo(i, n) => {
                    elige(i).map_or("nada".into(), |(id, _)| id.chars().take(*n).collect())
                }
                Consulta::Medio(i, a, n) => elige(i).map_or("nada".into(), |(id, _)| {
                    let trozo: String = id.chars().skip(*a).take(*n).collect();
                    if trozo.is_empty() {
                        "nada".into()
                    } else {
                        trozo
                    }
                }),
                Consulta::Texto(t) => (*t).to_owned(),
            }
        }

        proptest! {
            #![proptest_config(config(48))]

            /// B027: con cualquier mezcla de nombres repetidos (y de instancias
            /// renombradas), `find_instance` nunca dice «no existe» si algo encaja, y si
            /// encaja más de una lista todas. El nombre gana al prefijo de id.
            #[test]
            fn resolver_instancias_ambiguas(
                nombres in prop::collection::vec(nombre(), 0..8),
                renombrar in renombres(),
                q in consulta(),
            ) {
                let (todas, q, real) = run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let mut todas = crear_todas(&core, &nombres).await;
                    if !todas.is_empty() {
                        for (k, nuevo) in &renombrar {
                            let k = k % todas.len();
                            core.update_instance(&todas[k].0, |i| i.name = (*nuevo).to_owned())
                                .await
                                .unwrap();
                            todas[k].1 = (*nuevo).to_owned();
                        }
                    }
                    let q = texto(&q, &todas);
                    let real = observada(core.find_instance(&q).await);
                    (todas, q, real)
                });
                prop_assert_eq!(real, esperada(&todas, &q), "consulta {:?} entre {:?}", q, todas);
            }

            /// B059: en un disco que no distingue mayúsculas, `Mismo` abre la carpeta de
            /// `mismo`, pero un id solo cuenta si coincide tal cual. En Linux se simula con
            /// un enlace `instances/Mismo -> mismo` (en Windows y macOS es el disco real).
            #[test]
            fn id_con_otras_mayusculas_no_es_el_id(
                nombres in prop::collection::vec(nombre(), 1..6),
                k in 0usize..6,
                mascara in prop::collection::vec(any::<bool>(), 1..8),
            ) {
                let (todas, q, real) = run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let todas = crear_todas(&core, &nombres).await;
                    let (id_x, _) = &todas[k % todas.len()];
                    // Mayúscula en la primera letra: nunca es un id (siempre en minúsculas).
                    let mut q = con_mascara(id_x, &mascara);
                    let primera = q.find(|c: char| c.is_ascii_alphabetic()).unwrap();
                    q[primera..=primera].make_ascii_uppercase();
                    // Si solo encaja el nombre de X, abrir su carpeta da lo mismo: no prueba nada.
                    if por_nombre(&todas, &q) != [id_x.clone()] {
                        #[cfg(unix)]
                        let _ = std::os::unix::fs::symlink(id_x, core.paths().instances_dir().join(&q));
                    }
                    let real = observada(core.find_instance(&q).await);
                    (todas, q, real)
                });
                prop_assert_eq!(real, esperada(&todas, &q), "consulta {:?} entre {:?}", q, todas);
            }

            /// B090: borrar y recrear el mismo id muchas veces (con nombres de la papelera
            /// ya ocupados) nunca falla, no pisa nada y cada entrada guarda sus datos.
            #[test]
            fn borrar_el_mismo_id_varias_veces(
                ciclos in 1usize..7,
                ocupadas in prop::collection::btree_set((1u32..4, 0i64..4), 0..8),
                nombre in prop::sample::select(vec!["Doble", "Pack raro 2"]),
                cual in 0usize..7,
            ) {
                run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let trash = core.paths().trash_dir();
                    let id = slugify(nombre);
                    // Nombres que `delete_instance` podría querer usar en los próximos segundos.
                    let ahora = now_secs();
                    let mut ocupadas_ids = BTreeSet::new();
                    for (n, s) in &ocupadas {
                        let base = if *n == 1 { id.clone() } else { format!("{id}-{n}") };
                        let d = format!("{base}__{}", ahora + s);
                        std::fs::create_dir_all(trash.join(&d)).unwrap();
                        std::fs::write(trash.join(&d).join("ocupada"), "x").unwrap();
                        ocupadas_ids.insert(d);
                    }
                    let mut por_marca = BTreeMap::new();
                    for c in 0..ciclos {
                        let i = nueva(&core, nombre).await;
                        prop_assert_eq!(&i.id, &id);
                        let marca = format!("ciclo-{c}");
                        std::fs::write(core.instance_game_dir(&id).unwrap().join("marca"), &marca).unwrap();
                        let t = core
                            .delete_instance(&id)
                            .await
                            .map_err(|e| TestCaseError::fail(format!("borrar falló: {e}")))?;
                        prop_assert!(!ocupadas_ids.contains(&t.trash_id), "pisó {}", t.trash_id);
                        prop_assert_eq!(trash_deleted_at(&t.trash_id), Some(t.deleted_at));
                        prop_assert!(por_marca.insert(t.trash_id.clone(), marca).is_none(), "id repetido");
                    }
                    for (t, marca) in &por_marca {
                        let dato = std::fs::read_to_string(trash.join(t).join("game/marca")).unwrap();
                        prop_assert_eq!(&dato, marca);
                    }
                    for d in &ocupadas_ids {
                        prop_assert!(trash.join(d).join("ocupada").exists(), "se perdió {}", d);
                    }
                    let listadas = core.list_trash().await.unwrap();
                    prop_assert_eq!(listadas.len(), ciclos);
                    // Recuperar una cualquiera devuelve el id real (el original está libre).
                    let (t, marca) = por_marca.iter().nth(cual % ciclos).unwrap();
                    let r = core.restore_instance(t).await.unwrap();
                    prop_assert_eq!(&r.id, &id);
                    let dato = std::fs::read_to_string(core.instance_game_dir(&id).unwrap().join("marca")).unwrap();
                    prop_assert_eq!(&dato, marca);
                    Ok::<(), TestCaseError>(())
                })?;
            }
        }

        #[derive(Debug, Clone)]
        enum Forma {
            /// `<id>__<epoch>`
            Id,
            /// `<id>-N__<epoch>`
            Numerada(u32),
            /// Sin fecha en el nombre.
            Sin(&'static str),
        }

        #[derive(Debug, Clone, Copy)]
        enum Json {
            Valido,
            Ausente,
            Roto,
            Vacio,
        }

        fn forma() -> impl Strategy<Value = Forma> {
            prop_oneof![
                3 => Just(Forma::Id),
                2 => (2u32..5).prop_map(Forma::Numerada),
                2 => prop::sample::select(vec![
                    "algo-del-usuario", "otra__no-es-fecha", "x__", "x_1_2", "sin-fecha",
                ])
                .prop_map(Forma::Sin),
            ]
        }

        /// Edad en segundos: reciente, cerca del límite de 30 días (hasta 1 día antes,
        /// con 60 s de holgura para el reloj), caducada o con fecha futura (hasta 90 días).
        fn edad() -> impl Strategy<Value = i64> {
            const R: i64 = TRASH_RETENTION_SECS;
            prop_oneof![
                2 => 0..R - 86_400,
                3 => R - 86_400..R - 60,
                1 => prop::sample::select(vec![R - 86_400, R - 3_600, R - 60]),
                1 => Just(R),
                2 => R..3 * R,
                2 => -3 * R..0,
            ]
        }

        proptest! {
            #![proptest_config(config(48))]

            /// B091: la purga mira el nombre, no el `instance.json`: borra exactamente las
            /// carpetas con fecha de 30 días o más (legibles o no) y no toca nada más.
            #[test]
            fn purgar_solo_lo_caducado(
                entradas in prop::collection::vec(
                    (forma(), edad(), prop::sample::select(vec![Json::Valido, Json::Ausente, Json::Roto, Json::Vacio]), 0u8..8),
                    0..10,
                ),
            ) {
                run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let trash = core.paths().trash_dir();
                    std::fs::create_dir_all(&trash).unwrap();
                    let ahora = now_secs();
                    // (ruta, ¿debe purgarse?)
                    let mut modelo = Vec::new();
                    for (i, (forma, edad, json, suelto)) in entradas.iter().enumerate() {
                        let epoch = ahora - edad;
                        let nombre = match forma {
                            Forma::Id => format!("e{i}__{epoch}"),
                            Forma::Numerada(n) => format!("e{i}-{n}__{epoch}"),
                            Forma::Sin(s) => format!("e{i}-{s}"),
                        };
                        let con_fecha = !matches!(forma, Forma::Sin(_));
                        let ruta = trash.join(&nombre);
                        // Uno de cada ocho es un archivo suelto con ese nombre, no una carpeta.
                        let es_dir = *suelto != 0;
                        if es_dir {
                            std::fs::create_dir_all(ruta.join("game")).unwrap();
                            std::fs::write(ruta.join("game/mundo.dat"), "datos").unwrap();
                            let contenido = match json {
                                Json::Valido => Some(serde_json::to_string(&instancia(&format!("e{i}"), "E")).unwrap()),
                                Json::Roto => Some("{ no es json".to_owned()),
                                Json::Vacio => Some(String::new()),
                                Json::Ausente => None,
                            };
                            if let Some(c) = contenido {
                                std::fs::write(ruta.join("instance.json"), c).unwrap();
                            }
                        } else {
                            std::fs::write(&ruta, "suelto").unwrap();
                        }
                        let caduca = es_dir && con_fecha && *edad >= TRASH_RETENTION_SECS;
                        modelo.push((ruta, es_dir, caduca));
                    }
                    let esperadas = modelo.iter().filter(|m| m.2).count();
                    prop_assert_eq!(core.purge_expired_trash().await.unwrap(), esperadas);
                    for (ruta, es_dir, caduca) in &modelo {
                        prop_assert_eq!(!ruta.exists(), *caduca, "{}", ruta.display());
                        if !caduca {
                            let dato = if *es_dir { ruta.join("game/mundo.dat") } else { ruta.clone() };
                            prop_assert!(dato.exists(), "se tocó {}", ruta.display());
                        }
                    }
                    prop_assert_eq!(core.purge_expired_trash().await.unwrap(), 0);
                    Ok::<(), TestCaseError>(())
                })?;
            }
        }

        fn instancia(id: &str, name: &str) -> Instance {
            Instance {
                schema: INSTANCE_SCHEMA,
                id: id.into(),
                name: name.into(),
                game: fabric(),
                created_at: 0,
                last_played: None,
                playtime_seconds: 0,
                java: JavaSettings::default(),
                window: WindowSettings::default(),
                backups: BackupSettings::default(),
                dev_console: false,
                imported_from: None,
            }
        }

        #[cfg(unix)]
        mod sin_permiso {
            use std::os::unix::fs::PermissionsExt;
            use std::path::Path;
            use std::time::Duration;

            use super::*;

            /// Devuelve los permisos a la carpeta al salir, aunque el test falle.
            struct Restaura<'a>(&'a Path);
            impl Drop for Restaura<'_> {
                fn drop(&mut self) {
                    let _ =
                        std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
                }
            }

            proptest! {
                #![proptest_config(config(12))]

                /// B092: si no se puede mirar `trash/`, `instances/` o `backups/`, buscar un
                /// nombre libre o borrar termina (con error) en vez de probar `-2`, `-3`… sin fin.
                #[test]
                fn carpeta_sin_permiso_no_cuelga(
                    cual in 0usize..3,
                    modo in prop::sample::select(vec![0o000u32, 0o400, 0o600]),
                    nombre in prop::sample::select(vec!["Bloqueada", "Pack raro 2"]),
                ) {
                    run(async {
                        let dir = tempfile::tempdir().unwrap();
                        let core = core(dir.path()).await;
                        let i = nueva(&core, nombre).await;
                        let paths = core.paths();
                        let tocada = [paths.trash_dir(), paths.instances_dir(), paths.backups_dir()][cual].clone();
                        std::fs::create_dir_all(&tocada).unwrap();
                        let _restaura = Restaura(&tocada);
                        std::fs::set_permissions(&tocada, std::fs::Permissions::from_mode(modo)).unwrap();
                        // Con root (o si el sistema no lo aplica) no hay nada que probar.
                        let efecto = std::fs::metadata(tocada.join("x"))
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
                        if !efecto {
                            return Ok(());
                        }
                        let limite = Duration::from_secs(5);
                        let libre = tokio::time::timeout(limite, core.unique_instance_id(nombre)).await;
                        let libre = libre.map_err(|_| TestCaseError::fail("unique_instance_id se colgó"))?;
                        // `trash/` no interviene al buscar un id; las otras dos sí.
                        prop_assert_eq!(libre.is_err(), cual != 0, "{:?}", libre);
                        let borrado = tokio::time::timeout(limite, core.delete_instance(&i.id)).await;
                        let borrado = borrado.map_err(|_| TestCaseError::fail("delete_instance se colgó"))?;
                        // Con `backups/` cerrado solo se queda sin mover sus backups: puede ir bien.
                        prop_assert!(cual == 2 || borrado.is_err(), "borró con la carpeta cerrada");
                        if borrado.is_err() {
                            std::fs::set_permissions(&tocada, std::fs::Permissions::from_mode(0o755)).unwrap();
                            prop_assert_eq!(core.get_instance(&i.id).await.unwrap().id, i.id);
                        }
                        Ok::<(), TestCaseError>(())
                    })?;
                }
            }
        }
    }
}
