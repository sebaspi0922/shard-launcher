//! Trabajo con el núcleo (`lcore::Core`) en tokio, sin bloquear la UI.
//! Sustituye a las funciones del bridge de flutter_rust_bridge: cada acción
//! es una tarea que llama al núcleo directo y devuelve el resultado al hilo
//! de la UI con `post`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use lcore::Core;
use lcore::events::Event;
use lcore::launch::LaunchOptions;
use lcore::update::{Package, UpdateInfo};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;

use crate::console;
use crate::controller::{Actions, Controller};
use crate::errors;
use crate::home::{Server, Status};
use crate::instances::Record;
use crate::launch::{Failure, is_ready_line};
use crate::notices::UpdateView;
use crate::tanda::Tanda;

/// Cuántas lecturas de la lista de instancias han arrancado.
static READS: AtomicU64 = AtomicU64::new(0);

/// Número de una lectura de la lista que arranca ahora (el primero es 1). Las
/// respuestas llegan en cualquier orden: la UI se queda con la de número más
/// alto (la iniciada más tarde), no con la que llega más tarde.
pub(crate) fn begin_read() -> u64 {
    READS.fetch_add(1, Ordering::SeqCst) + 1
}

/// Lee la lista de instancias y la entrega a la UI. Con `show_error`, un fallo
/// se muestra en pantalla; si no, solo se anota.
pub(crate) async fn read_instances(core: &Core, show_error: bool) {
    let seq = begin_read();
    match core.list_instances().await {
        Ok(list) => {
            let conflicts = lcore::instance::case_conflicts(&list);
            // Las miniaturas de capturas de instancias borradas (desde la CLI) sobran.
            let (paths, ids) = (core.paths().clone(), list.iter().map(|i| i.id.clone()).collect::<Vec<_>>());
            tokio::task::spawn_blocking(move || crate::screenshots::ThumbCache::forget_orphans(&paths, &ids));
            let list: Vec<Record> = list.into_iter().map(Record::from).collect();
            post(move |c| c.set_instances_read(seq, list, conflicts));
        }
        Err(e) if show_error => post(move |c| {
            let (msg, detail) = errors::describe(&c.lang(), &e);
            c.set_failed_read(seq, msg, detail);
        }),
        Err(e) => tracing::warn!(error = %e, "no se pudo recargar la lista de instancias"),
    }
}

thread_local! {
    static CONTROLLER: RefCell<Option<Rc<Controller>>> = const { RefCell::new(None) };
}

/// Registra el controlador del hilo de la UI (una vez, al arrancar).
pub fn install(ctl: Rc<Controller>) {
    CONTROLLER.with(|c| *c.borrow_mut() = Some(ctl));
}

/// `f` con el controlador, ya en el hilo de la UI.
pub fn with_controller(f: impl FnOnce(&Controller)) {
    crate::slot::with_slot(&CONTROLLER, |x| f(x));
}

/// Ejecuta `f` en el hilo de la UI con el controlador.
pub fn post(f: impl FnOnce(&Controller) + Send + 'static) {
    crate::slot::post_to(&CONTROLLER, move |x| f(x));
}

/// Espera tras el arranque y entre consultas automáticas de versión nueva.
pub const UPDATE_FIRST_CHECK: Duration = Duration::from_secs(20);
pub const UPDATE_INTERVAL: Duration = Duration::from_secs(6 * 3600);

/// Espera tras el arranque antes del mantenimiento (papelera y backups
/// automáticos): la ventana ya pintó y el primer uso no compite con el disco.
pub const MANTENIMIENTO_ESPERA: Duration = Duration::from_secs(5);
/// Cada cuánto corre el planificador de backups automáticos (como en el bridge).
pub const BACKUPS_CADA: Duration = Duration::from_secs(15 * 60);

/// Cada cuánto se miran las partidas vivas de otros procesos (`--detach`, otra
/// CLI o una sesión anterior de la app): no mandan eventos a esta ventana.
pub const EXTERNAL_GAMES_INTERVAL: Duration = Duration::from_secs(3);

