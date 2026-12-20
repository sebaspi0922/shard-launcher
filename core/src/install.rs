//! Instalación de una versión: cliente, librerías, natives antiguos y assets.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use tokio::sync::{Mutex, OwnedMutexGuard, Semaphore};
use tokio::task::JoinSet;

use crate::download::{DownloadTask, Verify, download_all, is_valid, maven_sha1, sha1_file};
use crate::events::{Event, NoticeKind, ProgressUnit, TaskGuard};
use crate::fsutil::{blocking, read_json, write_atomic};
use crate::launcher::Core;
use crate::meta::VersionInfo;
use crate::meta::library::{LibraryKind, ResolvedLibrary};
use crate::meta::rules::{Features, Platform};
use crate::paths::{is_plain_relative, safe_join};
use crate::{Error, Result};

const RESOURCES_URL: &str = "https://resources.download.minecraft.net";

static TASK_IDS: AtomicU64 = AtomicU64::new(1);

pub fn next_task_id() -> u64 {
    TASK_IDS.fetch_add(1, Ordering::Relaxed)
}

/// Un candado por clave: quien pide la misma clave espera a que el anterior
/// suelte el suyo; claves distintas no se estorban. Se suelta al soltar el
/// guarda (también si se cancela el future que lo tenía).
#[derive(Default)]
pub(crate) struct CandadosPorClave {
    mapa: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl CandadosPorClave {
    pub(crate) async fn tomar(&self, clave: &str) -> OwnedMutexGuard<()> {
        let candado = {
            let mut mapa = self.mapa.lock().expect("candados por clave");
            // Los que nadie tiene ni espera no se acumulan.
            mapa.retain(|_, c| Arc::strong_count(c) > 1);
            mapa.entry(clave.to_owned()).or_default().clone()
        };
        candado.lock_owned().await
    }
}

/// Resultado de instalar una versión: todo lo necesario para lanzar.
#[derive(Debug, Clone)]
pub struct Installed {
    pub version: VersionInfo,
    pub client_jar: PathBuf,
    /// Librerías del classpath en orden (sin el cliente).
    pub classpath: Vec<PathBuf>,
    pub natives_dir: PathBuf,
    pub assets: AssetsLayout,
}

#[derive(Debug, Clone)]
pub struct AssetsLayout {
    pub index_name: String,
    /// `${assets_root}`.
    pub root: PathBuf,
    /// `${game_assets}`: `assets/virtual/<id>` en versiones muy antiguas.
    pub game_assets: PathBuf,
    /// Índices antiguos (`map_to_resources`): copiar a `<gameDir>/resources`.
    pub map_to_resources: bool,
}

#[derive(Debug, Deserialize)]
struct AssetIndex {
    objects: BTreeMap<String, AssetObject>,
    #[serde(default, rename = "virtual")]
    is_virtual: bool,
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    size: u64,
}

impl Core {
    /// Asegura que la versión (ya con loader) está completa en disco.
    ///
    /// Su progreso es una tarea del bus: acaba siempre con `TaskFinished`, con
    /// éxito, con error o si se suelta el future.
    pub async fn install_version(&self, version_id: &str, verify: Verify) -> Result<Installed> {
        self.install_version_de(None, version_id, verify).await
    }

    /// Como [`Core::install_version`], con la instancia que lo pide: sus
    /// eventos `Progress` la llevan en `owner`.
    pub(crate) async fn install_version_de(
        &self,
        owner: Option<&str>,
        version_id: &str,
        verify: Verify,
    ) -> Result<Installed> {
        let task_id = next_task_id();
        let tarea = TaskGuard::new(&self.inner.events, task_id);
        // Una instalación por versión a la vez (#414): la segunda espera y
        // encuentra todo en disco. Sin esto, dos tareas escriben a la vez el
        // jar con el nombre de la versión y los natives, y en Windows una
        // lee el archivo mientras la otra lo borra (`os error 32`). Es el
        // primer candado que se toma: `install_assets` toma otro después,
        // nunca al revés.
        let _version = self
            .inner
            .candados_instalacion
            .tomar(&format!("version:{version_id}"))
            .await;
        let result = self
            .install_version_tarea(owner, version_id, verify, task_id)
            .await;
        tarea.finish(&result);
        result
    }

    async fn install_version_tarea(
        &self,
        owner: Option<&str>,
        version_id: &str,
        verify: Verify,
        task_id: u64,
    ) -> Result<Installed> {
        let version = self.resolve_version(version_id).await?;
        let platform = Platform::current();
        let paths = self.paths();
        let concurrency = self.settings().await.max_concurrent_downloads;

        // Cliente: `versions/<id-base>/<id-base>.jar` (la versión con `downloads.client`).
        let base_id = self.base_version_id(version_id).await?;
        let client_jar = paths
            .versions_dir()
            .join(&base_id)
            .join(format!("{base_id}.jar"));
        let client = version
            .downloads
            .as_ref()
            .and_then(|d| d.client.clone())
            .ok_or_else(|| {
                Error::InvalidInput(format!("{version_id} has no downloadable client"))
            })?;

        let libs: Vec<ResolvedLibrary> = version
            .libraries
            .iter()
            .flat_map(|l| l.resolve(&platform, &Features::new()))
            .collect();

        let mut tasks = vec![DownloadTask {
            url: client.url.clone(),
            dest: client_jar.clone(),
            sha1: client.sha1.clone(),
            size: client.size,
        }];
        let mut lib_tasks = self.library_downloads(&libs)?;

        self.fill_maven_sha1(&mut lib_tasks, verify, task_id)
            .await?;
        tasks.append(&mut lib_tasks);

        let events = self.inner.events.clone();
        let dueno = owner.map(str::to_owned);
        download_all(
            self.http(),
            tasks,
            concurrency,
            verify,
            move |done, total| {
                events.emit(Event::Progress {
                    task_id,
                    owner: dueno.clone(),
                    stage: "libraries".into(),
                    done,
                    total,
                    unit: ProgressUnit::Files,
                });
            },
        )
        .await?;

        // Como el launcher oficial: el cliente se usa con el nombre de la versión
        // lanzada (`versions/<id>/<id>.jar`). NeoForge/Forge 1.17+ lo necesitan
        // para excluirlo con `-DignoreList=…,${version_name}.jar`.
        let client_jar = if version.id != base_id {
            let target = paths
                .versions_dir()
                .join(&version.id)
                .join(format!("{}.jar", version.id));
            link_or_copy(&client_jar, &target).await?;
            target
        } else {
            client_jar
        };

        let natives_dir = paths.natives_dir().join(&version.id);
        self.extract_natives(&libs, &natives_dir).await?;
        let assets = self
            .install_assets(owner, &version, verify, task_id)
            .await?;

        let classpath = libs
            .iter()
            .filter(|l| l.kind == LibraryKind::Classpath)
            .map(|l| safe_join(&paths.libraries_dir(), &l.path))
            .collect::<Result<Vec<_>>>()?;
        Ok(Installed {
            version,
            client_jar,
            classpath: dedup(classpath),
            natives_dir,
            assets,
        })
    }

