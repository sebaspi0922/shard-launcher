//! The window opens whole inside the screen: no bigger than the usable area of its monitor
//! (what the taskbar, the Dock or the menu bar leave free) and with no side out of it. A
//! window that already fits keeps its size and its place.

use std::cell::RefCell;

use slint::ComponentHandle;
use slint::winit_030::winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use slint::winit_030::winit::event_loop::ActiveEventLoop;
use slint::winit_030::winit::window::Window;
use slint::winit_030::{WinitWindowAccessor, invoke_from_active_event_loop};

use crate::MainWindow;

/// `preferred-width`, `min-width`... of `MainWindow`, at the system scale.
const SIZE: LogicalSize<f64> = LogicalSize::new(1120.0, 640.0);
const MIN: LogicalSize<f64> = LogicalSize::new(960.0, 600.0);

/// A window or the usable area of a monitor, in physical pixels of the whole desktop: with
/// several monitors `x` and `y` can be negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// `win` moved and shrunk just enough to be whole inside the area that holds most of it or,
/// if it is outside all of them (its monitor is gone), inside the nearest one.
pub fn fit(win: Rect, areas: &[Rect]) -> Rect {
    // Signed overlap of two stretches: negative, the gap between them.
    let shared = |a: i32, a_len: i32, b: i32, b_len: i32| {
        i64::from((a + a_len).min(b + b_len)) - i64::from(a.max(b))
    };
    let closeness = |a: &&Rect| {
        let w = shared(win.x, win.w, a.x, a.w);
        let h = shared(win.y, win.h, a.y, a.h);
        (w.max(0) * h.max(0), w.min(0) + h.min(0))
    };
    let Some(a) = areas.iter().max_by_key(closeness) else {
        return win;
    };
    let (w, h) = (win.w.min(a.w), win.h.min(a.h));
    Rect {
        x: win.x.clamp(a.x, a.x + a.w - w),
        y: win.y.clamp(a.y, a.y + a.h - h),
        w,
        h,
    }
}

/// The minimum size that leaves room for `size`: [`MIN`] at Slint's scale, or less if it is
/// bigger. In logical pixels of its monitor (`dpi`), so that it follows the scale of the next.
fn minimum(size: PhysicalSize<i32>, scale: f64, dpi: f64) -> LogicalSize<f64> {
    let min = MIN.to_physical::<i32>(scale);
    PhysicalSize::new(size.width.min(min.width), size.height.min(min.height)).to_logical(dpi)
}

/// The last fit: to which areas and at which scale, the size asked for and the one it got.
struct Fitted {
    areas: Vec<Rect>,
    dpi: f64,
    asked: LogicalSize<f64>,
    got: PhysicalSize<i32>,
}

thread_local! {
    static FITTED: RefCell<Option<Fitted>> = const { RefCell::new(None) };
}

/// Opens the window: it is fitted while still hidden and only then shown, so nothing jumps.
/// With `show` false (it starts in the tray) it stays hidden, ready for [`reopen`].
pub fn open(ui: &MainWindow, show: bool) -> Result<(), slint::EventLoopError> {
    let weak = ui.as_weak();
    invoke_from_active_event_loop(move |event_loop| {
        let Some(ui) = weak.upgrade() else { return };
        // Wayland has no hidden windows: there it exists only once it is shown.
        if is_wayland(event_loop) {
            if show {
                show_window(&ui);
                fit_when_made(&ui);
            }
            return;
        }
        spawn(async move {
            // The winit window is not kept: a reference to it would stop it from hiding.
            if ui.window().winit_window().await.is_err() {
                return;
            }
            fit_window(&ui, preferred);
            if show {
                // The new size arrives as an event: the first frame is painted after it.
                tokio::task::yield_now().await;
                show_window(&ui);
            }
        });
    })
}

