//! Une el estado de Rust con la UI Slint. Corre en el hilo de la UI: el
//! trabajo con el núcleo lo hace `backend` en tokio y entrega los resultados
//! aquí con `slint::invoke_from_event_loop`.
//!
//! Regla: Rust es la fuente de verdad. Slint solo guarda estado de vista
//! (hover, foco); lo demás se copia desde los modelos en `refresh`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use lcore::events::Event;
use lcore::instance::Edition;
use slint::{ComponentHandle, Image, Model as _, ModelRc, SharedPixelBuffer, VecModel};

use crate::appearance::Appearance;
use crate::cache::Capped;
use crate::home::{self, Server, Status};
use crate::instances::{self, Load, Phase, Record};
use crate::launch::{self, Failure};
use crate::notices::{CrashNotice, Crashes, Update, UpdateStatus, UpdateView};
use crate::prefs::UiPrefs;
use crate::{
    AccountChip, Activity, Fmt, HomeState, InstanceItem, InstanceTab, InstancesState,
    LaunchFailure, LaunchPhase, LaunchState, LoadState, MainWindow, Notices, PillItem, Route,
    ServerItem, SettingsState, UpdatePhase, art, errors, face, i18n,
};

/// Lo que la UI pide hacer fuera de ella (núcleo, diálogos).
/// La app real usa el núcleo; los tests, un registro. Los métodos con cuerpo
/// por defecto no hacen nada: quien los quiera los sobrescribe.
pub trait Actions {
    /// Detalle de la instancia (si no hay `Opener`; ver `set_opener`).
    fn open_instance(&self, _id: &str) {}
    /// Lanzar (el controlador ya marcó la instancia como «Preparando»).
    fn play(&self, id: &str);
    /// «Nueva instancia» (si no hay hooks de diálogo).
    fn new_instance(&self) {}
    /// Papelera (si no hay hooks de diálogo).
    fn show_trash(&self) {}
    /// Lanzar entrando directo a un servidor, con su cuenta si tiene.
    fn join_server(&self, instance_id: &str, _address: &str, _account: Option<&str>) {
        self.play(instance_id)
    }
    /// Añadir servidor.
    fn add_server(&self) {}
    /// Doctor.
    fn diagnose(&self, _instance_id: &str) {}
    /// Registros de la instancia (fase 3: detalle, pestaña Registros).
    fn show_logs(&self, instance_id: &str) {
        self.open_instance(instance_id)
    }
    /// Instalar la versión nueva (AppImage).
    fn install_update(&self) {}
    /// Abrir el AppImage nuevo y salir.
    fn restart_update(&self, _path: &std::path::Path) {}
    fn open_url(&self, _url: &str) {}
    /// Volver a consultar el estado de los servidores (al entrar en Inicio).
    fn refresh_servers(&self) {}
    /// Guardar `ui.json` (el filtro de edición de la Biblioteca).
    fn save_prefs(&self, _prefs: &UiPrefs) {}
}

/// Quien quiere enterarse de cada cambio del modelo (bandeja, etc.).
type Listener = Box<dyn Fn(&instances::Model)>;

/// Quien abre el detalle de una instancia (fase 3: `instance::InstanceDetail`).
type Opener = Box<dyn Fn(&str, Option<InstanceTab>)>;

/// Quien abre un diálogo (fase 3: crear instancia, papelera).
type Hook = Box<dyn Fn()>;

/// Tope de los paisajes guardados: cada tamaño de ventana deja uno nuevo.
const ART_BYTES: usize = 64 << 20;
/// Tope de los favicons de servidores (64×64 = 16 KiB cada uno).
const FAVICON_BYTES: usize = 8 << 20;

pub struct Controller {
    ui: slint::Weak<MainWindow>,
    lang: RefCell<String>,
    pub model: RefCell<instances::Model>,
    /// Hora actual en segundos Unix (fija en las escenas de paridad).
    now: Box<dyn Fn() -> i64>,
    /// Paisajes ya pintados por (semilla, bloque, ancho, alto físicos).
    art: RefCell<Capped<(String, u32, u32, u32)>>,
    items: Rc<VecModel<InstanceItem>>,
    home_recent: Rc<VecModel<InstanceItem>>,
    home_picker: Rc<VecModel<InstanceItem>>,
    home_running: Rc<VecModel<InstanceItem>>,
    home_servers: Rc<VecModel<ServerItem>>,
    actions: Box<dyn Actions>,
    toast_timer: slint::Timer,
    /// Grupos de ids que solo difieren en mayúsculas ya avisados (ver `case_conflicts`).
    case_conflicts: RefCell<Vec<Vec<String>>>,
    listeners: RefCell<Vec<Listener>>,
    opener: RefCell<Option<Opener>>,
    new_instance_hook: RefCell<Option<Hook>>,
    trash_hook: RefCell<Option<Hook>>,
    /// Instancia elegida en Inicio (`homeSelectionProvider`).
    selected: RefCell<Option<String>>,
    /// Servidores guardados (`None` = aún sin leer) y su estado por dirección.
    servers: RefCell<Option<Vec<Server>>>,
    statuses: RefCell<HashMap<String, Status>>,
    /// Favicons decodificados, por hash del base64.
    favicons: RefCell<Capped<u64>>,
    hero_size: Cell<(f32, f32)>,
    /// Aplaza el paisaje del hero hasta que el tamaño se asienta.
    hero_timer: slint::Timer,
    /// Paisajes pintados de verdad (los de la caché no cuentan).
    painted: Cell<usize>,
    /// Temporizadores de «Iniciando» por instancia.
    starting: RefCell<HashMap<String, slint::Timer>>,
    pub update: RefCell<Update>,
    /// Progreso de la instalación de la versión nueva (etapa `update`).
    update_progress: Cell<f32>,
    pub crashes: RefCell<Crashes>,
    pub appearance: Rc<Appearance>,
}

