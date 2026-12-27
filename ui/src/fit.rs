//! The window opens whole inside the screen: no bigger than the usable area of its monitor
//! (what the taskbar, the Dock or the menu bar leave free) and with no side out of it. A
//! window that already fits keeps its size and its place.

use std::cell::{Cell, RefCell};

use slint::ComponentHandle;
use slint::winit_030::winit::dpi::{LogicalSize, PhysicalSize};
use slint::winit_030::winit::event_loop::ActiveEventLoop;
use slint::winit_030::winit::window::Window;
use slint::winit_030::{WinitWindowAccessor, invoke_from_active_event_loop};

use crate::MainWindow;

/// `preferred-width`, `min-width`... of `MainWindow`, at the system scale.
const SIZE: LogicalSize<f64> = LogicalSize::new(1120.0, 640.0);
const MIN: LogicalSize<f64> = LogicalSize::new(960.0, 600.0);

/// Differences smaller than this are not a change. A full Dock grows or shrinks a few points
/// with each icon that comes or goes, also the one of Shard when it is in the tray, and macOS
/// then shrinks the window that is over it.
const SLACK: i32 = 12;

/// A window or the usable area of a monitor, in physical pixels of the whole desktop: with
/// several monitors `x` and `y` can be negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// How much of `win` is in `area` or, if nothing is, how far it is, as a negative number.
fn closeness(win: Rect, area: &Rect) -> (i64, i64) {
    // Signed overlap of two stretches: negative, the gap between them.
    let shared = |a: i32, a_len: i32, b: i32, b_len: i32| {
        i64::from((a + a_len).min(b + b_len)) - i64::from(a.max(b))
    };
    let w = shared(win.x, win.w, area.x, area.w);
    let h = shared(win.y, win.h, area.y, area.h);
    (w.max(0) * h.max(0), w.min(0) + h.min(0))
}

/// The area that holds most of `win` or, if it is outside all of them (its monitor is gone),
/// the nearest one.
fn area_of(win: Rect, areas: &[Rect]) -> Option<Rect> {
    areas.iter().max_by_key(|a| closeness(win, a)).copied()
}

