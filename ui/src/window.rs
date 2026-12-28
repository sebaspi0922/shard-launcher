//! Frameless window, tray and close according to `close_behavior` (app_shell.dart,
//! tray_controller.dart, core/window.dart).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use lcore::settings::CloseBehavior;
use slint::ComponentHandle;
use slint::winit_030::winit::keyboard::ModifiersState;

use crate::appearance::Appearance;
use crate::backend::{Backend, Saving};
use crate::{MainWindow, ResizeEdge, ShardTray};

/// Window name for the compositor (`app_id` on Wayland, `WM_CLASS` on X11), the AppImage
/// `.desktop`, the autostart `Icon=` and the macOS `CFBundleIdentifier`: all must be this.
pub const APP_ID: &str = "dev.shard.Shard";

/// Does it start with the window hidden in the tray? With `--background`, without the
/// first-start wizard pending and only if there is a tray (otherwise there would be no way
/// back). `tray` is only queried when needed: on Linux it is a call to the session bus.
pub fn start_hidden(background: bool, first_run: bool, tray: impl FnOnce() -> bool) -> bool {
    background && !first_run && tray()
}

/// What `pause_background` does with a winit event: `Focused` and `Occluded` go to the
/// animated background, and the mouse, the wheel, the keyboard and touch count as input
/// (without it the background pauses after 60 s); the rest it does not touch. On macOS the
/// value of `Focused` can lie (winit#4371): what the window says wins (`has_focus`, which is
/// only queried there and only with `Focused`), and if it does not answer, the event's. Slint
/// asks the same way.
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

/// The person comes back to the window: meanwhile the hours have passed, a server may have started
/// or closed and a terminal may have changed the active account or the instance of the open page.
pub fn came_back() {
    crate::backend::post(|c| c.came_back());
    crate::accounts::post(|a| a.reload());
    crate::instance::post(|d| d.reload());
    crate::bedrock_content::post(|c| c.came_back());
}

/// X11: takes over the change of the system scale, which winit 0.30 and Slint 1.19 turn into a
/// panic or into a window that grows on its own (see [`scale_changed`]). `false`: not for here.
fn x11_scale(window: &slint::Window, ev: &slint::winit_030::winit::event::WindowEvent) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::event::WindowEvent as Ev;
    let Ev::ScaleFactorChanged {
        scale_factor,
        inner_size_writer,
    } = ev
    else {
        return false;
    };
    let size = window.with_winit_window(|w| crate::fit::on_x11(w).then(|| w.inner_size()));
    let Some(Some(size)) = size else { return false };
    let told = crate::fit::TOLD.get();
    scale_changed(window, *scale_factor);
    if let Some(told) = told {
        // winit does not write down the new scale of an open window: it announces it again the
        // next time the window moves, and counts the next one from the old one.
        let size = crate::fit::grown(size, scale_factor / told);
        // It only fails if winit no longer waits for an answer.
        let _ = inner_size_writer.clone().request_inner_size(size);
    }
    // winit sets the minimum from the change, as if it always came from 100 %.
    window.with_winit_window(crate::fit::rescaled);
    true
}

/// Moves Slint to a new system scale, if it is not the last one it was told of.
///
/// Slint by itself keeps the logical size until the new physical one arrives, and a frame
/// painted in between does not fit in its buffer: the software renderer panics. Here the size
/// that stays is the physical one, as in `Appearance::rescale`.
pub fn scale_changed(window: &slint::Window, scale: f64) {
    use slint::platform::WindowEvent;
    if crate::fit::TOLD.replace(Some(scale)) == Some(scale) {
        return;
    }
    // With this variable Slint does not follow the system.
    if std::env::var_os("SLINT_SCALE_FACTOR").is_none() {
        let scale_factor = scale as f32;
        let size = window.size().to_logical(scale_factor);
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        window.dispatch_event(WindowEvent::Resized { size });
        // `Appearance::rescale` moves it on to the total scale before the next frame. One at this
        // scale stays under it in a maximized window, where no resize repaints everything.
        slint::platform::update_timers_and_animations();
    }
}