fn phase_state(p: Phase) -> LaunchState {
    let (phase, done, total) = match p {
        Phase::Idle => (LaunchPhase::Idle, 0, 0),
        Phase::Preparing => (LaunchPhase::Preparing, 0, 0),
        Phase::Downloading { done, total } => (LaunchPhase::Downloading, done, total),
        Phase::Starting => (LaunchPhase::Starting, 0, 0),
        Phase::Running => (LaunchPhase::Running, 0, 0),
        Phase::Error => (LaunchPhase::Error, 0, 0),
    };
    let progress = if total > 0 {
        (done as f32 / total as f32).min(1.0)
    } else {
        -1.0
    };
    LaunchState {
        phase,
        done: done.min(i32::MAX as u64) as i32,
        total: total.min(i32::MAX as u64) as i32,
        progress,
        notice: Default::default(),
    }
}

/// Copia `new` en `model` tocando solo las filas que cambian (así Slint no
/// recrea las tarjetas y no se pierde el hover).
pub fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, new: Vec<T>) {
    if model.row_count() != new.len() {
        model.set_vec(new);
        return;
    }
    for (i, row) in new.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
}

/// `{nombre}` → valor en un texto del ARB.
/// El archivo al que apunta una URL (lo último de la ruta, sin consulta ni ancla).
fn nombre_de_url(url: &str) -> &str {
    let ruta = url.split(['?', '#']).next().unwrap_or(url);
    ruta.rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(ruta)
}

pub(crate) fn fill(text: String, args: &[(&str, &str)]) -> String {
    args.iter()
        .fold(text, |t, (k, v)| t.replace(&format!("{{{k}}}"), v))
}

/// La señal como se muestra: `SIGSEGV (11)`, o solo el número si no tiene nombre común.
fn signal_label(signal: i32) -> String {
    match lcore::launch::signal_name(signal) {
        Some(name) => format!("{name} ({signal})"),
        None => signal.to_string(),
    }
}

impl Controller {
    pub fn new(
        ui: &MainWindow,
        lang: &str,
        now: Box<dyn Fn() -> i64>,
        actions: Box<dyn Actions>,
    ) -> Rc<Self> {
        i18n::select(lang);
        let ctl = Rc::new(Self {
            ui: ui.as_weak(),
            lang: RefCell::new(lang.to_owned()),
            model: RefCell::new(instances::Model {
                grid: true,
                ..Default::default()
            }),
            now,
            art: RefCell::new(Capped::new(ART_BYTES)),
            items: Rc::new(VecModel::default()),
            home_recent: Rc::new(VecModel::default()),
            home_picker: Rc::new(VecModel::default()),
            home_running: Rc::new(VecModel::default()),
            home_servers: Rc::new(VecModel::default()),
            actions,
            toast_timer: slint::Timer::default(),
            case_conflicts: RefCell::default(),
            listeners: RefCell::default(),
            opener: RefCell::default(),
            new_instance_hook: RefCell::default(),
            trash_hook: RefCell::default(),
            selected: RefCell::default(),
            servers: RefCell::default(),
            statuses: RefCell::default(),
            favicons: RefCell::new(Capped::new(FAVICON_BYTES)),
            hero_size: Cell::new((0.0, 0.0)),
            hero_timer: slint::Timer::default(),
            painted: Cell::new(0),
            starting: RefCell::default(),
            update: RefCell::default(),
            update_progress: Cell::new(-1.0),
            crashes: RefCell::default(),
            appearance: Appearance::new(ui),
        });
        ui.global::<Fmt>().set_decimal(i18n::decimal(lang).into());
        let st = ui.global::<InstancesState>();
        st.set_items(ModelRc::from(ctl.items.clone()));
        on!(ctl, st, on_search, |c, q| {
            c.model.borrow_mut().query = q.to_string();
            c.refresh();
        });
        on!(ctl, st, on_grid_changed, |c, g| c.model.borrow_mut().grid =
            g);
        on!(ctl, st, on_edition_changed, |c, e| c.set_edition(&e));
        on!(ctl, st, on_open, |c, id| c.open_instance(&id, None));
        on!(ctl, st, on_play, |c, id| c.play(&id));
        on!(ctl, st, on_new_instance, |c| c.new_instance());
        on!(ctl, st, on_show_trash, |c| c.show_trash());
        let weak = Rc::downgrade(&ctl);
        st.on_art(move |id, width| {
            weak.upgrade()
                .map(|c| c.landscape(&id, 12.0, width, 104.0))
                .unwrap_or_default()
        });

        let hs = ui.global::<HomeState>();
        hs.set_recent(ModelRc::from(ctl.home_recent.clone()));
        hs.set_picker(ModelRc::from(ctl.home_picker.clone()));
        hs.set_running(ModelRc::from(ctl.home_running.clone()));
        hs.set_servers(ModelRc::from(ctl.home_servers.clone()));
        on!(ctl, hs, on_select, |c, id| {
            *c.selected.borrow_mut() = Some(id.to_string());
            c.refresh();
        });
        on!(ctl, hs, on_play, |c, id| c.play(&id));
        on!(ctl, hs, on_dismiss_failure, |c, id| {
            c.model.borrow_mut().launches.dismiss(&id);
            c.refresh();
        });
        on!(ctl, hs, on_open, |c, id| c.open_instance(&id, None));
        on!(ctl, hs, on_see_all_instances, |c| c
            .navigate(Route::Instances));
        on!(ctl, hs, on_see_all_servers, |c| c.navigate(Route::Servers));
        on!(ctl, hs, on_join, |c, id| c.join(&id));
        on!(ctl, hs, on_new_instance, |c| c.new_instance());
        on!(ctl, hs, on_add_server, |c| c.actions.add_server());
        on!(ctl, hs, on_diagnose, |c, id| c.actions.diagnose(&id));
        on!(ctl, hs, on_show_logs, |c, id| c.show_logs(&id));
        on!(ctl, hs, on_hero_size, |c, w, h| {
            c.hero_size.set((w, h));
            // Al arrancar llegan varios tamaños de paso seguidos: se pinta
            // solo el último, en la siguiente vuelta del bucle.
            let weak = Rc::downgrade(&c);
            c.hero_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::ZERO,
                move || {
                    if let Some(c) = weak.upgrade() {
                        c.refresh_hero_art();
                    }
                },
            );
        });

