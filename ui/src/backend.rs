//! Work with the core (`lcore::Core`) in tokio, without blocking the UI. Replaces the
//! functions of the flutter_rust_bridge bridge: each action is a task that calls the
//! core directly and returns the result to the UI thread with `post`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, SystemTime};

use lcore::Core;
use lcore::events::Event;
use lcore::instance::LoaderKind;
use lcore::launch::LaunchOptions;
use lcore::update::{Package, UpdateInfo};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;

use crate::console;
use crate::controller::{Actions, Controller, StopFailure};
use crate::errors;
use crate::home::{Server, Status};
use crate::instances::Record;
use crate::launch::{Failure, is_ready_line};
use crate::notices::{StoppedGame, UpdateView};
use crate::prefs::{self, UiPrefs};
use crate::tanda::Tanda;

/// How many reads of the instance list have started.
static READS: AtomicU64 = AtomicU64::new(0);

/// The `instance.json` files as the last read of the list found them (`None` before the first).
static LISTED: Mutex<Option<InstanceFiles>> = Mutex::new(None);

/// Saves of what the person chose that have not finished, and the notice that one did.
static SAVES: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

fn saves() -> MutexGuard<'static, usize> {
    SAVES.0.lock().expect("saves")
}

/// Extensions for a file chooser, also in capitals (`IMG_2041.JPG`): on Linux it tells them apart.
pub fn both_cases(extensions: &[&str]) -> Vec<String> {
    let upper = extensions.iter().map(|e| e.to_uppercase());
    extensions
        .iter()
        .map(|e| e.to_string())
        .chain(upper)
        .collect()
}

/// A save in progress, from when it is requested until this is dropped: its task holds it. The
/// tasks die with the runtime, so closing waits for them ([`wait_saves`]).
#[must_use]
pub struct Saving(());

impl Saving {
    pub fn start() -> Self {
        *saves() += 1;
        Self(())
    }
}

impl Drop for Saving {
    fn drop(&mut self) {
        *saves() -= 1;
        SAVES.1.notify_all();
    }
}

/// Waits until no save is in progress, `limit` at most (a disk that does not answer). Returns
/// whether they all finished.
pub fn wait_saves(limit: Duration) -> bool {
    let (left, _) = SAVES
        .1
        .wait_timeout_while(saves(), limit, |n| *n > 0)
        .expect("saves");
    *left == 0
}

/// Number of an instance-list read that starts now (the first is 1). Responses arrive in
/// any order: the UI keeps the one with the highest number (the one started last), not
/// the one that arrives last.
pub(crate) fn begin_read() -> u64 {
    READS.fetch_add(1, Ordering::SeqCst) + 1
}

/// Date and size of each `instance.json`, by folder.
type InstanceFiles = HashMap<OsString, (Option<SystemTime>, u64)>;

/// Only looks at the files: it is asked every few seconds, and reading them would also warn
/// about a broken one each time.
async fn instance_files(core: &Core) -> InstanceFiles {
    let dir = core.paths().instances_dir();
    let look = move || {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries
            .filter_map(|e| {
                let m = std::fs::metadata(e.path().join("instance.json")).ok()?;
                Some((e.file_name(), (m.modified().ok(), m.len())))
            })
            .collect()
    };
    tokio::task::spawn_blocking(look).await.unwrap_or_default()
}

/// Reads the list and the open page again if another process (the CLI, an agent) created,
/// changed or deleted an instance since the last read.
async fn read_instances_changed_outside(core: &Core) {
    if changed_outside(core).await && read_instances(core, false).await {
        crate::instance::post(|d| d.reload());
    }
}

/// Are the `instance.json` files other than those of the last list that could be read?
async fn changed_outside(core: &Core) -> bool {
    let files = instance_files(core).await;
    let listed = LISTED.lock().expect("instance files");
    listed.as_ref().is_some_and(|listed| *listed != files)
}