    /// Las descargas de las librerías en `libraries/`. Una sin URL la genera
    /// el instalador del loader (Forge/NeoForge): si falta, es un error.
    pub(crate) fn library_downloads(&self, libs: &[ResolvedLibrary]) -> Result<Vec<DownloadTask>> {
        let mut missing_generated = Vec::new();
        let mut tasks = Vec::new();
        for lib in libs {
            let dest = safe_join(&self.paths().libraries_dir(), &lib.path)?;
            match &lib.url {
                Some(url) => tasks.push(DownloadTask {
                    url: url.clone(),
                    dest,
                    sha1: lib.sha1.clone(),
                    size: lib.size,
                }),
                None if !dest.exists() => missing_generated.push(lib.name.clone()),
                None => {}
            }
        }
        if !missing_generated.is_empty() {
            return Err(Error::InvalidInput(format!(
                "missing libraries that the loader installer generates: {}",
                missing_generated.join(", ")
            )));
        }
        Ok(tasks)
    }

    /// Las librerías Maven que el JSON da sin SHA-1 (todas las de Quilt, las de
    /// Forge antiguo) lo piden al Maven (`<url>.sha1`), para que lo que se baje
    /// quede comprobado. Solo las que se van a bajar (o, con `Verify::Full`,
    /// las que se revisan); sin red no se pide nada. Un 404 las deja sin
    /// comprobar y se avisa con un `Event::Notice` de la tarea; otra respuesta
    /// es un error.
    async fn fill_maven_sha1(
        &self,
        tasks: &mut [DownloadTask],
        verify: Verify,
        task_id: u64,
    ) -> Result<()> {
        if self.http().is_offline() {
            return Ok(());
        }
        let concurrency = self.settings().await.max_concurrent_downloads.max(1);
        let semaforo = Arc::new(Semaphore::new(concurrency));
        let mut set = JoinSet::new();
        for (i, task) in tasks.iter().enumerate().filter(|(_, t)| t.sha1.is_none()) {
            let (http, task, semaforo) = (self.http().clone(), task.clone(), semaforo.clone());
            set.spawn(async move {
                let _permiso = semaforo.acquire_owned().await.expect("semaphore open");
                if verify == Verify::Size && is_valid(&task, Verify::Size).await {
                    return Ok((i, None, false));
                }
                let sha1 = maven_sha1(&http, &task.url).await?;
                Ok::<_, Error>((i, sha1, true))
            });
        }
        // Al primer error se sale y `set` aborta lo que quede.
        while let Some(joined) = set.join_next().await {
            let (i, sha1, pedido) =
                joined.map_err(|e| Error::InvalidInput(format!("SHA-1 task: {e}")))??;
            if pedido && sha1.is_none() {
                tracing::warn!(url = %tasks[i].url, "Maven does not publish the SHA-1 of the library; could not verify");
                self.inner.events.emit(Event::Notice {
                    task_id,
                    stage: "libraries".into(),
                    kind: NoticeKind::UnverifiedDownload,
                    target: tasks[i].url.clone(),
                });
            }
            tasks[i].sha1 = sha1;
        }
        Ok(())
    }

    /// Primera versión de la cadena `inheritsFrom` que trae `downloads.client`.
    async fn base_version_id(&self, version_id: &str) -> Result<String> {
        let mut current = version_id.to_owned();
        for _ in 0..8 {
            let info = match self.installed_version_json(&current).await? {
                Some(i) => i,
                None => return Ok(current),
            };
            if info
                .downloads
                .as_ref()
                .and_then(|d| d.client.as_ref())
                .is_some()
            {
                return Ok(current);
            }
            match info.inherits_from {
                Some(p) => current = p,
                None => return Ok(current),
            }
        }
        Ok(current)
    }

    /// Extrae los natives antiguos (LWJGL 2) una sola vez por versión.
    async fn extract_natives(&self, libs: &[ResolvedLibrary], natives_dir: &Path) -> Result<()> {
        let natives: Vec<(PathBuf, Vec<String>)> = libs
            .iter()
            .filter_map(|l| match &l.kind {
                LibraryKind::Natives { exclude } => Some((l, exclude.clone())),
                LibraryKind::Classpath => None,
            })
            .map(|(l, ex)| Ok((safe_join(&self.paths().libraries_dir(), &l.path)?, ex)))
            .collect::<Result<_>>()?;
        tokio::fs::create_dir_all(natives_dir)
            .await
            .map_err(|e| Error::io(natives_dir, e))?;
        if natives.is_empty() {
            return Ok(());
        }
        let mut stamp = String::new();
        for (jar, _) in &natives {
            stamp.push_str(&sha1_file(jar).await?);
            stamp.push('\n');
        }
        let stamp_path = natives_dir.join(".extracted");
        if tokio::fs::read_to_string(&stamp_path).await.ok().as_deref() == Some(stamp.as_str()) {
            return Ok(());
        }
        let dir = natives_dir.to_path_buf();
        blocking(move || {
            for (jar, exclude) in natives {
                extract_zip(&jar, &dir, &exclude)?;
            }
            Ok(())
        })
        .await?;
        write_atomic(&stamp_path, stamp.as_bytes()).await
    }

    async fn install_assets(
        &self,
        owner: Option<&str>,
        version: &VersionInfo,
        verify: Verify,
        task_id: u64,
    ) -> Result<AssetsLayout> {
        let root = self.paths().assets_dir();
        let index_ref = version
            .asset_index
            .clone()
            .ok_or_else(|| Error::InvalidInput(format!("{} has no asset index", version.id)))?;
        let index_path = root.join("indexes").join(format!("{}.json", index_ref.id));
        let concurrency = self.settings().await.max_concurrent_downloads;
        download_all(
            self.http(),
            vec![DownloadTask {
                url: index_ref.url.clone(),
                dest: index_path.clone(),
                sha1: index_ref.sha1.clone(),
                size: index_ref.size,
            }],
            1,
            Verify::Full,
            |_, _| {},
        )
        .await?;
        let index: AssetIndex = read_json(&index_path)
            .await?
            .ok_or_else(|| Error::InvalidInput("asset index missing".into()))?;

        let objects = root.join("objects");
        // Son ~4 000 en cada lanzamiento: la URL y la ruta se arman de una vez,
        // con su tamaño, sin pasar por `format!` ni por rutas intermedias.
        let mut tasks = Vec::with_capacity(index.objects.len());
        for o in index.objects.values().filter(|o| is_object_hash(&o.hash)) {
            let prefix = &o.hash[..2];
            let mut url =
                String::with_capacity(RESOURCES_URL.len() + 2 + prefix.len() + o.hash.len());
            url.extend([RESOURCES_URL, "/", prefix, "/", &o.hash]);
            let mut dest =
                PathBuf::with_capacity(objects.as_os_str().len() + 2 + prefix.len() + o.hash.len());
            dest.push(&objects);
            dest.push(prefix);
            dest.push(&o.hash);
            tasks.push(DownloadTask {
                url,
                dest,
                sha1: Some(o.hash.clone()),
                size: Some(o.size),
            });
        }
        let events = self.inner.events.clone();
        let owner = owner.map(str::to_owned);
        download_all(
            self.http(),
            tasks,
            concurrency,
            verify,
            move |done, total| {
                events.emit(Event::Progress {
                    task_id,
                    owner: owner.clone(),
                    stage: "assets".into(),
                    done,
                    total,
                    unit: ProgressUnit::Files,
                });
            },
        )
        .await?;

        let mut game_assets = root.clone();
        if index.is_virtual {
            let virtual_dir = root.join("virtual").join(&index_ref.id);
            // La carpeta la comparten todas las versiones con este índice
            // (vainilla y sus loaders): copias a la vez chocan en Windows.
            let _carpeta = self
                .inner
                .candados_instalacion
                .tomar(&format!("assets-virtual:{}", index_ref.id))
                .await;
            for (name, obj) in &index.objects {
                let dest = safe_join(&virtual_dir, name)?;
                refresh_object(&objects, obj, &dest, verify).await?;
            }
            game_assets = virtual_dir;
        }
        Ok(AssetsLayout {
            index_name: index_ref.id,
            root,
            game_assets,
            map_to_resources: index.map_to_resources,
        })
    }