/// Versión del paquete (`0.1.0.r23`), la pone el empaquetado al compilar;
/// vacía en las compilaciones propias (como `kPackageVersion`).
pub const PACKAGE_VERSION: &str = match option_env!("SHARD_VERSION") {
    Some(v) => v,
    None => "",
};

/// Construye en segundo plano el cliente HTTP (certificados, unos 3 ms) para
/// que la primera petición del usuario no lo pague. Solo construye: no abre
/// conexiones. Sin red (`--offline`) no hace nada; si falla, la primera
/// petición lo vuelve a intentar y devuelve su error de siempre. Devuelve
/// `true` si el cliente quedó listo.
pub fn precalentar_http(http: &lcore::net::Http, rt: &Handle) -> tokio::task::JoinHandle<bool> {
    let http = http.clone();
    rt.spawn_blocking(move || {
        if http.is_offline() {
            return false;
        }
        http.client().is_ok()
    })
}

#[derive(Clone)]
pub struct Backend {
    pub core: Core,
    pub rt: Handle,
    /// Última versión nueva consultada (la que instala `install_update`).
    pending_update: Arc<Mutex<Option<UpdateInfo>>>,
}

impl Backend {
    pub fn new(core: Core, rt: Handle) -> Self {
        Self {
            core,
            rt,
            pending_update: Arc::default(),
        }
    }

    /// Guarda `ui.json`. Se hace en el hilo de la UI: es un archivo pequeño y así las
    /// escrituras no se cruzan ni llegan en desorden.
    pub fn save_ui_prefs(&self, prefs: &crate::prefs::UiPrefs) {
        if let Err(e) = crate::prefs::save(self.core.paths().root(), prefs) {
            tracing::warn!(error = %e, "no se pudo guardar ui.json");
        }
    }

    /// Instancias y servidores (la cuenta activa la lleva `accounts`).
    pub fn load(&self) {
        let core = self.core.clone();
        let me = self.clone();
        self.rt.spawn(async move {
            read_instances(&core, true).await;
            me.load_servers();
        });
    }

    /// Servidores guardados y, después, su estado (ping en paralelo; el núcleo
    /// guarda 30 s el resultado).
    pub fn load_servers(&self) {
        let core = self.core.clone();
        self.rt.spawn(async move {
            let list = match core.list_servers().await {
                Ok(l) => l,
                Err(e) => {
                    tracing::warn!(error = %e, "no se pudieron leer los servidores");
                    return;
                }
            };
            let servers: Vec<Server> = list.into_iter().map(Server::from).collect();
            let addresses: Vec<String> = servers.iter().map(|s| s.address.clone()).collect();
            post(move |c| c.set_servers(servers));
            ping(&core, addresses).await;
        });
    }

    /// Reenvía a la UI los eventos que cambian lo que se ve. Las líneas de
    /// registro van a la consola agrupadas como en el bridge (50 ms o 200
    /// líneas, y lo pendiente antes de cualquier otro evento); al
    /// controlador solo pasa la que dice que el juego ya abrió.
    ///
    /// Antes, las partidas que siguen abiertas al arrancar (`_restore`), en
    /// la misma tarea y ya suscrita: un cierre posterior llega a la UI
    /// después y no lo pisa la lista vieja.
    pub fn pump_events(&self) {
        let rx = self.core.subscribe();
        let me = self.clone();
        let core = self.core.clone();
        let reloader = self.clone();
        self.rt.spawn(async move {
            let mut vigilante = crate::launch::Vigilante::default();
            loop {
                match core.external_running_instances().await {
                    Ok(ids) => {
                        // Murió una partida de otro proceso: nadie suma aquí su tiempo
                        // ni avisa con un evento. Se cierra su registro un sondeo después
                        // (ver `Vigilante`) y se recarga para que la lista muestre el
                        // tiempo y la última partida.
                        let toca = vigilante.sondeo(&ids);
                        if !toca.is_empty() {
                            if let Err(e) = core.reconcile_instances(&toca).await {
                                tracing::warn!(error = %e, "no se pudieron revisar las partidas anteriores");
                            }
                            reloader.load();
                        }
                        post(move |c| c.sync_external_games(&ids));
                    }
                    Err(e) => tracing::debug!(error = %e, "no se pudieron leer las partidas de otros procesos"),
                }
                tokio::time::sleep(EXTERNAL_GAMES_INTERVAL).await;
            }
        });
        let games = self.core.clone();
        let running = move || {
            let core = games.clone();
            async move { core.running_games().await }
        };
        self.rt.spawn(relay(rx, running, move || me.load()));
    }