/// Waits for `list`, a read of the instance list, and notes which files it found. If it fails,
/// those of the last good one stay noted, so that the next check reads the list again.
async fn note_listed<T>(
    core: &Core,
    list: impl Future<Output = lcore::Result<T>>,
) -> lcore::Result<T> {
    // Before the list: what changes while it is read is noticed later.
    let files = instance_files(core).await;
    let list = list.await;
    let mut listed = LISTED.lock().expect("instance files");
    if list.is_ok() || listed.is_none() {
        *listed = Some(files);
    }
    list
}

/// Reads the instance list and delivers it to the UI. With `show_error`, a failure is
/// shown on screen; otherwise it is only logged. Returns whether it could be read.
pub(crate) async fn read_instances(core: &Core, show_error: bool) -> bool {
    let seq = begin_read();
    let list = note_listed(core, core.list_instances()).await;
    let read = list.is_ok();
    match list {
        Ok(list) => {
            let conflicts = lcore::instance::case_conflicts(&list);
            // Screenshot thumbnails of deleted instances (from the CLI) are not needed.
            let (paths, ids) = (
                core.paths().clone(),
                list.iter().map(|i| i.id.clone()).collect::<Vec<_>>(),
            );
            tokio::task::spawn_blocking(move || {
                crate::screenshots::ThumbCache::forget_orphans(&paths, &ids)
            });
            let list: Vec<Record> = list.into_iter().map(Record::from).collect();
            post(move |c| c.set_instances_read(seq, list, conflicts));
        }
        Err(e) if show_error => post(move |c| {
            c.set_failed_read(seq, errors::Failure::new(&c.lang(), &e));
        }),
        Err(e) => tracing::warn!(error = %e, "no se pudo recargar la lista de instancias"),
    }
    read
}

thread_local! {
    static CONTROLLER: RefCell<Option<Rc<Controller>>> = const { RefCell::new(None) };
}

/// Registers the UI thread's controller (once, at startup).
pub fn install(ctl: Rc<Controller>) {
    CONTROLLER.with(|c| *c.borrow_mut() = Some(ctl));
}

/// `f` with the controller, already on the UI thread.
pub fn with_controller(f: impl FnOnce(&Controller)) {
    crate::slot::with_slot(&CONTROLLER, |x| f(x));
}

/// Runs `f` on the UI thread with the controller.
pub fn post(f: impl FnOnce(&Controller) + Send + 'static) {
    crate::slot::post_to(&CONTROLLER, move |x| f(x));
}

/// Wait after startup and between automatic checks for a new version.
pub const UPDATE_FIRST_CHECK: Duration = Duration::from_secs(20);
pub const UPDATE_INTERVAL: Duration = Duration::from_secs(6 * 3600);

/// Wait after startup before maintenance (trash and automatic backups): the window has
/// already painted and first use does not compete with the disk.
pub const MANTENIMIENTO_ESPERA: Duration = Duration::from_secs(5);
/// How often the automatic backup scheduler runs (as in the bridge).
pub const BACKUPS_CADA: Duration = Duration::from_secs(15 * 60);

/// How often the live games of other processes are checked (`--detach`, another CLI or a
/// previous app session) and the instances that those processes change: they do not send
/// events to this window.
pub const EXTERNAL_GAMES_INTERVAL: Duration = Duration::from_secs(3);

/// Package version (`0.1.0.r23`), set by the packaging at build time; empty in custom
/// builds (like `kPackageVersion`).
pub const PACKAGE_VERSION: &str = match option_env!("SHARD_VERSION") {
    Some(v) => v,
    None => "",
};

/// Builds the HTTP client in the background (certificates, about 3 ms) so the user's first
/// request does not pay for it. It only builds: it opens no connections. Without network
/// (`--offline`) it does nothing; if it fails, the first request tries again and returns
/// its usual error. Returns `true` if the client is ready.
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
    /// Last new version found (the one `install_update` installs).
    pending_update: Arc<Mutex<Option<UpdateInfo>>>,
    /// `ui.json` as this window last read or wrote it: only what changed since then is saved.
    known_prefs: Arc<Mutex<Option<UiPrefs>>>,
}

