//! Importador de instancias de Prism Launcher / MultiMC.
//!
//! Solo lectura sobre el origen. De cada instancia se abren únicamente
//! `instance.cfg`, `mmc-pack.json` y la carpeta del juego (`.minecraft/` o
//! `minecraft/`). Jamás se abre `accounts.json` (cuentas y tokens), que vive
//! en la raíz de Prism, ni `prismlauncher.cfg`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::common::{
    MAX_META_BYTES, Progress, Tree, alloc_id, copy_tree, guard_overlap, read_capped, split_jvm_args,
};
use crate::fsutil::{blocking, now_secs};
use crate::instance::{
    BackupSettings, GameVersion, INSTANCE_SCHEMA, ImportedFrom, Instance, JavaSettings, LoaderKind,
    WindowSettings, slugify,
};
use crate::launcher::Core;
use crate::notice::{self, Warnings};
use crate::{Error, Result};

/// Valor de `imported_from.kind` de las instancias que vienen de Prism/MultiMC.
pub const IMPORT_KIND: &str = "prism";

// ---------------------------------------------------------------------------
// Inspección
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct PrismInstanceInfo {
    /// Carpeta de la instancia.
    pub dir: PathBuf,
    /// Nombre de la carpeta.
    pub folder: String,
    pub name: String,
    pub icon_key: Option<String>,
    pub game: Option<GameVersion>,
    /// `.minecraft/` o `minecraft/` dentro de la instancia.
    pub game_dir: Option<PathBuf>,
    /// Solo si la instancia sobrescribe la memoria (`OverrideMemory`).
    pub memory_mb: Option<u32>,
    /// Solo si sobrescribe los argumentos de Java (`OverrideJavaArgs`), sin -Xmx/-Xms.
    pub jvm_args: Option<Vec<String>>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub last_played: Option<i64>,
    pub playtime_seconds: u64,
    /// `Some` = no se puede importar, con el motivo.
    pub unusable_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrismInfo {
    pub path: PathBuf,
    /// `true` si `path` es una raíz de Prism/MultiMC (o su carpeta `instances`);
    /// `false` si es una sola instancia.
    pub is_root: bool,
    pub instances: Vec<PrismInstanceInfo>,
    #[serde(flatten)]
    pub warnings: Warnings,
}

/// Examina una instancia suelta (con `instance.cfg` y `mmc-pack.json`) o una
/// raíz de Prism/MultiMC (con `instances/`).
pub async fn inspect_prism(path: &Path) -> Result<PrismInfo> {
    let path = path.to_path_buf();
    blocking(move || inspect(&path)).await
}

fn inspect(path: &Path) -> Result<PrismInfo> {
    let meta = fs::metadata(path).map_err(|e| Error::io(path, e))?;
    if !meta.is_dir() {
        return Err(Error::InvalidPath(format!(
            "{} is not a folder",
            path.display()
        )));
    }
    let mut warnings = Warnings::default();
    if path.join("instance.cfg").is_file() {
        let folder = folder_name(path);
        return Ok(PrismInfo {
            path: path.to_path_buf(),
            is_root: false,
            instances: vec![read_instance(path, &folder)],
            warnings,
        });
    }
    // Raíz de Prism (`instances/`) o la propia carpeta de instancias.
    let list_dir = if path.join("instances").is_dir() {
        path.join("instances")
    } else {
        path.to_path_buf()
    };
    let mut instances = Vec::new();
    let mut names: Vec<_> = fs::read_dir(&list_dir)
        .map_err(|e| Error::io(&list_dir, e))?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        // `_LAUNCHER_TEMP`, `.tmp`…: carpetas internas, no instancias.
        .filter(|n| !n.starts_with(['.', '_']))
        .collect();
    names.sort();
    for name in names {
        let dir = list_dir.join(&name);
        if dir.join("instance.cfg").is_file() {
            instances.push(read_instance(&dir, &name));
        } else {
            warnings.push(notice::prism_no_instance_cfg(&name));
        }
    }
    if instances.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{} is neither an instance nor a Prism/MultiMC root (no instance.cfg or instances/)",
            path.display()
        )));
    }
    Ok(PrismInfo {
        path: path.to_path_buf(),
        is_root: true,
        instances,
        warnings,
    })
}

fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `mmc-pack.json`: solo los componentes.
#[derive(Debug, Default, Deserialize)]
struct Pack {
    #[serde(default)]
    components: Vec<Component>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Component {
    uid: String,
    version: Option<String>,
}

fn read_instance(dir: &Path, folder: &str) -> PrismInstanceInfo {
    let mut info = PrismInstanceInfo {
        dir: dir.to_path_buf(),
        folder: folder.to_owned(),
        name: folder.to_owned(),
        icon_key: None,
        game: None,
        game_dir: None,
        memory_mb: None,
        jvm_args: None,
        width: None,
        height: None,
        last_played: None,
        playtime_seconds: 0,
        unusable_reason: None,
    };

    match read_capped(&dir.join("instance.cfg"), MAX_META_BYTES) {
        Ok(bytes) => apply_cfg(&mut info, &parse_ini(&String::from_utf8_lossy(&bytes))),
        Err(e) => info.unusable_reason = Some(format!("unreadable instance.cfg: {e}")),
    }

    match read_capped(&dir.join("mmc-pack.json"), MAX_META_BYTES) {
        Ok(bytes) => match serde_json::from_slice::<Pack>(&bytes) {
            Ok(pack) => match game_from_components(&pack.components) {
                Some(game) => info.game = Some(game),
                None => {
                    info.unusable_reason.get_or_insert_with(|| {
                        "mmc-pack.json has no net.minecraft component".into()
                    });
                }
            },
            Err(e) => {
                info.unusable_reason
                    .get_or_insert_with(|| format!("invalid mmc-pack.json: {e}"));
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            info.unusable_reason
                .get_or_insert_with(|| "mmc-pack.json is missing".into());
        }
        Err(e) => {
            info.unusable_reason
                .get_or_insert_with(|| format!("unreadable mmc-pack.json: {e}"));
        }
    }

    info.game_dir = [".minecraft", "minecraft"]
        .into_iter()
        .map(|n| dir.join(n))
        .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));
    info
}

/// Pares `clave=valor` de un `instance.cfg` (INI de Qt). Las claves se pasan a
/// minúsculas; las secciones se ignoran.
fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#', '[']) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        map.insert(key.trim().to_ascii_lowercase(), value.to_owned());
    }
    map
}