    /// Copia los assets a `<gameDir>/resources` (versiones anteriores a 1.6).
    /// Solo copia lo que falta: un archivo existente no se toca, porque ahí se
    /// cambiaban sonidos a mano. Para reparar, [`Self::map_assets_to_resources_with`].
    pub async fn map_assets_to_resources(
        &self,
        assets: &AssetsLayout,
        game_dir: &Path,
    ) -> Result<()> {
        self.map_assets_to_resources_with(assets, game_dir, Verify::Size)
            .await
    }

    /// Como [`Self::map_assets_to_resources`], pero con `Verify::Full` (reparar)
    /// también rehace las copias existentes cuyo SHA-1 no coincide con el índice.
    pub async fn map_assets_to_resources_with(
        &self,
        assets: &AssetsLayout,
        game_dir: &Path,
        verify: Verify,
    ) -> Result<()> {
        if !assets.map_to_resources {
            return Ok(());
        }
        let index_path = assets
            .root
            .join("indexes")
            .join(format!("{}.json", assets.index_name));
        let index: AssetIndex = read_json(&index_path)
            .await?
            .ok_or_else(|| Error::InvalidInput("asset index missing".into()))?;
        let objects = assets.root.join("objects");
        let resources = game_dir.join("resources");
        for (name, obj) in &index.objects {
            let dest = safe_join(&resources, name)?;
            if verify == Verify::Full {
                refresh_object(&objects, obj, &dest, verify).await?;
            } else if !dest.exists() {
                copy_object(&objects, &obj.hash, &dest).await?;
            }
        }
        Ok(())
    }
}

/// Enlace duro (o copia) de `src` en `dst` si `dst` falta o difiere de `src`.
///
/// No basta con el tamaño: al reparar, `src` se vuelve a descargar con un
/// rename, el enlace duro se rompe y `dst` puede quedarse con el jar corrupto
/// del mismo tamaño.
async fn link_or_copy(src: &Path, dst: &Path) -> Result<()> {
    let src_meta = tokio::fs::metadata(src)
        .await
        .map_err(|e| Error::io(src, e))?;
    if let Ok(dst_meta) = tokio::fs::metadata(dst).await
        && dst_meta.len() == src_meta.len()
        && (same_file(&src_meta, &dst_meta) || sha1_file(src).await? == sha1_file(dst).await?)
    {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| Error::io(parent, e))?;
    }
    let _ = tokio::fs::remove_file(dst).await;
    if tokio::fs::hard_link(src, dst).await.is_err() {
        tokio::fs::copy(src, dst)
            .await
            .map_err(|e| Error::io(dst, e))?;
    }
    Ok(())
}

/// Mismo fichero en disco (enlace duro vigente). Fuera de Unix no se sabe y
/// se compara el contenido.
#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    false
}

/// Hash de un objeto de assets utilizable como ruta `objects/<xx>/<hash>`.
fn is_object_hash(hash: &str) -> bool {
    hash.len() > 2 && hash.chars().all(|c| c.is_ascii_hexdigit())
}

async fn copy_object(objects: &Path, hash: &str, dest: &Path) -> Result<()> {
    if !is_object_hash(hash) {
        return Err(Error::InvalidInput(format!("invalid asset hash: {hash:?}")));
    }
    let src = objects.join(&hash[..2]).join(hash);
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| Error::io(parent, e))?;
    }
    tokio::fs::copy(&src, dest)
        .await
        .map(|_| ())
        .map_err(|e| Error::io(&src, e))
}

/// Copia el objeto a `dest` si falta o no vale según `verify`: con `Size` solo
/// se mira el tamaño (un `stat`, como antes); con `Full` se calcula también el
/// SHA-1 de la copia, para que reparar arregle copias hechas de un objeto que
/// estaba corrupto y se ha vuelto a descargar.
async fn refresh_object(
    objects: &Path,
    obj: &AssetObject,
    dest: &Path,
    verify: Verify,
) -> Result<()> {
    let copy = DownloadTask {
        url: String::new(),
        dest: dest.to_path_buf(),
        sha1: Some(obj.hash.clone()),
        size: Some(obj.size),
    };
    if is_valid(&copy, verify).await {
        return Ok(());
    }
    copy_object(objects, &obj.hash, dest).await
}

fn dedup(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

/// Lo que queda por extraer de un zip que no es de fiar: entradas y bytes descomprimidos.
/// Se comparte entre los zips anidados de un mismo archivo.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ZipBudget {
    pub entries: usize,
    pub bytes: u64,
}

/// Extrae un zip en `dest` saltando las rutas que empiezan por `exclude` y las inseguras.
pub fn extract_zip(archive: &Path, dest: &Path, exclude: &[String]) -> Result<()> {
    extract_zip_with(archive, dest, exclude, None)
}

/// Como [`extract_zip`], para un zip que no es de fiar: con topes ([`ZipBudget`], se descuenta
/// lo extraído) y sin perdonar nada. Una ruta insegura, un enlace simbólico o pasarse de los
/// topes es un error: no se queda a medias en silencio.
pub(crate) fn extract_zip_capped(
    archive: &Path,
    dest: &Path,
    budget: &mut ZipBudget,
) -> Result<()> {
    extract_zip_with(archive, dest, &[], Some(budget))
}

