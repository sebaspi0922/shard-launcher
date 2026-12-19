//! Pestaña Amigos (docs/jugar-con-amigos.md, «Java con e4mc»): preparar la
//! instancia con e4mc (en Vanilla, pasándola antes a Fabric con una copia) y,
//! con el juego abierto, el link que da e4mc al abrir el mundo a LAN, con
//! «Copiar invitación».
//!
//! `Friends` corre en el hilo de la UI y copia el estado a `FriendsState`. El
//! link llega con los eventos `LanLink` y `LanLinkEnded` del núcleo
//! (`Controller::on_event` los pasa aquí) o, si el juego lo abrió otro proceso
//! (la CLI, el MCP, una sesión anterior), se lee del log con
//! [`FriendsActions::read_link`]. El trabajo con el núcleo lo hace un
//! [`FriendsActions`] ([`CoreFriends`] en la app, `fixtures::Recorder` en los
//! tests) que entrega los resultados con [`post`].
//!
//! El servidor propio llega en otro PR: esta pestaña no lo ofrece todavía.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use lcore::events::Event;
use lcore::instance::LoaderKind;
use lcore::lan::LanSetupOptions;
use slint::ComponentHandle;

use crate::backend::Backend;
use crate::errors::Failure;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::instances::{Phase, loader_label};
use crate::{FriendsState, FriendsView, InstanceTab, MainWindow, i18n};

/// «Qué es e4mc».
pub const E4MC_URL: &str = "https://e4mc.link";

/// Cada cuánto se mira el log mientras se espera el link (solo hace falta si
/// el juego lo abrió otro proceso: los de esta sesión avisan con eventos).
pub const LINK_POLL: Duration = Duration::from_secs(5);

/// Si la pestaña Amigos sale en una instancia con ese loader: Vanilla (se pasa
/// a Fabric) y los que cargan mods de Modrinth, como decide `lcore::lan`.
/// Bedrock y Horizon no la tienen todavía: lo suyo llega con los servidores
/// propios.
pub fn available(loader: &str) -> bool {
    LoaderKind::parse(loader).is_some_and(|l| {
        l == LoaderKind::Vanilla || !lcore::content::types::loader_names(l).is_empty()
    })
}

/// Lo que se sabe de e4mc en la instancia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// Instalado y activo, con un loader que lo carga.
    Enabled,
    /// No está, está desactivado o la instancia es Vanilla: se puede preparar.
    Missing,
    /// e4mc no tiene build para ese loader y esa versión de Minecraft.
    Unsupported { loader: String, mc: String },
}

/// `lan_unsupported` no es un fallo de la pestaña: es su estado «sin build».
fn or_unsupported(e: lcore::Error) -> lcore::Result<Check> {
    match e {
        lcore::Error::LanUnsupported { loader, mc, .. } => Ok(Check::Unsupported { loader, mc }),
        e => Err(e),
    }
}

/// Juego abierto: hay proceso (todavía sin ventana o ya jugando).
fn running(phase: Phase) -> bool {
    matches!(phase, Phase::Starting | Phase::Running)
}

/// «Jugar» en curso: preparando o descargando, aún sin proceso.
fn launching(phase: Phase) -> bool {
    matches!(phase, Phase::Preparing | Phase::Downloading { .. })
}

/// El estado de la tabla «Java con e4mc» que toca. Con link, el link (e4mc
/// funciona aunque no se haya comprobado); si no, según e4mc y el juego.
pub fn view(check: Option<&Check>, vanilla: bool, phase: Phase, link: bool) -> FriendsView {
    if link {
        return FriendsView::Link;
    }
    match check {
        None => FriendsView::Loading,
        Some(Check::Unsupported { .. }) => FriendsView::Unsupported,
        Some(Check::Missing) if vanilla => FriendsView::Vanilla,
        Some(Check::Missing) => FriendsView::Setup,
        Some(Check::Enabled) if running(phase) => FriendsView::Waiting,
        Some(Check::Enabled) => FriendsView::Ready,
    }
}

/// Lo que el controlador pide fuera de la UI. Todas responden con [`post`].
pub trait FriendsActions {
    /// Estado de e4mc → [`Friends::checked`].
    fn check(&self, instance: &str);
    /// «Preparar para amigos» (`lan_setup`; en Vanilla, con el cambio a Fabric y una
    /// copia con `backup_label`) → [`Friends::set_up`].
    fn setup(&self, instance: &str, switch_to_fabric: bool, backup_label: &str);
    /// «Desactivar e4mc» (`lan_off`) → [`Friends::turned_off`].
    fn turn_off(&self, instance: &str);
    /// Link de la partida abierta, leído de su log (`lan_link`) → [`Friends::link_read`]
    /// con el mismo `epoch` ([`Friends::epoch`] al pedirlo).
    fn read_link(&self, instance: &str, epoch: u64);
    /// Copia al portapapeles; `false` si no se pudo.
    fn copy(&self, text: &str) -> bool;
}