/// `win` moved and shrunk just enough to be whole inside its area.
pub fn fit(win: Rect, areas: &[Rect]) -> Rect {
    let Some(a) = area_of(win, areas) else {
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

/// `win` without moving it, bigger towards `w` x `h` as far as its area leaves room.
fn grow(win: Rect, w: i32, h: i32, areas: &[Rect]) -> Rect {
    let Some(a) = area_of(win, areas) else {
        return win;
    };
    let more = |now: i32, most: i32| if most - now < SLACK { now } else { most };
    Rect {
        w: more(win.w, w.min(a.x + a.w - win.x)),
        h: more(win.h, h.min(a.y + a.h - win.y)),
        ..win
    }
}

/// Whether `win` cannot be whole on its monitor: it is bigger than its area, and it is not whole
/// across several monitors either.
fn too_big(win: Rect, areas: &[Rect]) -> bool {
    let Some(a) = area_of(win, areas) else {
        return false;
    };
    let seen: i64 = areas.iter().map(|a| closeness(win, a).0).sum();
    (win.w - a.w >= SLACK || win.h - a.h >= SLACK) && seen < i64::from(win.w) * i64::from(win.h)
}

/// The minimum size that leaves room for `size`: [`MIN`] at Slint's scale, or less if it is
/// bigger. In logical pixels of its monitor (`dpi`), so that it follows the scale of the next.
fn minimum(size: PhysicalSize<i32>, scale: f64, dpi: f64) -> LogicalSize<f64> {
    let min = MIN.to_physical::<i32>(scale);
    PhysicalSize::new(size.width.min(min.width), size.height.min(min.height)).to_logical(dpi)
}

/// The usable area and the scale of every monitor, the same whichever one the window is on:
/// while they do not change, the window stays where the user left it.
#[derive(Debug)]
struct Monitors {
    areas: Vec<Rect>,
    scales: Vec<f64>,
}

impl Monitors {
    fn new(mut areas: Vec<Rect>, mut scales: Vec<f64>) -> Self {
        // The system can list the same ones in another order.
        areas.sort_by_key(|a| (a.x, a.y, a.w, a.h));
        scales.sort_by(f64::total_cmp);
        Self { areas, scales }
    }

    fn now(w: &Window) -> Self {
        let scales = w.available_monitors().map(|m| m.scale_factor());
        Self::new(every_area(w, 1.0), scales.collect())
    }

    fn same(&self, other: &Self) -> bool {
        let sides = |a: &Rect| [a.x, a.y, a.x + a.w, a.y + a.h];
        let near = |(a, b): (i32, i32)| (a - b).abs() < SLACK;
        let same = |(a, b)| sides(a).into_iter().zip(sides(b)).all(near);
        self.scales == other.scales
            && self.areas.len() == other.areas.len()
            && self.areas.iter().zip(&other.areas).all(same)
    }
}

/// The last fit. The sizes are in logical pixels: they are the same on every monitor.
struct Fitted {
    /// The ones there were. `None` if there have been others since then, even if they are the
    /// same again.
    monitors: Option<Monitors>,
    /// The scale of the one of the window.
    dpi: f64,
    asked: LogicalSize<f64>,
    got: LogicalSize<f64>,
    /// The user has chosen a size since it was opened.
    chosen: bool,
}

impl Fitted {
    /// Whether there have been other monitors since the last fit.
    fn changed(&mut self, now: &Monitors) -> bool {
        self.monitors.take_if(|last| !last.same(now));
        self.monitors.is_none()
    }

    /// Where a window that comes back goes. It is at `now`, which counts its `frame`, on a
    /// monitor at scale `dpi`. If the monitors have `changed`, or if it cannot be whole on its
    /// own, it is fitted. If not, it stays where the user left it, but the size that the last
    /// fit took from it comes back: the user may have taken it to a bigger monitor.
    fn back(
        &mut self,
        now: Rect,
        frame: PhysicalSize<i32>,
        dpi: f64,
        areas: &[Rect],
        changed: bool,
    ) -> Rect {
        let size = PhysicalSize::new(now.w - frame.width, now.h - frame.height).to_logical(dpi);
        let room = area_of(now, areas).unwrap_or(now);
        let own = self.gave(size, dpi, PhysicalSize::new(room.w, room.h).to_logical(dpi));
        self.chosen |= !own;
        // The user saw how it was left there: it can be bigger than the monitor on purpose.
        let on_purpose = self.chosen && dpi == self.dpi;
        if !own {
            // The user chose this one: it is the one to give back from now on.
            (self.dpi, self.asked, self.got) = (dpi, size, size);
        }
        let asked = self.asked.to_physical::<i32>(dpi);
        let (w, h) = (asked.width + frame.width, asked.height + frame.height);
        if changed || (too_big(now, areas) && !on_purpose) {
            fit(Rect { w, h, ..now }, areas)
        } else {
            grow(now, w, h, areas)
        }
    }

    /// Whether `size` comes from the one that the fit gave, and not from the user, on a monitor
    /// at scale `dpi` with `room` for a window. winit keeps the logical size when the scale
    /// changes, but Windows 11 24H2 scales again a window that is being dragged (winit#4600).
    /// Windows also shrinks a window that can be seen when its monitor gets smaller, and one
    /// that was minimized while the scale changed is a strip, as it measured 160 x 28.
    fn gave(&self, size: LogicalSize<f64>, dpi: f64, room: LogicalSize<f64>) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < f64::from(SLACK);
        let from = |size: f64, got: f64, room: f64| near(size, got) || near(size, got.min(room));
        let strip = size.height < MIN.height / 4.0;
        strip
            || [1.0, dpi / self.dpi].iter().any(|k| {
                from(size.width, self.got.width * k, room.width)
                    && from(size.height, self.got.height * k, room.height)
            })
    }
}

thread_local! {
    static FITTED: RefCell<Option<Fitted>> = const { RefCell::new(None) };
    /// The window is in the tray.
    static HIDDEN: Cell<bool> = const { Cell::new(false) };
    /// X11: the last scale the window was told of. winit keeps the one before it until the
    /// window manager says where the window is.
    pub(crate) static TOLD: Cell<Option<f64>> = const { Cell::new(None) };
}

/// [`Fitted::changed`] with the monitors there are now.
fn monitors_changed(w: &Window) -> bool {
    FITTED.with_borrow_mut(|last| last.as_mut().is_some_and(|l| l.changed(&Monitors::now(w))))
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
            fit_window(&ui, None);
            if show {
                // The new size arrives as an event: the first frame is painted after it.
                tokio::task::yield_now().await;
                show_window(&ui);
            } else {
                HIDDEN.set(true);
            }
        });
    })
}