        let nt = ui.global::<Notices>();
        on!(ctl, nt, on_update_dismiss, |c| {
            c.update.borrow_mut().dismissed = true;
            c.refresh_notices();
        });
        on!(ctl, nt, on_update_install, |c| {
            let ok = c.update.borrow_mut().begin_install();
            if ok {
                c.update_progress.set(-1.0);
                c.refresh_notices();
                c.actions.install_update();
            }
        });
        on!(ctl, nt, on_update_restart, |c| {
            let path = c.update.borrow().path.clone();
            if let Some(p) = path {
                c.actions.restart_update(&p);
            }
        });
        on!(ctl, nt, on_update_download, |c| {
            let url = c
                .update
                .borrow()
                .info
                .as_ref()
                .map(|i| i.download_url.clone());
            if let Some(u) = url {
                c.actions.open_url(&u);
            }
        });
        on!(ctl, nt, on_update_notes, |c| {
            let url = c
                .update
                .borrow()
                .info
                .as_ref()
                .and_then(|i| i.notes_url.clone());
            if let Some(u) = url {
                c.actions.open_url(&u);
            }
        });
        on!(ctl, nt, on_crash_dismiss, |c| {
            c.crashes.borrow_mut().dismiss();
            c.refresh_notices();
        });
        on!(ctl, nt, on_crash_diagnose, |c| {
            if let Some(id) = c.take_crash() {
                c.actions.diagnose(&id);
            }
        });
        on!(ctl, nt, on_crash_logs, |c| {
            if let Some(id) = c.take_crash() {
                c.show_logs(&id);
            }
        });