thread_local! {
    static FRIENDS: RefCell<Option<Rc<Friends>>> = const { RefCell::new(None) };
}

/// Ejecuta `f` en el hilo de la UI con el controlador de Amigos.
pub fn post(f: impl FnOnce(&Friends) + Send + 'static) {
    crate::slot::post_to(&FRIENDS, move |x| f(x));
}

/// `f` con el controlador de Amigos, ya en el hilo de la UI.
pub fn with(f: impl FnOnce(&Friends)) {
    crate::slot::with_slot(&FRIENDS, |x| f(x));
}

pub struct Friends {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn FriendsActions>,
    /// Instancia abierta en el detalle.
    instance: RefCell<Option<String>>,
    /// e4mc en esa instancia (`None` = aún no se sabe).
    check: RefCell<Option<Check>>,
    /// Instancias instalando o desactivando e4mc. No depende de la instancia
    /// abierta: al volver a una que sigue en curso, el botón sigue ocupado.
    busy: RefCell<HashSet<String>>,
    /// Link vigente de cada instancia con el juego abierto.
    links: RefCell<HashMap<String, String>>,
    /// Instancias con el juego abierto cuyo log ya se leyó buscando el link.
    asked: RefCell<HashSet<String>>,
    /// Cuántos `LanLink`/`LanLinkEnded` llegaron por instancia: una lectura del
    /// log pedida antes de uno de ellos ya no vale.
    epochs: RefCell<HashMap<String, u64>>,
    /// Vuelve a mirar el log mientras se espera el link.
    poll: slint::Timer,
}

