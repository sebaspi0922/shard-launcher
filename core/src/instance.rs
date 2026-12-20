//! Instancias: `instances/<id>/{instance.json, content.json, icon.png, logs/, game/}`
//! (docs/arquitectura.md §4). Al borrar van a `trash/<id>__<epoch>/` durante 30 días.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{blocking, now_secs, read_json, write_json, write_json_std};
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub const INSTANCE_SCHEMA: u32 = 1;
pub const TRASH_RETENTION_SECS: i64 = 30 * 24 * 3600;
const TRASH_SEPARATOR: &str = "__";
/// Carpeta, dentro de la instancia en la papelera (o preparada por una importación), con sus
/// backups.
pub(crate) const TRASH_BACKUPS: &str = ".backups";
/// Prefijo de las carpetas de `instances/` donde se prepara una importación.
const IMPORT_STAGING: &str = ".importando-";
/// Tras esto, una carpeta de importación es de una importación cortada.
const IMPORT_STAGING_MAX_SECS: i64 = 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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
    /// Minecraft Bedrock con un motor externo; `loader_version` es el motor y `mc` la
    /// versión (`latest` = la que tenga el motor). Ver `crate::bedrock`.
    Bedrock,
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
            LoaderKind::Bedrock => "bedrock",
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
            "bedrock" => LoaderKind::Bedrock,
            _ => return None,
        })
    }

    /// Como `parse`, pero con el error de entrada inválida que muestran la
    /// CLI, el MCP y la UI.
    pub fn parse_or_err(s: &str) -> Result<Self> {
        Self::parse(s).ok_or_else(|| Error::InvalidInput(format!("unknown loader: {s}")))
    }
}

/// Edición del juego que abre una instancia. Se deriva del loader: no se guarda en `instance.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Java,
    Bedrock,
    Horizon,
}

impl Edition {
    pub const ALL: [Edition; 3] = [Edition::Java, Edition::Bedrock, Edition::Horizon];

    pub fn as_str(self) -> &'static str {
        match self {
            Edition::Java => "java",
            Edition::Bedrock => "bedrock",
            Edition::Horizon => "horizon",
        }
    }

    /// In any case, like [`LoaderKind::parse`].
    pub fn parse(s: &str) -> Option<Edition> {
        match s.to_ascii_lowercase().as_str() {
            "java" => Some(Edition::Java),
            "bedrock" => Some(Edition::Bedrock),
            "horizon" => Some(Edition::Horizon),
            _ => None,
        }
    }
}

impl LoaderKind {
    /// La edición que abre este loader: Bedrock y Horizon son las suyas; el resto es Java.
    pub fn edition(&self) -> Edition {
        match self {
            LoaderKind::Bedrock => Edition::Bedrock,
            LoaderKind::Horizon => Edition::Horizon,
            _ => Edition::Java,
        }
    }
}

/// Como `parse`: un `instance.json` editado a mano con «Fabric» sigue siendo la instancia de
/// siempre y no desaparece de la lista. Al guardar se escribe en minúsculas. El error es el de
/// `parse_or_err`, así que no repite la lista de variantes.
impl<'de> Deserialize<'de> for LoaderKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        LoaderKind::parse_or_err(&s).map_err(serde::de::Error::custom)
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
    /// Campos de primer nivel que esta versión no conoce (los escribió una Shard más nueva). Se
    /// guardan tal cual al reescribir el archivo, para que una versión vieja no los borre. Solo
    /// primer nivel: dentro de `game`, `java`, `window`, `backups` e `imported_from` un campo
    /// desconocido sigue perdiéndose al reescribir. Tampoco son exactos los números que no caben
    /// en `i64`/`u64` (se pasan a `f64`: `1e20` pierde ceros, un entero de 128 bits se redondea) ni
    /// los decimales con más de ~17 dígitos; los enteros y textos sí se conservan tal cual.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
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
    } else if es_reservado_de_windows(&slug) {
        // `CON`, `AUX`… son dispositivos en Windows: no se puede crear una carpeta así.
        format!("instancia-{slug}")
    } else {
        slug
    }
}

/// Nombres de dispositivo de Windows (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`,
/// `LPT1`-`LPT9`). Recibe el slug, ya en minúsculas ASCII y sin puntos.
fn es_reservado_de_windows(slug: &str) -> bool {
    matches!(slug, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|p| {
            slug.strip_prefix(p)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        })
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

/// Id sin mayúsculas, para comparar ids como los discos que no las distinguen (NTFS en
/// Windows, APFS en macOS): letra a letra con la minúscula de Unicode, no solo ASCII, porque
/// esos discos también tratan `Ñ` y `ñ` como la misma carpeta. Es la regla simple, sin
/// contexto: no junta `ß` con `ss` ni una `é` compuesta con `e` + tilde. La sigma final `ς`
/// cuenta como `σ` (las dos son la minúscula de `Σ`); otras variantes de letra (`ſ`, `ϐ`…)
/// no se juntan.
fn sin_mayusculas(id: &str) -> String {
    id.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .collect()
}

/// Grupos de ids de `instances` que solo se diferencian en las mayúsculas (`survival` y
/// `Survival`), ordenados. En Windows y macOS serían la misma carpeta: no se pueden crear
/// así, pero pueden estar en disco (copiadas a mano en Linux). La CLI, el MCP y la UI lo
/// avisan al listar.
pub fn case_conflicts(instances: &[Instance]) -> Vec<Vec<String>> {
    let mut grupos: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for i in instances {
        grupos
            .entry(sin_mayusculas(&i.id))
            .or_default()
            .push(i.id.clone());
    }
    let mut out: Vec<Vec<String>> = grupos
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|mut g| {
            g.sort();
            g
        })
        .collect();
    out.sort();
    out
}

/// Aviso de un grupo de `case_conflicts`, para la CLI y el MCP.
pub fn case_conflict_warning(ids: &[String]) -> String {
    format!(
        "instances {} differ only in letter case: on Windows and macOS they would be the same \
         folder; rename one of their folders in instances",
        ids.join(", ")
    )
}