    /// Consultas automáticas de versión nueva, solo en una app empaquetada
    /// (con versión de paquete) y con el ajuste activo
    /// (`UpdateController._autoCheck`). Windows, macOS y el tar.gz no se
    /// sustituyen solos, pero avisan y enlazan la descarga.
    pub fn schedule_update_checks(&self) {
        self.programar_consultas(PACKAGE_VERSION, &Package::detect());
    }

    /// Decide y programa las consultas; devuelve si las programó. La puerta
    /// solo cuenta la versión del paquete (vacía en las compilaciones
    /// propias): el tipo de paquete no decide nada, tampoco `Unpackaged`.
    /// Es lo único que mira `schedule_update_checks`, así la decisión vive en
    /// un solo sitio y se puede probar con (versión, paquete).
    pub fn programar_consultas(&self, version_del_paquete: &str, _paquete: &Package) -> bool {
        if version_del_paquete.is_empty() {
            return false;
        }
        let me = self.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(UPDATE_FIRST_CHECK).await;
            loop {
                if me.core.settings().await.check_updates {
                    me.check_update(false).await;
                }
                tokio::time::sleep(UPDATE_INTERVAL).await;
            }
        });
        true
    }

    /// Mantenimiento del núcleo al abrir la app, fuera del hilo de la UI y sin
    /// que el arranque lo espere: purga lo caducado de la papelera y deja
    /// corriendo el planificador de backups automáticos (el ajuste de cada
    /// instancia decide si hace copias). Es lo que hacía `start` del bridge.
    pub fn schedule_maintenance(&self) {
        self.programar_mantenimiento(MANTENIMIENTO_ESPERA, BACKUPS_CADA);
    }

    /// Programa el mantenimiento: tras `espera`, la purga de la papelera y el
    /// planificador de backups con una pasada cada `cada`. Vuelve al instante.
    pub fn programar_mantenimiento(&self, espera: Duration, cada: Duration) {
        let core = self.core.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(espera).await;
            match core.purge_expired_trash().await {
                Ok(0) => {}
                Ok(n) => tracing::info!(n, "papelera: purgadas las instancias caducadas"),
                Err(e) => tracing::warn!(error = %e, "no se pudo purgar la papelera"),
            }
            // Una pasada ya y otra cada `cada`; el ajuste de cada instancia
            // decide si hay copia.
            core.spawn_backup_scheduler(cada);
        });
    }

    pub async fn check_update(&self, manual: bool) {
        // Sin versión de paquete, la del núcleo (como `currentVersion` de Flutter).
        let current = if PACKAGE_VERSION.is_empty() {
            env!("CARGO_PKG_VERSION")
        } else {
            PACKAGE_VERSION
        };
        match self.core.check_update(current, &Package::detect()).await {
            Ok(info) => {
                if let Some(i) = &info {
                    tracing::info!(version = %i.version, url = i.download_url(), "versión nueva disponible");
                }
                // La versión a instalar se guarda solo si la UI acepta el
                // resultado (no lo acepta durante una instalación).
                let pending = self.pending_update.clone();
                post(move |c| {
                    if c.update_checked(info.as_ref().map(UpdateView::from), manual) {
                        *pending.lock().expect("candado de actualización") = info;
                    }
                });
            }
            Err(e) => {
                tracing::info!(error = %e, "no se pudo consultar si hay versión nueva");
                post(move |c| {
                    let err = errors::describe(&c.lang(), &e);
                    c.update_check_failed(err, manual);
                });
            }
        }
    }

    /// Acento de la imagen de fondo (decodificar y cuantizar lleva un rato).
    pub fn image_accent(&self, path: std::path::PathBuf) {
        self.rt.spawn_blocking(move || {
            let accent = crate::accent::from_path(&path);
            post(move |c| c.appearance.set_image_accent(accent));
        });
    }
}