impl Friends {
    pub fn new(
        ui: &MainWindow,
        detail: &Rc<InstanceDetail>,
        actions: Box<dyn FriendsActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            detail: detail.clone(),
            actions,
            instance: RefCell::default(),
            check: RefCell::default(),
            busy: RefCell::default(),
            links: RefCell::default(),
            asked: RefCell::default(),
            epochs: RefCell::default(),
            poll: slint::Timer::default(),
        });
        FRIENDS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<FriendsState>();
        on!(me, st, on_setup, |f| f.setup());
        on!(me, st, on_play, |f| {
            if let Some(id) = f.id() {
                f.detail.controller().play(&id);
            }
        });
        on!(me, st, on_copy, |f| f.copy());
        on!(me, st, on_turn_off, |f| f.turn_off());
        on!(me, st, on_about, |f| f
            .detail
            .controller()
            .actions()
            .open_url(E4MC_URL));
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            if let Some(f) = weak.upgrade() {
                f.on_detail(e);
            }
        });
        // Abrir o cerrar el juego cambia el estado; al cerrarse, el link se va.
        let weak = Rc::downgrade(&me);
        detail.controller().on_refresh(move |m| {
            if let Some(f) = weak.upgrade() {
                f.links.borrow_mut().retain(|id, _| running(m.phase(id)));
                f.asked.borrow_mut().retain(|id| running(m.phase(id)));
                f.render();
            }
        });
        me
    }

    pub fn lang(&self) -> String {
        self.detail.lang()
    }

    fn id(&self) -> Option<String> {
        self.instance.borrow().clone()
    }

    fn busy(&self, id: &str) -> bool {
        self.busy.borrow().contains(id)
    }

    fn phase(&self, id: &str) -> Phase {
        self.detail.controller().model.borrow().phase(id)
    }

    /// Cuántos eventos de link llegaron para `instance` (ver [`Friends::link_read`]).
    pub fn epoch(&self, instance: &str) -> u64 {
        self.epochs.borrow().get(instance).copied().unwrap_or(0)
    }

    /// La pestaña Amigos de `id` está a la vista.
    fn shown(&self, id: &str) -> bool {
        self.detail.tab() == InstanceTab::Friends && self.detail.id().as_deref() == Some(id)
    }

    fn on_detail(&self, e: &DetailEvent) {
        match *e {
            DetailEvent::Shown { id, tab } => {
                if self.instance.borrow().as_deref() != Some(id) {
                    self.reset(Some(id));
                }
                // Sin la instancia completa todavía, la pide `Loaded`.
                if tab == InstanceTab::Friends && self.detail.detail().is_some() {
                    self.load();
                }
                self.render();
            }
            // También tras pasar a Fabric o cambiar de versión desde el menú.
            DetailEvent::Loaded(d) => {
                if self.shown(&d.instance.id) {
                    self.load();
                }
            }
            DetailEvent::Closed => self.reset(None),
            DetailEvent::ChangeVersion(_) => {}
        }
    }

    /// Otra instancia o vuelta a la lista: lo de la anterior no vale.
    fn reset(&self, id: Option<&str>) {
        *self.instance.borrow_mut() = id.map(str::to_owned);
        *self.check.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<FriendsState>();
            st.set_confirm_open(false);
            st.set_menu_open(false);
        }
    }

    /// Pide el estado de e4mc (al mostrarse la pestaña o cambiar la instancia).
    pub fn load(&self) {
        if let Some(id) = self.id() {
            self.actions.check(&id);
        }
    }

    /// Copia el estado a la UI y, si toca, lee el link del log.
    fn render(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(id) = self.id() else { return };
        let (phase, loader) = {
            let m = self.detail.controller().model.borrow();
            let loader = m.by_id(&id).map(|r| r.loader.clone()).unwrap_or_default();
            (m.phase(&id), loader)
        };
        let link = self.links.borrow().get(&id).cloned();
        let check = self.check.borrow().clone();
        let v = view(check.as_ref(), loader == "vanilla", phase, link.is_some());
        let st = ui.global::<FriendsState>();
        st.set_view(v);
        st.set_enabled(check == Some(Check::Enabled));
        st.set_busy(self.busy(&id));
        st.set_game_open(running(phase) || launching(phase));
        st.set_launching(launching(phase));
        let version = match &check {
            Some(Check::Unsupported { loader, mc }) => {
                format!("{} {mc}", loader_label(&self.lang(), loader))
            }
            _ => String::new(),
        };
        st.set_version(version.into());
        st.set_domain(link.unwrap_or_default().into());
        self.watch_log(&id, v == FriendsView::Waiting && self.shown(&id));
    }

    /// Esperando el link con la pestaña a la vista: se lee el log ahora (una vez
    /// por partida) y cada [`LINK_POLL`]; si no, nada.
    fn watch_log(&self, id: &str, waiting: bool) {
        if !waiting {
            self.poll.stop();
            return;
        }
        if self.asked.borrow_mut().insert(id.to_owned()) {
            self.actions.read_link(id, self.epoch(id));
        }
        if !self.poll.running() {
            let id = id.to_owned();
            self.poll
                .start(slint::TimerMode::Repeated, LINK_POLL, move || {
                    with(|f| {
                        if f.id().as_deref() == Some(id.as_str()) {
                            f.actions.read_link(&id, f.epoch(&id));
                        }
                    })
                });
        }
    }

    fn setup(&self) {
        let Some(id) = self.id() else { return };
        if self.busy(&id) || *self.check.borrow() != Some(Check::Missing) {
            return;
        }
        // El aviso pudo quedar abierto mientras arrancaba el juego: con el juego
        // abierto no se instala ni se cambia el loader.
        let phase = self.phase(&id);
        if running(phase) || launching(phase) {
            return;
        }
        let vanilla = self
            .detail
            .controller()
            .model
            .borrow()
            .by_id(&id)
            .is_some_and(|r| r.loader == "vanilla");
        self.busy.borrow_mut().insert(id.clone());
        self.render();
        let label = i18n::text(&self.lang(), "friendsBackupLabel");
        self.actions.setup(&id, vanilla, &label);
    }

    fn turn_off(&self) {
        let Some(id) = self.id() else { return };
        if !self.busy.borrow_mut().insert(id.clone()) {
            return;
        }
        self.render();
        self.actions.turn_off(&id);
    }

    fn copy(&self) {
        let Some(id) = self.id() else { return };
        let Some(link) = self.links.borrow().get(&id).cloned() else {
            return;
        };
        // Solo la dirección: es lo que el amigo pega en Multijugador › Agregar servidor.
        let ok = self.actions.copy(&link);
        let key = if ok {
            "friendsCopied"
        } else {
            "friendsCopyFailed"
        };
        self.detail
            .controller()
            .toast(&i18n::text(&self.lang(), key), !ok);
    }

    /// Resultado de [`FriendsActions::check`].
    pub fn checked(&self, instance: &str, result: Result<Check, Failure>) {
        if self.id().as_deref() != Some(instance) {
            return;
        }
        match result {
            Ok(c) => *self.check.borrow_mut() = Some(c),
            Err(f) => {
                // Se puede intentar igual: «Preparar» dice el fallo real.
                *self.check.borrow_mut() = Some(Check::Missing);
                self.detail.controller().toast(&f.message, true);
            }
        }
        self.render();
    }

    /// Resultado de [`FriendsActions::setup`]: e4mc listo, sin build o el fallo.
    pub fn set_up(&self, instance: &str, result: Result<Check, Failure>) {
        self.busy.borrow_mut().remove(instance);
        if self.id().as_deref() != Some(instance) {
            return;
        }
        match result {
            Ok(c) => {
                *self.check.borrow_mut() = Some(c);
                // El loader pudo pasar a Fabric: cabecera y etiquetas al día.
                self.detail.reload();
            }
            Err(f) => self.detail.controller().toast(&f.message, true),
        }
        self.render();
    }

    /// Resultado de [`FriendsActions::turn_off`].
    pub fn turned_off(&self, instance: &str, result: Result<Check, Failure>) {
        self.busy.borrow_mut().remove(instance);
        if self.id().as_deref() != Some(instance) {
            return;
        }
        match result {
            Ok(c) => {
                *self.check.borrow_mut() = Some(c);
                let msg = i18n::text(&self.lang(), "friendsTurnedOff");
                self.detail.controller().toast(&msg, false);
            }
            Err(f) => self.detail.controller().toast(&f.message, true),
        }
        self.render();
    }

    /// Resultado de [`FriendsActions::read_link`]. Solo suma: el fin de la
    /// publicación llega con `LanLinkEnded` o al cerrarse el juego, y así una
    /// lectura que salió antes que un `LanLink` no lo borra. Si entre el pedido
    /// y la respuesta llegó un `LanLink` o un `LanLinkEnded` (otro `epoch`), la
    /// lectura es vieja y no trae de vuelta un link que ya terminó.
    pub fn link_read(&self, instance: &str, epoch: u64, result: Result<Option<String>, Failure>) {
        match result {
            Ok(Some(domain)) => {
                if running(self.phase(instance)) && epoch == self.epoch(instance) {
                    self.links.borrow_mut().insert(instance.to_owned(), domain);
                    self.render();
                }
            }
            Ok(None) => {}
            Err(f) => {
                tracing::debug!(instance, error = %f.detail, "no se pudo leer el link de e4mc")
            }
        }
    }

    /// Un evento del núcleo (ya en el hilo de la UI).
    pub fn on_event(&self, e: &Event) {
        match e {
            Event::LanLink {
                instance_id,
                domain,
                ..
            } => {
                self.bump(instance_id);
                self.links
                    .borrow_mut()
                    .insert(instance_id.clone(), domain.clone());
            }
            Event::LanLinkEnded { instance_id, .. } => {
                self.bump(instance_id);
                self.links.borrow_mut().remove(instance_id);
            }
            Event::GameExited { instance_id, .. } | Event::GameCrashed { instance_id, .. } => {
                self.links.borrow_mut().remove(instance_id);
            }
            _ => return,
        }
        self.render();
    }

    fn bump(&self, instance: &str) {
        *self
            .epochs
            .borrow_mut()
            .entry(instance.to_owned())
            .or_default() += 1;
    }
}