/// Hides the window in the tray, ready for [`reopen`]. The monitors can have changed while it
/// could be seen, and be the same again when it comes back.
pub fn hide(ui: &MainWindow) -> Result<(), slint::PlatformError> {
    ui.window().with_winit_window(monitors_changed);
    HIDDEN.set(true);
    // macOS leaves a black screen in the Space of a fullscreen window that hides: it leaves
    // fullscreen first. winit does not tell when that ends, and it takes less than a second.
    if crate::window::native_frame() && ui.window().is_fullscreen() {
        ui.window().set_fullscreen(false);
        let ui = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_secs(1), move || {
            // Asked for again meanwhile, it stays.
            if let Some(ui) = ui.upgrade()
                && HIDDEN.get()
                && let Err(e) = ui.hide()
            {
                tracing::warn!(error = %e, "could not hide the window");
            }
        });
        return Ok(());
    }
    ui.hide()
}

/// Shows the window again, also if it was minimized. One that was in the tray goes where
/// [`Fitted::back`] says, unless it is maximized.
pub fn reopen(ui: &MainWindow) -> Result<(), slint::PlatformError> {
    let window = ui.window();
    let hidden = HIDDEN.take();
    let back = window.with_winit_window(|w| {
        let changed = hidden && monitors_changed(w);
        // Minimized, winit says that it is not maximized; Slint remembers it.
        let maximized = window.is_maximized() || w.is_maximized();
        let minimized = w.is_minimized() == Some(true);
        (hidden && !maximized).then(|| (changed, minimized, w.scale_factor()))
    });
    if back.is_none() {
        // On Wayland showing it makes a new one.
        fit_when_made(ui);
    }
    let back = back.flatten();
    if let Some((changed, false, _)) = back {
        fit_window(ui, Some(changed));
    }
    ui.show()?;
    window.set_minimized(false);
    if let Some((changed, minimized, dpi)) = back {
        // A minimized window has no size and no place until it is restored. And Windows only
        // tells one that its scale changed when it shows it, and then winit scales its size.
        let scaled = window.with_winit_window(|w| w.scale_factor() != dpi) == Some(true);
        if minimized || scaled {
            fit_window(ui, Some(changed || scaled));
        }
    }
    Ok(())
}