fn extract_zip_with(
    archive: &Path,
    dest: &Path,
    exclude: &[String],
    mut budget: Option<&mut ZipBudget>,
) -> Result<()> {
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", archive.display())))?;
    let too_big = || Error::InvalidInput(format!("{} is too large to import", archive.display()));
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", archive.display())))?;
        let name = entry
            .name()
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", archive.display())))?
            .into_owned();
        if exclude.iter().any(|ex| name.starts_with(ex.as_str())) {
            continue;
        }
        let Some(rel) = entry.enclosed_name().filter(|r| is_plain_relative(r)) else {
            if budget.is_some() {
                return Err(Error::InvalidInput(format!(
                    "{} has an unsafe path ({name:?}): not imported",
                    archive.display()
                )));
            }
            tracing::warn!(%name, "unsafe entry ignored");
            continue;
        };
        if let Some(b) = budget.as_deref_mut() {
            if entry.is_symlink() {
                return Err(Error::InvalidInput(format!(
                    "{} has a symbolic link ({name:?}): not imported",
                    archive.display()
                )));
            }
            b.entries = b.entries.checked_sub(1).ok_or_else(too_big)?;
        }
        let out = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| Error::io(&out, e))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let mut f = std::fs::File::create(&out).map_err(|e| Error::io(&out, e))?;
        match budget.as_deref_mut() {
            None => {
                std::io::copy(&mut entry, &mut f).map_err(|e| Error::io(&out, e))?;
            }
            Some(b) => {
                // El tamaño que declara el zip puede mentir: se cuenta lo que se escribe.
                if entry.size() > b.bytes {
                    return Err(too_big());
                }
                let mut limited = std::io::Read::take(&mut entry, b.bytes.saturating_add(1));
                let n = std::io::copy(&mut limited, &mut f).map_err(|e| Error::io(&out, e))?;
                b.bytes = b.bytes.checked_sub(n).ok_or_else(too_big)?;
            }
        }
    }
    Ok(())
}

/// `fuzz_json_red`: un índice de assets cualquiera. Las rutas que se arman con
/// sus hashes y nombres quedan dentro de `objects/` y de la carpeta virtual.
#[cfg(any(test, fuzzing))]
pub(crate) fn indice_de_assets_para_fuzz(bytes: &[u8]) {
    use crate::json_red::{leer, unida_en_base};

    let Some(index) = leer::<AssetIndex>(bytes, "asset index") else {
        return;
    };
    let objects = Path::new("objects");
    for (name, obj) in &index.objects {
        if is_object_hash(&obj.hash) {
            let dest = objects.join(&obj.hash[..2]).join(&obj.hash);
            assert_eq!(
                dest.components().count(),
                3,
                "object outside objects/: {dest:?}"
            );
        }
        unida_en_base(Path::new("virtual/id"), name);
    }
}