impl Backend {
    pub fn new(core: Core, rt: Handle) -> Self {
        Self {
            core,
            rt,
            pending_update: Arc::default(),
            known_prefs: Arc::default(),
        }
    }

    /// Reads `ui.json` when the window opens (see [`prefs::load`]).
    pub fn load_ui_prefs(&self, has_data: impl FnOnce() -> bool) -> UiPrefs {
        let p = prefs::load(self.core.paths().root(), has_data);
        *self.known_prefs.lock().expect("ui.json") = Some(p.clone());
        p
    }

    /// With a damaged `settings.json` the app opens with the default settings: it says so.
    pub fn warn_damaged_settings(&self) {
        let core = self.core.clone();
        self.rt.spawn(async move {
            if let Some(e) = core.damaged_settings().await {
                tracing::warn!(error = %e, "settings.json is not in use");
                post(|c| c.toast(&crate::i18n::text(&c.lang(), "settingsDamaged"), true));
            }
        });
    }

    /// Saves `ui.json`. It is done on the UI thread: it is a small file and this way the
    /// writes do not overlap or arrive out of order.
    pub fn save_ui_prefs(&self, p: &UiPrefs) {
        let root = self.core.paths().root();
        let mut known = self.known_prefs.lock().expect("ui.json");
        let saved = match &*known {
            Some(known) => prefs::save_changes(root, known, p),
            None => prefs::save(root, p),
        };
        match saved {
            Ok(()) => *known = Some(p.clone()),
            Err(e) => {
                tracing::warn!(error = %e, "no se pudo guardar ui.json");
                post(Controller::settings_not_saved);
            }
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

    /// Saved servers and, afterwards, the status of each one as it answers (the core keeps the
    /// result for 30 s).
    pub fn load_servers(&self) {
        let core = self.core.clone();
        self.rt.spawn(async move {
            let list = match core.list_servers().await {
                Ok(l) => l,
                Err(e) => {
                    tracing::warn!(error = %e, "no se pudieron leer los servidores");
                    crate::servers::post(move |s| s.load_failed(&e));
                    return;
                }
            };
            let servers: Vec<Server> = list.into_iter().map(Server::from).collect();
            let addresses: Vec<String> = servers.iter().map(|s| s.address.clone()).collect();
            post(move |c| c.set_servers(servers));
            ping(&core, addresses).await;
        });
    }

    /// Forwards to the UI the events that change what is seen. Log lines go to the console
    /// grouped as in the bridge (50 ms or 200 lines, and whatever is pending before any other
    /// event); only the line saying the game has already opened goes to the controller.
    ///
    /// First, the games that are still open at startup (`_restore`), in the same task and
    /// already subscribed: a later exit reaches the UI afterwards and the old list does not
    /// overwrite it.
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
                        // A game from another process died: nobody here adds up its time or
                        // notifies with an event. Its record is closed one poll later (see
                        // `Vigilante`) and the list is reloaded so it shows the time and the last
                        // game.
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
                read_instances_changed_outside(&core).await;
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

    /// Automatic checks for a new version, only in a packaged app (with a package version)
    /// and with the setting on (`UpdateController._autoCheck`). Windows, macOS and the
    /// tar.gz do not replace themselves, but they notify and link the download.
    pub fn schedule_update_checks(&self) {
        self.programar_consultas(PACKAGE_VERSION, &Package::detect());
    }

    /// Decides and schedules the checks; returns whether it scheduled them. The gate only
    /// counts the package version (empty in custom builds): the package type decides
    /// nothing, not even `Unpackaged`. It is the only thing `schedule_update_checks` looks
    /// at, so the decision lives in one place and can be tested with (version, package).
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

    /// Core maintenance when the app opens, off the UI thread and without startup waiting
    /// for it: purges what has expired from the trash and leaves the automatic backup
    /// scheduler running (each instance's setting decides whether it makes copies). It is
    /// what the bridge's `start` did.
    pub fn schedule_maintenance(&self) {
        self.programar_mantenimiento(MANTENIMIENTO_ESPERA, BACKUPS_CADA);
    }

    /// Schedules the maintenance: after `espera`, the trash purge and the backup scheduler
    /// with one pass every `cada`. Returns immediately.
    pub fn programar_mantenimiento(&self, espera: Duration, cada: Duration) {
        let core = self.core.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(espera).await;
            match core.purge_expired_trash().await {
                Ok(0) => {}
                Ok(n) => tracing::info!(n, "papelera: purgadas las instancias caducadas"),
                Err(e) => tracing::warn!(error = %e, "no se pudo purgar la papelera"),
            }
            // One pass now and another every `cada`; each instance's setting decides whether there
            // is a backup. Each pass that fails says so: the window may be hidden during the first.
            core.spawn_backup_scheduler(cada, |errors| {
                post(move |c| c.automatic_backups_failed(&errors));
            });
        });
    }

