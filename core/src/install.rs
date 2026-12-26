//! Installing a version: client, libraries, old natives and assets.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use tokio::sync::{Mutex, OwnedMutexGuard, Semaphore};
use tokio::task::JoinSet;

use crate::download::{DownloadTask, Verify, download_all, is_valid, maven_sha1, sha1_file};
use crate::events::{Event, NoticeKind, ProgressUnit, TaskGuard};
use crate::fsutil::{BorraAlSoltar, blocking, copy_whole, read_json, sync_tree, write_atomic};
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

/// A lock per key: whoever asks for the same key waits for the previous one to release
/// theirs; different keys do not get in each other's way. It is released when the guard is
/// dropped (also if the future that held it is cancelled).
#[derive(Default)]
pub(crate) struct CandadosPorClave {
    mapa: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl CandadosPorClave {
    pub(crate) async fn tomar(&self, clave: &str) -> OwnedMutexGuard<()> {
        let candado = {
            let mut mapa = self.mapa.lock().expect("candados por clave");
            // Those that nobody holds or waits for do not accumulate.
            mapa.retain(|_, c| Arc::strong_count(c) > 1);
            mapa.entry(clave.to_owned()).or_default().clone()
        };
        candado.lock_owned().await
    }
}

/// Result of installing a version: everything needed to launch.
#[derive(Debug, Clone)]
pub struct Installed {
    pub version: VersionInfo,
    pub client_jar: PathBuf,
    /// Classpath libraries in order (without the client).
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
    /// Old indexes (`map_to_resources`): copy to `<gameDir>/resources`.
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
    /// Makes sure the version (already with loader) is complete on disk.
    ///
    /// Its progress is a bus task: it always ends with `TaskFinished`, on success, on error or
    /// if the future is dropped.
    pub async fn install_version(&self, version_id: &str, verify: Verify) -> Result<Installed> {
        self.install_version_de(None, version_id, verify).await
    }