/// Shows the window again when it comes back from the tray. If it was hidden and the monitors
/// are no longer the ones it was fitted to, it is fitted again, from its size or, if nobody
/// has changed it since, from the one asked for then.
pub fn reopen(ui: &MainWindow) -> Result<(), slint::PlatformError> {
    let window = ui.window();
    // `None` while it is where the user wants it: it can be seen, or it is maximized.
    let asked = window.with_winit_window(|w| {
        let hidden = w.is_visible() == Some(false) && w.is_minimized() != Some(true);
        if !hidden || w.is_maximized() {
            return None;
        }
        FITTED.with_borrow(|last| {
            let last = last.as_ref()?;
            let (dpi, now) = (w.scale_factor(), w.inner_size().cast::<i32>());
            let same = last.dpi == dpi && last.areas == usable_areas(w);
            let asked = if last.got == now {
                last.asked
            } else {
                now.to_logical(dpi)
            };
            Some((asked, dpi, same))
        })
    });
    match asked {
        // On Wayland showing it makes a new one.
        None => {
            fit_when_made(ui);
            ui.show()
        }
        Some(None) => ui.show(),
        Some(Some((asked, dpi, same))) => {
            let size = |w: &Window| asked.to_physical(w.scale_factor());
            if !same {
                fit_window(ui, size);
            }
            ui.show()?;
            // Windows only tells a window that its scale changed when it shows it, and then
            // winit scales the size it already had.
            if window.with_winit_window(|w| w.scale_factor() != dpi) == Some(true) {
                fit_window(ui, size);
            }
            Ok(())
        }
    }
}

/// Fits a Wayland window as soon as it exists, before its first frame. Slint gives each new
/// one the preferred size, whatever the last one had, unless the compositor sets it.
fn fit_when_made(ui: &MainWindow) {
    let ui = ui.clone_strong();
    spawn(async move {
        if ui.window().winit_window().await.is_ok() {
            fit_window(&ui, preferred);
        }
    });
}

fn spawn(task: impl Future<Output = ()> + 'static) {
    if let Err(e) = slint::spawn_local(task) {
        tracing::error!(error = %e, "could not fit the window");
    }
}

fn is_wayland(_event_loop: &ActiveEventLoop) -> bool {
    #[cfg(target_os = "linux")]
    {
        use slint::winit_030::winit::platform::wayland::ActiveEventLoopExtWayland;
        _event_loop.is_wayland()
    }
    #[cfg(not(target_os = "linux"))]
    false
}

fn show_window(ui: &MainWindow) {
    if let Err(e) = ui.show() {
        tracing::error!(error = %e, "could not show the window");
    }
}

/// The scale Slint counts at: the monitor's, unless this variable sets another.
fn slint_scale(w: &Window) -> f64 {
    let forced = std::env::var("SLINT_SCALE_FACTOR").ok();
    let forced = forced.and_then(|v| v.parse().ok()).filter(|f| *f > 0.0);
    forced.unwrap_or(w.scale_factor())
}

/// The size Slint gives to a window that is shown as it is created, and only to that one.
fn preferred(w: &Window) -> PhysicalSize<i32> {
    SIZE.to_physical(slint_scale(w))
}

/// Applies [`fit`] to the window, with the size `asked` for.
fn fit_window(ui: &MainWindow, asked: impl FnOnce(&Window) -> PhysicalSize<i32>) {
    let fitted = ui.window().with_winit_window(|w| {
        let areas = usable_areas(w);
        let (at, frame) = place(w, &areas)?;
        let (dpi, inner) = (w.scale_factor(), w.inner_size().cast::<i32>());
        let asked = asked(w);
        let win = Rect {
            x: at.x,
            y: at.y,
            w: asked.width + frame.width,
            h: asked.height + frame.height,
        };
        let new = fit(win, &areas);
        tracing::debug!(?win, ?new, ?areas, dpi, "window fit");
        let got = PhysicalSize::new(new.w - frame.width, new.h - frame.height);
        w.set_min_inner_size(Some(minimum(got, slint_scale(w), dpi)));
        let asked = asked.to_logical(dpi);
        FITTED.set(Some(Fitted {
            areas,
            dpi,
            asked,
            got,
        }));
        // On Linux the place is not Shard's to choose.
        let at = (new != win && !cfg!(target_os = "linux")).then_some(new);
        Some(((got != inner).then_some(got), at))
    });
    let Some(Some((size, at))) = fitted else {
        return;
    };
    if let Some(size) = size {
        let size = slint::PhysicalSize::new(size.width as u32, size.height as u32);
        ui.window().set_size(size);
    }
    if let Some(at) = at {
        ui.window()
            .set_position(slint::PhysicalPosition::new(at.x, at.y));
    }
}