fn apply_cfg(info: &mut PrismInstanceInfo, cfg: &HashMap<String, String>) {
    let text = |k: &str| cfg.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let flag = |k: &str| text(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let number = |k: &str| text(k).and_then(|v| v.parse::<u64>().ok());

    if let Some(name) = text("name") {
        info.name = name.to_owned();
    }
    info.icon_key = text("iconkey").map(str::to_owned);
    // Sin `OverrideMemory` manda la memoria global de Prism, que no se lee.
    if flag("overridememory") {
        info.memory_mb = number("maxmemalloc")
            .and_then(|m| u32::try_from(m).ok())
            .filter(|m| *m > 0);
    }
    if flag("overridejavaargs") {
        info.jvm_args = text("jvmargs").and_then(split_jvm_args);
    }
    if flag("overridewindow") {
        info.width = number("minecraftwinwidth")
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        info.height = number("minecraftwinheight")
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
    }
    // `lastLaunchTime` va en milisegundos; `totalTimePlayed`, en segundos.
    info.last_played = number("lastlaunchtime")
        .map(|ms| (ms / 1000) as i64)
        .filter(|t| *t > 0);
    info.playtime_seconds = number("totaltimeplayed").unwrap_or(0);
    // `JavaPath` se ignora a propósito: apunta a una Java de esa máquina.
}

fn game_from_components(components: &[Component]) -> Option<GameVersion> {
    let version = |uid: &str| {
        components
            .iter()
            .find(|c| c.uid == uid)
            .map(|c| c.version.clone().filter(|v| !v.is_empty()))
    };
    let mc = version("net.minecraft")??;
    let (loader, loader_version) = [
        ("net.fabricmc.fabric-loader", LoaderKind::Fabric),
        ("org.quiltmc.quilt-loader", LoaderKind::Quilt),
        ("net.neoforged", LoaderKind::NeoForge),
        ("net.minecraftforge", LoaderKind::Forge),
    ]
    .into_iter()
    .find_map(|(uid, kind)| version(uid).map(|v| (kind, v)))
    .unwrap_or((LoaderKind::Vanilla, None));
    let mut game = GameVersion {
        mc,
        loader,
        loader_version,
        extra: Default::default(),
    };
    // Un `mmc-pack.json` editado a mano puede juntar un loader y una Minecraft que no casan
    // (NeoForge 21.1.77 con 1.21.4): se descarta la versión del loader y queda la más reciente.
    if crate::loader::check_game(&game).is_err() {
        game.loader_version = None;
    }
    Some(game)
}

// ---------------------------------------------------------------------------
// Importación
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct PrismImport {
    /// Instancia suelta o raíz de Prism/MultiMC.
    pub source: PathBuf,
    /// Instancias a importar, por nombre o por carpeta (sin distinguir
    /// mayúsculas); vacío = todas.
    pub instances: Vec<String>,
    /// Solo calcula el plan.
    pub dry_run: bool,
    /// Reimporta aunque la instancia ya se hubiera importado (con id nuevo).
    pub force: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrismPlanned {
    pub source_dir: PathBuf,
    pub folder: String,
    pub name: String,
    /// Id que tendrá (o que ya tiene, si se omite por estar importada).
    pub new_id: String,
    pub game: Option<GameVersion>,
    pub files: u64,
    pub bytes: u64,
    /// `Some` = no se importa, con el motivo.
    pub skipped_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrismReport {
    pub instances: Vec<PrismPlanned>,
    /// Ids nuevos de las instancias importadas.
    pub imported: Vec<String>,
    pub copied_files: u64,
    #[serde(flatten)]
    pub warnings: Warnings,
}

struct InstWork {
    info: PrismInstanceInfo,
    new_id: String,
    /// Slug del nombre, del que salió `new_id` (`base` o `base-N`).
    base: String,
    original_id: String,
    tree: Tree,
}

impl Core {
    /// Importa instancias de Prism/MultiMC (copia el juego tal cual). Es
    /// idempotente: las ya importadas se omiten salvo `force`.
    pub async fn import_prism(&self, opts: &PrismImport) -> Result<PrismReport> {
        let existing = self.imported_ids(IMPORT_KIND).await?;
        let (job, paths) = (opts.clone(), self.paths().clone());
        let (mut report, work) = blocking(move || plan(&job, &paths, &existing)).await?;
        if opts.dry_run {
            return Ok(report);
        }

        let total = work.iter().map(|w| w.tree.files).sum();
        let progress = Arc::new(Progress::new(self.inner.events.clone(), total));
        let mut outcome = Ok(());
        for iw in work {
            match self.import_prism_instance(&iw, &progress).await {
                Ok((id, copied)) => {
                    report.copied_files += copied;
                    // El id puede diferir del previsto si otro lo ocupó mientras tanto.
                    if let Some(p) = report
                        .instances
                        .iter_mut()
                        .find(|p| p.skipped_reason.is_none() && p.source_dir == iw.info.dir)
                    {
                        p.new_id.clone_from(&id);
                    }
                    report.imported.push(id);
                }
                Err(e) => {
                    outcome = Err(e);
                    break;
                }
            }
        }
        progress.finish(&outcome);
        outcome.map(|()| report)
    }

    /// Copia la instancia a una carpeta oculta y la coloca con el id previsto (o el siguiente
    /// libre); devuelve su id y los archivos copiados. Si se corta o falla a medias no queda
    /// ninguna carpeta que ocupe el id. Al fallar borra la oculta, que es solo suya.
    async fn import_prism_instance(
        &self,
        iw: &InstWork,
        progress: &Arc<Progress>,
    ) -> Result<(String, u64)> {
        let staged = self.import_staging_dir().await?;
        let result = self
            .import_prism_instance_inner(iw, progress, &staged)
            .await;
        if result.is_err() {
            let _ = tokio::fs::remove_dir_all(&staged).await;
        }
        result
    }

    async fn import_prism_instance_inner(
        &self,
        iw: &InstWork,
        progress: &Arc<Progress>,
        staged: &Path,
    ) -> Result<(String, u64)> {
        let game_dst = staged.join("game");
        let copied = match &iw.info.game_dir {
            Some(src) => {
                let (src, tree, dst, prog) = (
                    src.clone(),
                    iw.tree.clone(),
                    game_dst.clone(),
                    progress.clone(),
                );
                blocking(move || copy_tree(&src, &dst, &tree, &prog)).await?
            }
            None => {
                tokio::fs::create_dir_all(&game_dst)
                    .await
                    .map_err(|e| Error::io(&game_dst, e))?;
                0
            }
        };

        let info = &iw.info;
        let instance = Instance {
            schema: INSTANCE_SCHEMA,
            id: String::new(),
            name: info.name.clone(),
            game: info.game.clone().ok_or_else(|| {
                Error::InvalidInput(format!("{}: no Minecraft version", info.folder))
            })?,
            created_at: now_secs(),
            last_played: info.last_played,
            playtime_seconds: info.playtime_seconds,
            java: JavaSettings {
                path: None,
                memory_mb: info.memory_mb,
                jvm_args: info.jvm_args.clone(),
                extra: Default::default(),
            },
            window: WindowSettings {
                width: info.width,
                height: info.height,
                fullscreen: false,
                extra: Default::default(),
            },
            backups: BackupSettings::default(),
            dev_console: false,
            imported_from: Some(ImportedFrom {
                kind: IMPORT_KIND.to_owned(),
                original_id: iw.original_id.clone(),
                extra: Default::default(),
            }),
            extra: Default::default(),
        };
        let instance = self
            .place_imported(staged, &iw.new_id, &iw.base, instance)
            .await?;
        Ok((instance.id, copied))
    }
}

fn plan(
    opts: &PrismImport,
    paths: &crate::paths::Paths,
    existing: &HashMap<String, String>,
) -> Result<(PrismReport, Vec<InstWork>)> {
    let source = fs::canonicalize(&opts.source).map_err(|e| Error::io(&opts.source, e))?;
    guard_overlap(&source, paths.root())?;
    let info = inspect(&source)?;

    // Selección por nombre o carpeta; lo que no case, error.
    let wanted: Vec<String> = opts
        .instances
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let matches =
        |i: &PrismInstanceInfo, w: &str| i.name.to_lowercase() == w || i.folder.to_lowercase() == w;
    if let Some(missing) = opts
        .instances
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .find(|s| {
            let w = s.to_lowercase();
            !info.instances.iter().any(|i| matches(i, &w))
        })
    {
        let available: Vec<_> = info.instances.iter().map(|i| i.name.as_str()).collect();
        return Err(Error::InvalidInput(format!(
            "no instance {missing:?} in {} (available: {})",
            source.display(),
            available.join(", ")
        )));
    }

    let mut report = PrismReport {
        instances: Vec::new(),
        imported: Vec::new(),
        copied_files: 0,
        warnings: info.warnings.clone(),
    };
    let mut work = Vec::new();
    let mut reserved = HashSet::new();

    for inst in info.instances {
        if !wanted.is_empty() && !wanted.iter().any(|w| matches(&inst, w)) {
            continue;
        }
        let original_id = fs::canonicalize(&inst.dir)
            .unwrap_or_else(|_| inst.dir.clone())
            .display()
            .to_string();
        let mut planned = PrismPlanned {
            source_dir: inst.dir.clone(),
            folder: inst.folder.clone(),
            name: inst.name.clone(),
            new_id: String::new(),
            game: inst.game.clone(),
            files: 0,
            bytes: 0,
            skipped_reason: inst.unusable_reason.clone(),
        };
        if planned.skipped_reason.is_none()
            && !opts.force
            && let Some(id) = existing.get(&original_id)
        {
            planned.new_id = id.clone();
            planned.skipped_reason = Some(format!("already imported as {id} (use --force)"));
        }
        if planned.skipped_reason.is_some() {
            report.instances.push(planned);
            continue;
        }

        let mut tree = Tree::default();
        match &inst.game_dir {
            Some(dir) => tree
                .add_dir(dir, Path::new(""), &mut report.warnings)
                .map_err(|e| Error::io(dir, e))?,
            None => report
                .warnings
                .push(notice::prism_no_game_dir(&inst.folder)),
        }
        planned.new_id = alloc_id(paths, &inst.name, &mut reserved)?;
        planned.files = tree.files;
        planned.bytes = tree.bytes;
        work.push(InstWork {
            new_id: planned.new_id.clone(),
            base: slugify(&inst.name),
            original_id,
            info: inst,
            tree,
        });
        report.instances.push(planned);
    }
    Ok((report, work))
}

/// `fuzz_json_red`: un `mmc-pack.json` y un `instance.cfg` de Prism/MultiMC (el
/// mismo texto leído de las dos formas). El juego que sale de los componentes
/// siempre pasa `check_game`, las claves del INI van en minúsculas y las cifras
/// de ventana y memoria no son cero.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    use crate::json_red::{acotado, leer};

    if let Some(pack) = leer::<Pack>(bytes, "mmc-pack.json")
        && let Some(game) = game_from_components(&pack.components)
    {
        assert!(
            crate::loader::check_game(&game).is_ok(),
            "juego que no pasa check_game: {game:?}"
        );
    }
    let cfg = parse_ini(&String::from_utf8_lossy(bytes));
    for (k, v) in &cfg {
        assert_eq!(*k, k.to_ascii_lowercase(), "clave sin pasar a minúsculas");
        assert!(!k.contains('='), "clave con `=`: {k:?}");
        acotado(v, bytes, "valor del INI");
    }
    let mut info = PrismInstanceInfo {
        dir: PathBuf::new(),
        folder: String::new(),
        name: String::new(),
        icon_key: None,
        game: None,
        game_dir: None,
        memory_mb: None,
        jvm_args: None,
        width: None,
        height: None,
        last_played: None,
        playtime_seconds: 0,
        unusable_reason: None,
    };
    apply_cfg(&mut info, &cfg);
    assert!(info.memory_mb != Some(0) && info.width != Some(0) && info.height != Some(0));
    assert!(info.last_played.is_none_or(|t| t > 0));
    assert!(
        info.jvm_args
            .iter()
            .flatten()
            .all(|a| !a.starts_with("-Xmx") && !a.starts_with("-Xms")),
        "quedó un -Xmx/-Xms"
    );
}

#[cfg(test)]
mod no_pisa {
    //! Una importación solo escribe (y solo borra) en la carpeta que reservó
    //! ella misma. El plan se calcula antes de copiar y la copia puede tardar
    //! minutos: mientras tanto el usuario puede crear una instancia con el id
    //! que el plan tenía previsto.

    use std::collections::BTreeMap;

    use proptest::prelude::*;

    use super::*;
    use crate::Options;
    use crate::instance::NewInstance;
    use crate::proptest_util::config;
    use crate::secrets::MemoryStore;

    fn escribir(path: &Path, contenido: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contenido).unwrap();
    }

    /// Origen de Prism con una instancia por carpeta; cada una con un mod.
    fn origen(raiz: &Path, carpetas: &[&str]) {
        for c in carpetas {
            let dir = raiz.join("instances").join(c);
            escribir(&dir.join("instance.cfg"), &format!("name={c}\n"));
            escribir(
                &dir.join("mmc-pack.json"),
                r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}],"formatVersion":1}"#,
            );
            escribir(&dir.join(".minecraft/mods/a.jar"), "a");
            escribir(&dir.join(".minecraft/options.txt"), "fov:70");
        }
    }

    async fn abrir(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap()
    }

    fn game() -> GameVersion {
        GameVersion {
            mc: "1.21".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        }
    }

    fn run<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f)
    }

    /// Plan hecho; luego el usuario crea instancias con `nombres` (con una marca
    /// propia en `game/`); después se ejecuta la importación con el plan viejo.
    /// Con `rompe`, a la última instancia le falta un archivo que el plan daba
    /// por bueno, así que su copia falla.
    ///
    /// Comprueba que las instancias del usuario no cambian, que los ids
    /// resultantes no se repiten y que cada importada existe con su contenido.
    async fn caso(carpetas: &[&str], nombres: &[String], rompe: bool) -> Result<(), String> {
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join("origen"), tmp.path().join("data"));
        origen(&src, carpetas);
        let core = abrir(&data).await;

        let opts = PrismImport {
            source: src.clone(),
            instances: Vec::new(),
            force: false,
            dry_run: false,
        };
        let (job, paths) = (opts.clone(), core.paths().clone());
        let (_, work) = blocking(move || plan(&job, &paths, &HashMap::new()))
            .await
            .unwrap();
        if rompe {
            let ultima = work.last().unwrap();
            fs::remove_file(ultima.info.game_dir.as_ref().unwrap().join("mods/a.jar")).unwrap();
        }

        // Lo que el usuario crea mientras tanto.
        let mut suyas: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for n in nombres {
            let i = core
                .create_instance(NewInstance {
                    name: n.clone(),
                    game: game(),
                })
                .await
                .unwrap();
            escribir(
                &core.instance_dir(&i.id).unwrap().join("game/marca.txt"),
                &i.id,
            );
            let json = fs::read(core.instance_dir(&i.id).unwrap().join("instance.json")).unwrap();
            suyas.insert(i.id, json);
        }

        let progress = Arc::new(Progress::new(core.inner.events.clone(), 0));
        let mut importadas = Vec::new();
        let mut fallo = false;
        for iw in &work {
            match core.import_prism_instance(iw, &progress).await {
                Ok((id, _)) => importadas.push(id),
                Err(_) => {
                    fallo = true;
                    break;
                }
            }
        }
        if fallo != rompe {
            return Err(format!("fallo={fallo}, se esperaba {rompe}"));
        }

        for (id, json) in &suyas {
            let dir = core.instance_dir(id).unwrap();
            if fs::read(dir.join("instance.json")).ok().as_ref() != Some(json) {
                return Err(format!("instance.json de {id} cambió o desapareció"));
            }
            if fs::read_to_string(dir.join("game/marca.txt"))
                .ok()
                .as_deref()
                != Some(id)
            {
                return Err(format!("la marca de {id} cambió o desapareció"));
            }
            if dir.join("game/mods/a.jar").exists() || dir.join("game/options.txt").exists() {
                return Err(format!("{id} recibió archivos de la importación"));
            }
        }
        let ids: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        let unicos: HashSet<_> = ids.iter().collect();
        if unicos.len() != ids.len() {
            return Err(format!("ids repetidos: {ids:?}"));
        }
        if ids.len() != suyas.len() + importadas.len() {
            return Err(format!("{ids:?} no son {} + {importadas:?}", suyas.len()));
        }
        Ok(())
    }

    #[test]
    fn el_id_del_plan_ya_lo_tiene_otra_instancia() {
        run(async {
            caso(&["Mundo", "Otra"], &["Mundo".to_owned()], false)
                .await
                .unwrap();
        });
    }

    #[test]
    fn si_la_copia_falla_no_se_borra_la_instancia_ajena() {
        run(async {
            caso(&["Mundo"], &["Mundo".to_owned()], true).await.unwrap();
        });
    }

    proptest! {
        #![proptest_config(config(12))]

        /// Nombres que chocan al pasar a id (`Mi Mundo`, `mi-mundo`, `MI_MUNDO`):
        /// con cualquier mezcla de instancias creadas entre el plan y la copia,
        /// ninguna cambia y no hay ids repetidos.
        #[test]
        fn creadas_entre_el_plan_y_la_copia(
            carpetas in prop::sample::subsequence(
                vec!["Mi Mundo", "mi-mundo", "MI_MUNDO", "Otra", "Mundo 2"], 1..=4),
            nombres in prop::collection::vec(
                prop::sample::select(vec![
                    "Mi Mundo", "mi-mundo", "MI_MUNDO", "mi mundo 2", "otra", "Mundo-2", "Mundo",
                ]),
                0..4,
            ),
            rompe in any::<bool>(),
        ) {
            let nombres: Vec<String> = nombres.into_iter().map(str::to_owned).collect();
            let r = run(caso(&carpetas, &nombres, rompe));
            prop_assert!(r.is_ok(), "{}", r.unwrap_err());
        }
    }
}