    /// Like [`Core::install_version`], with the instance that requests it: its `Progress`
    /// events carry it in `owner`.
    pub(crate) async fn install_version_de(
        &self,
        owner: Option<&str>,
        version_id: &str,
        verify: Verify,
    ) -> Result<Installed> {
        let task_id = next_task_id();
        let tarea = TaskGuard::new(&self.inner.events, task_id);
        // One install per version at a time (#414): the second waits and finds everything on disk.
        // Without this, two tasks write the jar named after the version and the natives at the same
        // time, and on Windows one reads the file while the other deletes it (`os error 32`). It is
        // the first lock taken: `install_assets` takes another one afterwards, never the other way
        // round.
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

        // Client: `versions/<id-base>/<id-base>.jar` (the version with `downloads.client`).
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
        // An empty library is what a power cut leaves. The ones without a size used to pass for
        // good, so without a network, where they cannot be replaced, the game starts as always.
        let (mut empty, mut lib_tasks): (Vec<_>, Vec<_>) =
            self.library_downloads(&libs)?.into_iter().partition(|t| {
                t.size.is_none() && std::fs::metadata(&t.dest).is_ok_and(|m| m.len() == 0)
            });
        let replaced = async {
            self.fill_maven_sha1(&mut empty, verify, task_id).await?;
            download_all(self.http(), empty, concurrency, verify, |_, _| {}).await
        }
        .await;
        match replaced {
            Err(e @ (Error::Offline { .. } | Error::Network(_))) => {
                tracing::warn!(error = %e, "an empty library could not be downloaded again");
            }
            r => {
                r?;
            }
        }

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

        // Like the official launcher: the client is used under the name of the launched version
        // (`versions/<id>/<id>.jar`). NeoForge/Forge 1.17+ need it to exclude it with
        // `-DignoreList=…,${version_name}.jar`.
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
        self.extract_natives(&libs, &natives_dir, verify).await?;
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

    /// The library downloads into `libraries/`. One without a URL is generated by the loader
    /// installer (Forge/NeoForge): if it is missing, it is an error.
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

    /// The Maven libraries that the JSON gives without a SHA-1 (all of Quilt's, those of old
    /// Forge) request it from the Maven (`<url>.sha1`), so that what is downloaded ends up
    /// verified. Only those that are going to be downloaded (or, with `Verify::Full`, those that
    /// are checked); without network nothing is requested. A 404 leaves them unverified and a
    /// `Event::Notice` of the task warns about it; any other response is an error.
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
        // On the first error it exits and `set` aborts whatever remains.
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

    /// First version of the `inheritsFrom` chain that has `downloads.client`.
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

    /// Extracts the old natives (LWJGL 2) only once per version, and again with `Verify::Full`
    /// (repair).
    async fn extract_natives(
        &self,
        libs: &[ResolvedLibrary],
        natives_dir: &Path,
        verify: Verify,
    ) -> Result<()> {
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
        // The stamp says which jars were extracted, not that the files are still whole.
        if verify != Verify::Full
            && tokio::fs::read_to_string(&stamp_path).await.ok().as_deref() == Some(stamp.as_str())
        {
            return Ok(());
        }
        let dir = natives_dir.to_path_buf();
        blocking(move || {
            // Apart first: another game of this version may have loaded the ones that are there.
            let tmp = crate::download::part_path(&dir);
            let extracted = (|| {
                std::fs::create_dir_all(&tmp).map_err(|e| Error::io(&tmp, e))?;
                for (jar, exclude) in natives {
                    extract_zip(&jar, &tmp, &exclude)?;
                }
                // The stamp is flushed: they have to reach the disk before it.
                sync_tree(&tmp)?;
                move_changed(&tmp, &dir)
            })();
            let _ = std::fs::remove_dir_all(&tmp);
            extracted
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
        let downloaded = download_all(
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
        .await;
        match downloaded {
            // Without a network, the one that another version refreshed is better than nothing.
            Err(e @ (Error::Offline { .. } | Error::Network(_)))
                if matches!(read_json::<AssetIndex>(&index_path).await, Ok(Some(_))) =>
            {
                tracing::warn!(error = %e, index = %index_ref.id, "using the asset index on disk");
            }
            r => {
                r?;
            }
        }
        let index: AssetIndex = read_json(&index_path)
            .await?
            .ok_or_else(|| Error::InvalidInput("asset index missing".into()))?;

        let objects = root.join("objects");
        // There are ~4 000 on each launch: the URL and the path are built in one go, with their
        // size, without going through `format!` or intermediate paths.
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
            // The folder is shared by all versions with this index (vanilla and its loaders):
            // copies at the same time collide on Windows.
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

    /// Copies the assets to `<gameDir>/resources` (versions before 1.6). It only copies what is
    /// missing: an existing file is not touched, because sounds used to be changed by hand
    /// there. To repair, [`Self::map_assets_to_resources_with`].
    pub async fn map_assets_to_resources(
        &self,
        assets: &AssetsLayout,
        game_dir: &Path,
    ) -> Result<()> {
        self.map_assets_to_resources_with(assets, game_dir, Verify::Size)
            .await
    }

    /// Like [`Self::map_assets_to_resources`], but with `Verify::Full` (repair) it also redoes
    /// the existing copies whose SHA-1 does not match the index.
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

/// Hard link (or copy) of `src` at `dst` if `dst` is missing or differs from `src`.
///
/// The size is not enough: when repairing, `src` is downloaded again with a rename, the
/// hard link breaks and `dst` may be left with the corrupt jar of the same size.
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
    #[cfg(test)]
    tests::other_process_links(src, dst);
    // Straight to its name: Windows does not rename a link to a jar that an open game is using.
    if tokio::fs::hard_link(src, dst).await.is_ok() {
        return Ok(());
    }
    // Copied under its own name and then a rename: another process may have linked `dst` first,
    // and copying over that link would empty `src`, which is the same file.
    let tmp = crate::download::part_path(dst);
    let _guard = BorraAlSoltar(tmp.clone());
    tokio::fs::copy(src, &tmp)
        .await
        .map_err(|e| Error::io(&tmp, e))?;
    match tokio::fs::rename(&tmp, dst).await {
        // Windows may refuse to replace the one that another process has just put there.
        Err(e) if sha1_file(src).await? != sha1_file(dst).await.unwrap_or_default() => {
            Err(Error::io(dst, e))
        }
        _ => Ok(()),
    }
}

/// Same file on disk (a hard link still in force). Outside Unix it is not known and the
/// content is compared.
#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    false
}

/// Hash of an asset object usable as the path `objects/<xx>/<hash>`.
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
    // Whole or nothing: `resources` never touches again a file that exists.
    let dest = dest.to_owned();
    blocking(move || copy_whole(&src, &dest).map_err(|e| Error::io(&src, e))).await?;
    Ok(())
}

/// Copies the object to `dest` if it is missing or not valid according to `verify`: with
/// `Size` only the size is checked (one `stat`, as before); with `Full` the SHA-1 of the
/// copy is also computed, so that repairing fixes copies made from an object that was
/// corrupt and has been downloaded again.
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

/// Moves to `to` the files under `from` that are missing there or have other content.
fn move_changed(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from, e))? {
        let new = entry.map_err(|e| Error::io(from, e))?.path();
        let dest = to.join(new.file_name().unwrap_or_default());
        if new.is_dir() {
            move_changed(&new, &dest)?;
        } else if std::fs::read(&dest).ok() != std::fs::read(&new).ok() {
            std::fs::rename(&new, &dest).map_err(|e| Error::io(&dest, e))?;
        }
    }
    Ok(())
}

fn dedup(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

/// What is left to extract from an untrusted zip: entries and uncompressed bytes. It is
/// shared among the nested zips of the same archive.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ZipBudget {
    pub entries: usize,
    pub bytes: u64,
}

/// Extracts a zip into `dest`, skipping the paths that start with `exclude` and the unsafe
/// ones.
pub fn extract_zip(archive: &Path, dest: &Path, exclude: &[String]) -> Result<()> {
    extract_zip_with(archive, dest, exclude, None)
}

/// Like [`extract_zip`], for an untrusted zip: with limits ([`ZipBudget`], what is extracted
/// is deducted) and forgiving nothing. An unsafe path, a symbolic link or exceeding the
/// limits is an error: it does not silently stop halfway.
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
                // The size the zip declares can lie: what is written is counted.
                if entry.size() > b.bytes {
                    return Err(too_big());
                }
                let mut limited = std::io::Read::take(&mut entry, b.bytes.saturating_add(1));
                let n = std::io::copy(&mut limited, &mut f).map_err(|e| Error::io(&out, e))?;
                b.bytes = b.bytes.checked_sub(n).ok_or_else(too_big)?;
            }
        }
        // Trusted archives (Horizon on macOS, natives) carry executables: keep their mode, as
        // tar does. Untrusted ones keep the default mode.
        #[cfg(unix)]
        if budget.is_none()
            && let Some(mode) = entry.unix_mode()
        {
            use std::os::unix::fs::PermissionsExt;
            drop(f);
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))
                .map_err(|e| Error::io(&out, e))?;
        }
    }
    Ok(())
}