/// [`FriendsActions`] contra el núcleo.
pub struct CoreFriends(pub Backend);

/// Estado de e4mc: activo, o si no, un `lan_setup` de prueba dice si hay build
/// (sin red se da por bueno: «Preparar» dirá el fallo).
pub async fn check_in_core(core: &lcore::Core, instance: &str) -> lcore::Result<Check> {
    if core.lan_status(instance).await?.enabled {
        return Ok(Check::Enabled);
    }
    let opts = LanSetupOptions {
        switch_to_fabric: true,
        dry_run: true,
        backup_label: None,
    };
    match core.lan_setup(instance, opts).await {
        Ok(_) => Ok(Check::Missing),
        Err(e) => or_unsupported(e).or_else(|e| {
            tracing::debug!(instance, error = %e, "no se pudo saber si e4mc tiene build");
            Ok(Check::Missing)
        }),
    }
}

fn fail(f: &Friends, e: &lcore::Error) -> Failure {
    Failure::new(&f.lang(), e)
}

impl FriendsActions for CoreFriends {
    fn check(&self, instance: &str) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = check_in_core(&core, &id).await;
            post(move |f| f.checked(&id, r.map_err(|e| fail(f, &e))));
        });
    }

    fn setup(&self, instance: &str, switch_to_fabric: bool, backup_label: &str) {
        let (core, id, label) = (
            self.0.core.clone(),
            instance.to_owned(),
            backup_label.to_owned(),
        );
        self.0.rt.spawn(async move {
            let opts = LanSetupOptions {
                switch_to_fabric,
                dry_run: false,
                backup_label: Some(label),
            };
            let r = match core.lan_setup(&id, opts).await {
                Ok(s) => {
                    if s.switched_to_fabric {
                        // La lista también muestra el loader.
                        crate::create_instance::reload_instances(&core).await;
                    }
                    Ok(if s.status.enabled {
                        Check::Enabled
                    } else {
                        Check::Missing
                    })
                }
                Err(e) => or_unsupported(e),
            };
            post(move |f| f.set_up(&id, r.map_err(|e| fail(f, &e))));
        });
    }

    fn turn_off(&self, instance: &str) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = core.lan_off(&id).await.map(|s| {
                if s.enabled {
                    Check::Enabled
                } else {
                    Check::Missing
                }
            });
            post(move |f| f.turned_off(&id, r.map_err(|e| fail(f, &e))));
        });
    }

    fn read_link(&self, instance: &str, epoch: u64) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = core.lan_link(&id).await.map(|l| l.domain);
            post(move |f| f.link_read(&id, epoch, r.map_err(|e| fail(f, &e))));
        });
    }

    fn copy(&self, text: &str) -> bool {
        crate::clipboard::copy_text(text)
    }
}