/// Otra carpeta de `instances` con el mismo nombre que `id` salvo por las mayúsculas.
pub(crate) fn otra_con_mayusculas(instances: &Path, id: &str) -> Result<Option<String>> {
    let entradas = match std::fs::read_dir(instances) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(instances, e)),
    };
    let clave = sin_mayusculas(id);
    for e in entradas {
        let e = e.map_err(|e| Error::io(instances, e))?;
        if let Ok(nombre) = e.file_name().into_string()
            && nombre != id
            && sin_mayusculas(&nombre) == clave
        {
            return Ok(Some(nombre));
        }
    }
    Ok(None)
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

    /// La instancia de una edición que se jugó más recientemente; si ninguna se jugó, la creada
    /// más recientemente. `NoInstanceOfEdition` si no hay ninguna.
    pub async fn latest_instance_of(&self, edition: Edition) -> Result<Instance> {
        self.list_instances()
            .await?
            .into_iter()
            .filter(|i| i.game.loader.edition() == edition)
            .max_by_key(|i| (i.last_played, i.created_at))
            .ok_or(Error::NoInstanceOfEdition(edition.as_str()))
    }

    /// Instancias de `instances/`, con el id de su carpeta. Si hay ids que solo se diferencian
    /// en mayúsculas (copiadas a mano), se listan igual: la CLI, el MCP y la UI lo avisan con
    /// `case_conflicts` (aquí no, o la CLI lo sacaría dos veces y fuera del JSON).
    pub async fn list_instances(&self) -> Result<Vec<Instance>> {
        let dir = self.paths().instances_dir();
        // Un solo salto al pool bloqueante: con cientos de instancias, un
        // `await` de `tokio::fs` por archivo cuesta más que leerlo.
        let mut out = blocking(move || leer_instancias(&dir)).await?;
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
    /// Si el sistema abre la carpeta con otro nombre que no es una variante en mayúsculas
    /// (en Windows `survival.` o `SURVIV~1`, en macOS una tilde en NFC o NFD), no existe:
    /// el id nunca es algo que no sea el nombre de una carpeta.
    pub async fn get_instance(&self, id: &str) -> Result<Instance> {
        let mut i: Instance = read_json(&self.instance_dir(id)?.join("instance.json"))
            .await?
            .ok_or_else(|| Error::InstanceNotFound(id.to_owned()))?;
        i.id = self
            .folder_name(id)
            .await
            .ok_or_else(|| Error::InstanceNotFound(id.to_owned()))?;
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
            if similar.is_none() && sin_mayusculas(&name) == sin_mayusculas(id) {
                similar = Some(name);
            }
        }
        similar
    }

    /// Busca por id exacto, nombre (sin distinguir mayúsculas) o prefijo único de id.
    pub async fn find_instance(&self, query: &str) -> Result<Instance> {
        // Todo id empieza por «»: con una consulta vacía (o solo espacios) la
        // única instancia saldría como resuelta sin que nadie la haya pedido.
        if query.trim().is_empty() {
            return Err(Error::InstanceNotFound(query.to_owned()));
        }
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

    /// Id libre a partir de un nombre (`slug`, `slug-2`…), con la regla de `create_instance`:
    /// error `instance_id_case_conflict` si el slug solo se diferencia en mayúsculas de otra
    /// instancia. Un id está ocupado si existe su instancia, otra que solo cambia en
    /// mayúsculas o su carpeta de backups (para no heredar backups ajenos).
    pub async fn unique_instance_id(&self, name: &str) -> Result<String> {
        let base = slugify(name);
        self.sin_choque_de_mayusculas(&base).await?;
        self.free_id(&base, 1).await
    }

    async fn free_id(&self, base: &str, n: u32) -> Result<String> {
        self.free_id_con(base, n, true).await
    }

    /// Como `free_id`, pero `backups_cuentan` decide si `backups/<id>` ocupa el id.
    async fn free_id_con(&self, base: &str, mut n: u32, backups_cuentan: bool) -> Result<String> {
        loop {
            let candidate = if n <= 1 {
                base.to_owned()
            } else {
                format!("{base}-{n}")
            };
            if !self.id_taken(&candidate, backups_cuentan).await? {
                return Ok(candidate);
            }
            n = n.max(1) + 1;
        }
    }

    async fn otra_con_mayusculas(&self, id: &str) -> Result<Option<String>> {
        let (dir, id) = (self.paths().instances_dir(), id.to_owned());
        blocking(move || otra_con_mayusculas(&dir, &id)).await
    }

    /// Error si ya hay una instancia cuyo id solo se diferencia de `id` en las mayúsculas.
    /// Crear e importar lo miran con el id que sale del nombre; los numerados (`id-2`) que
    /// chocan así se saltan como ocupados (`free_id`).
    async fn sin_choque_de_mayusculas(&self, id: &str) -> Result<()> {
        match self.otra_con_mayusculas(id).await? {
            Some(existing) => Err(Error::InstanceIdCaseConflict {
                id: id.to_owned(),
                existing,
            }),
            None => Ok(()),
        }
    }

    /// Un id está ocupado si existe su instancia, otra cuyo id solo cambia en mayúsculas o,
    /// con `backups_cuentan`, su carpeta de backups. Un error al mirar (permisos, E/S) se
    /// devuelve: contarlo como «ocupado» hacía que el bucle de `free_id` no terminara nunca.
    async fn id_taken(&self, id: &str, backups_cuentan: bool) -> Result<bool> {
        let dir = self.instance_dir(id)?;
        if tokio::fs::try_exists(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?
            || self.otra_con_mayusculas(id).await?.is_some()
        {
            return Ok(true);
        }
        if !backups_cuentan {
            return Ok(false);
        }
        let backups = self.paths().backups_dir().join(single_segment(id)?);
        tokio::fs::try_exists(&backups)
            .await
            .map_err(|e| Error::io(&backups, e))
    }

    /// Carpeta nueva y oculta en `instances/` donde una importación copia la instancia antes de
    /// colocarla con `place_imported`. Sin `instance.json` no se lista y ningún id empieza por
    /// punto, así que si se corta la importación no ocupa nada; la borra un arranque posterior.
    pub(crate) async fn import_staging_dir(&self) -> Result<PathBuf> {
        static SIGUIENTE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        loop {
            let n = SIGUIENTE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let nombre = format!("{IMPORT_STAGING}{}-{}-{n}", now_secs(), std::process::id());
            let dir = instances.join(nombre);
            match tokio::fs::create_dir(&dir).await {
                Ok(()) => return Ok(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Error::io(&dir, e)),
            }
        }
    }

    /// Coloca `staged` (de `import_staging_dir`, con su `.backups` si los hay) como la instancia
    /// `planned`, el id que previó el plan. Si entre el plan y ahora lo ocupó otro (su carpeta o
    /// `backups/<id>`), usa el siguiente libre: nunca se escribe en una carpeta ajena.
    ///
    /// `base` es el slug del nombre del que salió `planned`: `planned` es `base` o `base-N`, y
    /// el siguiente libre sigue desde ahí (`base-2`, `base-3`…), como al crear. La base no se deduce del
    /// texto: `survival-2024` es una base entera, no `survival` en la entrega 2024.
    pub(crate) async fn place_imported(
        &self,
        staged: &Path,
        planned: &str,
        base: &str,
        mut instance: Instance,
    ) -> Result<Instance> {
        // En fila con las recuperaciones, que también mueven una carpeta a un id reservado
        // (ver `restore_instance`).
        let _guard = self.inner.instances_lock.lock().await;
        self.sin_choque_de_mayusculas(base).await?;
        // `base-N` -> se sigue desde `N + 1`; `base` (o cualquier otra cosa) -> desde 2.
        let mut n = planned
            .strip_prefix(base)
            .and_then(|resto| resto.strip_prefix('-'))
            .and_then(|k| k.parse::<u32>().ok())
            .filter(|k| *k >= 2)
            .and_then(|k| k.checked_add(1))
            .unwrap_or(2);
        instance.id = planned.to_owned();
        loop {
            let (de, a) = (staged.to_path_buf(), self.instance_dir(&instance.id)?);
            let backups = self.paths().backups_dir().join(&instance.id);
            let nueva = instance.clone();
            // Reservar (`create_dir` exclusivo), mover, escribir `instance.json` y sacar los
            // backups van en el mismo hilo: si se suelta el futuro a medias, el hilo acaba igual
            // y no queda una carpeta sin instancia ocupando el id.
            let instances = self.paths().instances_dir();
            let id = instance.id.clone();
            let colocada = blocking(move || {
                if backups.try_exists().map_err(|e| Error::io(&backups, e))?
                    || otra_con_mayusculas(&instances, &id)?.is_some()
                {
                    return Ok(Err(std::io::ErrorKind::AlreadyExists.into()));
                }
                if let Err(e) = reservar_y_mover(&de, &a) {
                    return Ok(Err(e));
                }
                let r = colocar_recuperada(&a, &nueva, &backups);
                if r.is_err() {
                    // La carpeta la reservó esta importación: todo lo de dentro es suyo.
                    let _ = std::fs::remove_dir_all(&a);
                }
                r.map(Ok)
            });
            match colocada.await? {
                Ok(()) => return Ok(instance),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    instance.id = self.free_id(base, n).await?;
                    n = siguiente_n(base, &instance.id);
                }
                Err(e) => return Err(Error::io(staged, e)),
            }
        }
    }

    /// Borra las carpetas de importaciones cortadas (`import_staging_dir`) de hace más de un
    /// día: por el nombre son de una importación y por la fecha ya no sigue ninguna.
    pub(crate) async fn purge_stale_imports(&self) {
        let instances = self.paths().instances_dir();
        let ahora = now_secs();
        let _ = blocking(move || {
            let Ok(entradas) = std::fs::read_dir(&instances) else {
                return Ok(());
            };
            for e in entradas.flatten() {
                let nombre = e.file_name().to_string_lossy().into_owned();
                let creada = nombre
                    .strip_prefix(IMPORT_STAGING)
                    .and_then(|resto| resto.split('-').next())
                    .and_then(|t| t.parse::<i64>().ok());
                let es_carpeta = e.file_type().is_ok_and(|t| t.is_dir());
                if es_carpeta && creada.is_some_and(|t| ahora - t >= IMPORT_STAGING_MAX_SECS) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
            Ok(())
        })
        .await;
    }

    pub async fn create_instance(&self, new: NewInstance) -> Result<Instance> {
        let name = new.name.trim();
        if name.is_empty() {
            return Err(Error::InvalidInput("the name cannot be empty".into()));
        }
        self.validate_game(&new.game).await?;
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        let mut instance = Instance {
            schema: INSTANCE_SCHEMA,
            id: String::new(),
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
            extra: Default::default(),
        };
        let base = slugify(name);
        // En fila con importar y recuperar: si no, mirar las mayúsculas y reservar la carpeta
        // no van juntos, y crear «Survival» mientras se recupera `SURVIVAL` dejaba las dos.
        let _guard = self.inner.instances_lock.lock().await;
        self.sin_choque_de_mayusculas(&base).await?;
        let mut n = 1;
        loop {
            instance.id = self.free_id(&base, n).await?;
            let (dir, nueva) = (self.instance_dir(&instance.id)?, instance.clone());
            // La reserva (`create_dir` exclusivo: dos creaciones a la vez no comparten carpeta)
            // y `instance.json` van en el mismo hilo: si se suelta el futuro a medias, el hilo
            // acaba igual y no queda una carpeta sin instancia ocupando el id.
            if blocking(move || crear_en(&dir, &nueva)).await? {
                return Ok(instance);
            }
            n = siguiente_n(&base, &instance.id);
        }
    }

    /// Copia la instancia `id` en una nueva con su propio id: `game/` (mundos, mods,
    /// config), `content.json` y los ajustes. No copia sus backups, ni el registro de su
    /// partida, ni el deshacer de Doctor (apunta a backups de la original), ni una
    /// bisección a medias (es de la original), ni los enlaces simbólicos; el tiempo de
    /// juego empieza de cero. El nombre por defecto es «<nombre> (copia)» y el id sale de
    /// él como al crear (`-2`, `-3`… si está ocupado): nunca se escribe sobre otra
    /// instancia. Con el juego abierto falla con `instance_running` (los mundos se
    /// copiarían a medio guardar). En Bedrock solo se copia la ficha: los packs y mundos
    /// viven en la carpeta del motor, que comparten las dos.
    pub async fn duplicate_instance(&self, id: &str, name: Option<&str>) -> Result<Instance> {
        let original = self.get_instance(id).await?;
        self.ensure_instance_stopped(&original.id).await?;
        let name = match name.map(str::trim) {
            Some("") => return Err(Error::InvalidInput("the name cannot be empty".into())),
            Some(n) => n.to_owned(),
            None => format!("{} (copia)", original.name),
        };
        let planned = self.unique_instance_id(&name).await?;
        let staged = self.import_staging_dir().await?;
        let (from, to) = (self.instance_dir(&original.id)?, staged.clone());
        let original_id = original.id.clone();
        let copiada = blocking(move || {
            use crate::import::common::{Progress, Tree, copy_tree};
            // Como al importar: sin seguir enlaces simbólicos (uno absoluto seguiría
            // apuntando a la original y escribir en la copia la cambiaría).
            let propios = [
                crate::sessions::RECORD_FILE,
                crate::doctor::autofix::UNDO_FILE,
                crate::doctor::bisect::SNAPSHOT_DIR,
                TRASH_BACKUPS,
            ];
            let (mut tree, mut enlaces) = (Tree::default(), crate::notice::Warnings::default());
            let mut nombres: Vec<std::ffi::OsString> = std::fs::read_dir(&from)
                .map_err(|e| Error::io(&from, e))?
                .map(|e| e.map(|e| e.file_name()))
                .collect::<std::io::Result<_>>()
                .map_err(|e| Error::io(&from, e))?;
            nombres.sort();
            for nombre in nombres.iter().filter(|n| !propios.iter().any(|p| n == p)) {
                tree.add_path(&from, Path::new(nombre), &mut enlaces)
                    .map_err(|e| Error::io(from.join(nombre), e))?;
            }
            for aviso in enlaces.messages() {
                tracing::warn!(instance = %original_id, "{aviso}");
            }
            copy_tree(
                &from,
                &to,
                &tree,
                &Progress::new(crate::events::EventBus::new(), tree.files),
            )?;
            Ok(())
        })
        .await;
        let copia = Instance {
            name,
            created_at: now_secs(),
            last_played: None,
            playtime_seconds: 0,
            imported_from: None,
            ..original
        };
        let colocada = match copiada {
            Ok(()) => {
                self.place_imported(&staged, &planned, &slugify(&copia.name), copia)
                    .await
            }
            Err(e) => Err(e),
        };
        if colocada.is_err() {
            let _ = tokio::fs::remove_dir_all(&staged).await;
        }
        colocada
    }

    pub async fn save_instance(&self, instance: &Instance) -> Result<()> {
        write_json(
            &self.instance_dir(&instance.id)?.join("instance.json"),
            instance,
        )
        .await
    }

    /// Lee, modifica y guarda una instancia. Si cambia el juego, el loader tiene que ser
    /// compatible con la versión de Minecraft (`loader::check_game`); si no, no se guarda nada.
    ///
    /// El núcleo solo valida: no corrige el juego por su cuenta. Quien cambia `mc` o `loader`
    /// y quiere «la más reciente» tiene que dejar `loader_version` en `None` él mismo (la CLI
    /// en `instance set mc|loader`, el Picker de la UI); si la deja igual, es que la eligió.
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
        let before = instance.game.clone();
        f(&mut instance);
        // Solo lo que cambia: una instancia ya guardada puede seguir editándose.
        if instance.game != before {
            self.validate_game(&instance.game).await?;
        }
        instance.id = id_carpeta;
        // Un archivo de una versión más nueva conserva su `schema` (bajarlo lo haría pasar por
        // uno de esta) y sus campos de primer nivel desconocidos. No se rechaza la escritura: esta
        // versión guarda el archivo entero con los campos que conoce, y eso es una decisión
        // consciente, no un descuido.
        instance.schema = instance.schema.max(INSTANCE_SCHEMA);
        // Si la carpeta es un enlace, el JSON es el de la carpeta a la que apunta (otra
        // instancia): se guarda con el id que ya tenía, no con el del enlace.
        let dir = self.instance_dir(&instance.id)?;
        let es_enlace = tokio::fs::symlink_metadata(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?
            .file_type()
            .is_symlink();
        if es_enlace {
            let json = dir.join("instance.json");
            let mut guardada = instance.clone();
            if let Some(id) = read_json::<serde_json::Value>(&json)
                .await?
                .and_then(|v| v.get("id")?.as_str().map(str::to_owned))
            {
                guardada.id = id;
            }
            write_json(&json, &guardada).await?;
        } else {
            self.save_instance(&instance).await?;
        }
        Ok(instance)
    }

    /// Suma una sesión de juego al contador.
    pub async fn record_play_session(&self, id: &str, seconds: u64) -> Result<Instance> {
        self.update_instance(id, |i| {
            i.playtime_seconds = i.playtime_seconds.saturating_add(seconds);
            i.last_played = Some(now_secs());
        })
        .await
    }

    /// Manda la instancia a la papelera.
    /// Sus backups van con ella (`trash/<trash_id>/.backups`).
    pub async fn delete_instance(&self, id: &str) -> Result<TrashedInstance> {
        let instance = self.get_instance(id).await?;
        // Desde aquí, el id real de la carpeta: `id` puede venir con otras mayúsculas
        // (Windows, macOS) y no coincidiría con el de la partida vigilada.
        let id = instance.id.as_str();
        self.ensure_instance_stopped(id).await?;
        let from = self.instance_dir(id)?;
        // Un enlace en la papelera no se puede recuperar (relativo, ni se lista; absoluto,
        // falla al restaurar): se rechaza antes de tocar nada. La original no se toca.
        if tokio::fs::symlink_metadata(&from)
            .await
            .map_err(|e| Error::io(&from, e))?
            .file_type()
            .is_symlink()
        {
            return Err(Error::InvalidInput(format!(
                "instance \"{id}\" is a symbolic link and cannot be deleted: remove the link by hand"
            )));
        }
        let now = now_secs();
        let trash = self.paths().trash_dir();
        tokio::fs::create_dir_all(&trash)
            .await
            .map_err(|e| Error::io(&trash, e))?;
        // El JSON de la papelera lleva el id de la carpeta: el de una copia a mano trae
        // el de la original y `restore_instance` la devolvería con ese. Solo se reescribe
        // si difiere (un borrado normal deja el archivo tal cual, byte a byte) y se cambia
        // solo el campo `id`, sin pasar por `Instance`, para no perder campos que esta
        // versión no conoce. Se escribe antes de mover: si falla, no se movió nada.
        let json = from.join("instance.json");
        if let Some(mut crudo) = read_json::<serde_json::Value>(&json).await?
            && crudo.get("id").and_then(|v| v.as_str()) != Some(instance.id.as_str())
            && let Some(obj) = crudo.as_object_mut()
        {
            obj.insert("id".into(), instance.id.clone().into());
            write_json(&json, &crudo).await?;
        }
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
        // Se mira antes de mover nada: si no se puede comprobar, el error se devuelve
        // con la instancia en su sitio (tratarlo como «sin backups» los dejaría sueltos).
        let backups = self.paths().backups_dir().join(single_segment(id)?);
        let con_backups = tokio::fs::try_exists(&backups)
            .await
            .map_err(|e| Error::io(&backups, e))?;
        tokio::fs::rename(&from, &to)
            .await
            .map_err(|e| Error::io(&from, e))?;
        if con_backups && let Err(e) = tokio::fs::rename(&backups, to.join(TRASH_BACKUPS)).await {
            // Sin los backups la instancia no se queda en la papelera: iría partida.
            let _ = tokio::fs::rename(&to, &from).await;
            return Err(Error::io(&backups, e));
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
        // Más recientes primero; con la misma fecha, por `trash_id` (orden estable).
        out.sort_by(|a, b| {
            b.deleted_at
                .cmp(&a.deleted_at)
                .then_with(|| a.trash_id.cmp(&b.trash_id))
        });
        Ok(out)
    }

    /// Recupera una instancia de la papelera (con otro id si el original está ocupado, también
    /// si solo lo ocupa otro que se diferencia en mayúsculas: `Survival` en la papelera y
    /// `survival` en `instances/` da `Survival-2`). No falla por eso, para no dejarla atrapada.
    pub async fn restore_instance(&self, trash_id: &str) -> Result<Instance> {
        // Dos recuperaciones a la vez se ponen en fila y la segunda ya no encuentra la entrada.
        // Las reservas solas no bastan: en Windows `rename` puede seguir a la carpeta abierta y
        // no a su ruta, y las dos acabarían bien con la misma carpeta.
        let _guard = self.inner.instances_lock.lock().await;
        let from = self.paths().trash_dir().join(single_segment(trash_id)?);
        let mut instance: Instance = read_json(&from.join("instance.json"))
            .await?
            .ok_or_else(|| Error::InstanceNotFound(trash_id.to_owned()))?;
        // Un error al mirar se devuelve, con todo en la papelera: tratarlo como «sin
        // backups» dejaría `.backups` dentro de `instances/<id>`.
        let trashed_backups_dir = from.join(TRASH_BACKUPS);
        let con_backups = tokio::fs::try_exists(&trashed_backups_dir)
            .await
            .map_err(|e| Error::io(&trashed_backups_dir, e))?;
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        // El destino es un id libre que se reserva con `create_dir` exclusivo, como al crear
        // o importar: nunca la carpeta de otro. Si la papelera trae backups, `backups/<id>`
        // también ocupa el id (restos que no deben pisarse). Si no los trae, los de
        // `backups/<id>` son de esta instancia (un borrado antiguo que falló a medias) y se
        // reconectan solos con el id original.
        let base = std::mem::take(&mut instance.id);
        let mut n = 1;
        loop {
            instance.id = self.free_id_con(&base, n, con_backups).await?;
            let (de, a) = (from.clone(), self.instance_dir(&instance.id)?);
            let backups = self.paths().backups_dir().join(&instance.id);
            let recuperada = instance.clone();
            // Reservar, mover, poner el id nuevo en `instance.json` y sacar los backups van en
            // el mismo hilo: si se suelta el futuro a medias, el hilo acaba igual y no queda una
            // reserva vacía ni una instancia con el id de otra carpeta.
            let movida = blocking(move || {
                if let Err(e) = reservar_y_mover(&de, &a) {
                    return Ok(Err(e));
                }
                // El `instance.json` de la papelera tal cual, para devolverlo byte a byte.
                let antes = std::fs::read(a.join("instance.json")).ok();
                match colocar_recuperada(&a, &recuperada, &backups) {
                    Ok(()) => Ok(Ok(())),
                    Err(e) => {
                        // Todo o nada: si falla algún paso, la instancia vuelve a la
                        // papelera tal como estaba, con su `instance.json` original.
                        match std::fs::rename(&a, &de) {
                            Ok(()) => {
                                if let Some(antes) = antes {
                                    let _ = std::fs::write(de.join("instance.json"), antes);
                                }
                            }
                            Err(e) => tracing::warn!(
                                error = %e,
                                "could not put the instance back in the trash"
                            ),
                        }
                        Err(e)
                    }
                }
            });
            match movida.await? {
                Ok(()) => return Ok(instance),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    n = siguiente_n(&base, &instance.id);
                }
                Err(e) => return Err(Error::io(&from, e)),
            }
        }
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
    /// La app la llama al abrir (`Backend::schedule_maintenance`, en shard-ui).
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

/// Lee el `instance.json` de cada carpeta de `dir`, en el orden del disco, con el id de la
/// carpeta. Sin carpeta o sin `instance.json`, se salta; uno ilegible se avisa y se salta.
fn leer_instancias(dir: &Path) -> Result<Vec<Instance>> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(Error::io(dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let path = entry.path().join("instance.json");
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Instance>(&bytes) {
                Ok(mut i) => {
                    // El id es el nombre de la carpeta, diga lo que diga el JSON
                    // (una carpeta copiada a mano trae el id de la original).
                    let Ok(carpeta) = entry.file_name().into_string() else {
                        tracing::warn!(path = %path.display(), "folder with a non-UTF-8 name; skipped");
                        continue;
                    };
                    if single_segment(&carpeta).is_err() {
                        tracing::warn!(path = %path.display(), "folder whose name is not a valid id; skipped");
                        continue;
                    }
                    i.id = carpeta;
                    out.push(i);
                }
                Err(e) => {
                    let e = Error::json(path.display().to_string(), e);
                    tracing::warn!(error = %e, "unreadable instance");
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(error = %Error::io(&path, e), "unreadable instance"),
        }
    }
    Ok(out)
}

/// Número desde el que seguir buscando id tras ver ocupado `candidate` (`base` o `base-N`).
fn siguiente_n(base: &str, candidate: &str) -> u32 {
    candidate
        .strip_prefix(base)
        .and_then(|resto| resto.strip_prefix('-'))
        .and_then(|k| k.parse::<u32>().ok())
        .unwrap_or(1)
        .saturating_add(1)
}

/// Mueve `from` a `to` solo si `to` no existía: la reserva vacía con `create_dir` exclusivo
/// (`AlreadyExists` si es de otro) y renombra encima. Si no se puede mover, quita su reserva.
fn reservar_y_mover(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    // `rename` sustituye la carpeta vacía propia: en Linux, macOS y Windows 10+ sobre NTFS.
    let r = std::fs::rename(from, to);
    // FAT, exFAT o un Windows viejo no pisan una carpeta, y un antivirus o el indexador con un
    // archivo recién copiado abierto hacen fallar el `rename` un momento: se quita la reserva y
    // se prueba otra vez, con unas esperas cortas. Si en ese hueco otro la reserva, el `rename`
    // choca y se pasa al siguiente id.
    #[cfg(windows)]
    if r.as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
    {
        std::fs::remove_dir(to)?;
        let mut r = std::fs::rename(from, to);
        for ms in [50, 100, 200, 400, 800] {
            let denegado = r
                .as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
            if !denegado || to.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(ms));
            r = std::fs::rename(from, to);
        }
        return r.map_err(|e| {
            if to.exists() && from.exists() {
                std::io::ErrorKind::AlreadyExists.into()
            } else {
                e
            }
        });
    }
    if r.is_err() {
        let _ = std::fs::remove_dir(to);
    }
    r
}

/// Crea la instancia en `dir` si estaba libre (`false` si es de otro). Si falla a medias quita
/// lo que creó, que sigue vacío: sin `instance.json` la carpeta no se lista y ocuparía el id.
fn crear_en(dir: &Path, instance: &Instance) -> Result<bool> {
    match std::fs::create_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(Error::io(dir, e)),
    }
    let game = dir.join("game");
    let r = std::fs::create_dir(&game)
        .map_err(|e| Error::io(&game, e))
        .and_then(|()| write_json_std(&dir.join("instance.json"), instance));
    if r.is_err() {
        let _ = std::fs::remove_dir(&game);
        let _ = std::fs::remove_dir(dir);
    }
    r.map(|()| true)
}

/// Deja la instancia recién movida a `dir` con su id en `instance.json` y sus backups (de la
/// papelera o de la importación) en `backups`. Primero el id: es lo que usan las acciones
/// siguientes.
fn colocar_recuperada(dir: &Path, instance: &Instance, backups: &Path) -> Result<()> {
    write_json_std(&dir.join("instance.json"), instance)?;
    let dentro = dir.join(TRASH_BACKUPS);
    if dentro.exists() {
        if let Some(padre) = backups.parent() {
            std::fs::create_dir_all(padre).map_err(|e| Error::io(padre, e))?;
        }
        std::fs::rename(&dentro, backups).map_err(|e| Error::io(&dentro, e))?;
    }
    Ok(())
}

/// Fecha de borrado que lleva el nombre de una carpeta de la papelera (`<id>__<epoch>`).
fn trash_deleted_at(trash_id: &str) -> Option<i64> {
    trash_id
        .rsplit_once(TRASH_SEPARATOR)
        .and_then(|(_, t)| t.parse::<i64>().ok())
}

#[cfg(test)]
mod ida_y_vuelta;

#[cfg(test)]
mod mayusculas;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::core;
    use std::sync::Arc;

    /// Todas las variantes, en el orden de `posicion` (su `match` exhaustivo hace fallar la
    /// compilación al añadir una y obliga a ponerla aquí).
    const LOADERS: [LoaderKind; 9] = [
        LoaderKind::Vanilla,
        LoaderKind::Fabric,
        LoaderKind::Quilt,
        LoaderKind::Forge,
        LoaderKind::NeoForge,
        LoaderKind::LabyMod,
        LoaderKind::Custom,
        LoaderKind::Horizon,
        LoaderKind::Bedrock,
    ];

    fn posicion(l: LoaderKind) -> usize {
        match l {
            LoaderKind::Vanilla => 0,
            LoaderKind::Fabric => 1,
            LoaderKind::Quilt => 2,
            LoaderKind::Forge => 3,
            LoaderKind::NeoForge => 4,
            LoaderKind::LabyMod => 5,
            LoaderKind::Custom => 6,
            LoaderKind::Horizon => 7,
            LoaderKind::Bedrock => 8,
        }
    }

    #[test]
    fn edicion_de_cada_loader() {
        for l in LOADERS {
            let esperada = match l {
                LoaderKind::Bedrock => Edition::Bedrock,
                LoaderKind::Horizon => Edition::Horizon,
                _ => Edition::Java,
            };
            assert_eq!(l.edition(), esperada, "{l:?}");
        }
        for e in Edition::ALL {
            assert_eq!(Edition::parse(e.as_str()), Some(e));
        }
        // Like `LoaderKind::parse`: `--edition Java` works as `--loader Fabric` does.
        assert_eq!(Edition::parse("Java"), Some(Edition::Java));
        assert_eq!(Edition::parse("BEDROCK"), Some(Edition::Bedrock));
        assert_eq!(Edition::parse("pocket"), None);
    }

    #[test]
    fn loader_serde_acepta_cada_variante_en_cualquier_caja() {
        let pos: Vec<usize> = LOADERS.iter().map(|l| posicion(*l)).collect();
        assert_eq!(
            pos,
            (0..LOADERS.len()).collect::<Vec<_>>(),
            "falta una variante en LOADERS"
        );
        for l in LOADERS {
            let nombre = l.as_str();
            for texto in [nombre.to_owned(), nombre.to_uppercase()] {
                let json = serde_json::to_string(&texto).unwrap();
                assert_eq!(
                    serde_json::from_str::<LoaderKind>(&json).unwrap(),
                    l,
                    "{texto}"
                );
            }
            // Ida y vuelta: se escribe en minúsculas, igual que `as_str`.
            let escrito = serde_json::to_string(&l).unwrap();
            assert_eq!(escrito, format!("\"{nombre}\""));
            assert_eq!(serde_json::from_str::<LoaderKind>(&escrito).unwrap(), l);
        }
        let err = serde_json::from_str::<LoaderKind>("\"rift\"").unwrap_err();
        assert!(err.to_string().contains("unknown loader: rift"), "{err}");
    }

    #[test]
    fn loader_parse_or_err_conserva_el_mensaje() {
        assert_eq!(
            LoaderKind::parse_or_err("NeoForge").unwrap(),
            LoaderKind::NeoForge
        );
        let err = LoaderKind::parse_or_err("rift").unwrap_err();
        assert_eq!(err.kind(), "invalid_input");
        assert_eq!(err.to_string(), "unknown loader: rift");
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Fabulously Optimized"), "fabulously-optimized");
        assert_eq!(slugify("  Técnico   ñandú!! "), "tecnico-nandu");
        assert_eq!(slugify("¿?"), "instancia");
        assert_eq!(slugify(&"a".repeat(100)).len(), 48);
    }

    #[test]
    fn slugify_esquiva_los_nombres_reservados_de_windows() {
        assert_eq!(slugify("CON"), "instancia-con");
        assert_eq!(slugify(" Con "), "instancia-con");
        assert_eq!(slugify("LPT1"), "instancia-lpt1");
        assert_eq!(slugify("cóm1"), "instancia-com1");
        assert_eq!(slugify("aux-"), "instancia-aux");
        // Solo cuenta el nombre entero: el resto no se toca.
        assert_eq!(slugify("Consola"), "consola");
        assert_eq!(slugify("com0"), "com0");
        assert_eq!(slugify("com10"), "com10");
        assert_eq!(slugify("con 2"), "con-2");
        assert_eq!(slugify("instancia-con"), "instancia-con");
    }

    fn fabric() -> GameVersion {
        GameVersion {
            mc: "26.2".into(),
            loader: LoaderKind::Fabric,
            loader_version: Some("0.19.3".into()),
        }
    }

    /// Guarda una instancia con nombre y última partida dadas.
    async fn instancia(core: &Core, nombre: &str, jugada: Option<i64>) -> Instance {
        let mut i = core
            .create_instance(NewInstance {
                name: nombre.into(),
                game: fabric(),
            })
            .await
            .unwrap();
        i.last_played = jugada;
        core.save_instance(&i).await.unwrap();
        i
    }

    #[tokio::test]
    async fn la_mas_reciente_de_una_edicion() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let err = core.latest_instance_of(Edition::Java).await.unwrap_err();
        assert_eq!(err.kind(), "instance_not_found");
        assert!(err.to_string().starts_with("No java instances."));

        let vieja = instancia(&core, "Vieja", Some(100)).await;
        let _ = instancia(&core, "Sin jugar", None).await;
        let nueva = instancia(&core, "Nueva", Some(200)).await;
        let id = |e| core.latest_instance_of(e);
        assert_eq!(id(Edition::Java).await.unwrap().id, nueva.id);
        // La jugada gana a las que no se jugaron; sin jugar, la creada después.
        let mut v = core.get_instance(&vieja.id).await.unwrap();
        v.last_played = None;
        core.save_instance(&v).await.unwrap();
        let mut n = core.get_instance(&nueva.id).await.unwrap();
        n.last_played = None;
        core.save_instance(&n).await.unwrap();
        let elegida = id(Edition::Java).await.unwrap();
        let mas_nueva = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .max_by_key(|i| i.created_at)
            .unwrap();
        assert_eq!(elegida.created_at, mas_nueva.created_at);
        assert_eq!(
            id(Edition::Horizon).await.unwrap_err().kind(),
            "instance_not_found"
        );
    }

    #[tokio::test]
    async fn lista_sin_carpeta_de_instancias_es_vacia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let _ = std::fs::remove_dir_all(core.paths().instances_dir());
        assert!(core.list_instances().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn lista_ordena_por_ultima_partida_y_luego_por_nombre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        instancia(&core, "zeta", None).await;
        instancia(&core, "Beta", Some(10)).await;
        instancia(&core, "alfa", Some(10)).await;
        instancia(&core, "Reciente", Some(99)).await;
        instancia(&core, "Árbol", None).await;
        let nombres: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.name)
            .collect();
        // Más reciente primero; a igual fecha, por nombre sin mayúsculas (sin plegar tildes: «Árbol» va tras «zeta»).
        assert_eq!(nombres, ["Reciente", "alfa", "Beta", "zeta", "Árbol"]);
    }

    #[tokio::test]
    async fn lista_salta_lo_que_no_es_una_instancia_legible() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let buena = instancia(&core, "Buena", Some(5)).await;
        let raiz = core.paths().instances_dir();
        // JSON roto, carpeta vacía, archivo suelto y un `instance.json` que es una carpeta.
        std::fs::create_dir_all(raiz.join("rota")).unwrap();
        std::fs::write(raiz.join("rota/instance.json"), b"{ no es json").unwrap();
        std::fs::create_dir_all(raiz.join("vacia")).unwrap();
        std::fs::write(raiz.join("suelto.txt"), b"hola").unwrap();
        std::fs::create_dir_all(raiz.join("carpeta/instance.json")).unwrap();
        let lista = core.list_instances().await.unwrap();
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0].id, buena.id);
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

    /// Duplicar copia `game/`, `content.json` y los ajustes en una instancia nueva, sin
    /// los backups, el registro de la partida ni el tiempo jugado, y sin tocar la original.
    #[tokio::test]
    async fn duplicar_copia_la_instancia_sin_sus_backups() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut a = instancia(&core, "Survival", Some(1_700_000_000)).await;
        a.java.memory_mb = Some(4096);
        a.playtime_seconds = 600;
        core.save_instance(&a).await.unwrap();
        let carpeta = core.instance_dir(&a.id).unwrap();
        std::fs::create_dir_all(carpeta.join("game/saves/Mundo")).unwrap();
        std::fs::write(carpeta.join("game/saves/Mundo/level.dat"), "nivel").unwrap();
        std::fs::write(carpeta.join("content.json"), "{\"schema\":1,\"files\":[]}").unwrap();
        std::fs::write(carpeta.join(crate::sessions::RECORD_FILE), "{}").unwrap();
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();
        let antes = std::fs::read(carpeta.join("instance.json")).unwrap();

        let b = core.duplicate_instance(&a.id, None).await.unwrap();
        assert_eq!(b.id, "survival-copia");
        assert_eq!(b.name, "Survival (copia)");
        assert_eq!(b.game, a.game);
        assert_eq!(b.java.memory_mb, Some(4096));
        assert_eq!((b.playtime_seconds, b.last_played), (0, None));
        assert_eq!(core.get_instance(&b.id).await.unwrap().name, b.name);
        let copia = core.instance_dir(&b.id).unwrap();
        assert_eq!(
            std::fs::read_to_string(copia.join("game/saves/Mundo/level.dat")).unwrap(),
            "nivel"
        );
        assert!(copia.join("content.json").is_file());
        assert!(!copia.join(crate::sessions::RECORD_FILE).exists());
        assert!(!core.paths().backups_dir().join(&b.id).exists());
        // La original, intacta.
        assert_eq!(std::fs::read(carpeta.join("instance.json")).unwrap(), antes);
        assert!(backups.join("backup-1.zip").is_file());
        // Ni carpetas de copia a medias.
        let sueltas: Vec<_> = std::fs::read_dir(core.paths().instances_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(sueltas.is_empty(), "{sueltas:?}");
    }

    /// Duplicar no copia enlaces simbólicos (escribir a través de la copia cambiaría la
    /// original) ni una bisección a medias de la original.
    #[cfg(unix)]
    #[tokio::test]
    async fn duplicar_no_copia_enlaces_ni_la_biseccion() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let carpeta = core.instance_dir(&a.id).unwrap();
        let fuera = dir.path().join("fuera");
        std::fs::create_dir_all(&fuera).unwrap();
        std::fs::create_dir_all(carpeta.join("game/mods")).unwrap();
        std::fs::write(carpeta.join("game/mods/a.jar"), "jar").unwrap();
        std::os::unix::fs::symlink(&fuera, carpeta.join("game/saves")).unwrap();
        std::os::unix::fs::symlink(fuera.join("x"), carpeta.join("game/mods/enlace.jar")).unwrap();
        std::fs::create_dir_all(carpeta.join(".doctor-bisect")).unwrap();
        std::fs::write(carpeta.join(".doctor-bisect/state.json"), "{}").unwrap();

        let b = core.duplicate_instance(&a.id, None).await.unwrap();
        let copia = core.instance_dir(&b.id).unwrap();
        assert_eq!(
            std::fs::read_to_string(copia.join("game/mods/a.jar")).unwrap(),
            "jar"
        );
        for sin in ["game/saves", "game/mods/enlace.jar", ".doctor-bisect"] {
            assert!(std::fs::symlink_metadata(copia.join(sin)).is_err(), "{sin}");
        }
        assert!(carpeta.join(".doctor-bisect/state.json").is_file());
    }

    /// Con un nombre cuyo id ya existe, la copia toma el siguiente libre: no pisa nada.
    #[tokio::test]
    async fn duplicar_no_pisa_otra_instancia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let otra = nueva(&core, "Otra").await;
        let json_otra =
            std::fs::read(core.instance_dir(&otra.id).unwrap().join("instance.json")).unwrap();

        let b = core.duplicate_instance(&a.id, Some("Otra")).await.unwrap();
        assert_eq!(b.id, "otra-2");
        assert_eq!(b.name, "Otra");
        assert_eq!(
            std::fs::read(core.instance_dir(&otra.id).unwrap().join("instance.json")).unwrap(),
            json_otra
        );
        // Otra copia con el nombre por defecto tampoco choca con la primera.
        let c = core.duplicate_instance(&a.id, None).await.unwrap();
        let d = core.duplicate_instance(&a.id, None).await.unwrap();
        assert_eq!(
            (c.id.as_str(), d.id.as_str()),
            ("survival-copia", "survival-copia-2")
        );
        assert!(matches!(
            core.duplicate_instance(&a.id, Some("  ")).await,
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            core.duplicate_instance("nada", None).await,
            Err(Error::InstanceNotFound(_))
        ));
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
        let caducada = trash.join(format!(
            "{}__{}",
            vieja.id,
            now_secs() - TRASH_RETENTION_SECS
        ));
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
        assert!(
            core.paths()
                .trash_dir()
                .join(&t.trash_id)
                .join(".backups/backup-1.zip")
                .exists()
        );
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, a.id);
        assert_eq!(
            std::fs::read_to_string(game.join("options.txt")).unwrap(),
            "fov:90"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("backup-1.zip")).unwrap(),
            "zip"
        );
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
        assert_eq!(
            core.get_instance("hardcore-2").await.unwrap().id,
            "hardcore-2"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore-2/viejo.zip")).unwrap(),
            "viejo"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore/nuevo.zip")).unwrap(),
            "nuevo"
        );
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

    /// Lo que deja `import_staging_dir` + `place_imported` (una importación) con una marca en
    /// `game/` y el nombre «Importada». Devuelve el id que le tocó.
    async fn importar(core: &Core, previsto: &str, base: &str) -> String {
        let staged = core.import_staging_dir().await.unwrap();
        std::fs::create_dir(staged.join("game")).unwrap();
        std::fs::write(staged.join("game/marca"), "importada").unwrap();
        let instance = Instance {
            schema: INSTANCE_SCHEMA,
            id: String::new(),
            name: "Importada".into(),
            game: fabric(),
            created_at: now_secs(),
            last_played: None,
            playtime_seconds: 0,
            java: JavaSettings::default(),
            window: WindowSettings::default(),
            backups: BackupSettings::default(),
            dev_console: false,
            imported_from: None,
            extra: Default::default(),
        };
        core.place_imported(&staged, previsto, base, instance)
            .await
            .unwrap()
            .id
    }

    /// Recuperar e importar con el mismo id a la vez: cada una se queda con una carpeta
    /// distinta y con lo suyo. El `Barrier` junta los dos lados en cada ronda.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn recuperar_e_importar_a_la_vez_no_comparten_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(core(dir.path()).await);
        for ronda in 0..200 {
            let nombre = format!("Ronda {ronda}");
            let a = nueva(&core, &nombre).await;
            let t = core.delete_instance(&a.id).await.unwrap();
            let barrera = Arc::new(tokio::sync::Barrier::new(2));
            let recuperar = {
                let (core, barrera, trash_id) = (core.clone(), barrera.clone(), t.trash_id.clone());
                tokio::spawn(async move {
                    barrera.wait().await;
                    core.restore_instance(&trash_id).await.unwrap()
                })
            };
            let importar = {
                let (core, barrera, id) = (core.clone(), barrera.clone(), a.id.clone());
                tokio::spawn(async move {
                    barrera.wait().await;
                    importar(&core, &id, &id).await
                })
            };
            let recuperada = recuperar.await.unwrap();
            let importada = importar.await.unwrap();
            assert_ne!(
                recuperada.id, importada,
                "ronda {ronda}: se quedaron el mismo id"
            );
            assert_eq!(
                core.get_instance(&recuperada.id).await.unwrap().name,
                nombre
            );
            assert!(
                core.instance_game_dir(&recuperada.id).unwrap().is_dir(),
                "ronda {ronda}: falta la carpeta recuperada"
            );
            assert!(
                !core
                    .instance_game_dir(&recuperada.id)
                    .unwrap()
                    .join("marca")
                    .exists(),
                "ronda {ronda}: la importación escribió en la recuperada"
            );
            assert_eq!(
                core.get_instance(&importada).await.unwrap().name,
                "Importada"
            );
            let marca = core.instance_game_dir(&importada).unwrap().join("marca");
            assert_eq!(std::fs::read_to_string(marca).unwrap(), "importada");
        }
    }

    /// Al abrir se borran las carpetas de importaciones cortadas de hace más de un día; las
    /// recientes (puede seguir otra importación) y lo demás no se tocan.
    #[tokio::test]
    async fn abrir_borra_solo_importaciones_cortadas_viejas() {
        let dir = tempfile::tempdir().unwrap();
        let instances = dir.path().join("instances");
        let vieja = instances.join(format!(
            "{IMPORT_STAGING}{}-1-0",
            now_secs() - 2 * 24 * 3600
        ));
        let reciente = instances.join(format!("{IMPORT_STAGING}{}-1-0", now_secs()));
        let ajenas = [
            instances.join(".importando"),
            instances.join(".otra-cosa-0"),
            instances.join("importando-0-1-0"),
            instances.join(format!("{IMPORT_STAGING}no-es-fecha")),
        ];
        for d in [&vieja, &reciente].into_iter().chain(&ajenas) {
            std::fs::create_dir_all(d.join("game")).unwrap();
            std::fs::write(d.join("game/mundo.dat"), "datos").unwrap();
        }
        let core = core(dir.path()).await;
        assert!(!vieja.exists());
        assert!(reciente.join("game/mundo.dat").exists());
        for d in &ajenas {
            assert!(d.join("game/mundo.dat").exists(), "{}", d.display());
        }
        assert!(core.list_instances().await.unwrap().is_empty());
    }

    /// Dos recuperaciones de la misma entrada: una gana y la otra falla sin dejar una carpeta
    /// vacía reservada.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn recuperar_dos_veces_lo_mismo_no_deja_reservas() {
        for ronda in 0..50 {
            let dir = tempfile::tempdir().unwrap();
            let core = Arc::new(core(dir.path()).await);
            let a = nueva(&core, "Doble").await;
            let t = core.delete_instance(&a.id).await.unwrap();
            let barrera = Arc::new(tokio::sync::Barrier::new(2));
            let lanzar = || {
                let (core, barrera, trash_id) = (core.clone(), barrera.clone(), t.trash_id.clone());
                tokio::spawn(async move {
                    barrera.wait().await;
                    core.restore_instance(&trash_id).await
                })
            };
            let (x, y) = (lanzar(), lanzar());
            let resultados = [x.await.unwrap(), y.await.unwrap()];
            let bien: Vec<_> = resultados.iter().filter_map(|r| r.as_ref().ok()).collect();
            assert_eq!(bien.len(), 1, "ronda {ronda}: {resultados:?}");
            let carpetas = std::fs::read_dir(core.paths().instances_dir())
                .unwrap()
                .count();
            assert_eq!(carpetas, 1, "ronda {ronda}: sobra una carpeta reservada");
            assert!(core.instance_game_dir(&bien[0].id).unwrap().is_dir());
        }
    }

    /// Lo que queda en `instances/` tras cortar: cada carpeta es una instancia completa cuyo
    /// `instance.json` lleva el id de su carpeta y sin `.backups` dentro. Devuelve los ids.
    fn instancias_coherentes(datos: &std::path::Path, corte: usize) -> Vec<String> {
        let entradas = match std::fs::read_dir(datos.join("instances")) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => panic!("{e}"),
        };
        let mut ids = Vec::new();
        for e in entradas {
            let d = e.unwrap().path();
            let carpeta = d.file_name().unwrap().to_string_lossy().into_owned();
            let json = std::fs::read(d.join("instance.json"))
                .unwrap_or_else(|_| panic!("corte {corte}: {carpeta} se quedó sin instance.json"));
            let inst: Instance = serde_json::from_slice(&json).unwrap();
            assert_eq!(inst.id, carpeta, "corte {corte}: id cruzado en {carpeta}");
            assert!(
                d.join("game").is_dir(),
                "corte {corte}: {carpeta} sin game/"
            );
            assert!(
                !d.join(TRASH_BACKUPS).exists(),
                "corte {corte}: {carpeta} se quedó con los backups dentro"
            );
            ids.push(carpeta);
        }
        ids.sort();
        ids
    }

    /// Corre `f` en un runtime propio y lo suelta tras `cortes` despertares. `true` si terminó
    /// antes. Soltar el runtime espera a las operaciones de disco que quedaron en marcha.
    fn cortar_tras<F, Fut>(datos: &std::path::Path, cortes: usize, f: F) -> bool
    where
        F: FnOnce(Core) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        use std::task::Poll;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let terminada = rt.block_on(async {
            let core = core(datos).await;
            let mut tarea = std::pin::pin!(f(core));
            let mut despertares = 0;
            std::future::poll_fn(|cx| {
                if despertares == cortes {
                    return Poll::Ready(false);
                }
                despertares += 1;
                tarea.as_mut().poll(cx).map(|()| true)
            })
            .await
        });
        drop(rt);
        terminada
    }

    /// Soltar la recuperación a medias (se cierra la ventana, un timeout) deja la instancia
    /// en la papelera o recuperada entera: sin una carpeta vacía que ocupe el id, sin un
    /// `instance.json` con el id de otra carpeta y con sus backups en `backups/<id>`. Con el
    /// id original libre y ocupado. Se corta tras `cortes` despertares, cada vez uno más.
    #[test]
    fn recuperar_cancelado_no_deja_reservas() {
        for ocupado in [true, false] {
            let mut terminada = false;
            for cortes in 0..400 {
                let dir = tempfile::tempdir().unwrap();
                let trash_id = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        let core = core(dir.path()).await;
                        let a = nueva(&core, "Cortada").await;
                        let propios = core.paths().backups_dir().join(&a.id);
                        std::fs::create_dir_all(&propios).unwrap();
                        std::fs::write(propios.join("propio.zip"), "propio").unwrap();
                        let t = core.delete_instance(&a.id).await.unwrap();
                        if ocupado {
                            nueva(&core, "Cortada").await;
                        }
                        t.trash_id
                    });
                // Lo previo no cuenta como despertar: se corta solo la recuperación.
                terminada = cortar_tras(dir.path(), cortes, |core| async move {
                    core.restore_instance(&trash_id).await.unwrap();
                });
                let ids = instancias_coherentes(dir.path(), cortes);
                let en_papelera = std::fs::read_dir(dir.path().join("trash")).unwrap().count();
                let ajenas = usize::from(ocupado);
                assert_eq!(
                    ids.len() + en_papelera,
                    1 + ajenas,
                    "corte {cortes}: {ids:?}, {en_papelera} en la papelera"
                );
                let backups = dir.path().join("backups");
                if en_papelera == 0 {
                    let id = if ocupado { "cortada-2" } else { "cortada" };
                    assert!(ids.contains(&id.to_owned()), "corte {cortes}: {ids:?}");
                    assert_eq!(
                        std::fs::read_to_string(backups.join(id).join("propio.zip")).unwrap(),
                        "propio",
                        "corte {cortes}: los backups no siguieron a la instancia"
                    );
                }
                if ocupado {
                    assert!(
                        !backups.join("cortada/propio.zip").exists(),
                        "corte {cortes}: los backups fueron a la otra instancia"
                    );
                }
                if terminada {
                    break;
                }
            }
            assert!(terminada, "la recuperación no terminó en 400 despertares");
        }
    }

    /// Soltar la creación a medias no deja una carpeta sin `instance.json` (invisible en la
    /// lista) que ocupe el id para siempre: o no hay instancia o está entera.
    #[test]
    fn crear_cancelado_no_deja_reservas() {
        for cortes in 0..400 {
            let dir = tempfile::tempdir().unwrap();
            let terminada = cortar_tras(dir.path(), cortes, |core| async move {
                nueva(&core, "Cortada").await;
            });
            let ids = instancias_coherentes(dir.path(), cortes);
            assert!(ids.len() <= 1, "corte {cortes}: {ids:?}");
            if terminada {
                assert_eq!(ids, ["cortada"], "corte {cortes}");
                return;
            }
        }
        panic!("la creación no terminó en 400 despertares");
    }

    #[tokio::test]
    async fn borrar_recuperar_y_borrar_en_el_mismo_segundo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Rapida").await;
        std::fs::write(
            core.instance_game_dir(&a.id).unwrap().join("mundo.dat"),
            "1",
        )
        .unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        core.restore_instance(&t.trash_id).await.unwrap();
        let t2 = core.delete_instance(&a.id).await.unwrap();
        let papelera = core.list_trash().await.unwrap();
        assert_eq!(papelera.len(), 1);
        assert_eq!(papelera[0].trash_id, t2.trash_id);
        let dat = core
            .paths()
            .trash_dir()
            .join(&t2.trash_id)
            .join("game/mundo.dat");
        assert_eq!(std::fs::read_to_string(dat).unwrap(), "1");
    }

    #[tokio::test]
    async fn borrar_el_mismo_id_dos_veces_en_el_mismo_segundo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Doble").await;
        std::fs::write(
            core.instance_game_dir(&a.id).unwrap().join("mundo.dat"),
            "primera",
        )
        .unwrap();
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
        std::fs::write(
            core.instance_game_dir(&b.id).unwrap().join("mundo.dat"),
            "segunda",
        )
        .unwrap();

        let t = core.delete_instance(&b.id).await.unwrap();
        let dat = trash.join(&t.trash_id).join("game/mundo.dat");
        assert_eq!(std::fs::read_to_string(dat).unwrap(), "segunda");
        let mut datos: Vec<String> = core
            .list_trash()
            .await
            .unwrap()
            .iter()
            .map(|t| {
                std::fs::read_to_string(trash.join(&t.trash_id).join("game/mundo.dat")).unwrap()
            })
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
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            core.delete_instance(&a.id),
        )
        .await;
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
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            core.unique_instance_id("Bloqueada"),
        )
        .await;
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

    /// En discos que distinguen mayúsculas `survival` y `SURVIVAL` copiadas a mano son dos
    /// instancias: cada una es su id y listar (con aviso), buscar, respaldar y borrar actúan
    /// sobre la suya.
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
        assert_eq!(
            case_conflicts(&core.list_instances().await.unwrap()),
            [["SURVIVAL", "survival"]]
        );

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
        // Recuperar no vuelve a dejar dos ids que solo cambian en mayúsculas: toma otro.
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "SURVIVAL-2");
        assert!(backups.join("SURVIVAL-2").is_dir());
        assert_eq!(carpetas(&core), ["SURVIVAL-2", "survival"]);
    }

    /// En discos que no distinguen mayúsculas (Windows, macOS) `update_instance("SURVIVAL")`
    /// abre la carpeta `survival`: lo guardado y lo devuelto llevan el id de la carpeta.
    /// En Linux `SURVIVAL` no existe y el cuerpo no se ejecuta: esa limitación es de la
    /// prueba, no del arreglo. La misma línea (`instance.id = id_carpeta`) sí se ejecuta
    /// en cualquier sistema con `actualizar_ignora_el_id_que_pone_el_cierre`.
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

    /// El cierre de `update_instance` no puede cambiar el id: se guarda en la carpeta
    /// por la que se abrió y no aparece ninguna carpeta nueva. Corre en todos los sistemas.
    #[tokio::test]
    async fn actualizar_ignora_el_id_que_pone_el_cierre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let u = core
            .update_instance("survival", |i| {
                i.id = "otro".into();
                i.name = "Otro".into();
            })
            .await
            .unwrap();
        assert_eq!(u.id, "survival");
        assert_eq!(carpetas(&core), ["survival"]);
        let g = core.get_instance("survival").await.unwrap();
        assert_eq!((g.id.as_str(), g.name.as_str()), ("survival", "Otro"));
        assert!(core.get_instance("otro").await.is_err());
        comprobar_ids(&core).await;
    }

    /// Actualizar una copia a mano (su JSON trae el id de la original) solo toca su
    /// carpeta: la original queda igual y, como se guarda con el id de la carpeta, el
    /// JSON de la copia deja de llevar el ajeno.
    #[tokio::test]
    async fn actualizar_una_copia_a_mano_solo_toca_su_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let u = core
            .update_instance("survival-copia", |i| i.name = "Copia".into())
            .await
            .unwrap();
        assert_eq!(
            (u.id.as_str(), u.name.as_str()),
            ("survival-copia", "Copia")
        );
        assert_eq!(
            core.get_instance("survival").await.unwrap().name,
            "Survival"
        );
        let json = std::fs::read_to_string(instances.join("survival-copia/instance.json")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["id"], "survival-copia");
        comprobar_ids(&core).await;
    }

    /// Un enlace a una carpeta de instancia cuenta como otra instancia, con el id de su
    /// nombre, sobre los mismos datos: no se repite ningún id y cada uno se abre por el suyo.
    #[cfg(unix)]
    #[tokio::test]
    async fn un_enlace_a_una_carpeta_es_otra_instancia_con_su_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        std::os::unix::fs::symlink("survival", instances.join("alias")).unwrap();
        let mut ids: Vec<String> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["alias", "survival"]);
        assert_eq!(core.get_instance("alias").await.unwrap().id, "alias");
        assert_eq!(core.get_instance("survival").await.unwrap().id, "survival");
        comprobar_ids(&core).await;
    }

    /// Una instancia que es un enlace (relativo o absoluto) no se borra: en la papelera
    /// no se podría recuperar. Error claro y nada cambia: ni el enlace, ni la papelera,
    /// ni el JSON ni la carpeta de la original.
    #[cfg(unix)]
    #[tokio::test]
    async fn borrar_un_enlace_se_rechaza_y_no_cambia_nada() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        let json = instances.join("survival/instance.json");
        let antes = std::fs::read_to_string(&json).unwrap();
        let absoluto = instances.join("survival");
        std::os::unix::fs::symlink("survival", instances.join("relativo")).unwrap();
        std::os::unix::fs::symlink(&absoluto, instances.join("absoluto")).unwrap();
        for alias in ["relativo", "absoluto"] {
            let e = core.delete_instance(alias).await.unwrap_err();
            assert_eq!(e.kind(), "invalid_input", "{e}");
            assert!(e.to_string().contains("symbolic link"), "{e}");
            assert!(std::fs::symlink_metadata(instances.join(alias)).is_ok());
        }
        assert_eq!(std::fs::read_to_string(&json).unwrap(), antes);
        assert!(core.list_trash().await.unwrap().is_empty());
        assert_eq!(
            std::fs::read_dir(core.paths().trash_dir()).map_or(0, |d| d.count()),
            0
        );
        assert_eq!(core.get_instance("survival").await.unwrap().id, "survival");
        // Una carpeta normal se borra como siempre.
        core.delete_instance("survival").await.unwrap();
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
    }

    /// Actualizar por un enlace cambia los datos (son los mismos) pero no escribe el id
    /// del enlace en el JSON de la original: sigue con `"id": "survival"`.
    #[cfg(unix)]
    #[tokio::test]
    async fn actualizar_por_un_enlace_no_cambia_el_id_de_la_original() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        std::os::unix::fs::symlink("survival", instances.join("alias")).unwrap();
        let r = core
            .update_instance("alias", |i| i.name = "Otro nombre".into())
            .await
            .unwrap();
        assert_eq!(r.id, "alias");
        let json: serde_json::Value = serde_json::from_slice(
            &std::fs::read(instances.join("survival/instance.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(json["id"], "survival");
        assert_eq!(json["name"], "Otro nombre");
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

    /// Un borrado normal no toca el `instance.json`: en la papelera queda byte a byte
    /// como estaba, con los campos que esta versión no conoce (de una versión más nueva).
    #[tokio::test]
    async fn borrar_deja_el_json_de_la_papelera_intacto() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let json = core
            .paths()
            .instances_dir()
            .join(&a.id)
            .join("instance.json");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        v["campo_futuro"] = serde_json::json!({ "x": [1, 2] });
        // Formato propio (sin sangrías ni salto final) para notar cualquier reescritura.
        let original = serde_json::to_vec(&v).unwrap();
        std::fs::write(&json, &original).unwrap();

        let t = core.delete_instance(&a.id).await.unwrap();
        let en_papelera = core
            .paths()
            .trash_dir()
            .join(&t.trash_id)
            .join("instance.json");
        assert_eq!(std::fs::read(en_papelera).unwrap(), original);
    }

    /// En una copia a mano solo cambia el `id` del JSON de la papelera: lo demás,
    /// campos desconocidos incluidos, se conserva.
    #[tokio::test]
    async fn borrar_una_copia_solo_corrige_el_id_del_json() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let json = instances.join("survival-copia/instance.json");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        v["campo_futuro"] = serde_json::json!("sigue");
        std::fs::write(&json, serde_json::to_vec(&v).unwrap()).unwrap();

        let t = core.delete_instance("survival-copia").await.unwrap();
        let en_papelera = core
            .paths()
            .trash_dir()
            .join(&t.trash_id)
            .join("instance.json");
        let guardado: serde_json::Value =
            serde_json::from_slice(&std::fs::read(en_papelera).unwrap()).unwrap();
        v["id"] = "survival-copia".into();
        assert_eq!(guardado, v);
    }

    /// Con el mismo segundo de borrado, la papelera sale siempre en el mismo orden
    /// (por `trash_id`), no en el de `read_dir`.
    #[tokio::test]
    async fn papelera_con_la_misma_fecha_sale_ordenada() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Mundo").await;
        let json = std::fs::read(
            core.paths()
                .instances_dir()
                .join(&a.id)
                .join("instance.json"),
        )
        .unwrap();
        let trash = core.paths().trash_dir();
        for nombre in ["c__100", "a__100", "b__100", "z__200"] {
            std::fs::create_dir_all(trash.join(nombre)).unwrap();
            std::fs::write(trash.join(nombre).join("instance.json"), &json).unwrap();
        }
        let ids: Vec<_> = core
            .list_trash()
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.trash_id)
            .collect();
        assert_eq!(ids, ["z__200", "a__100", "b__100", "c__100"]);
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

    /// Una carpeta hecha a mano con `\` en el nombre no es un id usable: no se lista.
    #[cfg(unix)]
    #[tokio::test]
    async fn carpeta_con_barra_invertida_no_se_lista() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = instancia(&core, "Normal", None).await;
        let instances = core.paths().instances_dir();
        let rara = instances.join("a\\b");
        std::fs::create_dir(&rara).unwrap();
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
        assert!(core.get_instance("a\\b").await.is_err());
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

        /// Todo id que devuelve `list_instances` se abre con `get_instance`, aunque haya
        /// carpetas hechas a mano con nombres raros, y la instancia válida sigue en la lista.
        #[cfg(unix)]
        #[test]
        fn ids_listados_se_abren(
            nombres in proptest::collection::vec(
                proptest::prop_oneof![
                    3 => "[ab. \\\\-]{1,6}",
                    1 => r"a\\b|\\|\.\.\.| |con|nul|a\.|\.a|a b\\c",
                ],
                1..8,
            )
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let valida = instancia(&core, "Valida", None).await;
                let instances = core.paths().instances_dir();
                let json = instances.join(&valida.id).join("instance.json");
                for nombre in nombres {
                    let carpeta = instances.join(&nombre);
                    // «.» y «..» no se pueden crear; los que ya existen se saltan.
                    if std::fs::create_dir(&carpeta).is_err() { continue; }
                    std::fs::copy(&json, carpeta.join("instance.json")).unwrap();
                }
                let listadas = core.list_instances().await.unwrap();
                proptest::prop_assert!(listadas.iter().any(|i| i.id == valida.id));
                for i in &listadas {
                    proptest::prop_assert!(
                        core.get_instance(&i.id).await.is_ok(),
                        "id listado que no abre: {:?}", i.id
                    );
                }
                Ok(())
            })?;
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

        /// El id nunca es un nombre de dispositivo de Windows (`CON`, `AUX`, `COM1`…),
        /// escriban como lo escriban: con mayúsculas, tildes o separadores alrededor.
        #[test]
        fn slugify_no_da_nombres_reservados_de_windows(nombre in nombre_reservado()) {
            let s = slugify(&nombre);
            proptest::prop_assert!(!RESERVADOS_WINDOWS.contains(&s.as_str()), "{nombre:?} dio {s:?}");
            proptest::prop_assert_eq!(slugify(&s), s.clone());
            proptest::prop_assert!(s.len() <= 48);
            proptest::prop_assert!(single_segment(&s).is_ok());
        }
    }

    /// Lista escrita a mano, aparte de la del código.
    const RESERVADOS_WINDOWS: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];

    /// Un reservado de Windows con mayúsculas, tildes y separadores alrededor, o un
    /// nombre cualquiera.
    fn nombre_reservado() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        let base = prop::sample::select(vec![
            "con", "prn", "aux", "nul", "com1", "com5", "com9", "lpt1", "lpt9", "cóm1", "Cón",
            "ÁUX", "nüL", "LPT1", "Con", "NUL", "com0", "com10", "lpt0", "consola", "auxiliar",
        ]);
        let borde = prop::sample::select(vec!["", " ", "-", "  ", "--", "_", "!", ".", " - "]);
        (base, borde.clone(), borde, any::<bool>()).prop_map(|(b, a, d, mayus)| {
            let b = if mayus {
                b.to_uppercase()
            } else {
                b.to_owned()
            };
            format!("{a}{b}{d}")
        })
    }

    /// Un sufijo en el tope de `u32` no desborda (antes: panic en debug, vuelta a 0 en release).
    #[tokio::test]
    async fn reservar_con_sufijo_en_el_tope_de_u32_no_desborda() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let previsto = "pack-4294967295";
        std::fs::create_dir_all(core.instance_dir(previsto).unwrap()).unwrap();
        // Previsto como `pack-N` de la base `pack`.
        assert_eq!(importar(&core, previsto, "pack").await, "pack-2");
        // Previsto como base entera.
        assert_eq!(
            importar(&core, previsto, previsto).await,
            "pack-4294967295-2"
        );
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

        #[derive(Debug, Clone)]
        enum ConsultaVacia {
            Texto(&'static str),
            Id(usize),
            /// Los primeros `n` caracteres del id (`n = 0` es la consulta vacía).
            Prefijo(usize, usize),
            OtraCaja(usize),
            Cualquiera(String),
        }

        fn consulta_vacia_o_parecida() -> impl Strategy<Value = ConsultaVacia> {
            prop_oneof![
                prop::sample::select(vec!["", " ", "  ", "\t", " \n ", "\u{a0}"])
                    .prop_map(ConsultaVacia::Texto),
                (0usize..6).prop_map(ConsultaVacia::Id),
                ((0usize..6), 0usize..8).prop_map(|(i, n)| ConsultaVacia::Prefijo(i, n)),
                (0usize..6).prop_map(ConsultaVacia::OtraCaja),
                "\\PC{0,12}".prop_map(ConsultaVacia::Cualquiera),
            ]
        }

        fn texto_vacio(c: &ConsultaVacia, todas: &[(String, String)]) -> String {
            let elige = |i: &usize| (!todas.is_empty()).then(|| &todas[i % todas.len()]);
            match c {
                ConsultaVacia::Texto(t) => (*t).to_owned(),
                ConsultaVacia::Id(i) => elige(i).map_or(String::new(), |(id, _)| id.clone()),
                ConsultaVacia::Prefijo(i, n) => {
                    elige(i).map_or(String::new(), |(id, _)| id.chars().take(*n).collect())
                }
                ConsultaVacia::OtraCaja(i) => {
                    elige(i).map_or(String::new(), |(_, n)| n.to_uppercase())
                }
                ConsultaVacia::Cualquiera(t) => t.clone(),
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

            /// Una consulta vacía o de solo espacios nunca resuelve nada (todo id
            /// empieza por «»). Cuando resuelve, es por id exacto, por nombre sin
            /// distinguir mayúsculas o por un prefijo no vacío que solo encaja en una.
            #[test]
            fn consulta_vacia_no_resuelve_nada(
                nombres in prop::collection::vec(nombre(), 0..5),
                q in consulta_vacia_o_parecida(),
            ) {
                let (todas, q, real) = run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let todas = crear_todas(&core, &nombres).await;
                    let q = texto_vacio(&q, &todas);
                    let real = core.find_instance(&q).await;
                    (todas, q, real)
                });
                if q.trim().is_empty() {
                    prop_assert!(
                        matches!(real, Err(Error::InstanceNotFound(_))),
                        "consulta {:?} entre {:?}: {:?}", q, todas, real
                    );
                } else if let Ok(x) = real {
                    let prefijos = todas.iter().filter(|(id, _)| id.starts_with(&q)).count();
                    prop_assert!(
                        q == x.id
                            || x.name.eq_ignore_ascii_case(&q)
                            || (x.id.starts_with(&q) && prefijos == 1),
                        "consulta {:?} resolvió {:?} entre {:?}", q, x.id, todas
                    );
                }
            }

            /// B059: en un disco que no distingue mayúsculas, `Mismo` abre la carpeta de
            /// `mismo`, pero un id solo cuenta si coincide tal cual. En Windows y macOS es el
            /// disco real. En Linux no hay alias: un enlace `instances/Mismo -> mismo` es otra
            /// carpeta, y por tanto otra instancia con ese id (el id es el nombre de la carpeta).
            #[test]
            fn id_con_otras_mayusculas_no_es_el_id(
                nombres in prop::collection::vec(nombre(), 1..6),
                k in 0usize..6,
                mascara in prop::collection::vec(any::<bool>(), 1..8),
            ) {
                let (todas, q, real) = run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let mut todas = crear_todas(&core, &nombres).await;
                    let (id_x, nombre_x) = todas[k % todas.len()].clone();
                    // Mayúscula en la primera letra: nunca es un id (siempre en minúsculas).
                    let mut q = con_mascara(&id_x, &mascara);
                    let primera = q.find(|c: char| c.is_ascii_alphabetic()).unwrap();
                    q[primera..=primera].make_ascii_uppercase();
                    // Si solo encaja el nombre de X, abrir su carpeta da lo mismo: no prueba nada.
                    if por_nombre(&todas, &q) != [id_x.clone()] {
                        #[cfg(unix)]
                        if std::os::unix::fs::symlink(&id_x, core.paths().instances_dir().join(&q)).is_ok() {
                            todas.push((q.clone(), nombre_x));
                        }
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
                extra: Default::default(),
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

    /// Marca `instance_id` como partida vigilada por este proceso.
    fn partida_en_marcha(core: &Core, instance_id: &str) {
        core.inner.games.try_lock().unwrap().insert(
            1,
            crate::launch::GameInfo {
                game_id: 1,
                instance_id: instance_id.to_owned(),
                pid: None,
                started_at: 0,
            },
        );
    }

    /// En discos que no distinguen mayúsculas (Windows, macOS) `delete_instance("SURVIVAL")`
    /// con `survival` en marcha debe negarse y dejar la carpeta en su sitio: la comprobación
    /// usa el id real de la carpeta, no el que escribió quien llama. En Linux `SURVIVAL` no
    /// existe y no hay nada que comprobar.
    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    async fn borrar_con_otras_mayusculas_respeta_la_partida_en_marcha() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        assert_eq!(a.id, "survival");
        let instances = core.paths().instances_dir();
        if !instances.join("SURVIVAL").exists() {
            return; // Disco que distingue mayúsculas: `SURVIVAL` no es esa carpeta.
        }
        partida_en_marcha(&core, "survival");

        let err = core.delete_instance("SURVIVAL").await.unwrap_err();
        assert!(matches!(err, Error::InstanceRunning(_)), "{err:?}");
        assert_eq!(carpetas(&core), ["survival"]);
        assert!(core.list_trash().await.unwrap().is_empty());
    }

    /// Con otras mayúsculas (Windows, macOS) el borrado, ya parada la partida, deja en la
    /// papelera el id real de la carpeta y se lleva sus backups.
    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    async fn borrar_con_otras_mayusculas_usa_el_id_de_la_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        if !instances.join("SURVIVAL").exists() {
            return; // Disco que distingue mayúsculas: `SURVIVAL` no es esa carpeta.
        }
        let backups = core.paths().backups_dir().join("survival");
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("b.zip"), b"zip").unwrap();

        let t = core.delete_instance("SURVIVAL").await.unwrap();
        assert_eq!(t.instance.id, "survival");
        assert!(t.trash_id.starts_with("survival"), "{}", t.trash_id);
        assert!(carpetas(&core).is_empty());
        assert!(
            core.paths()
                .trash_dir()
                .join(&t.trash_id)
                .join(TRASH_BACKUPS)
                .join("b.zip")
                .is_file()
        );
    }

    /// En cualquier sistema: borrar con el id exacto sigue funcionando, la papelera lleva
    /// ese id y una partida de otra instancia no lo impide, pero la propia sí.
    #[tokio::test]
    async fn borrar_con_el_id_exacto_usa_ese_id_y_respeta_la_partida() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let b = nueva(&core, "Otra").await;
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("b.zip"), b"zip").unwrap();

        partida_en_marcha(&core, &b.id);
        let err = core.delete_instance(&b.id).await.unwrap_err();
        assert!(matches!(err, Error::InstanceRunning(_)), "{err:?}");
        assert_eq!(carpetas(&core), ["otra", "survival"]);

        let t = core.delete_instance(&a.id).await.unwrap();
        assert_eq!(t.instance.id, a.id);
        assert!(t.trash_id.starts_with(&a.id), "{}", t.trash_id);
        assert_eq!(carpetas(&core), ["otra"]);
        assert!(
            core.paths()
                .trash_dir()
                .join(&t.trash_id)
                .join(TRASH_BACKUPS)
                .join("b.zip")
                .is_file()
        );
    }
}