/// `fuzz_json_red`: any assets index. The paths built from its hashes and names stay inside
/// `objects/` and the virtual folder.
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

    /// Puts on disk a base version (with client, a library, old natives and `virtual` +
    /// `map_to_resources` assets index) and a loader profile that inherits from it. All with
    /// real sizes, no network.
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
        // `org.t:b` points to the same jar as `org.t:a`: the classpath does not repeat it.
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

    /// Owner of each task that emitted progress, per stage: `(task_id, etapa) → owner`.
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

    /// Copy of the versions of `preparar_versiones` as `1.1-base` and `1.1-loader`, with their
    /// own assets index: installing it at the same time as `1.0` writes no file in common (jar
    /// named after the version, natives or virtual folder).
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
        // Two different versions: the same version twice at once collides on Windows when copying
        // the jar (#414), and this test is about the progress owner.
        preparar_otra_version(&core);
        let mut rx = core.subscribe();
        let (a, b) = tokio::join!(
            core.install_version_de(Some("survival"), "1.0-loader", Verify::Size),
            core.install_version_de(Some("skyblock"), "1.1-loader", Verify::Size),
        );
        a.unwrap();
        b.unwrap();
        let por_tarea = duenos(&mut rx);
        // Each of the two installs opened its task, with libraries and assets.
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
            // All the events of a task carry the same owner.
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

    /// #414: the same version twice at once. Without a lock both see the client not downloaded
    /// and request it from the server; on Windows, besides, one deletes and copies
    /// `versions/<id>/<id>.jar` while the other reads it (`os error 32`). With a lock per id the
    /// second waits and sees the version already installed.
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
        // The base client is not on disk: it is downloaded from the fake server.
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
        // Another key does not wait.
        drop(candados.tomar("b").await);
        // The same key waits until it is released.
        let espera = tokio::time::timeout(Duration::from_millis(50), candados.tomar("a")).await;
        assert!(espera.is_err(), "tomó la clave ocupada");
        drop(a);
        drop(candados.tomar("a").await);
        // With nobody waiting for or holding the key, the map does not grow.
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

        // The client is used with the loader's name and with the base's content.
        let loader_jar = paths
            .versions_dir()
            .join("1.0-loader")
            .join("1.0-loader.jar");
        assert_eq!(installed.client_jar, loader_jar);
        assert_eq!(std::fs::read(&loader_jar).unwrap(), CLIENTE);

        // Classpath in order (child first) and without the repeated jar.
        assert_eq!(
            installed.classpath,
            [
                paths.libraries_dir().join("org/t/a/1/a-1.jar"),
                paths.libraries_dir().join("org/t/c/1/c-1.jar"),
            ]
        );

        // Natives extracted respecting `exclude`, with their stamp.
        let natives = paths.natives_dir().join("1.0-loader");
        assert_eq!(installed.natives_dir, natives);
        assert_eq!(
            std::fs::read(natives.join("libnativo.so")).unwrap(),
            b"nativo"
        );
        assert!(!natives.join("META-INF").exists());
        assert!(natives.join(".extracted").is_file());

        // `virtual` index: copy into `assets/virtual/<id>`.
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

    /// Several versions share an assets index (1.20 and 1.20.1 use `5`) and Mojang republishes
    /// it. Playing one of them online refreshes the index for both, and the other, whose JSON
    /// still names the previous SHA-1, has to keep starting without a network.
    #[tokio::test]
    async fn offline_works_with_an_assets_index_that_another_version_refreshed() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();

        let index = core.paths().assets_dir().join("indexes/legacy.json");
        let mut nuevo = std::fs::read(&index).unwrap();
        nuevo.push(b'\n');
        write(&index, &nuevo);

        let r = core.install_version("1.0-loader", Verify::Size).await;
        assert!(r.is_ok(), "{:?}", r.unwrap_err());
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

        // Same natives jar: it is not extracted again.
        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&so).unwrap(), b"tocado");

        // Another natives jar: the stamp no longer matches and it is extracted again.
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

    /// A power cut can leave the natives empty and the stamp (which is flushed) in place: every
    /// launch of an old version dies with a broken `.so`. Repairing has to extract them again.
    #[tokio::test]
    async fn repairing_extracts_the_natives_again() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        let natives = core.paths().natives_dir();
        let so = natives.join("1.0-loader/libnativo.so");
        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();
        std::fs::write(&so, b"").unwrap();

        core.install_version("1.0-loader", Verify::Full)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&so).unwrap(), b"nativo");
        let left = std::fs::read_dir(&natives).unwrap().count();
        assert_eq!(left, 1, "temporary files were left");
    }

    /// Repairing with another game of the same version open: its natives are loaded, so the good
    /// ones are not touched and a broken one is replaced by another file, never written over.
    #[cfg(unix)]
    #[tokio::test]
    async fn repairing_does_not_write_over_natives_in_use() {
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        preparar_versiones(&core);
        let so = core.paths().natives_dir().join("1.0-loader/libnativo.so");
        let inode = || std::fs::metadata(&so).unwrap().ino();
        core.install_version("1.0-loader", Verify::Size)
            .await
            .unwrap();
        let before = inode();
        core.install_version("1.0-loader", Verify::Full)
            .await
            .unwrap();
        assert_eq!(inode(), before, "a good one was replaced");

        std::fs::write(&so, b"broken").unwrap();
        let mut in_use = std::fs::File::open(&so).unwrap();
        core.install_version("1.0-loader", Verify::Full)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&so).unwrap(), b"nativo");
        let mut seen = Vec::new();
        in_use.read_to_end(&mut seen).unwrap();
        assert_eq!(seen, b"broken");
    }

    /// An empty library of unknown size cannot be downloaded again without a network, in offline
    /// mode or not: the game may do without it, so it starts as always.
    #[tokio::test]
    async fn an_empty_library_does_not_stop_a_launch_without_a_network() {
        for offline in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let core = crate::testutil::core_un_intento(dir.path(), offline).await;
            // Nobody listens there, and Mojang knows none of these versions.
            let url = "http://127.0.0.1:1/";
            let manifest = r#"{"latest":{"release":"x","snapshot":"x"},"versions":[]}"#;
            core.http()
                .seed_cache(crate::meta::MANIFEST_URL, manifest)
                .await;
            preparar_versiones(&core);
            let profile = json!({
                "id": "1.0-quilt",
                "inheritsFrom": "1.0-base",
                "libraries": [{ "name": "org.q:lib:1", "url": url }],
            });
            core.save_version_json(&serde_json::to_vec(&profile).unwrap())
                .await
                .unwrap();
            let lib = core.paths().libraries_dir().join("org/q/lib/1/lib-1.jar");
            write(&lib, b"");

            let installed = core.install_version("1.0-quilt", Verify::Size).await;
            assert!(
                installed.is_ok_and(|i| i.classpath.contains(&lib)),
                "offline {offline}"
            );
        }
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

    /// Repairing (`Verify::Full`) downloads the base jar again with a rename, which breaks the
    /// hard link: the loader's copy, of the same size but corrupt, has to be replaced.
    #[tokio::test]
    async fn link_or_copy_reemplaza_destino_del_mismo_tamano() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("base.jar");
        let dst = dir.path().join("loader").join("loader.jar");
        write(&src, b"bueno");
        write(&dst, b"malo!");

        link_or_copy(&src, &dst).await.unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"bueno");

        // No destination: it is created.
        std::fs::remove_file(&dst).unwrap();
        link_or_copy(&src, &dst).await.unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"bueno");
    }

    /// Destinations that another process links just before `link_or_copy` puts its own there.
    static LINKED_BY_ANOTHER: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

    pub(super) fn other_process_links(src: &Path, dst: &Path) {
        if LINKED_BY_ANOTHER.lock().unwrap().iter().any(|d| d == dst) {
            let _ = std::fs::remove_file(dst);
            std::fs::hard_link(src, dst).unwrap();
        }
    }

    /// Two processes prepare the same loader at once and the other one links the client first:
    /// copying over that link would empty the client itself, which is the same file.
    #[tokio::test]
    async fn two_processes_do_not_empty_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("base.jar");
        let dst = dir.path().join("loader").join("loader.jar");
        write(&src, CLIENTE);
        write(&dst, b"old");
        LINKED_BY_ANOTHER.lock().unwrap().push(dst.clone());

        link_or_copy(&src, &dst).await.unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), CLIENTE);
        assert_eq!(std::fs::read(&dst).unwrap(), CLIENTE);
        let left = std::fs::read_dir(dst.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1, "temporary files were left");
    }

    /// Preparing a loader while the game is open without it: Java opens its jars without letting
    /// anyone delete or rename them, nor their links.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_client_of_an_open_game_is_linked() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("base.jar");
        let dst = dir.path().join("loader").join("loader.jar");
        write(&src, CLIENTE);
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        let _game = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&src)
            .unwrap();

        link_or_copy(&src, &dst).await.unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), CLIENTE);
        let left = std::fs::read_dir(dst.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1, "temporary files were left");
    }

    /// Set in the child process of `a_sound_copy_cut_by_a_full_disk_is_redone`: its data folder.
    #[cfg(all(unix, not(target_os = "macos")))]
    const FULL_DISK: &str = "SHARD_TEST_FULL_DISK_RESOURCES";

    /// Playing a version before 1.6 with a disk that fills up while its sounds are copied to
    /// `resources`: with room again, the next launch leaves the sound whole. The full disk is a
    /// file size limit, which is for the whole process: it is set in a child one. Not on macOS:
    /// there the copy is a clone, which writes nothing and does not reach the limit.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_sound_copy_cut_by_a_full_disk_is_redone() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let sound = vec![b'o'; 1000];
        let play = |root: PathBuf| {
            rt.block_on(async move {
                let core = core(&root).await;
                let layout = AssetsLayout {
                    index_name: "pre-1.6".into(),
                    root: core.paths().assets_dir(),
                    game_assets: core.paths().assets_dir(),
                    map_to_resources: true,
                };
                // What a normal launch does.
                core.map_assets_to_resources_with(&layout, &root.join("game"), Verify::Size)
                    .await
            })
        };
        if let Some(root) = std::env::var_os(FULL_DISK).map(PathBuf::from) {
            let limit = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            // SAFETY: this process only runs this test. Without the handler, the system kills
            // whoever goes over the limit instead of failing the write.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let e = play(root).unwrap_err();
            assert!(matches!(e, Error::Io { .. }), "{e:?}");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let hash = sha1_hex(&sound);
        write(&assets.join("objects").join(&hash[..2]).join(&hash), &sound);
        let index = json!({
            "map_to_resources": true,
            "objects": { "sound/step/grass1.ogg": { "hash": hash, "size": sound.len() } }
        });
        write(
            &assets.join("indexes/pre-1.6.json"),
            &serde_json::to_vec(&index).unwrap(),
        );
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "install::tests::a_sound_copy_cut_by_a_full_disk_is_redone",
            ])
            .env(FULL_DISK, dir.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        // "1 passed": with another name the child would run nothing and also succeed.
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );

        // There is room again.
        play(dir.path().to_path_buf()).unwrap();
        let copied = std::fs::read(dir.path().join("game/resources/sound/step/grass1.ogg"));
        assert_eq!(copied.unwrap().len(), sound.len(), "the sound stays cut");
    }

    /// An assets index with odd hashes (short, non-ASCII or with `..`) gives an error, not a
    /// panic or reads outside `objects/`.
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

    /// Horizon ships for macOS as a zip: if the executable bit is lost, `horizon-client
    /// --launch-api` fails with "Permission denied" and the engine never installs.
    #[cfg(unix)]
    #[test]
    fn extract_zip_conserva_el_bit_de_ejecucion() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("h.zip");
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, mode) in [("bin/horizon-client", 0o755), ("notas.txt", 0o644)] {
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(mode);
            zip.start_file(name, opts).unwrap();
            zip.write_all(b"x").unwrap();
        }
        write(&archive, &zip.finish().unwrap().into_inner());
        let dest = dir.path().join("dest");
        extract_zip(&archive, &dest, &[]).unwrap();

        let mode = |p: &str| {
            std::fs::metadata(dest.join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("bin/horizon-client"), 0o755);
        assert_eq!(mode("notas.txt") & 0o111, 0);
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

    /// On Windows, zip 9.0 gives `C:prueba` as the "safe" name of `a/C:/prueba`, and
    /// `dest.join` left it on drive C:.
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

    /// Path properties: assets index hashes and zip entry names never lead to reading or
    /// writing outside their folder.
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

        /// Hashes of all kinds: valid hex, short, non-ASCII, with `..` and `/`.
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

        /// Hashes that are not usable as `objects/<xx>/<hash>`: short, with something that is not
        /// hex, `..` or separators.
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

            /// A hash that `is_object_hash` accepts fits in `objects/<xx>/<hash>`: `&hash[..2]`
            /// does not panic and they are two normal names.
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

            /// What is short or not hex is never accepted (a stricter validator, e.g. exactly 40
            /// hex, also meets this).
            #[test]
            fn hash_raro_se_rechaza(h in hash_raro()) {
                prop_assert!(!is_object_hash(&h), "{h:?}");
            }
        }

        proptest! {
            #![proptest_config(config(128))]

            /// `copy_object` with any hash: it does not panic, an invalid hash gives `InvalidInput`
            /// without touching the destination (even if it points to a real file outside
            /// `objects/`) and a valid one copies its object.
            #[test]
            fn copy_object_con_cualquier_hash(h in hash_cualquiera(), presente in "[0-9a-f]{3,40}") {
                let tmp = tempfile::tempdir().unwrap();
                let assets = tmp.path().join("datos/assets");
                let objects = assets.join("objects");
                write(&objects.join(&presente[..2]).join(&presente), b"objeto");
                // Files that `..` would reach from `objects/<xx>/`.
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

        /// Puts on disk a `1.0-raro` version without libraries with an assets index whose objects
        /// are `nombre -> hash` (with none in `objects/`).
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

            /// An assets index with odd hashes gives an error (`virtual` or `map_to_resources`
            /// index), not a panic, and copies nothing: neither to `assets/virtual` nor to
            /// `resources/`, not even what exists outside `objects/` where a `..` points.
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
                        // 7 bytes, the same as the index `size`: this way a `..` would pass the
                        // size verification and would end up being copied.
                        write(&d.join("secreto"), format!("secret{i}").as_bytes());
                    }
                    preparar_indice(&core, &hashes, es_virtual);
                    let instalado = core.install_version("1.0-raro", Verify::Size).await;
                    let res = match instalado {
                        // Without `virtual`, odd hashes are skipped when downloading and the
                        // failure arrives when copying to `resources/`.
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

        /// Folders (without the final name) with a Windows drive in the middle (`a/C:/x`,
        /// `a/c:../x`): on Windows, zip 9.0 leaves them as `C:x`, which `dest.join` resolves
        /// against the drive; elsewhere they are normal names.
        fn carpeta_con_unidad() -> impl Strategy<Value = String> {
            prop_oneof!["[a-z]{1,3}/(C|c|D):", "[a-z]{1,3}/(C|c):\\.\\."]
        }

        /// Folders (without the final name) that `extract_zip` must ignore without error on this
        /// platform. A bare `C:abc`, at the start, does not count: zip skips the prefix and `abc`
        /// remains, inside the destination.
        fn carpeta_a_ignorar() -> BoxedStrategy<String> {
            let punto_punto = prop_oneof!["\\.\\.(/\\.\\.){0,2}", "[a-z]{1,3}(/\\.\\.){2,4}"];
            #[cfg(windows)]
            return prop_oneof![punto_punto, carpeta_con_unidad()].boxed();
            #[cfg(not(windows))]
            return punto_punto.boxed();
        }

        /// Everything a hostile zip can ask for, ignored or not: after extracting, nothing is left
        /// outside the destination.
        fn carpeta_insegura() -> impl Strategy<Value = String> {
            prop_oneof![
                carpeta_a_ignorar(),
                carpeta_con_unidad(),
                "/[a-z]{1,4}(/[a-z]{1,4}){0,2}",
                "(C|c):",
            ]
        }

        /// Gives each folder a unique final name (`<marca><i>`) so that that specific file can be
        /// searched for later outside the destination.
        fn con_nombre_unico(carpetas: Vec<String>, marca: &str) -> Vec<String> {
            carpetas
                .into_iter()
                .enumerate()
                .map(|(i, c)| format!("{c}/{marca}{i}"))
                .collect()
        }

        /// The unique-name mark of a test: derived from its temporary folder.
        fn marca(tmp: &Path) -> String {
            format!(
                "m{}-",
                tmp.file_name().unwrap().to_string_lossy().replace('.', "_")
            )
        }

        /// On Windows, `C:x` is relative to the current directory of drive C:, and outside the
        /// tempdir: it checks that no name got there (in `C:`, `c:`, `D:`, `d:`, also one level up)
        /// and deletes what it finds. On the other platforms `C:` is a normal name and there is
        /// nothing to check.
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

        /// An exit of two or more `..` lands above the tempdir: it looks for the unique final name
        /// of each entry in the ancestors of the tempdir and deletes what it finds, so as not to
        /// leave stray files in TMPDIR if the test fails.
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

            /// `extract_zip` (natives) with any entry name creates nothing outside the destination,
            /// even if it fails for something else. It also looks above the tempdir
            /// (`escapes_por_arriba`) and, on Windows, the drive (`escapes_a_unidades`), because
            /// `a/C:/x` would end up at `C:x`.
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

                // First what is outside (deletes what it finds), in case something fails.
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

            /// The safe entries are all extracted with their content even if they come mixed with
            /// unsafe ones, and the unsafe ones are ignored without error or trace (neither inside
            /// the tempdir nor, on Windows, on the drive).
            #[test]
            fn extract_zip_ignora_las_inseguras_y_extrae_las_demas(
                seguras in prop::collection::vec("[a-z]{1,4}(/[a-z]{1,4}){0,2}", 0..4),
                carpetas in prop::collection::vec(carpeta_a_ignorar(), 1..5),
            ) {
                let tmp = tempfile::tempdir().unwrap();
                let archive = tmp.path().join("natives.jar");
                // `ok<i>/` prevents two safe entries from colliding (file and folder).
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