    /// Another update channel: forgets the offered version, which belonged to the previous
    /// one. The settings then check the new channel.
    pub fn forget_update(&self) {
        *self
            .pending_update
            .lock()
            .expect("candado de actualización") = None;
        post(|c| c.update_forget());
    }

    pub async fn check_update(&self, manual: bool) {
        // Without a package version, the core's (like Flutter's `currentVersion`).
        let current = if PACKAGE_VERSION.is_empty() {
            env!("CARGO_PKG_VERSION")
        } else {
            PACKAGE_VERSION
        };
        let channel = self.core.settings().await.update_channel;
        let result = self
            .core
            .check_update_on(channel, current, &Package::detect())
            .await;
        // The channel changed while checking: the result belongs to the old one, and the
        // check of the new channel (`channel_changed`) replaces it.
        if self.core.settings().await.update_channel != channel {
            return;
        }
        match result {
            Ok(info) => {
                if let Some(i) = &info {
                    tracing::info!(version = %i.version, url = i.download_url(), "versión nueva disponible");
                }
                // The version to install is saved only if the UI accepts the result (it does not
                // accept it during an installation).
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
                    let err = errors::Failure::new(&c.lang(), &e);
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

/// Delivers the batches of lines to the console.
fn send_logs(batches: Vec<console::Batch>) {
    for (game, lines) in batches {
        console::post(move |k| k.lines(game, lines));
    }
}

/// Status of each address. With the core in `--offline`, `Core::ping_servers` opens no
/// socket and returns `Offline`: all come out as «No responde» ("No response").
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

/// Event loop from the core to the UI (the body of `pump_events`, with the live games
/// and the list reload injected so it can be tested with its own bus). First, restore the
/// games that are already open.
///
/// The bus has 1024 slots and shares `GameLog` with the state events: if this task falls
/// behind, `recv` returns `Lagged` and events are lost, among them possibly a
/// `GameStarted`, a `GameExited` or an `AccountsChanged`. When that happens, it reads
/// again which games are still alive, brings the console and the phases up to date
/// (`resync`), tells each live game's console that lines may be missing and reloads the
/// instance list, the accounts and the Xbox notice of an open BedrockOnLinux instance.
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
        // With no pending lines there is no timer (idle CPU).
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
                // Before a game ends, its pending lines.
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
                // Consecutive `Progress` events go to the UI in a single batch; any other event
                // closes it, so the order between types is kept.
                if matches!(e, Event::Progress { .. }) {
                    tandas.sumar(e);
                    continue;
                }
                tandas.cerrar();
                if matches!(e, Event::TaskFinished { .. }) {
                    crate::backups::post(|b| b.task_finished());
                }
                post(move |c| c.on_event(&e));
                if recargar {
                    // Time played, last game or account changed.
                    reload();
                }
            }
            Err(RecvError::Lagged(n)) => {
                tracing::debug!(n, "eventos omitidos hacia la UI");
                tandas.cerrar();
                // First the consoles of the live games are registered and then the pending lines
                // are delivered: those of a game whose `GameStarted` was lost would have nowhere to
                // go. Then each console says that some of its lines may be missing.
                let live = running().await;
                resync(&live);
                send_logs(logs.take());
                let games: Vec<u64> = live.iter().map(|g| g.game_id).collect();
                post(move |c| {
                    let aviso = crate::i18n::text(&c.lang(), "consoleLinesSkipped");
                    for game in games {
                        let linea = console::RawLine::new(aviso.clone(), false);
                        console::post(move |k| k.lines(game, vec![linea]));
                    }
                });
                // What a lost `GameExited`, `GameCrashed` or `AccountsChanged` would have
                // triggered: time played, last game and account. Both reloads are cheap and
                // idempotent.
                crate::accounts::post(|a| a.reload());
                reload();
                // And a lost `BedrockSignIn` (sent once per game): the Xbox notice of the open
                // BedrockOnLinux instance, from its marker.
                crate::instance::post(|d| d.recheck_xbox());
            }
            Err(RecvError::Closed) => break,
        }
    }
}

