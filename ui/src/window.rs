//! Ventana sin marco, bandeja y cierre según `close_behavior`
//! (app_shell.dart, tray_controller.dart, core/window.dart).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lcore::settings::CloseBehavior;
use slint::ComponentHandle;

use crate::appearance::Appearance;
use crate::backend::Backend;
use crate::{MainWindow, ResizeEdge, ShardTray};

/// Nombre de la ventana para el compositor (`app_id` en Wayland, `WM_CLASS` en
/// X11), el `.desktop` del AppImage, el `Icon=` del autoarranque y el
/// `CFBundleIdentifier` de macOS: todos deben ser este.
pub const APP_ID: &str = "dev.shard.Shard";

/// ¿Arranca con la ventana oculta en la bandeja? Con `--background`, sin el
/// asistente de primer arranque pendiente y solo si hay bandeja (si no, no
/// habría forma de volver). `tray` solo se consulta cuando hace falta: en
/// Linux es una llamada al bus de sesión.
pub fn start_hidden(background: bool, first_run: bool, tray: impl FnOnce() -> bool) -> bool {
    background && !first_run && tray()
}

/// Lo que `pause_background` hace con un evento de winit: `Focused` y
/// `Occluded` van al fondo animado, y el ratón, la rueda, el teclado y el
/// tacto cuentan como entrada (sin ella el fondo se pausa a los 60 s); el
/// resto no lo toca. En macOS el valor
/// de `Focused` puede mentir (winit#4371): manda lo que dice la ventana
/// (`has_focus`, que solo se consulta ahí y solo con `Focused`), y si no
/// contesta, el del evento. Slint pregunta igual.
pub fn apply_window_event(
    a: &Rc<Appearance>,
    ev: &slint::winit_030::winit::event::WindowEvent,
    has_focus: impl FnOnce() -> Option<bool>,
) {
    use slint::winit_030::winit::event::WindowEvent as Ev;
    match ev {
        Ev::Focused(f) => {
            let f = if cfg!(target_os = "macos") {
                has_focus().unwrap_or(*f)
            } else {
                *f
            };
            a.set_focused(f);
        }
        Ev::Occluded(o) => a.set_occluded(*o),
        Ev::CursorMoved { .. }
        | Ev::CursorEntered { .. }
        | Ev::MouseInput { .. }
        | Ev::MouseWheel { .. }
        | Ev::KeyboardInput { .. }
        | Ev::Touch(_)
        | Ev::Ime(_) => a.input(),
        _ => {}
    }
}

/// Aviso al ocultarse en la bandeja (`false`) y al volver (`true`).
type Shown = RefCell<Option<Box<dyn Fn(bool)>>>;

pub struct Shell {
    ui: slint::Weak<MainWindow>,
    tray: RefCell<Option<ShardTray>>,
    close: Cell<CloseBehavior>,
    backend: Option<Backend>,
    shown: Rc<Shown>,
}