        on!(ctl, ui, on_activity_clicked, |c, id| c
            .open_instance(&id, None));
        on!(ctl, ui, on_route_changed, |c, r| {
            if r == Route::Home {
                c.actions.refresh_servers();
            }
            // Fuera de Skins no hace falta el búfer de profundidad del visor.
            if r != Route::Skins {
                crate::skin_mesh::soltar_profundidad();
            }
            crate::settings::with(|s| s.route_changed(r));
            crate::content::route_changed();
        });
        on!(ctl, ui, on_resized, |c, w, h| c.appearance.resized(w, h));
        ctl.appearance.set_prefs(UiPrefs::default());
        ctl.refresh();
        ctl.refresh_notices();
        ctl
    }

    /// Llama a `f` cada vez que cambia el modelo (bandeja, etc.).
    pub fn on_refresh(&self, f: impl Fn(&instances::Model) + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    /// Lo que la UI pide fuera de ella (para los controladores de otras
    /// pantallas: Doctor, enlaces…).
    pub fn actions(&self) -> &dyn Actions {
        self.actions.as_ref()
    }

    /// Quién abre el detalle de una instancia; sin él, `Actions::open_instance`.
    pub fn set_opener(&self, f: impl Fn(&str, Option<InstanceTab>) + 'static) {
        *self.opener.borrow_mut() = Some(Box::new(f));
    }

    /// Quién abre «Nueva instancia» y la papelera; sin ellos, `Actions`.
    pub fn set_dialog_hooks(&self, new_instance: impl Fn() + 'static, trash: impl Fn() + 'static) {
        *self.new_instance_hook.borrow_mut() = Some(Box::new(new_instance));
        *self.trash_hook.borrow_mut() = Some(Box::new(trash));
    }

    /// Abre el detalle de `id` (en `tab` o en la pestaña por defecto).
    pub fn open_instance(&self, id: &str, tab: Option<InstanceTab>) {
        match self.opener.borrow().as_ref() {
            Some(f) => f(id, tab),
            None => self.actions.open_instance(id),
        }
    }

    /// «Ver registros»: el detalle en la pestaña Registros.
    pub fn show_logs(&self, id: &str) {
        if self.opener.borrow().is_some() {
            self.open_instance(id, Some(InstanceTab::Logs));
        } else {
            self.actions.show_logs(id);
        }
    }

    pub fn new_instance(&self) {
        match self.new_instance_hook.borrow().as_ref() {
            Some(f) => f(),
            None => self.actions.new_instance(),
        }
    }

    pub fn show_trash(&self) {
        match self.trash_hook.borrow().as_ref() {
            Some(f) => f(),
            None => self.actions.show_trash(),
        }
    }

    /// La instancia `id` tal como la pinta la UI (`None` = no está).
    /// Loader de una instancia de la lista (`horizon`, `fabric`…).
    pub fn loader_of(&self, id: &str) -> Option<String> {
        self.model.borrow().by_id(id).map(|r| r.loader.clone())
    }

    pub fn instance_item(&self, id: &str) -> Option<InstanceItem> {
        let m = self.model.borrow();
        m.by_id(id).map(|r| self.item(&m, r))
    }

    /// Último fallo de lanzamiento de `id` (nota bajo la cabecera).
    pub fn launch_failure(&self, id: &str) -> LaunchFailure {
        let m = self.model.borrow();
        self.failure(m.launches.state(id).failure.as_ref())
    }

    fn navigate(&self, r: Route) {
        if let Some(ui) = self.ui.upgrade() {
            ui.set_route(r);
            ui.invoke_route_changed(r);
        }
    }

    /// Cierra el aviso de cierre inesperado y devuelve su instancia.
    fn take_crash(&self) -> Option<String> {
        let id = self
            .crashes
            .borrow()
            .notice
            .as_ref()
            .map(|n| n.instance_id.clone());
        self.crashes.borrow_mut().dismiss();
        self.refresh_notices();
        id
    }

    /// Lanza una instancia (botón «Jugar» o menú de la bandeja).
    pub fn play(&self, id: &str) {
        let begun = self.model.borrow_mut().launches.begin(id);
        if begun {
            self.refresh();
            self.actions.play(id);
        }
    }

    /// «Entrar» de un servidor (Inicio y Servidores).
    pub fn join(&self, server_id: &str) {
        let server = self
            .servers
            .borrow()
            .as_ref()
            .and_then(|l| l.iter().find(|s| s.id == server_id).cloned());
        let Some(s) = server else { return };
        let Some(id) = s.instance_id.clone() else {
            return;
        };
        if self.model.borrow().by_id(&id).is_none() {
            return;
        }
        let begun = self.model.borrow_mut().launches.begin(&id);
        if begun {
            self.refresh();
            self.actions
                .join_server(&id, &s.address, s.account_id.as_deref());
        }
    }

    /// Resultado de `Core::launch`.
    pub fn launch_done(&self, id: &str, result: Result<u64, Failure>) {
        let timers = match result {
            Ok(game) => self.model.borrow_mut().launches.launched(id, game),
            Err(f) => {
                self.model.borrow_mut().launches.failed(id, f);
                vec![]
            }
        };
        self.timers(timers);
        self.refresh();
    }

    fn timers(&self, list: Vec<launch::Timer>) {
        for t in list {
            match t {
                launch::Timer::Start(id) => {
                    let timer = slint::Timer::default();
                    let key = id.clone();
                    let weak = self.ui.clone();
                    timer.start(
                        slint::TimerMode::SingleShot,
                        launch::STARTING_TIMEOUT,
                        move || {
                            if weak.upgrade().is_none() {
                                return;
                            }
                            crate::backend::with_controller(|c| c.starting_timeout(&key));
                        },
                    );
                    self.starting.borrow_mut().insert(id, timer);
                }
                launch::Timer::Cancel(id) => {
                    self.starting.borrow_mut().remove(&id);
                }
            }
        }
    }

    /// Venció «Iniciando»: se da el juego por abierto.
    pub fn starting_timeout(&self, id: &str) {
        let more = self.model.borrow_mut().launches.running(id);
        self.timers(more);
        self.refresh();
    }

    /// Un evento del núcleo (ya en el hilo de la UI).
    pub fn on_event(&self, e: &Event) {
        let timers = self.model.borrow_mut().launches.on_event(e);
        self.timers(timers);
        let crash_changed = self.crashes.borrow_mut().on_event(e);
        if self.update_progress_from(e) {
            self.refresh_notices();
        }
        if crash_changed {
            self.refresh_notices();
        }
        self.refresh();
        // El link de e4mc (`LanLink`, `LanLinkEnded`) es de la pestaña Amigos.
        crate::friends::with(|f| f.on_event(e));
    }

    /// Una tanda de eventos `Progress` ya en el hilo de la UI: el estado de
    /// cada uno, como si hubieran llegado uno a uno, y un solo repintado al
    /// final (un `Progress` no cambia los avisos de cierre inesperado).
    pub fn on_progress(&self, events: &[Event]) {
        let mut update = false;
        for e in events {
            let timers = self.model.borrow_mut().launches.on_event(e);
            self.timers(timers);
            update |= self.update_progress_from(e);
        }
        if update {
            self.refresh_notices();
        }
        self.refresh();
    }

    /// Guarda el progreso de la actualización de la app si `e` es suyo (etapa
    /// `update`). `true` si lo era.
    fn update_progress_from(&self, e: &Event) -> bool {
        if let Event::Progress {
            stage, done, total, ..
        } = e
            && stage == "update"
            && *total > 0
        {
            self.update_progress
                .set((*done as f32 / *total as f32).min(1.0));
            return true;
        }
        false
    }

    pub fn lang(&self) -> String {
        self.lang.borrow().clone()
    }

    /// «Ahora» en segundos Unix (fijo en las escenas y los tests).
    pub fn now(&self) -> i64 {
        (self.now)()
    }

    pub fn set_language(&self, lang: &str) {
        *self.lang.borrow_mut() = lang.to_owned();
        i18n::select(lang);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Fmt>().set_decimal(i18n::decimal(lang).into());
        }
        self.refresh();
        self.refresh_notices();
    }

    /// Lista nueva sin orden de lectura (tests y escenas).
    pub fn set_instances(&self, list: Vec<Record>) {
        let n = list.len();
        self.model.borrow_mut().set_all(list);
        self.listed(n);
    }

    /// Lista que trajo la lectura número `seq` (ver `backend::begin_read`), con sus grupos
    /// de ids que solo difieren en mayúsculas: si ya se aplicó una lectura que arrancó
    /// después, se descarta todo, también el aviso.
    pub fn set_instances_read(&self, seq: u64, list: Vec<Record>, conflicts: Vec<Vec<String>>) {
        let n = list.len();
        if self.model.borrow_mut().set_all_read(seq, list) {
            self.listed(n);
            self.case_conflicts(conflicts);
        }
    }

    fn listed(&self, n: usize) {
        self.refresh();
        crate::timing::ready(n);
        // El nombre de la instancia del aviso puede haber llegado ahora.
        self.refresh_notices();
    }

    pub fn set_failed(&self, message: String, detail: String) {
        self.model.borrow_mut().load = Load::Failed { message, detail };
        self.refresh();
    }

    /// Como `set_failed`, para el fallo de la lectura número `seq`.
    pub fn set_failed_read(&self, seq: u64, message: String, detail: String) {
        if self.model.borrow_mut().fail_read(seq, message, detail) {
            self.refresh();
        }
    }

    /// Fija la fase de una instancia (tests y escenas; `debugSet` en Flutter).
    pub fn set_phase(&self, id: &str, phase: Phase) {
        self.model.borrow_mut().launches.force(id, phase, None);
        self.refresh();
    }

    /// Como `set_phase`, con el motivo de un fallo.
    pub fn set_failure(&self, id: &str, failure: Failure) {
        self.model
            .borrow_mut()
            .launches
            .force(id, Phase::Error, Some(failure));
        self.refresh();
    }

    /// Partida abierta al arrancar la app.
    pub fn restore_game(&self, id: &str, game_id: u64) {
        self.model.borrow_mut().launches.restore(id, game_id);
        self.refresh();
    }

    /// Tras perder eventos del núcleo: las partidas que siguen vivas (ver
    /// `Launches::resync`).
    pub fn resync_games(&self, live: &[(String, u64)]) {
        let timers = self.model.borrow_mut().launches.resync(live);
        self.timers(timers);
        self.refresh();
    }

    /// Instancias con una partida viva de otro proceso (ver `Launches::sync_external`).
    /// Solo repinta si cambió algo: se llama cada pocos segundos para siempre.
    pub fn sync_external_games(&self, running: &[String]) {
        if self.model.borrow_mut().launches.sync_external(running) {
            self.refresh();
        }
    }

    /// Avisa (sin error) si la lista leída tiene ids que solo difieren en mayúsculas
    /// (`lcore::instance::case_conflicts`). Solo cuando cambian: la lista se relee a menudo.
    fn case_conflicts(&self, groups: Vec<Vec<String>>) {
        if *self.case_conflicts.borrow() == groups {
            return;
        }
        if !groups.is_empty() {
            let ids = groups
                .iter()
                .map(|g| g.join(" / "))
                .collect::<Vec<_>>()
                .join(", ");
            self.toast(
                &fill(
                    i18n::text(&self.lang(), "instancesCaseConflict"),
                    &[("ids", &ids)],
                ),
                false,
            );
        }
        *self.case_conflicts.borrow_mut() = groups;
    }

    /// Aviso breve abajo (SnackBar), 4 s.
    pub fn toast(&self, message: &str, error: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_toast_message(message.into());
        ui.set_toast_error(error);
        ui.set_toast_shown(true);
        let weak = self.ui.clone();
        self.toast_timer.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_secs(4),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_toast_shown(false);
                }
            },
        );
    }

    /// Cuenta activa del raíl (`None` = sin cuenta).
    pub fn set_account(&self, name: Option<&str>) {
        let Some(ui) = self.ui.upgrade() else { return };
        // Caras pintadas al tamaño de cada avatar (dentro de su borde de 1 px).
        let scale = ui.window().scale_factor() as f64;
        ui.set_account(match name {
            Some(n) => AccountChip {
                present: true,
                name: n.into(),
                face: face::painted_face(n, 38.0, scale),
            },
            None => AccountChip::default(),
        });
        ui.global::<HomeState>().set_session_face(
            name.map(|n| face::painted_face(n, 42.0, scale))
                .unwrap_or_default(),
        );
    }

    /// Tipo de la cuenta activa (tarjeta Sesión de Inicio).
    pub fn set_account_kind(&self, microsoft: bool) {
        if let Some(ui) = self.ui.upgrade() {
            let hs = ui.global::<HomeState>();
            hs.set_account_microsoft(microsoft);
        }
    }

    pub fn set_servers(&self, list: Vec<Server>) {
        *self.servers.borrow_mut() = Some(list);
        self.refresh();
    }

    pub fn set_statuses(&self, list: Vec<(String, Status)>) {
        self.statuses.borrow_mut().extend(list);
        self.refresh();
    }

    /// Servidores guardados (`None` mientras no se han leído).
    pub fn servers(&self) -> Option<Vec<Server>> {
        self.servers.borrow().clone()
    }

    /// Último estado conocido de una dirección.
    pub fn status(&self, address: &str) -> Option<Status> {
        self.statuses.borrow().get(address).cloned()
    }

    /// Olvida los estados (se vuelven a consultar: se ve «Consultando…»).
    pub fn clear_statuses(&self) {
        self.statuses.borrow_mut().clear();
        self.refresh();
    }

    /// Instancia de Inicio (la elegida o la última jugada).
    pub fn home_instance_id(&self) -> Option<String> {
        let selected = self.selected.borrow().clone();
        home::home_instance(&self.model.borrow().all, selected.as_deref()).map(|r| r.id.clone())
    }

    /// Preferencias de apariencia (`ui.json`).
    pub fn set_prefs(&self, p: UiPrefs) {
        let edition = p.library_edition.clone();
        self.appearance.set_prefs(p);
        if std::mem::replace(&mut self.model.borrow_mut().edition, edition.clone()) != edition {
            self.refresh();
        }
    }

    /// Eligió un chip de edición en la Biblioteca: filtra y lo recuerda en `ui.json`.
    fn set_edition(&self, edition: &str) {
        self.model.borrow_mut().edition = edition.to_owned();
        self.refresh();
        self.actions
            .save_prefs(&self.appearance.set_library_edition(edition));
    }

    /// Edición que explora Contenido sin destino (la última elegida, de `ui.json`).
    pub fn content_edition(&self) -> String {
        self.appearance.prefs().content_edition
    }

    /// Eligió un chip de edición en Contenido: lo recuerda en `ui.json`.
    pub fn set_content_edition(&self, edition: &str) {
        self.actions
            .save_prefs(&self.appearance.set_content_edition(edition));
    }

    /// `false` si el resultado se descarta (hay una instalación en marcha).
    pub fn update_checked(&self, info: Option<UpdateView>, manual: bool) -> bool {
        let accepted = self.update.borrow_mut().checked(info, manual);
        self.refresh_notices();
        accepted
    }

    /// Consulta manual en marcha («Buscando…»). `false` si no hay que
    /// consultar: con una instalación en marcha o lista `checked` descartaría
    /// la respuesta, así que ni se pide y el estado sigue como estaba.
    pub fn update_checking(&self) -> bool {
        let consulta = {
            let mut u = self.update.borrow_mut();
            let consulta = !matches!(u.status, UpdateStatus::Installing | UpdateStatus::Ready);
            if consulta {
                u.status = UpdateStatus::Checking;
            }
            consulta
        };
        self.refresh_notices();
        consulta
    }

    pub fn update_check_failed(&self, error: (String, String), manual: bool) {
        self.update.borrow_mut().check_failed(error, manual);
        self.refresh_notices();
    }

    pub fn update_installed(&self, result: Result<std::path::PathBuf, (String, String)>) {
        {
            let mut u = self.update.borrow_mut();
            match result {
                Ok(p) => {
                    u.status = UpdateStatus::Ready;
                    u.path = Some(p);
                }
                Err(e) => {
                    u.status = UpdateStatus::Failed;
                    u.error = Some(e);
                }
            }
        }
        self.refresh_notices();
    }

    /// Aviso de cierre inesperado (escenas; `debugShow`).
    pub fn show_crash(&self, n: CrashNotice) {
        self.crashes.borrow_mut().notice = Some(n);
        self.refresh_notices();
    }

    /// Paisaje de bloques (art.dart) a un tamaño lógico, pintado a la escala
    /// de la ventana y guardado para no repetirlo.
    pub fn landscape(&self, seed: &str, block: f64, width: f32, height: f32) -> Image {
        let scale = self
            .ui
            .upgrade()
            .map(|u| u.window().scale_factor())
            .unwrap_or(1.0) as f64;
        let (w, h) = ((width as f64).max(1.0), (height as f64).max(1.0));
        let key = (
            seed.to_owned(),
            (block * 10.0) as u32,
            (w * scale).round() as u32,
            (h * scale).round() as u32,
        );
        if let Some(img) = self.art.borrow_mut().get(&key) {
            return img;
        }
        self.painted.set(self.painted.get() + 1);
        let cv = art::landscape(seed, block, w, h, scale);
        let mut px = cv.to_bgra();
        for p in px.as_chunks_mut::<4>().0.iter_mut() {
            p.swap(0, 2);
        }
        let img = Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
            &px,
            cv.w as u32,
            cv.h as u32,
        ));
        self.art.borrow_mut().insert(key, img.clone());
        img
    }

    /// Cuántos paisajes se han pintado (sin contar los de la caché).
    pub fn landscapes_painted(&self) -> usize {
        self.painted.get()
    }

    fn refresh_hero_art(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (w, h) = self.hero_size.get();
        let id = ui.global::<HomeState>().get_hero().id;
        if w >= 1.0 && h >= 1.0 && !id.is_empty() {
            ui.global::<HomeState>()
                .set_hero_art(self.landscape(&id, 18.0, w, h));
        }
    }

    fn item(&self, m: &instances::Model, r: &Record) -> InstanceItem {
        let now = (self.now)();
        let (from, to) = art::icon_colors(&r.id);
        InstanceItem {
            id: r.id.as_str().into(),
            name: r.name.as_str().into(),
            mc: r.mc.as_str().into(),
            loader: r.loader.as_str().into(),
            edition: r.edition.as_str().into(),
            meta: instances::display_meta(&self.lang(), r).into(),
            playtime: r.playtime_seconds.min(i32::MAX as u64) as i32,
            last_ago: r
                .last_played
                .map(|t| (now - t).clamp(0, i32::MAX as i64) as i32)
                .unwrap_or(-1),
            initials: art::initials(&r.name).into(),
            icon_from: from.into(),
            icon_to: to.into(),
            launch: LaunchState {
                notice: self.launch_notice(m.launches.unverified(&r.id)).into(),
                ..phase_state(m.phase(&r.id))
            },
        }
    }

    /// La línea de detalle de una preparación con descargas sin verificar ("" si no hay).
    fn launch_notice(&self, unverified: &[String]) -> String {
        let Some(first) = unverified.first() else {
            return String::new();
        };
        let lang = self.lang();
        let file = nombre_de_url(first);
        match unverified.len() - 1 {
            0 => fill(i18n::text(&lang, "launchUnverified"), &[("file", file)]),
            n => fill(
                i18n::text(&lang, "launchUnverifiedMore"),
                &[("file", file), ("n", &n.to_string())],
            ),
        }
    }

    fn failure(&self, f: Option<&Failure>) -> LaunchFailure {
        let lang = self.lang();
        let t = |k| i18n::text(&lang, k);
        match f {
            None => LaunchFailure::default(),
            Some(Failure::Launch {
                kind,
                cause,
                message,
            }) => LaunchFailure {
                present: true,
                title: t("launchFailed").into(),
                detail: t(errors::key(kind, cause.as_deref())).into(),
                tech: if message.is_empty() {
                    String::new()
                } else {
                    errors::tech(kind, cause.as_deref(), message)
                }
                .into(),
                crashed: false,
            },
            Some(Failure::Crash {
                code,
                crash_report,
                signal,
            }) => {
                let mut lines = vec![];
                if let Some(c) = code {
                    lines.push(fill(t("launchExitCode"), &[("code", &c.to_string())]));
                }
                if let Some(s) = signal {
                    lines.push(fill(t("launchSignal"), &[("signal", &signal_label(*s))]));
                }
                if let Some(p) = crash_report {
                    lines.push(fill(t("launchCrashReport"), &[("path", p)]));
                }
                LaunchFailure {
                    present: true,
                    title: t("launchCrashed").into(),
                    detail: lines.join("\n").into(),
                    tech: "".into(),
                    crashed: true,
                }
            }
        }
    }

    fn server_item(&self, m: &instances::Model, s: &Server) -> ServerItem {
        let lang = self.lang();
        let statuses = self.statuses.borrow();
        let st = statuses.get(&s.address);
        let instance = s.instance_id.as_deref().and_then(|id| m.by_id(id));
        let ls = instance
            .map(|r| m.launches.state(&r.id))
            .unwrap_or_default();
        let running = ls.phase == Phase::Running;
        let tooltip = match instance {
            None => i18n::text(&lang, "serverNoInstance"),
            Some(r) if running => fill(
                i18n::text(&lang, "serverAlreadyRunning"),
                &[("instance", &r.name)],
            ),
            Some(r) => fill(
                i18n::text(&lang, "serverJoinWith"),
                &[("instance", &r.name)],
            ),
        };
        let favicon = st
            .and_then(|st| st.favicon_png_base64.as_deref())
            .and_then(|b64| self.favicon(b64));
        ServerItem {
            id: s.id.as_str().into(),
            name: s.name.as_str().into(),
            status: home::status_line(&lang, st).into(),
            level: home::ping_level(st),
            online: st.is_some_and(|s| s.online),
            icon: favicon.unwrap_or_else(|| self.landscape(&s.address, 6.0, 34.0, 34.0)),
            can_join: instance.is_some() && !ls.busy() && !running,
            busy: ls.busy(),
            running,
            tooltip: tooltip.into(),
        }
    }

    /// Favicon PNG en base64 del ping (`faviconProvider`).
    pub fn favicon(&self, b64: &str) -> Option<Image> {
        let key = {
            use std::hash::{BuildHasher as _, BuildHasherDefault, DefaultHasher};
            BuildHasherDefault::<DefaultHasher>::default().hash_one(b64)
        };
        if let Some(img) = self.favicons.borrow_mut().get(&key) {
            return Some(img);
        }
        use base64::Engine as _;
        let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(clean)
            .ok()?;
        let rgba = crate::media::decode_rgba(&bytes)?;
        let img = Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
        ));
        self.favicons.borrow_mut().insert(key, img.clone());
        Some(img)
    }

    /// Copia el estado de los avisos a la UI.
    pub fn refresh_notices(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let lang = self.lang();
        let t = |k| i18n::text(&lang, k);
        let nt = ui.global::<Notices>();
        let u = self.update.borrow();
        nt.set_update_shown(u.visible());
        if let Some(info) = &u.info {
            nt.set_update_version(info.version.as_str().into());
            nt.set_update_can_install(info.can_install);
            nt.set_update_has_notes(info.notes_url.is_some());
            nt.set_update_phase(match u.status {
                UpdateStatus::Installing => UpdatePhase::Installing,
                UpdateStatus::Ready => UpdatePhase::Ready,
                UpdateStatus::Failed => UpdatePhase::Failed,
                _ => UpdatePhase::Available,
            });
            let status = match (&u.status, &u.error) {
                (UpdateStatus::Installing, _) => t("updateInstalling"),
                (UpdateStatus::Ready, _) => t("updateReady"),
                (UpdateStatus::Failed, Some((msg, _))) => format!("{}: {msg}", t("updateFailed")),
                _ if !info.can_install => t("updateManualHint"),
                _ => info.notes.clone().unwrap_or_else(|| {
                    fill(t("updateAvailableBody"), &[("current", &info.current)])
                }),
            };
            nt.set_update_status(status.into());
        }
        nt.set_update_progress(self.update_progress.get());
        // Fila de Ajustes › Acerca de (_UpdateRow).
        let version = if crate::backend::PACKAGE_VERSION.is_empty() {
            env!("CARGO_PKG_VERSION")
        } else {
            crate::backend::PACKAGE_VERSION
        };
        let ss = ui.global::<SettingsState>();
        ss.set_update_details(u.info.is_some() && u.status != UpdateStatus::Checking);
        ss.set_update_checking(u.status == UpdateStatus::Checking);
        ss.set_update_description(
            match (&u.status, &u.error) {
                (UpdateStatus::Checking, _) => t("settingsUpdatesChecking"),
                (UpdateStatus::UpToDate, _) => {
                    fill(t("settingsUpdatesUpToDate"), &[("version", version)])
                }
                (UpdateStatus::Failed, Some((msg, _))) => format!("{}: {msg}", t("updateFailed")),
                _ => fill(t("settingsUpdatesCurrent"), &[("version", version)]),
            }
            .into(),
        );
        let c = self.crashes.borrow();
        nt.set_crash_shown(c.notice.is_some());
        if let Some(n) = &c.notice {
            let m = self.model.borrow();
            let name = m.by_id(&n.instance_id).map(|r| r.name.clone());
            let mut parts = vec![name.clone().unwrap_or_else(|| n.instance_id.clone())];
            if let Some(code) = n.code {
                parts.push(fill(t("crashBannerCode"), &[("code", &code.to_string())]));
            }
            if let Some(signal) = n.signal {
                parts.push(fill(
                    t("crashBannerSignal"),
                    &[("signal", &signal_label(signal))],
                ));
            }
            nt.set_crash_line(parts.join(" · ").into());
            nt.set_crash_has_instance(name.is_some());
        }
    }

    /// Copia el modelo de Rust a la UI.
    pub fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let lang = self.lang();
        let m = self.model.borrow();
        let st = ui.global::<InstancesState>();
        let items: Vec<InstanceItem> = m
            .visible(&lang)
            .into_iter()
            .map(|r| self.item(&m, r))
            .collect();
        sync(&self.items, items);
        st.set_total(m.all.len() as i32);
        st.set_grid(m.grid);
        let pills: Vec<PillItem> = m
            .edition_chips(&lang)
            .into_iter()
            .map(|(value, label, count)| PillItem {
                value: value.into(),
                label: label.into(),
                icon: "".into(),
                count: count as i32,
            })
            .collect();
        st.set_show_editions(m.shows_editions());
        st.set_edition(m.edition_filter().map_or("all", Edition::as_str).into());
        st.set_edition_items(ModelRc::new(VecModel::from(pills)));
        let state = match &m.load {
            Load::Loading => LoadState::Loading,
            Load::Ready => LoadState::Ready,
            Load::Failed { message, detail } => {
                st.set_error_message(message.as_str().into());
                st.set_error_detail(detail.as_str().into());
                LoadState::Failed
            }
        };
        st.set_state(state);

        // Inicio.
        let hs = ui.global::<HomeState>();
        hs.set_state(state);
        if let Load::Failed { message, detail } = &m.load {
            hs.set_error_message(message.as_str().into());
            hs.set_error_detail(detail.as_str().into());
        }
        let selected = self.selected.borrow().clone();
        let hero = home::home_instance(&m.all, selected.as_deref());
        let hero_changed = hero.map(|r| r.id.as_str()) != Some(hs.get_hero().id.as_str());
        hs.set_has_hero(hero.is_some());
        if let Some(h) = hero {
            hs.set_hero(self.item(&m, h));
            hs.set_hero_failure(self.failure(m.launches.state(&h.id).failure.as_ref()));
        }
        let recent: Vec<InstanceItem> = home::recent_cards(&m.all, hero.map(|r| r.id.as_str()))
            .into_iter()
            .map(|r| self.item(&m, r))
            .collect();
        sync(&self.home_recent, recent);
        sync(
            &self.home_picker,
            m.all.iter().map(|r| self.item(&m, r)).collect(),
        );
        let running: Vec<InstanceItem> = m
            .all
            .iter()
            .filter(|r| m.phase(&r.id) == Phase::Running)
            .map(|r| self.item(&m, r))
            .collect();
        sync(&self.home_running, running);
        let servers: Vec<ServerItem> = self
            .servers
            .borrow()
            .iter()
            .flatten()
            .take(3)
            .map(|s| self.server_item(&m, s))
            .collect();
        sync(&self.home_servers, servers);

        for f in self.listeners.borrow().iter() {
            f(&m);
        }
        ui.set_activity(match m.active() {
            Some((r, p)) => {
                let s = phase_state(p);
                Activity {
                    present: true,
                    instance_id: r.id.as_str().into(),
                    name: r.name.as_str().into(),
                    phase: s.phase,
                    done: s.done,
                    total: s.total,
                    progress: s.progress,
                }
            }
            None => Activity::default(),
        });
        drop(m);
        if hero_changed {
            self.refresh_hero_art();
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    use super::*;

    #[test]
    fn el_nombre_de_una_url_es_su_archivo() {
        assert_eq!(
            nombre_de_url("https://m/org/q/lib/1/lib-1.jar"),
            "lib-1.jar"
        );
        assert_eq!(nombre_de_url("https://m/a/lib-1.jar?x=a/b#c"), "lib-1.jar");
        // Sin archivo al final, la ruta entera antes que nada.
        assert_eq!(nombre_de_url("https://m/a/"), "https://m/a/");
        assert_eq!(nombre_de_url(""), "");
    }

    proptest! {
        #![proptest_config(Config { cases: 256, rng_seed: RngSeed::Fixed(0x53_4841_5244), failure_persistence: None, ..Config::default() })]

        /// Lo que pinta la tarjeta: fracción de 0 a 1 (o -1 sin total) y bytes
        /// que caben en el `int` de Slint, con cualquier `done` y `total`.
        #[test]
        fn el_progreso_pintado_es_una_fraccion_o_menos_uno(done in any::<u64>(), total in any::<u64>()) {
            let s = phase_state(Phase::Downloading { done, total });
            prop_assert!(s.progress == -1.0 || (0.0..=1.0).contains(&s.progress), "{}", s.progress);
            prop_assert_eq!(s.progress == -1.0, total == 0);
            prop_assert!(s.done >= 0 && s.total >= 0);
        }
    }
}
