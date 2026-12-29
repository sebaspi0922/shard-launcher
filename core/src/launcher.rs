//! `Core` facade: used by the CLI and the Flutter bridge (D7).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, RwLock, broadcast};

use crate::auth::Endpoints;
use crate::events::{Event, EventBus};
use crate::file_lock::{Busy, Turn, take_turn};
use crate::fsutil::{read_json, write_json};
use crate::launch::GameInfo;
use crate::net::{Http, RetryPolicy};
use crate::paths::Paths;
use crate::secrets::{KeyringStore, SecretStore};
use crate::settings::Settings;
use crate::{Error, Result};

#[derive(Default)]
pub struct Options {
    /// Directorio de datos; `None` = `Paths::default_root()`.
    pub data_dir: Option<PathBuf>,
    /// Do not make network requests (cache only).
    pub offline: bool,
    /// Secret store; `None` = the system keyring.
    pub secrets: Option<Arc<dyn SecretStore>>,
    pub endpoints: Endpoints,
    pub retry: Option<RetryPolicy>,
}

#[derive(Clone)]
pub struct Core {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub paths: Paths,
    pub settings: RwLock<Settings>,
    pub http: Http,
    pub events: EventBus,
    pub secrets: Arc<dyn SecretStore>,
    pub endpoints: Endpoints,
    /// Serializes the read-modify-write cycles of `accounts.json`.
    pub accounts_lock: Mutex<()>,
    /// Serializes the read-modify-write cycles of `instance.json`.
    pub instances_lock: Mutex<()>,
    /// How many times each instance was deleted in this process: a launch being prepared does not
    /// open the game of one that was deleted, even if it came back from the trash.
    pub deletions: std::sync::Mutex<HashMap<String, u64>>,
    /// Serializes the read-modify-write cycles of the `server.json` files under `hosting/`.
    pub hosting_lock: Mutex<()>,
    /// Partidas en marcha por `game_id`.
    pub games: Mutex<HashMap<u64, GameInfo>>,
    /// Serializes the closing of game sessions (`reconcile_*`, `end_watched_session`),
    /// so the time of each one is added only once in this process. It is taken before
    /// `games` and `instances_lock`, never after, and with `Core::sessions_turn`.
    pub sessions_lock: Mutex<()>,
    /// Games that Shard asked to close (`Core::stop_instance`, `Core::stop_game`): their death
    /// by a signal is expected, not a failure.
    pub stopped: std::sync::Mutex<HashSet<u64>>,
    /// Instances with a bisection running in this process.
    pub bisecting: std::sync::Mutex<HashSet<String>>,
    /// Restores done in this process, so that an update under way does not change what one of
    /// them put back.
    pub restores: std::sync::Mutex<Restores>,
    /// Highest version that the updater left in each AppImage since this process
    /// started: until a restart, `current` is still the old one.
    pub instaladas: std::sync::Mutex<BTreeMap<PathBuf, crate::update::Version>>,
    /// One app install at a time (checking and recording the version is atomic): it is
    /// held during the whole `install_update`.
    pub instalando: Mutex<()>,
    /// One install per version and one copy per virtual assets folder at a time (see
    /// `Core::install_version_de`).
    pub candados_instalacion: crate::install::CandadosPorClave,
    /// SHA-1 of the content files already read (instance Content).
    pub hashes: crate::content::HashCache,
    /// Turns for the batch requests to Modrinth, one per base URL: what the interface
    /// asks for with different `core.content()` calls shares the same cap.
    pub turnos_modrinth: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>,
    /// Last `index.json` of the Horizon registry that was read (in memory only).
    pub horizon_index: std::sync::Mutex<Option<crate::content::horizon::IndexCache>>,
    /// The worlds that are being looked at in the browser, and what serves them.
    pub world_viewer: Arc<crate::world_viewer::Server>,
}