#[cfg(test)]
mod componentes {
    use super::*;

    fn comp(uid: &str, version: &str) -> Component {
        Component {
            uid: uid.into(),
            version: Some(version.into()),
        }
    }

    #[test]
    fn lo_importado_pasa_check_game() {
        // NeoForge de otra Minecraft: se descarta su versión.
        let g = game_from_components(&[
            comp("net.minecraft", "1.21.4"),
            comp("net.neoforged", "21.1.77"),
        ])
        .unwrap();
        assert!(crate::loader::check_game(&g).is_ok());
        assert_eq!(
            (g.mc.as_str(), g.loader, g.loader_version),
            ("1.21.4", LoaderKind::NeoForge, None)
        );
        // Coherente: se conserva.
        let g = game_from_components(&[
            comp("net.minecraft", "1.21.1"),
            comp("net.neoforged", "21.1.77"),
        ])
        .unwrap();
        assert_eq!(g.loader_version.as_deref(), Some("21.1.77"));
        // Fabric no lleva la mc en la versión: se conserva.
        let g = game_from_components(&[
            comp("net.minecraft", "1.21.4"),
            comp("net.fabricmc.fabric-loader", "0.16.9"),
        ])
        .unwrap();
        assert_eq!(g.loader_version.as_deref(), Some("0.16.9"));
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, json_object_with, weird_string};