#[cfg(test)]
mod props_maven;
#[cfg(test)]
mod props_reparar;
#[cfg(test)]
mod props_tareas;

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::json;

    use super::*;
    use crate::testutil::{core, sha1_hex, zip_bytes};

    fn write(path: &Path, data: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }

    const URL: &str = "http://sin-red.invalid/x";
    const CLIENTE: &[u8] = b"jar del cliente";
    const SONIDO: &[u8] = b"OggS sonido";

    /// Deja en disco una versión base (con cliente, una librería, natives
    /// antiguos e índice de assets `virtual` + `map_to_resources`) y un perfil
    /// de loader que hereda de ella. Todo con tamaños reales, sin red.
    fn preparar_versiones(core: &Core) {
        let paths = core.paths();
        let natives_jar = zip_bytes(&[
            ("libnativo.so", b"nativo"),
            ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0"),
        ]);
        write(
            &paths.versions_dir().join("1.0-base").join("1.0-base.jar"),
            CLIENTE,
        );
        write(&paths.libraries_dir().join("org/t/a/1/a-1.jar"), b"aaa");
        write(&paths.libraries_dir().join("org/t/c/1/c-1.jar"), b"ccc");
        write(
            &paths.libraries_dir().join("org/t/nat/1/nat-1-natives.jar"),
            &natives_jar,
        );

        let hash = sha1_hex(SONIDO);
        write(
            &paths
                .assets_dir()
                .join("objects")
                .join(&hash[..2])
                .join(&hash),
            SONIDO,
        );
        let index = serde_json::to_vec(&json!({
            "virtual": true,
            "map_to_resources": true,
            "objects": { "sound/a.ogg": { "hash": hash, "size": SONIDO.len() } }
        }))
        .unwrap();
        write(&paths.assets_dir().join("indexes/legacy.json"), &index);

        let base = json!({
            "id": "1.0-base",
            "downloads": { "client": { "url": URL, "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len() } },
            "assetIndex": { "id": "legacy", "url": URL, "sha1": sha1_hex(&index), "size": index.len() },
            "libraries": [
                { "name": "org.t:a:1", "downloads": { "artifact": { "path": "org/t/a/1/a-1.jar", "url": URL, "size": 3 } } },
                {
                    "name": "org.t:nat:1",
                    "natives": { "linux": "natives", "osx": "natives", "windows": "natives" },
                    "extract": { "exclude": ["META-INF/"] },
                    "downloads": { "classifiers": { "natives": { "path": "org/t/nat/1/nat-1-natives.jar", "url": URL } } }
                }
            ]
        });
        // `org.t:b` apunta al mismo jar que `org.t:a`: el classpath no lo repite.
        let loader = json!({
            "id": "1.0-loader",
            "inheritsFrom": "1.0-base",
            "libraries": [
                { "name": "org.t:b:1", "downloads": { "artifact": { "path": "org/t/a/1/a-1.jar", "url": URL, "size": 3 } } },
                { "name": "org.t:c:1", "downloads": { "artifact": { "path": "org/t/c/1/c-1.jar", "url": URL, "size": 3 } } }
            ]
        });
        for v in [base, loader] {
            let id = v["id"].as_str().unwrap();
            write(
                &paths.versions_dir().join(id).join(format!("{id}.json")),
                &serde_json::to_vec(&v).unwrap(),
            );
        }
    }

    /// Dueño de cada tarea que emitió progreso, por etapa: `(task_id, etapa) → owner`.
    fn duenos(
        rx: &mut tokio::sync::broadcast::Receiver<Event>,
    ) -> Vec<(u64, String, Option<String>)> {
        let mut v = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let Event::Progress {
                task_id,
                owner,
                stage,
                ..
            } = ev
                && !v.iter().any(|(t, s, _)| (*t, s) == (task_id, &stage))
            {
                v.push((task_id, stage, owner));
            }
        }
        v
    }

    /// Copia de las versiones de `preparar_versiones` como `1.1-base` y
    /// `1.1-loader`, con su propio índice de assets: instalarla a la vez que la
    /// `1.0` no escribe ningún archivo en común (jar con el nombre de la
    /// versión, natives ni carpeta virtual).
    fn preparar_otra_version(core: &Core) {
        let paths = core.paths();
        let leer = |id: &str| -> serde_json::Value {
            let json = paths.versions_dir().join(id).join(format!("{id}.json"));
            serde_json::from_slice(&std::fs::read(json).unwrap()).unwrap()
        };
        let mut base = leer("1.0-base");
        base["id"] = json!("1.1-base");
        base["assetIndex"]["id"] = json!("legacy-1.1");
        let mut loader = leer("1.0-loader");
        loader["id"] = json!("1.1-loader");
        loader["inheritsFrom"] = json!("1.1-base");
        for v in [base, loader] {
            let id = v["id"].as_str().unwrap();
            write(
                &paths.versions_dir().join(id).join(format!("{id}.json")),
                &serde_json::to_vec(&v).unwrap(),
            );
        }
        write(
            &paths.versions_dir().join("1.1-base").join("1.1-base.jar"),
            CLIENTE,
        );
        let indices = paths.assets_dir().join("indexes");
        std::fs::copy(indices.join("legacy.json"), indices.join("legacy-1.1.json")).unwrap();
    }

    #[tokio::test]
    async fn dos_instalaciones_a_la_vez_dicen_de_quien_es_cada_progreso() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        // Dos versiones distintas: la misma versión dos veces a la vez choca en
        // Windows al copiar el jar (#414), y este test es del dueño del progreso.
        preparar_otra_version(&core);
        let mut rx = core.subscribe();
        let (a, b) = tokio::join!(
            core.install_version_de(Some("survival"), "1.0-loader", Verify::Size),
            core.install_version_de(Some("skyblock"), "1.1-loader", Verify::Size),
        );
        a.unwrap();
        b.unwrap();
        let por_tarea = duenos(&mut rx);
        // Cada una de las dos instalaciones abrió su tarea, con libraries y assets.
        let mut tareas: Vec<u64> = por_tarea.iter().map(|(t, ..)| *t).collect();
        tareas.sort_unstable();
        tareas.dedup();
        assert_eq!(tareas.len(), 2, "{por_tarea:?}");
        for t in tareas {
            let de_la_tarea: Vec<_> = por_tarea.iter().filter(|(x, ..)| *x == t).collect();
            let etapas: Vec<&str> = de_la_tarea.iter().map(|(_, s, _)| s.as_str()).collect();
            assert!(
                etapas.contains(&"libraries") && etapas.contains(&"assets"),
                "{etapas:?}"
            );
            // Todos los eventos de una tarea llevan el mismo dueño.
            assert!(
                de_la_tarea.iter().all(|(.., o)| *o == de_la_tarea[0].2),
                "{de_la_tarea:?}"
            );
        }
        let mut duenos: Vec<_> = por_tarea
            .iter()
            .filter_map(|(.., o)| o.as_deref())
            .collect();
        duenos.sort_unstable();
        duenos.dedup();
        assert_eq!(duenos, ["skyblock", "survival"]);
    }

    /// #414: la misma versión dos veces a la vez. Sin candado las dos ven el
    /// cliente sin bajar y lo piden al servidor; en Windows, además, una borra
    /// y copia `versions/<id>/<id>.jar` mientras la otra lo lee (`os error 32`).
    /// Con un candado por id la segunda espera y ve la versión ya instalada.
    #[tokio::test]
    async fn la_misma_version_a_la_vez_se_instala_una_sola_vez() {
        use std::time::Duration;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/cliente.jar"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(CLIENTE)
                    .set_delay(Duration::from_millis(300)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        preparar_versiones(&core);
        // El cliente base no está en disco: se baja del servidor falso.
        let paths = core.paths();
        let json = paths.versions_dir().join("1.0-base/1.0-base.json");
        let mut base: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        base["downloads"]["client"]["url"] = json!(format!("{}/cliente.jar", server.uri()));
        write(&json, &serde_json::to_vec(&base).unwrap());
        std::fs::remove_file(paths.versions_dir().join("1.0-base/1.0-base.jar")).unwrap();

        let (a, b) = tokio::join!(
            core.install_version("1.0-loader", Verify::Size),
            core.install_version("1.0-loader", Verify::Size),
        );
        let (a, b) = (a.unwrap(), b.unwrap());

        assert_eq!(a.client_jar, b.client_jar);
        assert_eq!(std::fs::read(&a.client_jar).unwrap(), CLIENTE);
        let pedidos = server.received_requests().await.unwrap().len();
        assert_eq!(
            pedidos, 1,
            "la segunda instalación volvió a bajar el cliente"
        );
    }

    #[tokio::test]
    async fn candados_por_clave_esperan_solo_a_la_misma_clave() {
        use std::time::Duration;

        let candados = CandadosPorClave::default();
        let a = candados.tomar("a").await;
        // Otra clave no espera.
        drop(candados.tomar("b").await);
        // La misma clave espera hasta que se suelta.
        let espera = tokio::time::timeout(Duration::from_millis(50), candados.tomar("a")).await;
        assert!(espera.is_err(), "tomó la clave ocupada");
        drop(a);
        drop(candados.tomar("a").await);
        // Sin nadie esperando ni teniendo la clave, el mapa no crece.
        drop(candados.tomar("c").await);
        assert_eq!(candados.mapa.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn install_version_sin_dueno_no_lo_inventa() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        let mut rx = core.subscribe();
        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();
        let por_tarea = duenos(&mut rx);
        assert!(!por_tarea.is_empty());
        assert!(por_tarea.iter().all(|(.., o)| o.is_none()), "{por_tarea:?}");
    }

    #[tokio::test]
    async fn instala_un_loader_sin_red() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        let paths = core.paths();

        assert_eq!(
            core.base_version_id("1.0-loader").await.unwrap(),
            "1.0-base"
        );
        assert_eq!(core.base_version_id("1.0-base").await.unwrap(), "1.0-base");
        assert_eq!(
            core.base_version_id("no-existe").await.unwrap(),
            "no-existe"
        );

        let installed = core
            .install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();

        // El cliente se usa con el nombre del loader y con el contenido del base.
        let loader_jar = paths
            .versions_dir()
            .join("1.0-loader")
            .join("1.0-loader.jar");
        assert_eq!(installed.client_jar, loader_jar);
        assert_eq!(std::fs::read(&loader_jar).unwrap(), CLIENTE);

        // Classpath en orden (hijo primero) y sin el jar repetido.
        assert_eq!(
            installed.classpath,
            [
                paths.libraries_dir().join("org/t/a/1/a-1.jar"),
                paths.libraries_dir().join("org/t/c/1/c-1.jar"),
            ]
        );

        // Natives extraídos respetando `exclude`, con su sello.
        let natives = paths.natives_dir().join("1.0-loader");
        assert_eq!(installed.natives_dir, natives);
        assert_eq!(
            std::fs::read(natives.join("libnativo.so")).unwrap(),
            b"nativo"
        );
        assert!(!natives.join("META-INF").exists());
        assert!(natives.join(".extracted").is_file());

        // Índice `virtual`: copia en `assets/virtual/<id>`.
        let virtual_dir = paths.assets_dir().join("virtual").join("legacy");
        assert_eq!(installed.assets.game_assets, virtual_dir);
        assert_eq!(
            std::fs::read(virtual_dir.join("sound/a.ogg")).unwrap(),
            SONIDO
        );

        // `map_to_resources`: copia en `<gameDir>/resources`.
        assert!(installed.assets.map_to_resources);
        let game = dir.path().join("juego");
        core.map_assets_to_resources(&installed.assets, &game)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(game.join("resources/sound/a.ogg")).unwrap(),
            SONIDO
        );
    }

    #[tokio::test]
    async fn natives_se_extraen_una_sola_vez_por_sello() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        let natives = core.paths().natives_dir().join("1.0-loader");
        let so = natives.join("libnativo.so");

        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();
        std::fs::write(&so, b"tocado").unwrap();

        // Mismo jar de natives: no se vuelve a extraer.
        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&so).unwrap(), b"tocado");

        // Otro jar de natives: el sello ya no coincide y se extrae de nuevo.
        write(
            &core
                .paths()
                .libraries_dir()
                .join("org/t/nat/1/nat-1-natives.jar"),
            &zip_bytes(&[("libnativo.so", b"nativo v2")]),
        );
        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&so).unwrap(), b"nativo v2");
    }

    #[tokio::test]
    async fn falta_libreria_generada_por_el_instalador() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        let perfil = json!({
            "id": "1.0-forge",
            "inheritsFrom": "1.0-base",
            "libraries": [
                { "name": "org.t:generada:1", "downloads": { "artifact": { "path": "org/t/generada/1/generada-1.jar", "url": "" } } }
            ]
        });
        core.save_version_json(&serde_json::to_vec(&perfil).unwrap())
            .await
            .unwrap();
        let err = core
            .install_version("1.0-forge", Verify::Size)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("org.t:generada:1"),
            "error inesperado: {err}"
        );
    }

    /// Reparar (`Verify::Full`) baja el jar base de nuevo con un rename, lo que
    /// rompe el enlace duro: la copia del loader, del mismo tamaño pero corrupta,
    /// tiene que reemplazarse.
    #[tokio::test]
    async fn link_or_copy_reemplaza_destino_del_mismo_tamano() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("base.jar");
        let dst = dir.path().join("loader").join("loader.jar");
        write(&src, b"bueno");
        write(&dst, b"malo!");

        link_or_copy(&src, &dst).await.unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"bueno");

        // Sin destino: se crea.
        std::fs::remove_file(&dst).unwrap();
        link_or_copy(&src, &dst).await.unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"bueno");
    }

    /// Un índice de assets con hashes raros (cortos, no ASCII o con `..`) da
    /// error, no pánico ni lecturas fuera de `objects/`.
    #[tokio::test]
    async fn hashes_invalidos_en_el_indice_dan_error() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let root = core.paths().assets_dir();
        // Fuera de `objects/`: `objects/..` + `../secreto` = `<root>/../secreto`.
        write(&dir.path().join("secreto"), b"privado");
        std::fs::create_dir_all(root.join("objects")).unwrap();
        let game = dir.path().join("juego");
        for hash in ["a", "aé", "../secreto"] {
            let index = json!({
                "map_to_resources": true,
                "objects": { "robado.txt": { "hash": hash, "size": 7 } }
            });
            write(
                &root.join("indexes/raro.json"),
                &serde_json::to_vec(&index).unwrap(),
            );
            let layout = AssetsLayout {
                index_name: "raro".into(),
                root: root.clone(),
                game_assets: root.clone(),
                map_to_resources: true,
            };
            let res = core.map_assets_to_resources(&layout, &game).await;
            assert!(res.is_err(), "{hash:?} debería fallar");
            assert!(!game.join("resources/robado.txt").exists(), "{hash:?}");
        }
    }

    #[test]
    fn extract_zip_respeta_exclude_y_rechaza_zip_slip() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("n.jar");
        write(
            &archive,
            &zip_bytes(&[
                ("ok.so", b"ok"),
                ("sub/dir/b.so", b"b"),
                ("META-INF/x.sf", b"firma"),
                ("../fuera.so", b"malo"),
                ("/abs.so", b"malo"),
            ]),
        );
        let dest = dir.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        extract_zip(&archive, &dest, &["META-INF/".into()]).unwrap();

        assert_eq!(std::fs::read(dest.join("ok.so")).unwrap(), b"ok");
        assert_eq!(std::fs::read(dest.join("sub/dir/b.so")).unwrap(), b"b");
        assert!(!dest.join("META-INF").exists());
        assert!(!dir.path().join("fuera.so").exists());
        assert!(!Path::new("/abs.so").exists());
    }

    #[test]
    fn extract_zip_de_algo_que_no_es_zip_da_error() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("roto.jar");
        write(&archive, b"esto no es un zip");
        assert!(extract_zip(&archive, dir.path(), &[]).is_err());
    }

    #[test]
    fn dedup_conserva_el_primero_y_el_orden() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(
            dedup(vec![p("b"), p("a"), p("b"), p("c"), p("a")]),
            [p("b"), p("a"), p("c")]
        );
    }

    /// En Windows, zip 9.0 da `C:prueba` como nombre «seguro» de
    /// `a/C:/prueba`, y `dest.join` lo dejaba en la unidad C:.
    #[cfg(windows)]
    #[test]
    fn extraer_no_sigue_una_unidad_de_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("natives.jar");
        std::fs::write(&zip, zip_bytes(&[("a/C:/shard-zip-slip-natives", b"x")])).unwrap();
        let outside = Path::new("C:shard-zip-slip-natives");
        let _ = std::fs::remove_file(outside);
        let dest = tmp.path().join("natives");
        let _ = extract_zip(&zip, &dest, &[]);
        let escaped = outside.exists();
        let _ = std::fs::remove_file(outside);
        assert!(!escaped);
    }

    /// Propiedades de rutas: hashes del índice de assets y nombres de entradas
    /// de zip nunca llevan a leer o escribir fuera de su carpeta.
    mod props {
        use proptest::prelude::*;

        use super::*;
        use crate::download::Verify;
        use crate::proptest_util::{config, tricky_path, weird_string};

        fn hex_valido(h: &str) -> bool {
            h.len() > 2 && h.bytes().all(|b| b.is_ascii_hexdigit())
        }

        fn rt() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        }

        /// Hashes de todo tipo: hex válido, cortos, no ASCII, con `..` y `/`.
        fn hash_cualquiera() -> impl Strategy<Value = String> {
            prop_oneof![
                weird_string(),
                "\\PC{0,50}",
                "[0-9a-fA-F]{0,60}",
                "[0-9a-f]{1,3}[é😀ñ][0-9a-f]{0,3}",
                "(\\.\\./){1,3}secreto",
                "[0-9a-f]{2}/(\\.\\./){1,2}secreto",
                Just("é".to_owned()),
            ]
        }

        /// Hashes que no sirven como `objects/<xx>/<hash>`: cortos, con algo que
        /// no es hex, `..` o separadores.
        fn hash_raro() -> impl Strategy<Value = String> {
            prop_oneof![
                "[0-9a-f]{0,2}",
                "\\PC{0,12}".prop_filter("no es hex", |h| !hex_valido(h)),
                "[0-9a-f]{1,3}[é😀ñ][0-9a-f]{0,3}",
                "(\\.\\.)(/\\.\\.){0,2}/secreto",
                "[0-9a-f]{2}/(\\.\\./){1,2}secreto",
            ]
        }

        proptest! {
            #![proptest_config(config(512))]

            /// Un hash que `is_object_hash` acepta cabe en `objects/<xx>/<hash>`:
            /// `&hash[..2]` no entra en pánico y son dos nombres normales.
            #[test]
            fn hash_aceptado_es_una_ruta_de_objects(h in hash_cualquiera()) {
                if is_object_hash(&h) {
                    let objects = Path::new("objects");
                    let src = objects.join(&h[..2]).join(&h);
                    let tail: Vec<_> = src.strip_prefix(objects).unwrap().components().collect();
                    prop_assert_eq!(tail.len(), 2);
                    prop_assert!(tail.iter().all(|c| matches!(c, std::path::Component::Normal(_))));
                }
            }
        }

        proptest! {
            #![proptest_config(config(512))]

            /// Lo corto o lo que no es hex nunca se acepta (un validador más
            /// estricto, p. ej. exactamente 40 hex, también cumple esto).
            #[test]
            fn hash_raro_se_rechaza(h in hash_raro()) {
                prop_assert!(!is_object_hash(&h), "{h:?}");
            }
        }

        proptest! {
            #![proptest_config(config(128))]

            /// `copy_object` con cualquier hash: no entra en pánico, un hash
            /// inválido da `InvalidInput` sin tocar el destino (aunque apunte a
            /// un archivo real fuera de `objects/`) y uno válido copia su objeto.
            #[test]
            fn copy_object_con_cualquier_hash(h in hash_cualquiera(), presente in "[0-9a-f]{3,40}") {
                let tmp = tempfile::tempdir().unwrap();
                let assets = tmp.path().join("datos/assets");
                let objects = assets.join("objects");
                write(&objects.join(&presente[..2]).join(&presente), b"objeto");
                // Archivos que `..` alcanzaría desde `objects/<xx>/`.
                for (i, d) in [&objects, &assets, &tmp.path().join("datos"), tmp.path()].iter().enumerate() {
                    write(&d.join("secreto"), format!("secreto{i}").as_bytes());
                }
                let dest = tmp.path().join("destino/x.bin");

                let res = rt().block_on(copy_object(&objects, &h, &dest));
                if hex_valido(&h) {
                    let existe = objects.join(&h[..2]).join(&h).is_file();
                    prop_assert_eq!(res.is_ok(), existe, "{:?}", res);
                    if existe {
                        prop_assert_eq!(std::fs::read(&dest).unwrap(), b"objeto");
                    }
                } else {
                    prop_assert!(matches!(res, Err(Error::InvalidInput(_))), "{:?}", res);
                    prop_assert!(!dest.exists() && !dest.parent().unwrap().exists());
                }
            }
        }

        fn archivos(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    archivos(&p, out);
                } else {
                    out.push(p);
                }
            }
        }

        /// Deja en disco una versión `1.0-raro` sin librerías con un índice de
        /// assets cuyos objetos son `nombre -> hash` (sin ninguno en `objects/`).
        fn preparar_indice(core: &Core, hashes: &[String], es_virtual: bool) {
            let paths = core.paths();
            write(&paths.versions_dir().join("1.0-raro/1.0-raro.jar"), CLIENTE);
            let objetos: serde_json::Map<String, serde_json::Value> = hashes
                .iter()
                .enumerate()
                .map(|(i, h)| (format!("sonido/{i}.ogg"), json!({ "hash": h, "size": 7 })))
                .collect();
            let indice = serde_json::to_vec(&json!({
                "virtual": es_virtual,
                "map_to_resources": !es_virtual,
                "objects": objetos,
            }))
            .unwrap();
            write(&paths.assets_dir().join("indexes/raro.json"), &indice);
            let version = json!({
                "id": "1.0-raro",
                "downloads": { "client": { "url": URL, "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len() } },
                "assetIndex": { "id": "raro", "url": URL, "sha1": sha1_hex(&indice), "size": indice.len() },
                "libraries": []
            });
            write(
                &paths.versions_dir().join("1.0-raro/1.0-raro.json"),
                &serde_json::to_vec(&version).unwrap(),
            );
        }

        proptest! {
            #![proptest_config(config(48))]

            /// Un índice de assets con hashes raros da error (índice `virtual`
            /// o `map_to_resources`), no pánico, y no copia nada: ni a
            /// `assets/virtual` ni a `resources/`, ni siquiera lo que haya fuera
            /// de `objects/` a donde apunte un `..`.
            #[test]
            fn indice_con_hashes_raros_no_copia_nada(
                hashes in prop::collection::vec(hash_raro(), 1..4),
                es_virtual in any::<bool>(),
            ) {
                let tmp = tempfile::tempdir().unwrap();
                let datos = tmp.path().join("datos");
                let game = tmp.path().join("juego");
                let rt = rt();
                let (res, assets) = rt.block_on(async {
                    let core = core(&datos).await;
                    let assets = core.paths().assets_dir();
                    for (i, d) in [assets.join("objects"), assets.clone(), datos.clone(), tmp.path().to_path_buf()]
                        .iter()
                        .enumerate()
                    {
                        // 7 bytes, igual que el `size` del índice: así un `..` pasaría
                        // la verificación de tamaño y se llegaría a copiar.
                        write(&d.join("secreto"), format!("secret{i}").as_bytes());
                    }
                    preparar_indice(&core, &hashes, es_virtual);
                    let instalado = core.install_version("1.0-raro", Verify::Size).await;
                    let res = match instalado {
                        // Sin `virtual`, los hashes raros se saltan al descargar y
                        // el fallo llega al copiar a `resources/`.
                        Ok(i) if !es_virtual => {
                            let a = core.map_assets_to_resources_with(&i.assets, &game, Verify::Size).await;
                            let b = core.map_assets_to_resources_with(&i.assets, &game, Verify::Full).await;
                            a.and(b)
                        }
                        Ok(_) => Ok(()),
                        Err(e) => Err(e),
                    };
                    (res, assets)
                });
                prop_assert!(res.is_err(), "{hashes:?} debería fallar");
                let mut copiados = Vec::new();
                archivos(&assets.join("virtual"), &mut copiados);
                archivos(&game, &mut copiados);
                prop_assert!(copiados.is_empty(), "{copiados:?}");
            }
        }

        /// Carpetas (sin el nombre final) con una unidad de Windows en medio
        /// (`a/C:/x`, `a/c:../x`): en Windows, zip 9.0 las deja como `C:x`, que
        /// `dest.join` resuelve contra la unidad; en el resto son nombres normales.
        fn carpeta_con_unidad() -> impl Strategy<Value = String> {
            prop_oneof!["[a-z]{1,3}/(C|c|D):", "[a-z]{1,3}/(C|c):\\.\\."]
        }

        /// Carpetas (sin el nombre final) que `extract_zip` debe ignorar sin
        /// error en esta plataforma. Un `C:abc` suelto, al principio, no cuenta:
        /// zip se salta el prefijo y queda `abc`, dentro del destino.
        fn carpeta_a_ignorar() -> BoxedStrategy<String> {
            let punto_punto = prop_oneof!["\\.\\.(/\\.\\.){0,2}", "[a-z]{1,3}(/\\.\\.){2,4}"];
            #[cfg(windows)]
            return prop_oneof![punto_punto, carpeta_con_unidad()].boxed();
            #[cfg(not(windows))]
            return punto_punto.boxed();
        }

        /// Todo lo que puede pedir un zip hostil, ignorado o no: tras extraer,
        /// nada queda fuera del destino.
        fn carpeta_insegura() -> impl Strategy<Value = String> {
            prop_oneof![
                carpeta_a_ignorar(),
                carpeta_con_unidad(),
                "/[a-z]{1,4}(/[a-z]{1,4}){0,2}",
                "(C|c):",
            ]
        }

        /// Pone a cada carpeta un nombre final único (`<marca><i>`) para poder
        /// buscar después ese archivo concreto fuera del destino.
        fn con_nombre_unico(carpetas: Vec<String>, marca: &str) -> Vec<String> {
            carpetas
                .into_iter()
                .enumerate()
                .map(|(i, c)| format!("{c}/{marca}{i}"))
                .collect()
        }

        /// La marca de nombres únicos de un test: derivada de su carpeta temporal.
        fn marca(tmp: &Path) -> String {
            format!(
                "m{}-",
                tmp.file_name().unwrap().to_string_lossy().replace('.', "_")
            )
        }

        /// En Windows, `C:x` es relativo al directorio actual de la unidad C:, y
        /// fuera del tempdir: comprueba que ningún nombre llegó ahí (en `C:`, `c:`,
        /// `D:`, `d:`, también un nivel arriba) y borra lo que encuentre. En el
        /// resto de plataformas `C:` es un nombre normal y no hay nada que mirar.
        fn escapes_a_unidades(entradas: &[String]) -> Vec<PathBuf> {
            if !cfg!(windows) {
                return Vec::new();
            }
            let nombres: Vec<&str> = entradas
                .iter()
                .map(|e| e.rsplit('/').next().unwrap())
                .collect();
            let mut fuera = Vec::new();
            for unidad in ["C:", "c:", "D:", "d:"] {
                for subida in ["", "../"] {
                    for n in &nombres {
                        let p = PathBuf::from(format!("{unidad}{subida}{n}"));
                        if p.exists() {
                            let _ = std::fs::remove_file(&p);
                            fuera.push(p);
                        }
                    }
                }
            }
            fuera
        }

        /// Una salida de dos o más `..` cae por encima del tempdir: busca el
        /// nombre final único de cada entrada en los ancestros del tempdir y
        /// borra lo que encuentre, para no dejar archivos sueltos en TMPDIR si el
        /// test falla.
        fn escapes_por_arriba(tmp: &Path, entradas: &[String]) -> Vec<PathBuf> {
            let mut fuera = Vec::new();
            for ancestro in tmp.ancestors().skip(1) {
                for n in entradas.iter().map(|e| e.rsplit('/').next().unwrap()) {
                    let p = ancestro.join(n);
                    if p.exists() {
                        let _ = std::fs::remove_file(&p);
                        fuera.push(p);
                    }
                }
            }
            fuera
        }

        fn zip_con(entradas: &[(String, Vec<u8>)]) -> Vec<u8> {
            let mut buf = std::io::Cursor::new(Vec::new());
            {
                let mut zip = zip::ZipWriter::new(&mut buf);
                for (nombre, datos) in entradas {
                    if zip
                        .start_file(nombre.as_str(), zip::write::SimpleFileOptions::default())
                        .is_ok()
                    {
                        zip.write_all(datos).unwrap();
                    }
                }
                zip.finish().unwrap();
            }
            buf.into_inner()
        }

        proptest! {
            #![proptest_config(config(128))]

            /// `extract_zip` (natives) con cualquier nombre de entrada no crea
            /// nada fuera del destino, aunque falle por otra cosa. Mira también
            /// por encima del tempdir (`escapes_por_arriba`) y, en Windows, la
            /// unidad (`escapes_a_unidades`), porque `a/C:/x` acabaría en `C:x`.
            #[test]
            fn extract_zip_no_sale_del_destino(
                nombres in prop::collection::btree_set(
                    prop_oneof![tricky_path(), "\\PC{0,20}"],
                    1..5,
                ),
                carpetas in prop::collection::vec(carpeta_insegura(), 1..5),
            ) {
                let tmp = tempfile::tempdir().unwrap();
                let archive = tmp.path().join("natives.jar");
                let unicos = con_nombre_unico(carpetas, &marca(tmp.path()));
                let entradas: Vec<_> = nombres
                    .into_iter()
                    .chain(unicos.iter().cloned())
                    .map(|n| (n, b"x".to_vec()))
                    .collect();
                write(&archive, &zip_con(&entradas));
                let dest = tmp.path().join("natives");
                std::fs::create_dir_all(&dest).unwrap();

                let _ = extract_zip(&archive, &dest, &[]);

                // Primero lo de fuera (borra lo que encuentre), por si falla algo.
                let unidades = escapes_a_unidades(&unicos);
                let arriba = escapes_por_arriba(tmp.path(), &unicos);
                let mut todo = Vec::new();
                archivos(tmp.path(), &mut todo);
                for p in todo {
                    prop_assert!(p == archive || p.starts_with(&dest), "fuera: {}", p.display());
                }
                prop_assert_eq!(unidades, Vec::<PathBuf>::new());
                prop_assert_eq!(arriba, Vec::<PathBuf>::new());
            }

            /// Las entradas seguras se extraen todas con su contenido aunque
            /// vengan mezcladas con inseguras, y las inseguras se ignoran sin
            /// error ni rastro (ni dentro del tempdir ni, en Windows, en la unidad).
            #[test]
            fn extract_zip_ignora_las_inseguras_y_extrae_las_demas(
                seguras in prop::collection::vec("[a-z]{1,4}(/[a-z]{1,4}){0,2}", 0..4),
                carpetas in prop::collection::vec(carpeta_a_ignorar(), 1..5),
            ) {
                let tmp = tempfile::tempdir().unwrap();
                let archive = tmp.path().join("natives.jar");
                // `ok<i>/` evita que dos entradas seguras choquen (archivo y carpeta).
                let seguras: Vec<(String, Vec<u8>)> = seguras
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| (format!("ok{i}/{n}"), format!("dato{i}").into_bytes()))
                    .collect();
                let inseguras = con_nombre_unico(carpetas, &marca(tmp.path()));
                let mut entradas = seguras.clone();
                entradas.extend(inseguras.iter().map(|n| (n.clone(), b"malo".to_vec())));
                write(&archive, &zip_con(&entradas));
                let dest = tmp.path().join("natives");
                std::fs::create_dir_all(&dest).unwrap();

                prop_assert!(extract_zip(&archive, &dest, &[]).is_ok());

                for (nombre, datos) in &seguras {
                    prop_assert_eq!(&std::fs::read(dest.join(nombre)).unwrap(), datos);
                }
                let unidades = escapes_a_unidades(&inseguras);
                let arriba = escapes_por_arriba(tmp.path(), &inseguras);
                let mut todo = Vec::new();
                archivos(tmp.path(), &mut todo);
                prop_assert_eq!(todo.len(), seguras.len() + 1, "{:?}", todo);
                prop_assert_eq!(unidades, Vec::<PathBuf>::new());
                prop_assert_eq!(arriba, Vec::<PathBuf>::new());
            }
        }
    }
}