#[derive(Default)]
pub(crate) struct Restores {
    pub count: HashMap<String, RestoreCount>,
    /// The count when the backup before some updates was made, by instance and backup.
    pub at_backup: HashMap<(String, String), RestoreCount>,
}

/// How many times something of an instance was put back.
#[derive(Clone, Copy, Default)]
pub(crate) struct RestoreCount {
    /// Everything, or the mods and settings.
    pub files: u64,
    /// Only the worlds, which have the data packs.
    pub worlds: u64,
}

/// How long a save waits for the one of another process. They are short: after this, that process
/// is stopped or the disk does not answer.
const SAVE_WAIT: Duration = Duration::from_secs(5);

impl Core {
    pub async fn open(opts: Options) -> Result<Self> {
        let root = match opts.data_dir {
            Some(dir) => dir,
            None => Paths::default_root()?,
        };
        // The game runs in its own folder, where a relative path would be another one.
        let root = std::path::absolute(&root).map_err(|e| Error::io(&root, e))?;
        tokio::fs::create_dir_all(&root)
            .await
            .map_err(|e| Error::io(&root, e))?;
        let paths = Paths::new(root);
        let settings = match read_json::<Settings>(&paths.settings_file()).await {
            Ok(settings) => settings.unwrap_or_default().normalizado(),
            // A typo in it must not lock the instances. The file stays as it is:
            // `update_settings` does not write over it, and `damaged_settings` tells.
            Err(Error::Json { .. }) => Settings::default(),
            Err(e) => return Err(e),
        };
        let mut http = Http::new(paths.http_cache_dir(), opts.offline);
        if let Some(retry) = opts.retry {
            http = http.with_retry(retry);
        }
        let hashes = crate::content::HashCache::new(paths.content_hashes_file());
        let core = Self {
            inner: Arc::new(Inner {
                paths,
                settings: RwLock::new(settings),
                http,
                events: EventBus::new(),
                secrets: opts.secrets.unwrap_or_else(|| Arc::new(KeyringStore)),
                endpoints: opts.endpoints,
                accounts_lock: Mutex::new(()),
                instances_lock: Mutex::new(()),
                deletions: std::sync::Mutex::new(HashMap::new()),
                hosting_lock: Mutex::new(()),
                games: Mutex::new(HashMap::new()),
                sessions_lock: Mutex::new(()),
                stopped: std::sync::Mutex::new(HashSet::new()),
                bisecting: std::sync::Mutex::new(HashSet::new()),
                restores: Default::default(),
                instaladas: std::sync::Mutex::new(BTreeMap::new()),
                instalando: Mutex::new(()),
                candados_instalacion: Default::default(),
                hashes,
                turnos_modrinth: std::sync::Mutex::new(HashMap::new()),
                horizon_index: std::sync::Mutex::new(None),
                world_viewer: Default::default(),
            }),
        };
        core.purge_stale_imports(crate::fsutil::now_secs()).await;
        core.barrer_restos().await;
        Ok(core)
    }

    pub fn paths(&self) -> &Paths {
        &self.inner.paths
    }