/// Entrega a la consola los lotes de líneas.
fn send_logs(batches: Vec<console::Batch>) {
    for (game, lines) in batches {
        console::post(move |k| k.lines(game, lines));
    }
}

/// Estado de cada dirección. Con el núcleo en `--offline`, `Core::ping_servers`
/// no abre ningún socket y devuelve `Offline`: todas salen como «No responde».
pub async fn ping_statuses(core: &lcore::Core, addresses: &[String]) -> Vec<(String, Status)> {
    match core.ping_servers(addresses).await {
        Ok(list) => list
            .into_iter()
            .map(|s| (s.address.clone(), Status::from(s)))
            .collect(),
        Err(_) => addresses
            .iter()
            .map(|a| (a.clone(), Status::default()))
            .collect(),
    }
}

/// Bucle de eventos del núcleo hacia la UI (el cuerpo de `pump_events`, con
/// las partidas vivas y la recarga de la lista inyectadas para poder probarlo
/// con un bus propio). Lo primero, restaurar las partidas ya abiertas.
///
/// El bus tiene 1024 plazas y comparte `GameLog` con los eventos de estado: si
/// esta tarea se retrasa, `recv` devuelve `Lagged` y se pierden eventos, entre
/// ellos quizá un `GameStarted`, un `GameExited` o un `AccountsChanged`. Ante
/// eso se vuelve a leer qué partidas siguen vivas, se ponen la consola y las
/// fases al día (`resync`) y se recargan la lista de instancias y las cuentas.
pub async fn relay<F, Fut>(
    mut rx: tokio::sync::broadcast::Receiver<Event>,
    running: F,
    reload: impl Fn(),
) where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Vec<lcore::launch::GameInfo>>,
{
    for g in running().await {
        let (game, id) = (g.game_id, g.instance_id.clone());
        console::post(move |k| k.started(game, &id));
        post(move |c| c.restore_game(&g.instance_id, g.game_id));
    }
    let mut logs = console::Batcher::default();
    let mut tandas = Tandas::default();
    loop {
        // Sin líneas pendientes no hay temporizador (CPU en reposo).
        let ev = match logs.deadline() {
            Some(at) => match tokio::time::timeout_at(at.into(), rx.recv()).await {
                Ok(ev) => ev,
                Err(_) => {
                    send_logs(logs.take());
                    continue;
                }
            },
            None => rx.recv().await,
        };
        match ev {
            Ok(Event::GameLog {
                game_id,
                stream,
                line,
            }) => {
                if is_ready_line(&line) {
                    tandas.cerrar();
                    let e = Event::GameLog {
                        game_id,
                        stream,
                        line: line.clone(),
                    };
                    post(move |c| c.on_event(&e));
                }
                if let Some(batch) = logs.push(game_id, stream, line, std::time::Instant::now()) {
                    send_logs(vec![batch]);
                }
            }
            Ok(e) => {
                // Antes de un fin de partida, sus líneas pendientes.
                send_logs(logs.take());
                if let Event::GameStarted {
                    game_id,
                    ref instance_id,
                    ..
                } = e
                {
                    let id = instance_id.clone();
                    console::post(move |k| k.started(game_id, &id));
                }
                let recargar = matches!(
                    e,
                    Event::GameExited { .. } | Event::GameCrashed { .. } | Event::AccountsChanged
                );
                if matches!(e, Event::AccountsChanged) {
                    crate::accounts::post(|a| a.reload());
                }
                // Los `Progress` seguidos van a la UI en una sola tanda; cualquier
                // otro evento la cierra, así el orden entre tipos se conserva.
                if matches!(e, Event::Progress { .. }) {
                    tandas.sumar(e);
                    continue;
                }
                tandas.cerrar();
                post(move |c| c.on_event(&e));
                if recargar {
                    // Tiempo jugado, última partida o cuenta cambiaron.
                    reload();
                }
            }
            Err(RecvError::Lagged(n)) => {
                tracing::debug!(n, "eventos omitidos hacia la UI");
                tandas.cerrar();
                // Primero se registran las consolas de las partidas vivas y
                // después se entregan las líneas pendientes: las de una
                // partida cuyo `GameStarted` se perdió no tendrían dónde caer.
                resync(&running().await);
                send_logs(logs.take());
                // Lo que habrían disparado un `GameExited`, un `GameCrashed` o
                // un `AccountsChanged` perdidos: tiempo jugado, última partida
                // y cuenta. Ambas recargas son baratas e idempotentes.
                crate::accounts::post(|a| a.reload());
                reload();
            }
            Err(RecvError::Closed) => break,
        }
    }
}