/// Notice when hiding in the tray (`false`) and when coming back (`true`).
pub type Shown = RefCell<Option<Box<dyn Fn(bool)>>>;

pub struct Shell {
    ui: slint::Weak<MainWindow>,
    tray: RefCell<Option<ShardTray>>,
    /// Name of the last instance, also while there is no icon.
    tray_last: RefCell<slint::SharedString>,
    close: Cell<CloseBehavior>,
    backend: Option<Backend>,
    shown: Rc<Shown>,
    #[cfg(target_os = "macos")]
    end: Rc<End>,
}

/// What is left to do when the system ends the process ([`Shell::on_end`]).
#[cfg(target_os = "macos")]
type End = RefCell<Option<Box<dyn FnOnce()>>>;

impl Shell {
    pub fn new(ui: &MainWindow, close: CloseBehavior, backend: Option<Backend>) -> Rc<Self> {
        let shell = Rc::new(Self {
            ui: ui.as_weak(),
            tray: RefCell::default(),
            tray_last: RefCell::default(),
            close: Cell::new(close),
            backend,
            shown: Rc::default(),
            #[cfg(target_os = "macos")]
            end: Rc::default(),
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
                // The system keeps the mouse and Slint may never see the release: without this,
                // the edge would take the next click. Not from inside the press itself.
                let weak = u.as_weak();
                slint::Timer::single_shot(Duration::ZERO, move || {
                    if let Some(u) = weak.upgrade() {
                        let gone = slint::platform::WindowEvent::PointerExited;
                        u.window().dispatch_event(gone);
                    }
                });
            }
        });
        // The system close (Alt+F4, window manager button) goes through the same path.
        let s = Rc::downgrade(&shell);
        ui.window().on_close_requested(move || {
            if let Some(s) = s.upgrade() {
                s.request_close();
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
        #[cfg(target_os = "macos")]
        {
            let (weak, shown, end) = (ui.as_weak(), shell.shown.clone(), shell.end.clone());
            crate::terminate::on_terminate(move || {
                may_terminate(weak.upgrade().as_ref(), &shown, &end)
            });
            let (weak, shown) = (ui.as_weak(), shell.shown.clone());
            crate::terminate::on_reopen(move || {
                if let Some(u) = weak.upgrade() {
                    bring_to_front(&u, &shown);
                }
            });
        }
        shell
    }

    /// When macOS quits the app, the end of `main` does not run: `f` does the part that cannot be
    /// skipped.
    #[cfg(target_os = "macos")]
    pub fn on_end(&self, f: impl FnOnce() + 'static) {
        *self.end.borrow_mut() = Some(Box::new(f));
    }

    /// The window hides in the tray or comes back from it.
    pub fn on_shown(&self, f: impl Fn(bool) + 'static) {
        *self.shown.borrow_mut() = Some(Box::new(f));
    }

    /// The animated background stays still with the window hidden in the tray, without focus
    /// (minimized, behind the game) or covered. A window has a single hook for the winit
    /// events, so this one also deals with [`x11_scale`].
    pub fn pause_background(&self, appearance: &Rc<Appearance>) {
        use slint::winit_030::winit::event::WindowEvent as Ev;
        use slint::winit_030::{EventResult, WinitWindowAccessor};
        let a = Rc::downgrade(appearance);
        self.on_shown(move |shown| {
            if let Some(a) = a.upgrade() {
                a.set_hidden(!shown);
            }
        });
        let Some(ui) = self.ui.upgrade() else { return };
        let a = Rc::downgrade(appearance);
        let mods = Cell::new(ModifiersState::empty());
        ui.window().on_winit_window_event(move |w, ev| {
            if x11_scale(w, ev) {
                return EventResult::PreventDefault;
            }
            if matches!(ev, Ev::Focused(true)) {
                crate::fit::focused(w);
                came_back();
            }
            if let Some(a) = a.upgrade() {
                apply_window_event(&a, ev, || w.with_winit_window(|w| w.has_focus()));
            }
            // Ctrl+Cmd+F: fullscreen in its own Space. AppKit only gives it to apps with a
            // View menu, and winit's menu has none.
            match ev {
                Ev::ModifiersChanged(m) => mods.set(m.state()),
                Ev::KeyboardInput { event, .. }
                    if native_frame()
                        && is_fullscreen_shortcut(
                            mods.get(),
                            event.state.is_pressed(),
                            event.repeat,
                            event.physical_key,
                        ) =>
                {
                    w.set_fullscreen(!w.is_fullscreen());
                    return EventResult::PreventDefault;
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    /// Settings changed "on window close".
    pub fn set_close_behavior(&self, close: CloseBehavior) {
        self.close.set(close);
        self.start_tray();
    }

    fn request_close(&self) {
        match self.close.get() {
            CloseBehavior::Quit if !self.ui.upgrade().is_some_and(|u| u.get_busy()) => quit(),
            CloseBehavior::Tray => self.to_background(),
            // Quitting would cut the modpack being installed, or the import: it asks first.
            CloseBehavior::Ask | CloseBehavior::Quit => {
                if let Some(u) = self.ui.upgrade() {
                    ask_to_close(&u, &self.shown);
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
            // With Settings loaded the choice goes through its save: this way it is seen right away
            // and a save of its own in flight does not undo it.
            let handled = Cell::new(false);
            crate::settings::with(|s| handled.set(s.remember_close(behavior)));
            if !handled.get()
                && let Some(b) = &self.backend
            {
                let core = b.core.clone();
                let saving = Saving::start();
                b.rt.spawn(async move {
                    let _saving = saving;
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

    /// Hides the window leaving the icon in the tray. Without a tray on the system it only
    /// minimizes, like Flutter (`toBackground`): otherwise the window would stay hidden with no
    /// way back.
    pub fn to_background(&self) {
        let Some(u) = self.ui.upgrade() else { return };
        if !tray_host_available() {
            tracing::info!("sin bandeja en el sistema: se minimiza");
            u.window().set_minimized(true);
            return;
        }
        self.ensure_tray();
        if let Err(e) = crate::fit::hide(&u) {
            tracing::warn!(error = %e, "no se pudo ocultar la ventana");
            return;
        }
        notify(&self.shown, false);
    }

    /// The icon goes in the tray if closing the window hides it there. `main` calls it after the
    /// first frame.
    pub fn start_tray(&self) {
        if self.close.get() == CloseBehavior::Tray {
            self.ensure_tray();
        }
    }

    fn ensure_tray(&self) {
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
            if let Some(u) = weak.upgrade() {
                bring_to_front(&u, &shown);
            }
        });
        let weak = self.ui.clone();
        let shown = self.shown.clone();
        tray.on_quit(move || quit_from_tray(weak.upgrade().as_ref(), &shown));
        let weak = self.ui.clone();
        let shown = self.shown.clone();
        tray.on_play_last(move || {
            let (weak, shown) = (weak.clone(), shown.clone());
            crate::backend::with_controller(|c| {
                let first = c.model.borrow().all.first().map(|r| r.id.clone());
                if let Some(id) = first {
                    // The menu says «Jugar», also after an error: not «Reintentar».
                    c.model.borrow_mut().launches.dismiss(&id);
                    c.play_from_tray(&id, move || {
                        if let Some(u) = weak.upgrade() {
                            bring_to_front(&u, &shown);
                        }
                    });
                }
            });
        });
        tray.set_last_instance(self.tray_last.borrow().clone());
        *self.tray.borrow_mut() = Some(tray);
    }

    /// Name of the last instance for the menu's «Jugar …».
    pub fn set_tray_last(&self, name: &str) {
        // The menu of the system takes a single one of these as the mark of the shortcut.
        let name: slint::SharedString = if cfg!(target_os = "linux") {
            let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
            linux_menu_text(name, &desktop).into()
        } else if cfg!(windows) {
            name.replace('&', "&&").into()
        } else {
            name.into()
        };
        *self.tray_last.borrow_mut() = name.clone();
        if let Some(t) = self.tray.borrow().as_ref() {
            t.set_last_instance(name);
        }
    }
}

/// `name` with its `_` as the menu of the tray needs them to paint it whole. `desktop` is
/// `XDG_CURRENT_DESKTOP`.
fn linux_menu_text(name: &str, desktop: &str) -> String {
    // These two say GNOME as well, but their menu is not the one of GNOME Shell.
    let other = desktop.contains("Budgie") || desktop.contains("Flashback");
    if desktop.contains("GNOME") && !other {
        // Its AppIndicator extension only undoes the first one.
        name.replacen('_', "__", 1)
    } else {
        name.replace('_', "__")
    }
}

/// The system is about to end the process ([`crate::terminate`]): may it? While a modpack installs
/// or something is imported it asks first, like [`quit_from_tray`]; otherwise it closes as [`quit`]
/// and the end of `main` do.
#[cfg(target_os = "macos")]
fn may_terminate(ui: Option<&MainWindow>, shown: &Shown, end: &End) -> bool {
    match ui {
        Some(u) if u.get_busy() => {
            ask_to_close(u, shown);
            false
        }
        _ => {
            finish_saves();
            // The rest may take a while, as a backup does: without a window that does not answer.
            if let Some(Err(e)) = ui.map(ComponentHandle::hide) {
                tracing::warn!(error = %e, "could not hide the window");
            }
            if let Some(end) = end.take() {
                end();
            }
            true
        }
    }
}

/// «Salir» in the tray menu. While a modpack installs or something is imported it asks first, like
/// closing the window.
pub fn quit_from_tray(ui: Option<&MainWindow>, shown: &Shown) {
    match ui {
        Some(u) if u.get_busy() => ask_to_close(u, shown),
        _ => quit(),
    }
}

/// The close dialog, where it can be seen: from the tray or the taskbar the window can be
/// hidden, minimized or behind the game.
fn ask_to_close(ui: &MainWindow, shown: &Shown) {
    ui.set_close_dialog_open(true);
    bring_to_front(ui, shown);
}

/// Shows the window over the others, whether it was hidden, minimized or covered.
fn bring_to_front(ui: &MainWindow, shown: &Shown) {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // On Wayland an app can neither restore nor raise its window, but a new one comes to the
    // front: hiding and showing it makes it again, as when it comes back from the tray.
    let stuck = ui.window().with_winit_window(|w| {
        let wayland = w
            .window_handle()
            .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)));
        wayland && !w.has_focus()
    });
    if stuck == Some(true)
        && let Err(e) = ui.hide()
    {
        tracing::warn!(error = %e, "could not hide the window");
    }
    if let Err(e) = crate::fit::reopen(ui) {
        tracing::warn!(error = %e, "could not show the window");
        return;
    }
    ui.window().with_winit_window(|w| {
        // Slint shows a window only once until it is hidden, and it does not know that macOS took
        // it out of sight with the whole app (Cmd+H).
        if cfg!(target_os = "macos") {
            w.set_visible(true);
        }
        w.focus_window();
    });
    notify(shown, true);
}

fn notify(shown: &Shown, visible: bool) {
    if let Some(f) = shown.borrow().as_ref() {
        f(visible);
    }
}

/// Is there anything that paints the tray icon? On Linux, a `StatusNotifierWatcher` on the
/// session bus (waybar, Noctalia, KDE, GNOME with AppIndicator...). Windows and macOS always
/// have a tray. `SHARD_TRAY=0|1` forces it (tests, odd environments).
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

/// Resize from an edge: the system does it (winit `drag_resize_window`), without a frame
/// there are no edges of its own.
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

/// How long closing waits for what is being saved: a disk that does not answer must not leave the
/// window stuck.
const QUIT_WAIT: Duration = Duration::from_secs(2);

/// Closes the app, once what was just changed is on disk.
pub fn quit() {
    finish_saves();
    if let Err(e) = slint::quit_event_loop() {
        tracing::warn!(error = %e, "no se pudo salir del bucle de eventos");
    }
}

/// What was just changed goes to disk, or [`QUIT_WAIT`] passes.
fn finish_saves() {
    crate::settings::with(|s| s.finish());
    crate::backups::with(|b| b.flush());
    if !crate::backend::wait_saves(QUIT_WAIT) {
        tracing::warn!("closing without waiting any longer for the last changes to be saved");
    }
}

/// Is this key the macOS fullscreen shortcut (Ctrl+Cmd+F, pressed, not a repeat)?
pub fn is_fullscreen_shortcut(
    mods: ModifiersState,
    pressed: bool,
    repeat: bool,
    key: slint::winit_030::winit::keyboard::PhysicalKey,
) -> bool {
    use slint::winit_030::winit::keyboard::{KeyCode, PhysicalKey};
    pressed
        && !repeat
        && key == PhysicalKey::Code(KeyCode::KeyF)
        && mods.control_key()
        && mods.super_key()
        && !mods.alt_key()
        && !mods.shift_key()
}

/// Does the window keep the system frame? Only on macOS: the traffic lights, the green
/// button's fullscreen in its own Space and the system resize edges. Linux and Windows draw
/// Shard's own title bar and edges.
pub fn native_frame() -> bool {
    cfg!(target_os = "macos")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::{Actions, Controller};
    use crate::fixtures;
    use crate::launch::Failure;

    struct NoActions;

    impl Actions for NoActions {
        fn open_instance(&self, _: &str) {}
        fn play(&self, _: &str) {}
        fn new_instance(&self) {}
        fn show_trash(&self) {}
    }

    /// Without an event loop of its own (`threading: false`) it can live with the other test of
    /// the library that has a window: the platform belongs to the thread.
    fn window() -> MainWindow {
        slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
            i_slint_backend_testing::TestingBackendOptions {
                mock_time: true,
                threading: false,
                renderer_name: Some("software".into()),
            },
        )))
        .unwrap();
        MainWindow::new().unwrap()
    }

    /// The icon that appears when closing with «Dejar en segundo plano» has «Jugar …» too: the
    /// name arrived when there was no icon yet.
    #[test]
    fn a_late_tray_icon_offers_the_last_instance() {
        let ui = window();
        let shell = Shell::new(&ui, CloseBehavior::Ask, None);
        shell.set_tray_last("Survival con amigos");
        assert!(shell.tray.borrow().is_none());
        shell.ensure_tray();
        let tray = shell.tray.borrow();
        assert_eq!(
            tray.as_ref().unwrap().get_last_instance(),
            "Survival con amigos"
        );
    }

    /// In the menu of the tray a single `_` (Linux) or `&` (Windows) is not painted: it marks the
    /// letter that comes after as the shortcut. Doubled, it is painted once.
    #[test]
    fn the_tray_menu_paints_the_whole_name() {
        let ui = window();
        let shell = Shell::new(&ui, CloseBehavior::Ask, None);
        shell.ensure_tray();
        shell.set_tray_last("Tom & Ana_mods");
        let expected = if cfg!(target_os = "linux") {
            "Tom & Ana__mods"
        } else if cfg!(windows) {
            "Tom && Ana_mods"
        } else {
            "Tom & Ana_mods"
        };
        let tray = shell.tray.borrow();
        assert_eq!(tray.as_ref().unwrap().get_last_instance(), expected);
    }

    /// Most desktops take every `_` of the menu as a mark. The AppIndicator extension of GNOME
    /// Shell takes out one and paints the rest as they come.
    #[test]
    fn every_linux_desktop_paints_the_underscores_of_the_name() {
        // `gtk_label_set_text_with_mnemonic`
        let every = |text: &str| {
            let mut chars = text.chars();
            let mut painted = String::new();
            while let Some(c) = chars.next() {
                painted.extend(if c == '_' { chars.next() } else { Some(c) });
            }
            painted
        };
        // `label.replace(/_([^_])/, '$1')`
        let first = |text: &str| {
            let chars: Vec<char> = text.chars().collect();
            let mark = chars.windows(2).position(|w| w[0] == '_' && w[1] != '_');
            let painted = chars.iter().enumerate().filter(|(i, _)| Some(*i) != mark);
            painted.map(|(_, c)| c).collect()
        };
        for name in ["Pack", "a_b", "My_Cool_Pack_1", "a__b_c", "_a_", "__"] {
            for desktop in ["GNOME", "ubuntu:GNOME", "GNOME-Classic:GNOME"] {
                let text = format!("«{}»", linux_menu_text(name, desktop));
                let painted: String = first(&text);
                assert_eq!(painted, format!("«{name}»"), "{desktop}");
            }
            for desktop in ["", "KDE", "Budgie:GNOME", "GNOME-Flashback:GNOME"] {
                let text = format!("«{}»", linux_menu_text(name, desktop));
                assert_eq!(every(&text), format!("«{name}»"), "{desktop}");
            }
        }
    }

    /// Shard hidden in the tray, and «Jugar …» clicked there.
    fn playing_from_the_tray() -> (MainWindow, Rc<Controller>, Rc<Shell>, String) {
        let ui = window();
        let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
        ctl.set_instances(fixtures::sample_instances());
        crate::backend::install(ctl.clone());
        let shell = Shell::new(&ui, CloseBehavior::Tray, None);
        shell.start_tray();
        ui.show().unwrap();
        crate::fit::hide(&ui).unwrap();
        assert!(!ui.window().is_visible());

        shell.tray.borrow().as_ref().unwrap().invoke_play_last();
        let id = ctl.model.borrow().all[0].id.clone();
        assert_eq!(
            ctl.model.borrow().phase(&id),
            crate::instances::Phase::Preparing
        );
        (ui, ctl, shell, id)
    }

    fn failure() -> Failure {
        Failure::Launch {
            kind: "not_found".into(),
            cause: Some("account".into()),
            message: "account does not exist".into(),
        }
    }

    /// If the game does not start, the window comes back with the reason: on Home, or in a notice
    /// if another screen was open.
    #[test]
    fn a_failed_launch_from_the_tray_is_seen() {
        let (ui, ctl, _shell, id) = playing_from_the_tray();
        ctl.launch_done(&id, Err(failure()));
        i_slint_backend_testing::testing_backend::mock_elapsed_time(300);
        assert!(
            ui.window().is_visible(),
            "the launch failed and nothing says so"
        );
        assert!(!ui.get_toast_shown(), "Home already says it");

        ui.set_route(crate::Route::Settings);
        crate::fit::hide(&ui).unwrap();
        ctl.play_from_tray(&id, || {});
        ctl.launch_done(&id, Err(failure()));
        assert!(ui.get_toast_shown());
        let reason = ctl.launch_failure(&id).detail;
        assert!(ui.get_toast_message().ends_with(reason.as_str()));

        // Launched from the window, it does not come to the front on its own.
        crate::fit::hide(&ui).unwrap();
        ctl.play(&id);
        ctl.launch_done(&id, Err(failure()));
        assert!(!ui.window().is_visible());
    }

    /// Home shows the reason of the chosen instance only: for another one, it goes in a notice.
    #[test]
    fn a_failed_launch_from_the_tray_is_seen_with_another_instance_on_home() {
        let (ui, ctl, _shell, id) = playing_from_the_tray();
        let other = ctl.model.borrow().all[2].id.clone();
        ui.global::<crate::HomeState>()
            .invoke_select(other.as_str().into());
        ctl.launch_done(&id, Err(failure()));
        assert!(ui.window().is_visible());
        assert!(
            ui.get_toast_shown(),
            "the window came back and nothing says why the game did not start"
        );
        let reason = ctl.launch_failure(&id).detail;
        assert!(ui.get_toast_message().ends_with(reason.as_str()));
    }

    /// The notice of a Bedrock game that opened signed out of Xbox is seen too.
    #[test]
    fn a_signed_out_launch_from_the_tray_is_seen() {
        let (ui, ctl, _shell, id) = playing_from_the_tray();
        ctl.launch_done(&id, Ok(1));
        assert!(!ui.window().is_visible());
        ctl.on_event(&lcore::events::Event::BedrockSignIn {
            game_id: 1,
            instance_id: id,
            needed: true,
        });
        assert!(ui.window().is_visible());
        assert!(ui.get_toast_shown());
    }
}