    pub fn http(&self) -> &Http {
        &self.inner.http
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// Current settings: what is in `settings.json`, which the CLI, the MCP and other
    /// windows also write. If the file cannot be read, the in-memory copy is returned.
    /// That copy is the one from when this `Core` was opened or from its last save, and
    /// it may be stale.
    pub async fn settings(&self) -> Settings {
        // With the read lock, an `update_settings` is never read half-done.
        let cached = self.inner.settings.read().await;
        match read_json::<Settings>(&self.inner.paths.settings_file()).await {
            Ok(disk) => disk.unwrap_or_default().normalizado(),
            Err(_) => cached.clone(),
        }
    }

    /// What is wrong in `settings.json` if it is damaged: its settings are not in use and no
    /// change can be saved until the person fixes or deletes it. Whoever opens the core says so.
    pub async fn damaged_settings(&self) -> Option<Error> {
        match read_json::<Settings>(&self.inner.paths.settings_file()).await {
            Err(e @ Error::Json { .. }) => Some(e),
            _ => None,
        }
    }

    /// The turn between processes to read, change and write the files of kind `name`: without it,
    /// the last one to write erases what another one saved in between. It is taken after the lock
    /// in memory of those files. If it does not arrive, the save goes on without it.
    pub(crate) async fn save_turn(&self, name: &str) -> Option<Turn> {
        match take_turn(self.paths().root(), name, Some(SAVE_WAIT)).await {
            Ok(turn) => turn,
            Err(Busy) => {
                tracing::warn!(
                    name,
                    "another process does not finish saving; not waiting more"
                );
                None
            }
        }
    }

    /// Modifies the settings and saves them. It starts from what is in `settings.json`
    /// right now, not from what was read at open: another Shard (a CLI, a newer
    /// version) may have rewritten it, and saving the in-memory copy would erase its
    /// changes and its unknown fields. If the file does not exist, it starts from the
    /// default values, like `settings()` and like a process that opens the folder from
    /// scratch: if someone deleted it to reset, the in-memory copy would bring it back
    /// to life. If it exists and cannot be read (permissions, a transient lock, broken
    /// JSON), it returns the error and writes nothing: the in-memory copy may be stale
    /// and would overwrite what another process saved.
    pub async fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let mut guard = self.inner.settings.write().await;
        let _turn = self.save_turn("settings").await;
        let path = self.inner.paths.settings_file();
        let mut next = read_json::<Settings>(&path)
            .await?
            .unwrap_or_default()
            .normalizado();
        f(&mut next);
        let next = next.normalizado();
        write_json(&path, &next).await?;
        *guard = next.clone();
        Ok(next)
    }

    pub(crate) async fn secret_get(&self, service: String, user: String) -> Result<Option<String>> {
        let store = self.inner.secrets.clone();
        blocking(move || store.get(&service, &user)).await
    }

    pub(crate) async fn secret_set(
        &self,
        service: String,
        user: String,
        value: String,
    ) -> Result<()> {
        let store = self.inner.secrets.clone();
        // A long secret is several entries on Windows, and two saves at once would spoil it.
        let turn = self.save_turn("secrets").await;
        blocking(move || {
            let _turn = turn;
            store.set(&service, &user, &value)
        })
        .await
    }