impl Shell {
    pub fn new(ui: &MainWindow, close: CloseBehavior, backend: Option<Backend>) -> Rc<Self> {
        let shell = Rc::new(Self {
            ui: ui.as_weak(),
            tray: RefCell::default(),
            close: Cell::new(close),
            backend,
            shown: Rc::default(),
        });
        let weak = ui.as_weak();
        ui.on_minimize(move || {
            if let Some(u) = weak.upgrade() {
                u.window().set_minimized(true);
            }
        });
        let weak = ui.as_weak();
        ui.on_toggle_max(move || {
            if let Some(u) = weak.upgrade() {
                let max = !u.window().is_maximized();
                u.window().set_maximized(max);
                u.set_is_maximized(max);
            }
        });
        let s = Rc::downgrade(&shell);
        ui.on_close_requested(move || {
            if let Some(s) = s.upgrade() {
                s.request_close();
            }
        });
        let s = Rc::downgrade(&shell);
        ui.on_close_chosen(move |quit, remember| {
            if let Some(s) = s.upgrade() {
                s.chosen(quit, remember);
            }
        });
        let weak = ui.as_weak();
        ui.on_resize_start(move |edge| {
            if let Some(u) = weak.upgrade() {
                drag_resize(&u, edge);
            }
        });
        // El cierre del sistema (Alt+F4, botón del gestor) pasa por lo mismo.
        let s = Rc::downgrade(&shell);
        ui.window().on_close_requested(move || {
            if let Some(s) = s.upgrade() {
                s.request_close();
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
        if close == CloseBehavior::Tray {
            shell.ensure_tray();
        }
        shell
    }

    /// La ventana se oculta en la bandeja o vuelve de ella.
    pub fn on_shown(&self, f: impl Fn(bool) + 'static) {
        *self.shown.borrow_mut() = Some(Box::new(f));
    }

    /// El fondo animado se queda quieto con la ventana oculta en la
    /// bandeja, sin foco (minimizada, detrás del juego) o tapada.
    pub fn pause_background(&self, appearance: &Rc<Appearance>) {
        use slint::winit_030::{EventResult, WinitWindowAccessor};
        let a = Rc::downgrade(appearance);
        self.on_shown(move |shown| {
            if let Some(a) = a.upgrade() {
                a.set_hidden(!shown);
            }
        });
        let Some(ui) = self.ui.upgrade() else { return };
        let a = Rc::downgrade(appearance);
        ui.window().on_winit_window_event(move |w, ev| {
            if let Some(a) = a.upgrade() {
                apply_window_event(&a, ev, || w.with_winit_window(|w| w.has_focus()));
            }
            EventResult::Propagate
        });
    }

    /// Ajustes cambió «al cerrar la ventana».
    pub fn set_close_behavior(&self, close: CloseBehavior) {
        self.close.set(close);
        if close == CloseBehavior::Tray {
            self.ensure_tray();
        }
    }

    fn request_close(&self) {
        match self.close.get() {
            CloseBehavior::Quit => quit(),
            CloseBehavior::Tray => self.to_background(),
            CloseBehavior::Ask => {
                if let Some(u) = self.ui.upgrade() {
                    u.set_close_dialog_open(true);
                }
            }
        }
    }

    fn chosen(&self, quit_app: bool, remember: bool) {
        if remember {
            let behavior = if quit_app {
                CloseBehavior::Quit
            } else {
                CloseBehavior::Tray
            };
            self.close.set(behavior);
            // Con Ajustes cargado la elección pasa por su guardado: así se ve
            // al momento y un guardado suyo en vuelo no la deshace.
            let handled = Cell::new(false);
            crate::settings::with(|s| handled.set(s.remember_close(behavior)));
            if !handled.get()
                && let Some(b) = &self.backend
            {
                let core = b.core.clone();
                b.rt.spawn(async move {
                    if let Err(e) = core.update_settings(|s| s.close_behavior = behavior).await {
                        tracing::warn!(error = %e, "no se pudo guardar close_behavior");
                    }
                });
            }
        }
        if quit_app {
            quit()
        } else {
            self.to_background()
        }
    }

    /// Oculta la ventana dejando el icono en la bandeja. Sin bandeja en el
    /// sistema solo minimiza, como Flutter (`toBackground`): si no, la
    /// ventana quedaría oculta sin forma de volver.
    pub fn to_background(&self) {
        let Some(u) = self.ui.upgrade() else { return };
        if !tray_host_available() {
            tracing::info!("sin bandeja en el sistema: se minimiza");
            u.window().set_minimized(true);
            return;
        }
        self.ensure_tray();
        if let Err(e) = u.hide() {
            tracing::warn!(error = %e, "no se pudo ocultar la ventana");
            return;
        }
        notify(&self.shown, false);
    }

    pub fn ensure_tray(&self) {
        if self.tray.borrow().is_some() {
            return;
        }
        let tray = match ShardTray::new() {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(error = %e, "sin bandeja");
                return;
            }
        };
        let weak = self.ui.clone();
        let shown = self.shown.clone();
        tray.on_open(move || {
            if let Some(u) = weak.upgrade()
                && u.show().is_ok()
            {
                notify(&shown, true);
            }
        });
        tray.on_quit(quit);
        tray.on_play_last(|| {
            crate::backend::with_controller(|c| {
                let first = c.model.borrow().all.first().map(|r| r.id.clone());
                if let Some(id) = first {
                    c.play(&id);
                }
            });
        });
        *self.tray.borrow_mut() = Some(tray);
    }

    /// Nombre de la última instancia para «Jugar …» del menú.
    pub fn set_tray_last(&self, name: &str) {
        if let Some(t) = self.tray.borrow().as_ref() {
            t.set_last_instance(name.into());
        }
    }
}

fn notify(shown: &Shown, visible: bool) {
    if let Some(f) = shown.borrow().as_ref() {
        f(visible);
    }
}

/// ¿Hay quien pinte el icono de la bandeja? En Linux, un
/// `StatusNotifierWatcher` en el bus de sesión (waybar, Noctalia, KDE,
/// GNOME con AppIndicator…). Windows y macOS siempre tienen bandeja.
/// `SHARD_TRAY=0|1` lo fuerza (tests, entornos raros).
pub fn tray_host_available() -> bool {
    match std::env::var("SHARD_TRAY").as_deref() {
        Ok("0") => return false,
        Ok("1") => return true,
        _ => {}
    }
    #[cfg(target_os = "linux")]
    {
        let has_watcher = || -> zbus::Result<bool> {
            let conn = zbus::blocking::Connection::session()?;
            let dbus = zbus::blocking::fdo::DBusProxy::new(&conn)?;
            Ok(dbus.name_has_owner("org.kde.StatusNotifierWatcher".try_into()?)?)
        };
        has_watcher().unwrap_or_else(|e| {
            tracing::info!(error = %e, "sin bus de sesión");
            false
        })
    }
    #[cfg(not(target_os = "linux"))]
    true
}

/// Redimensionar desde un borde: lo hace el sistema (winit
/// `drag_resize_window`), sin marco no hay bordes propios.
fn drag_resize(ui: &MainWindow, edge: ResizeEdge) {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::window::ResizeDirection as D;
    let dir = match edge {
        ResizeEdge::N => D::North,
        ResizeEdge::S => D::South,
        ResizeEdge::E => D::East,
        ResizeEdge::W => D::West,
        ResizeEdge::Ne => D::NorthEast,
        ResizeEdge::Nw => D::NorthWest,
        ResizeEdge::Se => D::SouthEast,
        ResizeEdge::Sw => D::SouthWest,
    };
    ui.window().with_winit_window(|w| {
        if let Err(e) = w.drag_resize_window(dir) {
            tracing::debug!(error = %e, "no se pudo redimensionar desde el borde");
        }
    });
}

pub fn quit() {
    if let Err(e) = slint::quit_event_loop() {
        tracing::warn!(error = %e, "no se pudo salir del bucle de eventos");
    }
}