/// The `Progress` events that the relay hands to the UI. The open batch is the one the UI
/// has not handled yet: each new `Progress` is added to it (it does not send another
/// notice to the UI); if it was already handled, it opens one and notifies once.
///
/// The open batch is kept as a `Weak`: only the notice to the UI keeps it alive. If that
/// notice is dropped without running (there is no controller yet, or the UI is gone),
/// the batch ceases to exist and the next `Progress` opens another one instead of
/// falling into one that nobody will deliver.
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

    /// Whatever arrives from now on goes to another batch.
    fn cerrar(&mut self) {
        self.abierta = None;
    }
}

/// Brings the UI up to date with the games the core says are alive: the console
/// registers each one (without emptying it if it already had it) and the phases are
/// adjusted. A game that ended without its `GameExited` arriving becomes inactive, but
/// without failure even if it ended badly: the exit code only travels in the event and
/// is not known here.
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

/// Servers asked for their status at once. A silent one holds its place for 5 s or more, so with
/// few places a list with old servers would delay the ones that answer.
const PINGS_AT_ONCE: usize = 32;

/// Requests the status of the addresses and delivers each one to the UI as it arrives.
async fn ping(core: &lcore::Core, addresses: Vec<String>) {
    let gate = Arc::new(tokio::sync::Semaphore::new(PINGS_AT_ONCE));
    let mut tasks = tokio::task::JoinSet::new();
    for address in addresses {
        let (core, gate) = (core.clone(), gate.clone());
        tasks.spawn(async move {
            let _place = gate.acquire_owned().await;
            ping_statuses(&core, &[address]).await
        });
    }
    while let Some(first) = tasks.join_next().await {
        // Those that are already here go together: a single repaint.
        let mut st = first.unwrap_or_default();
        while let Some(next) = tasks.try_join_next() {
            st.extend(next.unwrap_or_default());
        }
        post(move |c| c.set_statuses(st));
    }
}

/// Account it launches with: the requested one, otherwise the active one and otherwise
/// the first, not counting Shard's (the launcher does not use them yet). It is the one
/// the UI marks as active (`accounts::active`).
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
    // What the core resolves by that id has to be this account.
    let resolved = core.find_account(&account.id).await?;
    if resolved.id != account.id || resolved.kind != account.kind {
        return Err(lcore::Error::AccountNotFound(account.id.clone()));
    }
    Ok(resolved)
}

/// UI actions against the core.
pub struct CoreActions(pub Backend);