/// Where the window is and what its frame adds to its size. On Linux the compositor or the
/// window manager places it later: it counts as being in the corner of its monitor.
fn place(w: &Window, areas: &[Rect]) -> Option<(PhysicalPosition<i32>, PhysicalSize<i32>)> {
    if cfg!(target_os = "linux") {
        let corner = areas.first().map_or((0, 0), |a| (a.x, a.y));
        return Some((corner.into(), PhysicalSize::new(0, 0)));
    }
    let (inner, outer) = (w.inner_size().cast::<i32>(), w.outer_size().cast::<i32>());
    let frame = PhysicalSize::new(outer.width - inner.width, outer.height - inner.height);
    Some((w.outer_position().ok()?, frame))
}

/// The usable area of every monitor.
#[cfg(windows)]
fn usable_areas(w: &Window) -> Vec<Rect> {
    use slint::winit_030::winit::platform::windows::MonitorHandleExtWindows;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    let area = |hmonitor: isize| {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` lives through the call and carries its size; an unplugged monitor
        // only makes it return 0.
        let ok = unsafe { GetMonitorInfoW(hmonitor as _, &mut info) } != 0;
        let r = info.rcWork;
        ok.then_some(Rect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        })
    };
    w.available_monitors()
        .filter_map(|m| area(m.hmonitor()))
        .collect()
}

/// The usable area of every monitor, at the scale of the window (like winit's positions).
#[cfg(target_os = "macos")]
fn usable_areas(w: &Window) -> Vec<Rect> {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = objc2_app_kit::NSScreen::screens(mtm).to_vec();
    // AppKit measures up from the bottom of the first screen; winit, down from its top.
    let top = screens.first().map_or(0.0, |s| s.frame().size.height);
    let px = |v: f64| (v * w.scale_factor()).round() as i32;
    screens
        .iter()
        .map(|s| {
            let f = s.visibleFrame();
            Rect {
                x: px(f.origin.x),
                y: px(top - f.origin.y - f.size.height),
                w: px(f.size.width),
                h: px(f.size.height),
            }
        })
        .collect()
}

/// The usable area of the monitor where it opens. On X11, the one winit takes its scale from
/// (at first, the one with the pointer) if it is still there.
#[cfg(target_os = "linux")]
fn usable_areas(w: &Window) -> Vec<Rect> {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let wayland = w
        .window_handle()
        .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)));
    if wayland {
        let px = |v: i32| (f64::from(v) * w.scale_factor()).round() as i32;
        let area = |(w, h): (i32, i32)| Rect {
            x: 0,
            y: 0,
            w: px(w),
            h: px(h),
        };
        return compositor::room().map(area).into_iter().collect();
    }
    let at = w.current_monitor().map(|m| m.position());
    x11_area(at.unwrap_or_default())
        .ok()
        .flatten()
        .into_iter()
        .collect()
}

/// What the Wayland compositor says of the space there is. winit keeps the bounds to itself
/// (Slint then asks for the preferred size over them) and only tells the panel of a monitor
/// before turning it and scaling it; a new window may not even know its scale yet.
#[cfg(target_os = "linux")]
mod compositor {
    use smithay_client_toolkit::output::{OutputHandler, OutputState};
    use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
    use smithay_client_toolkit::reexports::client::protocol::wl_compositor::WlCompositor;
    use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
    use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
    use smithay_client_toolkit::reexports::client::{Connection, QueueHandle, delegate_noop};
    use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
    use smithay_client_toolkit::shell::WaylandSurface;
    use smithay_client_toolkit::shell::xdg::XdgShell;
    use smithay_client_toolkit::shell::xdg::window::{
        Window, WindowConfigure, WindowDecorations, WindowHandler,
    };
    use smithay_client_toolkit::{
        delegate_output, delegate_registry, delegate_xdg_shell, delegate_xdg_window,
        registry_handlers,
    };

    /// Logical size a window can have: the bounds the compositor gives to a new one, without
    /// the panels, or if it gives none the whole monitor, if there is just one. It asks with
    /// a window that is never painted, so it is never seen.
    pub fn room() -> Option<(i32, i32)> {
        let conn = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init(&conn).ok()?;
        let qh = queue.handle();
        let mut asked = Asked {
            registry: RegistryState::new(&globals),
            outputs: OutputState::new(&globals, &qh),
            configure: None,
        };
        let compositor: WlCompositor = globals.bind(&qh, 1..=1, ()).ok()?;
        let surface = compositor.create_surface(&qh, ());
        let shell = XdgShell::bind(&globals, &qh).ok()?;
        let window = shell.create_window(surface, WindowDecorations::None, &qh);
        window.commit();
        queue.roundtrip(&mut asked).ok()?;
        // Every new window gets one; winit has just waited for its own.
        while asked.configure.is_none() {
            queue.blocking_dispatch(&mut asked).ok()?;
        }
        if let Some((w, h)) = asked.configure?.suggested_bounds {
            return Some((w as i32, h as i32));
        }
        let mut each = asked.outputs.outputs();
        let (Some(one), None) = (each.next(), each.next()) else {
            return None;
        };
        asked.outputs.info(&one)?.logical_size
    }

    struct Asked {
        registry: RegistryState,
        outputs: OutputState,
        configure: Option<WindowConfigure>,
    }

    impl WindowHandler for Asked {
        fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {}
        fn configure(
            &mut self,
            _: &Connection,
            _: &QueueHandle<Self>,
            _: &Window,
            configure: WindowConfigure,
            _: u32,
        ) {
            self.configure = Some(configure);
        }
    }

    impl OutputHandler for Asked {
        fn output_state(&mut self) -> &mut OutputState {
            &mut self.outputs
        }
        fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
        fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
        fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    }

    impl ProvidesRegistryState for Asked {
        fn registry(&mut self) -> &mut RegistryState {
            &mut self.registry
        }
        registry_handlers![OutputState];
    }

    delegate_output!(Asked);
    delegate_registry!(Asked);
    delegate_xdg_shell!(Asked);
    delegate_xdg_window!(Asked);
    delegate_noop!(Asked: WlCompositor);
    delegate_noop!(Asked: ignore WlSurface);
}

/// The part that two rectangles share, if any.
#[cfg(target_os = "linux")]
fn common(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let w = (a.x + a.w).min(b.x + b.w) - x;
    let h = (a.y + a.h).min(b.y + b.h) - y;
    (w > 0 && h > 0).then_some(Rect { x, y, w, h })
}

/// The usable part of the monitor at `at`, or of the first one if there is none there.
/// winit's list of monitors can be the one from before a change. `_NET_WORKAREA` is a single
/// rectangle for all the monitors, and only some window managers set it.
#[cfg(target_os = "linux")]
fn x11_area(at: PhysicalPosition<i32>) -> Result<Option<Rect>, Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let monitors = conn.randr_get_monitors(root, true)?.reply()?.monitors;
    let monitors: Vec<_> = monitors
        .iter()
        .map(|m| Rect {
            x: m.x.into(),
            y: m.y.into(),
            w: m.width.into(),
            h: m.height.into(),
        })
        .collect();
    let corner = Rect {
        x: at.x,
        y: at.y,
        w: 1,
        h: 1,
    };
    let there = monitors.iter().find(|m| common(**m, corner).is_some());
    let Some(&monitor) = there.or(monitors.first()) else {
        return Ok(None);
    };
    let numbers = |name: &[u8]| -> Option<Vec<i32>> {
        let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
        let kind = AtomEnum::CARDINAL;
        let value = conn.get_property(false, root, atom, kind, 0, 1024).ok()?;
        Some(value.reply().ok()?.value32()?.map(|v| v as i32).collect())
    };
    let desktop = numbers(b"_NET_CURRENT_DESKTOP").and_then(|v| v.first().copied());
    let areas = numbers(b"_NET_WORKAREA").unwrap_or_default();
    let work = areas.as_chunks().0.get(desktop.unwrap_or(0) as usize);
    let usable = work.and_then(|&[x, y, w, h]| common(Rect { x, y, w, h }, monitor));
    Ok(Some(usable.unwrap_or(monitor)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// What Shard opens at, 1120 x 640 at the system scale.
    fn shard(x: i32, y: i32, scale: f64) -> Rect {
        rect(x, y, (1120.0 * scale) as i32, (640.0 * scale) as i32)
    }

    #[test]
    fn a_window_that_fits_does_not_change() {
        let areas = [rect(0, 0, 1920, 1040)];
        for win in [shard(0, 0, 1.0), shard(400, 200, 1.0), shard(800, 400, 1.0)] {
            assert_eq!(fit(win, &areas), win);
        }
        assert_eq!(fit(shard(5, 5, 1.0), &[]), shard(5, 5, 1.0), "no monitors");
    }

    #[test]
    fn small_screen() {
        // macOS centres it: 1024 x 768 with the menu bar and the Dock.
        let mac = [rect(0, 30, 1024, 670)];
        assert_eq!(
            fit(shard(-48, 45, 1.0), &mac),
            rect(0, 45, 1024, 640),
            "only what does not fit changes"
        );
        // Windows opens it a bit in from the corner.
        let windows = [rect(0, 0, 1024, 720)];
        assert_eq!(fit(shard(52, 104, 1.0), &windows), rect(0, 80, 1024, 640));
    }

    #[test]
    fn it_fits_but_a_side_is_out() {
        let areas = [rect(0, 0, 1366, 728)];
        assert_eq!(fit(shard(300, 200, 1.0), &areas), shard(246, 88, 1.0));
        assert_eq!(fit(shard(-20, -10, 1.0), &areas), shard(0, 0, 1.0));
    }

    #[test]
    fn the_scale_counts() {
        // 1280 x 720 at 150 % is 853 x 480 logical: even the minimum (1440 x 900) is too big.
        let areas = [rect(0, 0, 1280, 648)];
        assert_eq!(fit(shard(39, 39, 1.5), &areas), areas[0]);
        // 1920 x 1080 at 150 % is 1280 x 720 logical: it fits.
        let areas = [rect(0, 0, 1920, 1008)];
        assert_eq!(fit(shard(39, 39, 1.5), &areas), shard(39, 39, 1.5));
    }

    #[test]
    fn the_minimum_is_lowered_just_enough_and_follows_the_scale() {
        // It fits: the one of app.slint, at any scale.
        for dpi in [1.0, 1.25, 1.5, 2.0] {
            assert_eq!(minimum(SIZE.to_physical(dpi), dpi, dpi), MIN);
        }
        // 1366 x 708 usable at 125 %: only the height goes down, to 708 px there and to
        // 566 on another monitor at 100 %, not 708.
        let low = minimum(PhysicalSize::new(1366, 708), 1.25, 1.25);
        assert_eq!(low.to_physical::<i32>(1.25), PhysicalSize::new(1200, 708));
        assert_eq!(low.to_physical::<i32>(1.0), PhysicalSize::new(960, 566));
        // `SLINT_SCALE_FACTOR=1.5` on a monitor at 100 %.
        let forced = minimum(PhysicalSize::new(1680, 960), 1.5, 1.0);
        assert_eq!(forced, LogicalSize::new(1440.0, 900.0));
    }

    #[test]
    fn missing_monitor_goes_to_the_nearest_one() {
        let areas = [rect(0, 0, 1920, 1040), rect(1920, 0, 1280, 984)];
        assert_eq!(fit(shard(4000, 300, 1.0), &areas), shard(2080, 300, 1.0));
        assert_eq!(fit(shard(-3000, 300, 1.0), &areas), shard(0, 300, 1.0));
    }

    #[test]
    fn several_monitors_with_negative_origins() {
        // A small one to the left of the main one and another above.
        let areas = [
            rect(0, 0, 1920, 1040),
            rect(-1024, 100, 1024, 728),
            rect(0, -1080, 1920, 1080),
        ];
        assert_eq!(
            fit(shard(-1000, 150, 1.0), &areas),
            rect(-1024, 150, 1024, 640)
        );
        assert_eq!(fit(shard(300, -900, 1.0), &areas), shard(300, -900, 1.0));
        // Between two, the one that holds most of it.
        assert_eq!(fit(shard(-200, 150, 1.0), &areas), shard(0, 150, 1.0));
    }

    #[test]
    fn the_sizes_are_the_ones_in_slint() {
        let app = include_str!("../slint/app.slint");
        for line in [
            format!("    preferred-width: {}px;", SIZE.width),
            format!("    preferred-height: {}px;", SIZE.height),
            format!("    min-width: {}px;", MIN.width),
            format!("    min-height: {}px;", MIN.height),
        ] {
            assert!(app.contains(&line), "{line}");
        }
    }
}