impl FriendsActions for crate::fixtures::Recorder {
    fn check(&self, instance: &str) {
        self.push(format!("lan-status {instance}"));
    }
    fn setup(&self, instance: &str, switch_to_fabric: bool, backup_label: &str) {
        self.push(format!(
            "lan-setup {instance} switch={switch_to_fabric} {backup_label}"
        ));
    }
    fn turn_off(&self, instance: &str) {
        self.push(format!("lan-off {instance}"));
    }
    fn read_link(&self, instance: &str, _epoch: u64) {
        self.push(format!("lan-link {instance}"));
    }
    fn copy(&self, text: &str) -> bool {
        self.push(format!("copy {text}"));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pestana_solo_donde_e4mc_puede_ir() {
        for l in ["vanilla", "fabric", "quilt", "forge", "neoforge"] {
            assert!(available(l), "{l}");
        }
        for l in ["bedrock", "horizon", "labymod", "custom", "otro"] {
            assert!(!available(l), "{l}");
        }
    }

    #[test]
    fn estados_de_la_tabla() {
        let missing = Some(&Check::Missing);
        let on = Some(&Check::Enabled);
        let none = Some(&Check::Unsupported {
            loader: "forge".into(),
            mc: "1.21.1".into(),
        });
        assert_eq!(view(None, false, Phase::Idle, false), FriendsView::Loading);
        assert_eq!(view(missing, false, Phase::Idle, false), FriendsView::Setup);
        assert_eq!(
            view(missing, true, Phase::Idle, false),
            FriendsView::Vanilla
        );
        assert_eq!(
            view(none, false, Phase::Idle, false),
            FriendsView::Unsupported
        );
        assert_eq!(view(on, false, Phase::Idle, false), FriendsView::Ready);
        assert_eq!(view(on, false, Phase::Preparing, false), FriendsView::Ready);
        assert_eq!(
            view(on, false, Phase::Starting, false),
            FriendsView::Waiting
        );
        assert_eq!(view(on, false, Phase::Running, false), FriendsView::Waiting);
        assert_eq!(view(on, false, Phase::Running, true), FriendsView::Link);
        // El link manda aunque e4mc aún no se haya comprobado.
        assert_eq!(view(None, false, Phase::Running, true), FriendsView::Link);
    }

    #[test]
    fn sin_build_es_un_estado_y_lo_demas_un_fallo() {
        let e = lcore::Error::LanUnsupported {
            loader: "forge".into(),
            mc: "1.21.1".into(),
            dependency: None,
        };
        assert_eq!(
            or_unsupported(e).unwrap(),
            Check::Unsupported {
                loader: "forge".into(),
                mc: "1.21.1".into()
            }
        );
        assert!(or_unsupported(lcore::Error::Offline { url: "x".into() }).is_err());
    }
}