    pub(crate) async fn secret_delete(&self, service: String, user: String) -> Result<()> {
        let store = self.inner.secrets.clone();
        let turn = self.save_turn("secrets").await;
        blocking(move || {
            let _turn = turn;
            store.delete(&service, &user)
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::Secrets(format!("task interrupted: {e}")))?
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::config;
    use crate::secrets::MemoryStore;
    use crate::settings::CloseBehavior;

    async fn abrir(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_owned()),
            offline: true,
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap()
    }

    fn run<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f)
    }

    /// What is on disk, read without going through any `Core`.
    fn en_disco(dir: &Path) -> Settings {
        let bytes = std::fs::read(dir.join("settings.json")).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn escribir_ajustes(dir: &Path, n: &str) {
        std::fs::write(
            dir.join("settings.json"),
            format!(r#"{{"max_concurrent_downloads": {n}}}"#),
        )
        .unwrap();
    }

    proptest! {
        #![proptest_config(config(24))]

        /// A `settings.json` with absurd simultaneous downloads is clamped to 1..=64, and
        /// with that value `download_all` does not panic.
        #[test]
        fn settings_con_numeros_extremos(
            n in prop_oneof![
                Just(0u64), Just(1), Just(64), Just(65), Just(1u64 << 61), Just(u64::MAX),
                any::<u64>(),
            ],
        ) {
            run(async {
                let dir = tempfile::tempdir().unwrap();
                escribir_ajustes(dir.path(), &n.to_string());
                let core = abrir(dir.path()).await;
                let leido = core.settings().await.max_concurrent_downloads;
                let esperado = (n.min(64) as usize).max(1);
                prop_assert_eq!(leido, esperado);
                // What is saved after another change is also clamped.
                let s = core.update_settings(|s| s.check_updates = false).await.unwrap();
                prop_assert_eq!(s.max_concurrent_downloads, esperado);
                prop_assert_eq!(en_disco(dir.path()).max_concurrent_downloads, esperado);

                // A task that is already valid on disk: there is no network and there must be no
                // panic.
                let dest = dir.path().join("ya_esta.bin");
                std::fs::write(&dest, b"hola").unwrap();
                let tarea = crate::download::DownloadTask {
                    url: "http://invalido.test/ya_esta.bin".into(),
                    dest,
                    sha1: None,
                    size: Some(4),
                };
                let bajadas = crate::download::download_all(
                    core.http(),
                    vec![tarea],
                    leido,
                    crate::download::Verify::Size,
                    |_, _| {},
                )
                .await
                .unwrap();
                prop_assert_eq!(bajadas, 0);
                Ok(())
            })?;
        }
    }

    /// `docs/horizon.md` tells people to edit `settings.json`. A comma missing there must not take
    /// their instances away, nor what they wrote.
    #[test]
    fn a_damaged_settings_file_does_not_lock_the_instances() {
        run(async {
            let dir = tempfile::tempdir().unwrap();
            let core = abrir(dir.path()).await;
            core.create_instance(crate::instance::NewInstance {
                name: "Survival".into(),
                game: crate::instance::GameVersion {
                    mc: "1.21.1".into(),
                    loader: crate::instance::LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
            assert!(core.damaged_settings().await.is_none());
            let file = dir.path().join("settings.json");
            let damaged = r#"{"language": "es" "default_memory_mb": 6144}"#;
            std::fs::write(&file, damaged).unwrap();

            let core = abrir(dir.path()).await;
            assert_eq!(core.list_instances().await.unwrap().len(), 1);
            assert!(core.damaged_settings().await.is_some());
            // Nothing is saved over what they wrote, and once fixed it counts again.
            let saved = core.update_settings(|s| s.check_updates = false).await;
            assert!(matches!(saved, Err(Error::Json { .. })), "{saved:?}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged);
            std::fs::write(&file, damaged.replace("\"es\"", "\"es\",")).unwrap();
            assert!(core.damaged_settings().await.is_none());
            assert_eq!(core.settings().await.default_memory_mb, 6144);
        });
    }

    #[test]
    fn guardar_en_un_proceso_no_pisa_lo_del_otro() {
        run(async {
            let dir = tempfile::tempdir().unwrap();
            // La app abierta y, aparte, la CLI (`shard config set`).
            let app = abrir(dir.path()).await;
            let cli = abrir(dir.path()).await;
            cli.update_settings(|s| s.default_memory_mb = 8192)
                .await
                .unwrap();
            let guardado = app
                .update_settings(|s| s.check_updates = false)
                .await
                .unwrap();

            let disco = en_disco(dir.path());
            assert_eq!(disco.default_memory_mb, 8192);
            assert!(!disco.check_updates);
            // What it returns and what the app reads is what ended up on disk.
            assert_eq!(guardado, disco);
            assert_eq!(app.settings().await, disco);
            // A new process sees the same.
            assert_eq!(abrir(dir.path()).await.settings().await, disco);
        });
    }

    #[test]
    fn leer_ajustes_ve_lo_que_guardo_otro_proceso() {
        run(async {
            let dir = tempfile::tempdir().unwrap();
            let app = abrir(dir.path()).await;
            let cli = abrir(dir.path()).await;
            cli.update_settings(|s| {
                s.default_memory_mb = 8192;
                s.java_overrides.insert(17, "/opt/java17/bin/java".into());
            })
            .await
            .unwrap();
            let visto = app.settings().await;
            assert_eq!(visto.default_memory_mb, 8192);
            assert_eq!(visto.java_overrides.len(), 1);
        });
    }

    #[test]
    fn sin_archivo_leer_y_guardar_parten_de_los_valores_por_defecto() {
        run(async {
            let dir = tempfile::tempdir().unwrap();
            let app = abrir(dir.path()).await;
            app.update_settings(|s| s.default_memory_mb = 8192)
                .await
                .unwrap();
            // Someone deletes `settings.json` to reset it.
            std::fs::remove_file(dir.path().join("settings.json")).unwrap();
            // Reading and saving say the same thing: what a new process would see, not the old
            // copy.
            assert_eq!(app.settings().await, Settings::default());
            let guardado = app
                .update_settings(|s| s.check_updates = false)
                .await
                .unwrap();
            let esperado = Settings {
                check_updates: false,
                ..Settings::default()
            };
            assert_eq!(guardado, esperado);
            assert_eq!(en_disco(dir.path()), esperado);
        });
    }

    #[test]
    fn archivo_con_json_roto_no_se_reescribe() {
        run(async {
            let dir = tempfile::tempdir().unwrap();
            let app = abrir(dir.path()).await;
            let archivo = dir.path().join("settings.json");
            std::fs::write(&archivo, b"{ esto no es json").unwrap();
            let r = app.update_settings(|s| s.check_updates = false).await;
            assert!(r.is_err(), "debe avisar y no escribir encima");
            assert_eq!(std::fs::read(&archivo).unwrap(), b"{ esto no es json");
            // The last thing that was known stays visible.
            assert_eq!(app.settings().await, Settings::default());
        });
    }

    /// A file that exists but cannot be read is not overwritten with the in-memory
    /// copy, which may be stale.
    #[cfg(unix)]
    #[test]
    fn archivo_ilegible_no_se_pisa_con_la_copia_vieja() {
        use std::os::unix::fs::PermissionsExt;

        run(async {
            let dir = tempfile::tempdir().unwrap();
            let app = abrir(dir.path()).await;
            let cli = abrir(dir.path()).await;
            cli.update_settings(|s| s.default_memory_mb = 8192)
                .await
                .unwrap();
            let archivo = dir.path().join("settings.json");
            let antes = std::fs::read(&archivo).unwrap();
            std::fs::set_permissions(&archivo, std::fs::Permissions::from_mode(0o000)).unwrap();
            // As `root` the file is read anyway and there is nothing to test.
            if std::fs::read(&archivo).is_ok() {
                return;
            }
            let r = app.update_settings(|s| s.check_updates = false).await;
            std::fs::set_permissions(&archivo, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(r.is_err(), "debe avisar y no escribir encima");
            assert_eq!(std::fs::read(&archivo).unwrap(), antes);
            assert_eq!(en_disco(dir.path()).default_memory_mb, 8192);
        });
    }

    /// A one-field change, made from the `Core` `quien`.
    #[derive(Debug, Clone)]
    enum Cambio {
        Memoria(u32),
        Actualizaciones(bool),
        Cierre(CloseBehavior),
        Idioma(Option<String>),
        Args(Vec<String>),
        Java(u32, Option<String>),
    }

    impl Cambio {
        fn aplica(&self, s: &mut Settings) {
            match self.clone() {
                Cambio::Memoria(m) => s.default_memory_mb = m,
                Cambio::Actualizaciones(b) => s.check_updates = b,
                Cambio::Cierre(c) => s.close_behavior = c,
                Cambio::Idioma(l) => s.language = l,
                Cambio::Args(a) => s.default_jvm_args = a,
                Cambio::Java(v, Some(p)) => {
                    s.java_overrides.insert(v, p.into());
                }
                Cambio::Java(v, None) => {
                    s.java_overrides.remove(&v);
                }
            }
        }
    }

    fn cambio() -> impl Strategy<Value = Cambio> {
        prop_oneof![
            (512u32..65536).prop_map(Cambio::Memoria),
            any::<bool>().prop_map(Cambio::Actualizaciones),
            prop::sample::select(vec![
                CloseBehavior::Ask,
                CloseBehavior::Tray,
                CloseBehavior::Quit
            ])
            .prop_map(Cambio::Cierre),
            prop::option::of(prop::sample::select(vec!["es", "en"]))
                .prop_map(|l| Cambio::Idioma(l.map(str::to_owned))),
            prop::collection::vec("-X[a-z]{1,4}", 0..3).prop_map(Cambio::Args),
            (
                prop::sample::select(vec![8u32, 17, 21]),
                prop::option::of("/jvm/[a-z]{1,5}/bin/java")
            )
                .prop_map(|(v, p)| Cambio::Java(v, p)),
        ]
    }

    proptest! {
        #![proptest_config(config(24))]

        /// With several processes open on the same folder (the app, the CLI, the MCP),
        /// every saved change ends up in `settings.json` and none of the later ones
        /// loses it.
        #[test]
        fn guardar_ajustes_no_pierde_cambios_de_otros_procesos(
            pasos in prop::collection::vec((0usize..3, cambio()), 1..14),
        ) {
            run(async {
                let dir = tempfile::tempdir().unwrap();
                let procesos = [
                    abrir(dir.path()).await,
                    abrir(dir.path()).await,
                    abrir(dir.path()).await,
                ];
                let mut esperado = Settings::default();
                for (quien, c) in &pasos {
                    c.aplica(&mut esperado);
                    let devuelto = procesos[*quien]
                        .update_settings(|s| c.aplica(s))
                        .await
                        .unwrap();
                    prop_assert_eq!(&devuelto, &esperado, "devuelto tras {:?} en {}", c, quien);
                    prop_assert_eq!(&en_disco(dir.path()), &esperado, "disco tras {:?} en {}", c, quien);
                }
                Ok(())
            })?;
        }

        /// Each process reads what is on disk, not its copy from when it opened.
        #[test]
        fn leer_ajustes_ve_el_disco(
            pasos in prop::collection::vec((0usize..3, cambio()), 1..14),
        ) {
            run(async {
                let dir = tempfile::tempdir().unwrap();
                let procesos = [
                    abrir(dir.path()).await,
                    abrir(dir.path()).await,
                    abrir(dir.path()).await,
                ];
                let mut esperado = Settings::default();
                for (quien, c) in &pasos {
                    c.aplica(&mut esperado);
                    // Writes the file directly: any other process.
                    crate::fsutil::write_json(&dir.path().join("settings.json"), &esperado)
                        .await
                        .unwrap();
                    for (i, p) in procesos.iter().enumerate() {
                        prop_assert_eq!(&p.settings().await, &esperado, "proceso {} tras {:?} de {}", i, c, quien);
                    }
                }
                Ok(())
            })?;
        }
    }

    #[tokio::test]
    async fn abrir_y_leer_sin_red_no_construye_el_cliente_http() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let _ = core.paths().libraries_dir();
        let _ = core.settings().await;
        assert!(core.list_instances().await.unwrap().is_empty());
        assert!(!core.http().client_built());
    }

    /// Two processes that save different settings at once (the app and `shard settings set`):
    /// both changes stay.
    #[tokio::test]
    async fn two_processes_saving_at_once_keep_both_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (app, cli) = (abrir(dir.path()).await, abrir(dir.path()).await);
        for n in 1..=10 {
            let (a, b) = tokio::join!(
                app.update_settings(|s| s.default_memory_mb = 4096 + n),
                cli.update_settings(|s| s.max_concurrent_downloads = n as usize),
            );
            a.unwrap();
            b.unwrap();
            let disk = en_disco(dir.path());
            assert_eq!(
                (disk.default_memory_mb, disk.max_concurrent_downloads),
                (4096 + n, n as usize),
                "round {n}"
            );
        }
    }
}