/// Los `Progress` que el relé va entregando a la UI. La tanda abierta es la
/// que la UI aún no atendió: cada `Progress` nuevo se suma a ella (no manda
/// otro aviso a la UI); si ya se atendió, abre una y avisa una vez.
///
/// La tanda abierta se guarda como `Weak`: solo el aviso a la UI la mantiene
/// viva. Si ese aviso se descarta sin ejecutarse (aún no hay controlador, o la
/// UI ya no está), la tanda deja de existir y el siguiente `Progress` abre otra
/// en vez de caer en una que nadie va a entregar.
#[derive(Default)]
struct Tandas {
    abierta: Option<Weak<Mutex<Tanda>>>,
}

impl Tandas {
    fn sumar(&mut self, mut e: Event) {
        if let Some(t) = self.abierta.as_ref().and_then(Weak::upgrade) {
            match t.lock().expect("candado de tanda").sumar(e) {
                Ok(()) => return,
                Err(vuelve) => e = vuelve,
            }
        }
        let mut tanda = Tanda::default();
        let _ = tanda.sumar(e);
        let tanda = Arc::new(Mutex::new(tanda));
        self.abierta = Some(Arc::downgrade(&tanda));
        post(move |c| {
            let events = tanda.lock().expect("candado de tanda").entregar();
            crate::content::with(|x| events.iter().for_each(|e| x.on_event(e)));
            crate::settings::with(|x| events.iter().for_each(|e| x.on_event(e)));
            crate::first_run::with(|x| events.iter().for_each(|e| x.on_event(e)));
            c.on_progress(&events);
        });
    }

    /// Lo que llegue desde ahora va a otra tanda.
    fn cerrar(&mut self) {
        self.abierta = None;
    }
}

/// Pone la UI al día con las partidas que el núcleo dice vivas: la consola
/// registra cada una (sin vaciarla si ya la tenía) y las fases se ajustan.
/// Una partida que terminó sin que llegara su `GameExited` pasa a inactiva,
/// pero sin fallo aunque hubiera acabado mal: el código de salida solo viaja
/// en el evento y aquí no se conoce.
fn resync(live: &[lcore::launch::GameInfo]) {
    let games: Vec<(String, u64)> = live
        .iter()
        .map(|g| (g.instance_id.clone(), g.game_id))
        .collect();
    for (id, game) in games.clone() {
        console::post(move |k| k.started(game, &id));
    }
    post(move |c| c.resync_games(&games));
}

/// Pide el estado de las direcciones y lo entrega a la UI.
async fn ping(core: &lcore::Core, addresses: Vec<String>) {
    if addresses.is_empty() {
        return;
    }
    let st = ping_statuses(core, &addresses).await;
    post(move |c| c.set_statuses(st));
}