impl CoreActions {
    fn launch(&self, id: &str, mut opts: LaunchOptions) {
        let id = id.to_owned();
        let core = self.0.core.clone();
        let mut holder = 0;
        with_controller(|c| holder = c.model.borrow().launches.holder(&id));
        self.0.rt.spawn(async move {
            let result = async {
                // Bedrock signs in inside its engine, without a Shard account.
                if core.get_instance(&id).await?.game.loader != LoaderKind::Bedrock {
                    let account = launch_account(&core, opts.account.as_deref()).await?;
                    opts.account = Some(account.id);
                }
                core.launch(&id, opts).await
            }
            .await;
            let failed = result.is_err();
            let result = result.map_err(|e| {
                tracing::warn!(id, error = %e, "no se pudo lanzar");
                Failure::from_error(&e)
            });
            post(move |c| c.launch_answered(&id, holder, result));
            if failed {
                // BedrockOnLinux may have needed the account to download the game.
                crate::instance::post(|d| d.recheck_xbox());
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

    fn stop(&self, id: &str) {
        let id = id.to_owned();
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let result = if matches!(core.bisect_running(&id).await, Ok(true)) {
                Err(StopFailure::Bisect)
            } else {
                match core.stop_instance(&id).await {
                    Ok(s) => Ok(s.stopped),
                    Err(e) => {
                        tracing::warn!(id, error = %e, "no se pudo cerrar la partida");
                        Err(StopFailure::StillOpen)
                    }
                }
            };
            // No event tells that a game of another process ended: without this it would
            // wait for the next poll.
            if result == Ok(true)
                && let Ok(ids) = core.external_running_instances().await
            {
                post(move |c| c.sync_external_games(&ids));
            }
            let stopped = id.clone();
            post(move |c| c.stop_done(&stopped, result));
            if result == Ok(true)
                && let Ok(Some(started_at)) = core.stopped_in_a_world(&id).await
            {
                post(move |c| {
                    c.ask_froze(StoppedGame {
                        instance_id: id,
                        started_at,
                    })
                });
            }
        });
    }

    fn game_froze(&self, game: &StoppedGame) {
        let StoppedGame {
            instance_id: id,
            started_at,
        } = game.clone();
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            match core.game_froze(&id, started_at).await {
                Ok(()) => crate::doctor::post(move |d| d.open(&id)),
                Err(e) => {
                    tracing::warn!(id, error = %e, "could not save that the game froze");
                    post(move |c| c.toast(&errors::describe(&c.lang(), &e).0, true));
                }
            }
        });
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

    fn load_instances(&self) -> bool {
        self.0.load();
        true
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
                        let err = errors::Failure::new(&c.lang(), &e);
                        c.update_installed(Err(err));
                    })
                }
            }
        });
    }

    fn restart_update(&self, path: &std::path::Path) {
        // Open games continue: the game does not depend on the launcher. The data folder may come
        // from `--data-dir`. In the variable and not as an argument, which has to be UTF-8.
        let opened = std::process::Command::new(path)
            .env(lcore::paths::DATA_DIR_ENV, self.0.core.paths().root())
            .spawn();
        match opened {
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

    fn copy_text(&self, text: &str) -> bool {
        crate::clipboard::copy_text(text)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Closing does not hang on a save that never ends, and does not wait more than it takes.
    #[test]
    fn closing_waits_for_the_saves_but_not_forever() {
        let stuck = Saving::start();
        assert!(!wait_saves(Duration::from_millis(50)));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(stuck);
        });
        assert!(wait_saves(Duration::from_secs(30)));
    }

    /// A change of another process whose read failed is still a change: the next check tries again.
    #[test]
    fn a_list_that_could_not_be_read_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let core = Core::open(lcore::Options {
                data_dir: Some(dir.path().to_path_buf()),
                offline: true,
                secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            })
            .await
            .unwrap();
            assert!(read_instances(&core, false).await);
            assert!(!changed_outside(&core).await);

            let created = core.paths().instances_dir().join("new");
            std::fs::create_dir_all(&created).unwrap();
            std::fs::write(created.join("instance.json"), "{}").unwrap();
            assert!(changed_outside(&core).await);
            let failed = async { Err::<(), _>(lcore::Error::InvalidInput("no disk".into())) };
            note_listed(&core, failed).await.unwrap_err();
            assert!(changed_outside(&core).await, "nobody tries again");

            assert!(read_instances(&core, false).await);
            assert!(!changed_outside(&core).await);
        });
    }
}
