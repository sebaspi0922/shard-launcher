//! Fachada `Core`: la usan la CLI y el puente de Flutter (D7).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::{Mutex, RwLock, broadcast};

use crate::auth::Endpoints;
use crate::events::{Event, EventBus};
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
    /// No hacer peticiones de red (solo caché).
    pub offline: bool,
    /// Almacén de secretos; `None` = keyring del sistema.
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
    /// Serializa las lecturas-modificaciones de `accounts.json`.
    pub accounts_lock: Mutex<()>,
    /// Serializa las lecturas-modificaciones de `instance.json`.
    pub instances_lock: Mutex<()>,
    /// Serializa las lecturas-modificaciones de los `server.json` de `hosting/`.
    pub hosting_lock: Mutex<()>,
    /// Partidas en marcha por `game_id`.
    pub games: Mutex<HashMap<u64, GameInfo>>,
    /// Serializa el cierre de partidas (`reconcile_*`, `end_watched_session`):
    /// así el tiempo de cada una se suma una sola vez en este proceso. Se toma
    /// antes que `games` e `instances_lock`, nunca después.
    pub sessions_lock: Mutex<()>,
    /// Partidas que Shard pidió cerrar (`Core::stop_game`): su muerte por una
    /// señal es lo esperado, no un fallo.
    pub stopped: std::sync::Mutex<HashSet<u64>>,
    /// Instancias con una bisección en marcha en este proceso.
    pub bisecting: std::sync::Mutex<HashSet<String>>,
    /// Versión más alta que el actualizador dejó en cada AppImage desde que
    /// arrancó este proceso: hasta reiniciar, `current` sigue siendo la vieja.
    pub instaladas: std::sync::Mutex<BTreeMap<PathBuf, crate::update::Version>>,
    /// Una instalación de la app a la vez (comprobar y anotar la versión es
    /// atómico): se mantiene durante todo `install_update`.
    pub instalando: Mutex<()>,
    /// Una instalación por versión y una copia por carpeta de assets virtuales
    /// a la vez (ver `Core::install_version_de`).
    pub candados_instalacion: crate::install::CandadosPorClave,
    /// SHA-1 de los archivos de contenido ya leídos (Contenido de la instancia).
    pub hashes: crate::content::HashCache,
    /// Turnos de las peticiones por lotes a Modrinth, uno por URL base: lo que
    /// la interfaz pide con `core.content()` distintos comparte el mismo tope.
    pub turnos_modrinth: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>,
    /// Último `index.json` del registro de Horizon leído (solo en memoria).
    pub horizon_index: std::sync::Mutex<Option<crate::content::horizon::IndexCache>>,
}

impl Core {
    pub async fn open(opts: Options) -> Result<Self> {
        let root = match opts.data_dir {
            Some(dir) => dir,
            None => Paths::default_root()?,
        };
        tokio::fs::create_dir_all(&root)
            .await
            .map_err(|e| Error::io(&root, e))?;
        let paths = Paths::new(root);
        let settings = read_json::<Settings>(&paths.settings_file())
            .await?
            .unwrap_or_default()
            .normalizado();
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
                hosting_lock: Mutex::new(()),
                games: Mutex::new(HashMap::new()),
                sessions_lock: Mutex::new(()),
                stopped: std::sync::Mutex::new(HashSet::new()),
                bisecting: std::sync::Mutex::new(HashSet::new()),
                instaladas: std::sync::Mutex::new(BTreeMap::new()),
                instalando: Mutex::new(()),
                candados_instalacion: Default::default(),
                hashes,
                turnos_modrinth: std::sync::Mutex::new(HashMap::new()),
                horizon_index: std::sync::Mutex::new(None),
            }),
        };
        core.purge_stale_imports().await;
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

    /// Ajustes actuales: lo que hay en `settings.json`, que también escriben
    /// la CLI, el MCP y otras ventanas. Si el archivo no se puede leer, se
    /// devuelve la copia en memoria, que es la de la apertura o la del último
    /// guardado de este `Core` y puede estar vieja.
    pub async fn settings(&self) -> Settings {
        // Con el cerrojo de lectura no se lee a medias un `update_settings`.
        let cached = self.inner.settings.read().await;
        match read_json::<Settings>(&self.inner.paths.settings_file()).await {
            Ok(disk) => disk.unwrap_or_default().normalizado(),
            Err(_) => cached.clone(),
        }
    }

    /// Modifica los ajustes y los guarda. Parte de lo que hay en `settings.json` en este momento,
    /// no de lo leído al abrir: otra Shard (una CLI, una versión más nueva) pudo reescribirlo, y
    /// guardar la copia en memoria borraría sus cambios y sus campos desconocidos. Si el archivo
    /// no existe, parte de los valores por defecto, igual que `settings()` y que un proceso que
    /// abra la carpeta de cero: si alguien lo borró para restablecer, la copia en memoria lo
    /// resucitaría. Si existe y no se puede leer (permisos, un bloqueo pasajero, JSON roto)
    /// devuelve el error y no escribe: la copia en memoria puede ser vieja y pisaría lo que
    /// guardó otro proceso.
    pub async fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let mut guard = self.inner.settings.write().await;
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
        blocking(move || store.set(&service, &user, &value)).await
    }

    pub(crate) async fn secret_delete(&self, service: String, user: String) -> Result<()> {
        let store = self.inner.secrets.clone();
        blocking(move || store.delete(&service, &user)).await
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

    /// Lo que hay en el disco, leído sin pasar por ningún `Core`.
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

        /// Un `settings.json` con descargas simultáneas absurdas se acota a 1..=64 y
        /// con ese valor `download_all` no entra en pánico.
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
                // Lo que se guarda tras otro cambio también va acotado.
                let s = core.update_settings(|s| s.check_updates = false).await.unwrap();
                prop_assert_eq!(s.max_concurrent_downloads, esperado);
                prop_assert_eq!(en_disco(dir.path()).max_concurrent_downloads, esperado);

                // Una tarea ya válida en disco: no hay red y no debe haber pánico.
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
            // Lo que devuelve y lo que lee la app es lo que quedó en el disco.
            assert_eq!(guardado, disco);
            assert_eq!(app.settings().await, disco);
            // Un proceso nuevo ve lo mismo.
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
            // Alguien borra `settings.json` para restablecerlo.
            std::fs::remove_file(dir.path().join("settings.json")).unwrap();
            // Leer y guardar dicen lo mismo: lo que vería un proceso nuevo, no la copia vieja.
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
            // Lo último que se sabía sigue a la vista.
            assert_eq!(app.settings().await, Settings::default());
        });
    }

    /// Un archivo que existe pero no se puede leer no se pisa con la copia
    /// en memoria, que puede ser vieja.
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
            // Como `root` el archivo se lee igual y no hay nada que probar.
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

    /// Un cambio de un campo, hecho desde el `Core` `quien`.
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

        /// Con varios procesos abiertos sobre la misma carpeta (la app, la
        /// CLI, el MCP), cada cambio guardado queda en `settings.json` y
        /// ninguno de los siguientes lo pierde.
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

        /// Cada proceso lee lo que hay en el disco, no su copia de cuando abrió.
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
                    // Escribe el archivo directamente: otro proceso cualquiera.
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
}