/// Fits a Wayland window as soon as it exists, before its first frame. Slint gives each new
/// one the preferred size, whatever the last one had, unless the compositor sets it.
fn fit_when_made(ui: &MainWindow) {
    let ui = ui.clone_strong();
    spawn(async move {
        if ui.window().winit_window().await.is_ok() {
            fit_window(&ui, None);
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
    forced.unwrap_or(scale(w))
}

/// The scale that the size of the window is at.
fn scale(w: &Window) -> f64 {
    TOLD.get().unwrap_or(w.scale_factor())
}

/// X11: the scale of every monitor, `now`, if the window has not been told of it. Until the
/// window manager places it, winit only tells it of the changes in its monitor, and that one may
/// be gone. With different scales it depends on where it is placed: winit tells it then.
fn missed(told: f64, now: &[f64]) -> Option<f64> {
    let one = *now.first()?;
    (one != told && now.iter().all(|s| *s == one)).then_some(one)
}

/// Tells the window of the scale it [`missed`]. Its size is still the one at the old scale: it
/// returns how much it has to grow.
fn catch_up(window: &slint::Window) -> Option<f64> {
    let (old, new) = window.with_winit_window(|w| {
        if !on_x11(w) {
            return None;
        }
        let now: Vec<f64> = w.available_monitors().map(|m| m.scale_factor()).collect();
        let old = scale(w);
        Some((old, missed(old, &now)?))
    })??;
    crate::window::scale_changed(window, new);
    Some(new / old)
}

/// The user goes to a window that can be seen: its monitor may be gone too, and the window
/// manager may have left it where it was.
pub fn focused(window: &slint::Window) {
    if let Some(growth) = catch_up(window) {
        window.with_winit_window(|w| {
            let size = grown(w.inner_size(), growth);
            rescaled(w);
            let _ = w.request_inner_size(size);
        });
    }
}

/// `size` after its scale has grown by `growth`.
pub fn grown(size: PhysicalSize<u32>, growth: f64) -> PhysicalSize<u32> {
    let size = size.cast::<f64>();
    PhysicalSize::new(size.width * growth, size.height * growth).cast()
}

/// Sets the [`minimum`] of a window of `size` on a monitor at scale `dpi`.
fn set_minimum(w: &Window, size: PhysicalSize<i32>, dpi: f64) {
    let min = minimum(size, slint_scale(w), dpi);
    if on_x11(w) {
        // In logical pixels winit would count it at the scale it has for the window.
        w.set_min_inner_size(Some(min.to_physical::<i32>(dpi)));
    } else {
        w.set_min_inner_size(Some(min));
    }
}

/// X11: the minimum follows a new system scale, but it is never bigger than the monitor: a
/// maximized window would not fit in it.
pub fn rescaled(w: &Window) {
    let dpi = scale(w);
    FITTED.with_borrow(|last| {
        if let Some(last) = last {
            let got = last.got.to_physical::<i32>(dpi);
            let room = usable_areas(w).first().map_or(got, |a| (a.w, a.h).into());
            let size = (got.width.min(room.width), got.height.min(room.height));
            set_minimum(w, size.into(), dpi);
        }
    });
}

/// Whether the window is one of X11.
pub fn on_x11(w: &Window) -> bool {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    w.window_handle()
        .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Xlib(_)))
}

/// The size Slint gives to a window that is shown as it is created, and only to that one.
fn preferred(w: &Window) -> PhysicalSize<i32> {
    SIZE.to_physical(slint_scale(w))
}

/// Takes the window to where it goes and notes it. `changed` is `None` for a window that has just
/// been made, which has to be whole, and the one of [`Fitted::back`] for one that comes back.
fn fit_window(ui: &MainWindow, changed: Option<bool>) {
    let growth = changed.and_then(|_| catch_up(ui.window()));
    let changed = changed.map(|c| c || growth.is_some());
    let fitted = ui.window().with_winit_window(|w| {
        let areas = usable_areas(w);
        let (real, frame) = place(w, &areas)?;
        let px = |v: i32| (f64::from(v) * growth.unwrap_or(1.0)).round() as i32;
        let now = Rect {
            w: px(real.w),
            h: px(real.h),
            ..real
        };
        let dpi = scale(w);
        let (asked, new) = if let Some(changed) = changed {
            FITTED.with_borrow_mut(|last| {
                let last = last.as_mut()?;
                let new = last.back(now, frame, dpi, &areas, changed);
                Some((last.asked, new))
            })?
        } else {
            let asked = preferred(w);
            let (w, h) = (asked.width + frame.width, asked.height + frame.height);
            (asked.to_logical(dpi), fit(Rect { w, h, ..now }, &areas))
        };
        tracing::debug!(?now, ?asked, ?new, ?areas, dpi, ?changed, "window fit");
        if new == now && changed == Some(false) {
            return None;
        }
        let got = PhysicalSize::new(new.w - frame.width, new.h - frame.height);
        set_minimum(w, got, dpi);
        let chosen = FITTED.take().is_some_and(|last| last.chosen);
        FITTED.set(Some(Fitted {
            monitors: Some(Monitors::now(w)),
            dpi,
            asked,
            got: got.to_logical(dpi),
            chosen,
        }));
        // On Linux the place is not Shard's to choose. On macOS a window that changes its height
        // keeps the bottom side where it was, so it is placed then too.
        let moves = !cfg!(target_os = "linux") && new != now;
        let resized = (new.w, new.h) != (real.w, real.h);
        Some((resized.then_some(got), moves.then_some(new)))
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

/// Where the window is, with its frame, and what the frame adds to its size. On Linux the
/// compositor or the window manager places it later: it counts as being in the corner of its
/// monitor.
fn place(w: &Window, areas: &[Rect]) -> Option<(Rect, PhysicalSize<i32>)> {
    let inner = w.inner_size().cast::<i32>();
    let (at, outer) = if cfg!(target_os = "linux") {
        let corner = areas.first().map_or((0, 0), |a| (a.x, a.y));
        (corner.into(), inner)
    } else {
        (w.outer_position().ok()?, w.outer_size().cast())
    };
    let now = Rect {
        x: at.x,
        y: at.y,
        w: outer.width,
        h: outer.height,
    };
    let frame = PhysicalSize::new(outer.width - inner.width, outer.height - inner.height);
    Some((now, frame))
}

/// The areas [`fit`] can choose from: all of them, at the scale of the window.
#[cfg(not(target_os = "linux"))]
fn usable_areas(w: &Window) -> Vec<Rect> {
    every_area(w, w.scale_factor())
}

/// The usable area of every monitor.
#[cfg(windows)]
fn every_area(w: &Window, _scale: f64) -> Vec<Rect> {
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

/// The usable area of every monitor. macOS counts in points and winit places a window in pixels
/// of its scale.
#[cfg(target_os = "macos")]
fn every_area(_: &Window, scale: f64) -> Vec<Rect> {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = objc2_app_kit::NSScreen::screens(mtm).to_vec();
    // AppKit measures up from the bottom of the first screen; winit, down from its top.
    let top = screens.first().map_or(0.0, |s| s.frame().size.height);
    let px = |v: f64| (v * scale).round() as i32;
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
    if on_wayland(w) {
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
    let at = at.unwrap_or_default();
    let corner = Rect {
        x: at.x,
        y: at.y,
        w: 1,
        h: 1,
    };
    let monitors = x11_areas().unwrap_or_default();
    let there = monitors.iter().find(|m| common(m.0, corner).is_some());
    let one = there.or(monitors.first());
    one.map(|m| m.1).into_iter().collect()
}

/// The usable area of every monitor, only on X11: on Wayland a window does not come back.
#[cfg(target_os = "linux")]
fn every_area(w: &Window, _scale: f64) -> Vec<Rect> {
    if on_wayland(w) {
        return Vec::new();
    }
    let monitors = x11_areas().unwrap_or_default();
    monitors.into_iter().map(|m| m.1).collect()
}

#[cfg(target_os = "linux")]
fn on_wayland(w: &Window) -> bool {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    w.window_handle()
        .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)))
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

/// Every monitor with its usable part.
/// winit's list of monitors can be the one from before a change. `_NET_WORKAREA` is a single
/// rectangle for all the monitors, and only some window managers set it.
#[cfg(target_os = "linux")]
fn x11_areas() -> Result<Vec<(Rect, Rect)>, Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::{ConnectionExt as _, MonitorInfo};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let monitors = conn.randr_get_monitors(root, true)?.reply()?.monitors;
    let numbers = |name: &[u8]| -> Option<Vec<i32>> {
        let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
        let kind = AtomEnum::CARDINAL;
        let value = conn.get_property(false, root, atom, kind, 0, 1024).ok()?;
        Some(value.reply().ok()?.value32()?.map(|v| v as i32).collect())
    };
    let desktop = numbers(b"_NET_CURRENT_DESKTOP").and_then(|v| v.first().copied());
    let areas = numbers(b"_NET_WORKAREA").unwrap_or_default();
    let work = areas.as_chunks().0.get(desktop.unwrap_or(0) as usize);
    let usable = |m: &MonitorInfo| {
        let monitor = Rect {
            x: m.x.into(),
            y: m.y.into(),
            w: m.width.into(),
            h: m.height.into(),
        };
        let part = work.and_then(|&[x, y, w, h]| common(Rect { x, y, w, h }, monitor));
        (monitor, part.unwrap_or(monitor))
    };
    Ok(monitors.iter().map(usable).collect())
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
    fn only_a_size_of_the_user_is_kept() {
        let last = Fitted {
            got: LogicalSize::new(1092.8, 566.4),
            ..opened(vec![rect(0, 0, 1366, 708)], vec![1.25])
        };
        let big = LogicalSize::new(1920.0, 1040.0);
        // What Shard shrunk is still its own on monitors at other scales, one after another.
        let mut size = last.got;
        for dpi in [1.25, 1.1, 1.75, 1.5, 1.0] {
            size = size.to_physical::<i32>(dpi).to_logical(dpi);
            assert!(last.gave(size, dpi, big), "at {dpi}");
        }
        // Dragged to one at 100 % on Windows 11 24H2.
        assert!(last.gave((874.0, 453.0).into(), 1.0, big));
        // Windows has shrunk it: its monitor is now 1024 x 768.
        let small = LogicalSize::new(1024.0, 720.0);
        assert!(last.gave((1024.0, 566.0).into(), 1.0, small));
        assert!(last.gave(last.got, 1.0, small), "it does not fit there");
        // It was minimized while the scale changed.
        assert!(last.gave((160.0, 28.0).into(), 1.5, big));
        for user in [(1110.0, 566.0), (1024.0, 700.0), (1300.0, 700.0)] {
            assert!(!last.gave(user.into(), 1.0, big));
            assert!(!last.gave(user.into(), 1.25, big));
        }
    }

    /// [`open`] at 1120 x 640, whole, on the first of these monitors.
    fn opened(areas: Vec<Rect>, scales: Vec<f64>) -> Fitted {
        Fitted {
            dpi: scales[0],
            monitors: Some(Monitors::new(areas, scales)),
            asked: SIZE,
            got: SIZE,
            chosen: false,
        }
    }

    const NO_FRAME: PhysicalSize<i32> = PhysicalSize::new(0, 0);

    #[test]
    fn monitors_that_change_and_change_back_are_noticed() {
        let (small, big) = (rect(0, 0, 1366, 708), rect(1366, 0, 1920, 1032));
        let one = || Monitors::new(vec![small], vec![1.25]);
        let two = || Monitors::new(vec![small, big], vec![1.25, 1.0]);
        // The set when it is hidden, and the one when it comes back.
        for (hidden, back, changed) in [
            (one(), one(), false),
            (two(), one(), true),
            (one(), two(), true),
            (two(), two(), true),
        ] {
            // With the size of Shard and with one of the user, partly outside.
            for win in [shard(1700, 500, 1.0), rect(1700, 500, 1300, 700)] {
                let mut last = opened(vec![small], vec![1.25]);
                last.changed(&hidden);
                assert_eq!(last.changed(&back), changed, "{hidden:?} {back:?}");
                let new = last.back(win, NO_FRAME, 1.0, &[big], changed);
                assert_eq!((new.w, new.h), (win.w, win.h));
                assert_eq!(new != win, changed, "{hidden:?} {back:?}");
                assert_eq!(last.chosen, win.w == 1300);
            }
        }
    }

    #[test]
    fn a_size_of_the_user_is_kept_until_the_scale_makes_it_too_big() {
        let areas = vec![rect(0, 0, 1920, 1032), rect(1920, 0, 1366, 708)];
        let mut last = opened(areas.clone(), vec![1.0, 1.25]);
        // Bigger than its monitor on purpose: not moved, now or the next times.
        let win = rect(-40, 20, 2000, 700);
        for _ in 0..3 {
            assert_eq!(last.back(win, NO_FRAME, 1.0, &areas, false), win);
            assert_eq!(last.asked, LogicalSize::new(2000.0, 700.0));
        }
        // Taken to the other one, winit scales it.
        let win = rect(1900, 20, 2500, 875);
        assert_eq!(last.back(win, NO_FRAME, 1.25, &areas, false), areas[1]);
        assert_eq!(last.asked, LogicalSize::new(2000.0, 700.0));
    }

    #[test]
    fn it_moves_only_if_it_cannot_be_whole_where_it_is() {
        let areas = [rect(0, 0, 1920, 1032), rect(1920, 0, 1360, 708)];
        let back = |win: Rect, dpi| {
            let mut last = opened(areas.to_vec(), vec![1.0, 1.25]);
            last.back(win, NO_FRAME, dpi, &areas, false)
        };
        // 1120 x 640 at 125 %, also as Windows 11 24H2 leaves it, scaled twice.
        for win in [shard(1938, 488, 1.25), rect(1938, 488, 1750, 1000)] {
            assert_eq!(back(win, 1.25), areas[1]);
        }
        // It fits, but the user left it partly outside.
        for (win, dpi) in [
            (shard(2300, 500, 1.0), 1.25),
            (shard(1500, 800, 1.0), 1.0),
            (rect(2000, 90, 1360, 708), 1.25),
        ] {
            assert_eq!(back(win, dpi), win);
        }
        // Bigger than the one that holds most of it, but whole between the two.
        let between = rect(1700, 0, 1400, 700);
        assert_eq!(back(between, 1.25), between);
    }

    #[test]
    fn a_size_comes_back_without_moving() {
        let areas = [rect(0, 0, 1920, 1040), rect(1920, 0, 1024, 728)];
        let back = |win| grow(win, 1120, 640, &areas);
        // Shrunk on the small monitor and taken to the big one.
        assert_eq!(back(rect(300, 200, 1024, 566)), shard(300, 200, 1.0));
        assert_eq!(
            back(rect(850, 450, 1024, 566)),
            rect(850, 450, 1070, 590),
            "only as far as there is room"
        );
        // Still on the small one, left partly outside, or a Dock a bit smaller: nothing changes.
        for win in [
            rect(1920, 60, 1024, 640),
            rect(1300, 700, 1024, 640),
            rect(1920, 60, 1024, 636),
        ] {
            assert_eq!(back(win), win);
        }
    }

    #[test]
    fn a_scale_is_missed_only_if_every_monitor_has_it() {
        assert_eq!(missed(1.0, &[2.0]), Some(2.0));
        assert_eq!(missed(1.25, &[1.0, 1.0]), Some(1.0));
        for now in [&[1.0][..], &[2.0, 1.0], &[]] {
            assert_eq!(missed(1.0, now), None, "{now:?}");
        }
    }

    #[test]
    fn the_monitors_are_a_set() {
        let (a, b) = (rect(0, 0, 1920, 1032), rect(-1366, 0, 1366, 708));
        let two = Monitors::new(vec![a, b], vec![1.0, 1.25]);
        assert!(two.same(&Monitors::new(vec![b, a], vec![1.25, 1.0])));
        let dock = rect(0, 0, 1920, 1028);
        assert!(two.same(&Monitors::new(vec![dock, b], vec![1.0, 1.25])));
        for other in [
            Monitors::new(vec![a], vec![1.0]),
            Monitors::new(vec![a, b], vec![1.5, 1.25]),
            Monitors::new(vec![a, rect(-1366, 0, 1366, 768)], vec![1.0, 1.25]),
        ] {
            assert!(!two.same(&other), "{other:?}");
        }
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