/// Cuenta con la que se lanza: la pedida, si no la activa y si no la primera,
/// sin contar las de Shard (el lanzador aún no las usa). Es la que la UI
/// marca como activa (`accounts::active`).
pub async fn launch_account(
    core: &Core,
    wanted: Option<&str>,
) -> lcore::Result<lcore::auth::Account> {
    let file = core.accounts().await?;
    let supported = || {
        file.accounts
            .iter()
            .filter(|a| a.kind != lcore::auth::AccountKind::Shard)
    };
    let find = |id: &str| supported().find(|a| a.id == id);
    let account = wanted
        .and_then(find)
        .or_else(|| file.active.as_deref().and_then(find))
        .or_else(|| supported().next())
        .ok_or_else(|| lcore::Error::AccountNotFound(String::new()))?;
    // Lo que el núcleo resuelva por ese id tiene que ser esta cuenta.
    let resolved = core.find_account(&account.id).await?;
    if resolved.id != account.id || resolved.kind != account.kind {
        return Err(lcore::Error::AccountNotFound(account.id.clone()));
    }
    Ok(resolved)
}

/// Acciones de la UI contra el núcleo.
pub struct CoreActions(pub Backend);

impl CoreActions {
    fn launch(&self, id: &str, mut opts: LaunchOptions) {
        let id = id.to_owned();
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let result = async {
                let account = launch_account(&core, opts.account.as_deref()).await?;
                opts.account = Some(account.id.clone());
                core.launch(&id, opts).await
            }
            .await;
            match result {
                Ok(game) => post(move |c| c.launch_done(&id, Ok(game.game_id))),
                Err(e) => {
                    tracing::warn!(id, error = %e, "no se pudo lanzar");
                    let failure = Failure::from_error(&e);
                    post(move |c| c.launch_done(&id, Err(failure)));
                }
            }
        });
    }
}

impl Actions for CoreActions {
    fn save_prefs(&self, prefs: &crate::prefs::UiPrefs) {
        self.0.save_ui_prefs(prefs);
    }

    fn play(&self, id: &str) {
        self.launch(id, LaunchOptions::default());
    }

    fn join_server(&self, instance_id: &str, address: &str, account: Option<&str>) {
        self.launch(
            instance_id,
            LaunchOptions {
                server: Some(address.to_owned()),
                account: account.map(str::to_owned),
                ..Default::default()
            },
        );
    }

    fn add_server(&self) {
        crate::servers::post(|s| s.open_dialog(None));
    }

    fn diagnose(&self, id: &str) {
        crate::doctor::with(|d| d.open(id));
    }

    fn install_update(&self) {
        let b = self.0.clone();
        self.0.rt.spawn(async move {
            let info = b.pending_update.lock().expect("candado de actualización").clone();
            let Some(info) = info else { return };
            match b.core.install_update(&info).await {
                Ok(path) => {
                    tracing::info!(path = %path.display(), version = %info.version, "versión nueva instalada");
                    post(move |c| c.update_installed(Ok(path)))
                }
                Err(e) => {
                    tracing::warn!(error = %e, "no se pudo instalar la versión nueva");
                    post(move |c| {
                        let err = errors::describe(&c.lang(), &e);
                        c.update_installed(Err(err));
                    })
                }
            }
        });
    }

    fn restart_update(&self, path: &std::path::Path) {
        // Las partidas abiertas siguen: el juego no depende del launcher.
        match std::process::Command::new(path).spawn() {
            Ok(_) => crate::window::quit(),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "no se pudo abrir la versión nueva")
            }
        }
    }

    fn open_url(&self, url: &str) {
        if let Err(e) = webbrowser::open(url) {
            tracing::warn!(url, error = %e, "no se pudo abrir el enlace");
        }
    }

    fn refresh_servers(&self) {
        let b = self.0.clone();
        self.0.rt.spawn(async move {
            let addresses = match b.core.list_servers().await {
                Ok(l) => l.into_iter().map(|s| s.address).collect(),
                Err(_) => vec![],
            };
            ping(&b.core, addresses).await;
        });
    }
}