    proptest! {
        #![proptest_config(config(64))]

        /// instance.cfg y mmc-pack.json cualquiera: la instancia se lee (quizá
        /// marcada como inutilizable), sin pánico.
        #[test]
        fn instancias_raras(
            cfg in prop::collection::vec(
                (
                    prop::sample::select(&[
                        "name", "iconKey", "OverrideMemory", "MaxMemAlloc", "OverrideJavaArgs",
                        "JvmArgs", "OverrideWindow", "MinecraftWinWidth", "MinecraftWinHeight",
                        "lastLaunchTime", "totalTimePlayed", "[General]", "; x",
                    ][..]),
                    prop_oneof![weird_string(), Just("true".to_owned()), "[0-9]{1,22}", "-[0-9]{1,5}"],
                ),
                0..12,
            ),
            pack in json_object_with(&["components", "formatVersion"]),
            components in prop::collection::vec(
                json_object_with(&["uid", "version"]),
                0..4,
            ),
            raw in "\\PC{0,60}",
        ) {
            let text: String = cfg.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
            let _ = parse_ini(&raw);
            let tmp = tempfile::tempdir().unwrap();
            std::fs::write(tmp.path().join("instance.cfg"), format!("\u{feff}{text}")).unwrap();
            let mut pack = pack;
            if components.len() > 1 {
                pack["components"] = serde_json::Value::Array(components);
            }
            std::fs::write(tmp.path().join("mmc-pack.json"), pack.to_string()).unwrap();
            let info = read_instance(tmp.path(), "x");
            prop_assert!(info.memory_mb != Some(0));
        }
    }
}
