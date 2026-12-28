//! Appearance: style, accent and background (Flutter's `buildTheme`, `accentProvider`
//! and `AppBackdrop`). Copies the colors to `Palette`, the radii to `Theme` and paints
//! the background that applies (`backdrop`). Runs on the UI thread.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// With no input for this long, the animated background stands still.
pub const IDLE_AFTER: Duration = Duration::from_secs(60);

use slint::ComponentHandle;

use crate::backdrop::{self, Sphere};
use crate::prefs::{AccentMode, UiPrefs};
use crate::theme::{Colors, Style, brand_tones};
use crate::{Backdrop, BackdropKind, MainWindow, Palette, Theme};

/// Color de un ARGB de 32 bits (`0xAARRGGBB`).
pub fn color(argb: u32) -> slint::Color {
    slint::Color::from_argb_encoded(argb)
}

/// UI scale for a window size (`uiScaleFor`): 1 at 1280 × 800, up to 1.5. Below that,
/// the total scale (system × UI) does not go under 0.8: at 150 % or 200 % the UI can
/// shrink more, and the minimum window (960 × 600 logical) is always 768 × 480
/// physical pixels, which fit in 1366 × 768.
pub fn ui_scale_for(w: f32, h: f32, system: f32) -> f32 {
    let floor = 0.8 / system.max(1.0);
    (w / 1280.0).min(h / 800.0).clamp(floor, 1.5)
}

/// Thickness of an edge or a divider (`Theme.hairline`), in logical pixels, at the total scale:
/// 1, but never less than a physical pixel. The software renderer cuts the width of a border
/// down to whole pixels, and 0.8 is none. The extra ten-thousandth is for that cut: the pixel
/// comes back from logical units rounded, and a hair under 1 is also none.
pub fn hairline_for(scale: f32) -> f32 {
    if scale < 1.0 { 1.0001 / scale } else { 1.0 }
}

/// Background that applies according to the preferences (what `AppBackdrop` decides).
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// The page colour and nothing else: no shapes, no clock.
    Plain,
    Atmosphere,
    Sphere,
    Aurora,
    Landscape,
    Photo(std::path::PathBuf),
}

pub fn kind_for(p: &UiPrefs) -> Kind {
    if let Some(path) = p.uses_image().filter(|p| p.is_file()) {
        return Kind::Photo(path.to_owned());
    }
    match p.style {
        Style::Shard => Kind::Plain,
        Style::Graphite => Kind::Atmosphere,
        Style::Sebaspi => Kind::Sphere,
        Style::Aurora => Kind::Aurora,
        Style::Landscape => Kind::Landscape,
    }
}

/// Chosen accent (`accentOverrideProvider`); `None` = the style's.
pub fn accent_override(p: &UiPrefs, image_accent: Option<u32>) -> Option<u32> {
    match p.accent {
        AccentMode::Style => None,
        AccentMode::Preset => Some(p.accent_preset),
        AccentMode::Auto => p.uses_image().and(image_accent),
    }
}

pub struct Appearance {
    ui: slint::Weak<MainWindow>,
    prefs: RefCell<UiPrefs>,
    image_accent: Cell<Option<u32>>,
    colors: Cell<Colors>,
    /// Logical size and physical scale with which the background was painted.
    painted: Cell<(f32, f32, f32)>,
    size: Cell<(f32, f32)>,
    repaint: slint::Timer,
    /// Scale round trip: on the next turn of the loop and again after 150 ms.
    reshape: [slint::Timer; 2],
    sphere: RefCell<Sphere>,
    sphere_timer: slint::Timer,
    /// Segundos de giro fijos (escenas); `None` = su reloj.
    sphere_at: Cell<Option<f64>>,
    /// Sphere clock: adds one step per frame and stops with the background.
    sphere_clock: Cell<Duration>,
    /// Window hidden in the tray, unfocused or covered: background still.
    hidden: Cell<bool>,
    unfocused: Cell<bool>,
    occluded: Cell<bool>,
    /// No input (mouse, keyboard, wheel, focus) for `IDLE_AFTER`: background still until
    /// the first event. The count starts over with each one.
    idle: Cell<bool>,
    idle_timer: slint::Timer,
    /// Scale of the window set by the system and the one we apply.
    base_scale: Cell<f32>,
    applied_scale: Cell<f32>,
}

impl Appearance {
    pub fn new(ui: &MainWindow) -> Rc<Self> {
        let scale = ui.window().scale_factor();
        let this = Rc::new(Self {
            ui: ui.as_weak(),
            prefs: RefCell::default(),
            image_accent: Cell::new(None),
            colors: Cell::new(Colors::for_style(Style::default(), None)),
            painted: Cell::new((0.0, 0.0, 0.0)),
            size: Cell::new((0.0, 0.0)),
            repaint: slint::Timer::default(),
            reshape: Default::default(),
            sphere: RefCell::new(Sphere::new()),
            sphere_timer: slint::Timer::default(),
            sphere_at: Cell::new(None),
            sphere_clock: Cell::new(Duration::ZERO),
            hidden: Cell::new(false),
            unfocused: Cell::new(false),
            occluded: Cell::new(false),
            idle: Cell::new(false),
            idle_timer: slint::Timer::default(),
            base_scale: Cell::new(scale),
            applied_scale: Cell::new(scale),
        });
        this.input();
        this
    }

    pub fn prefs(&self) -> UiPrefs {
        self.prefs.borrow().clone()
    }

    /// Records the Library edition filter without repainting anything and returns the
    /// preferences so they can be saved.
    pub fn set_library_edition(&self, edition: &str) -> UiPrefs {
        let mut p = self.prefs.borrow_mut();
        p.library_edition = edition.to_owned();
        p.clone()
    }

    /// Like [`Self::set_library_edition`], with the edition that Content browses.
    pub fn set_content_edition(&self, edition: &str) -> UiPrefs {
        let mut p = self.prefs.borrow_mut();
        p.content_edition = edition.to_owned();
        p.clone()
    }

    pub fn colors(&self) -> Colors {
        self.colors.get()
    }

    /// Changes the preferences and applies everything again.
    pub fn set_prefs(self: &Rc<Self>, p: UiPrefs) {
        *self.prefs.borrow_mut() = p;
        self.apply();
    }

    /// Accent extracted from the background image (arrives from a background thread).
    pub fn set_image_accent(self: &Rc<Self>, accent: Option<u32>) {
        self.image_accent.set(accent);
        self.apply();
    }

    /// Escenas: esfera quieta en `t` segundos.
    pub fn set_sphere_time(self: &Rc<Self>, t: Option<f64>) {
        self.sphere_at.set(t);
        self.paint_sphere();
        self.run_motion();
    }

    /// The window gained or lost focus. Without focus (behind the game, minimized) the
    /// background uses no CPU; with focus it continues where it was.
    pub fn set_focused(self: &Rc<Self>, focused: bool) {
        self.unfocused.set(!focused);
        if focused {
            self.input();
        }
        self.run_motion();
    }

    /// The user touched the window (mouse, keyboard, wheel, focus, or came back from the
    /// tray): the background continues or resumes and the `IDLE_AFTER` count starts over.
    pub fn input(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.idle_timer.start(slint::TimerMode::SingleShot, IDLE_AFTER, move || {
            if let Some(a) = weak.upgrade() {
                a.idle.set(true);
                a.run_motion();
            }
        });
        if self.idle.replace(false) {
            self.run_motion();
        }
    }

    /// The window was hidden in the tray or came back. When it comes back it animates even
    /// if the system does not give it focus (Windows, Wayland when recreating it): the
    /// pause without focus only applies after a later `Focused(false)`.
    pub fn set_hidden(self: &Rc<Self>, hidden: bool) {
        self.hidden.set(hidden);
        if !hidden {
            self.unfocused.set(false);
            self.input();
        }
        self.run_motion();
    }

    /// The system says the window is fully covered or minimized (depending on the
    /// platform: macOS, X11, Windows).
    pub fn set_occluded(self: &Rc<Self>, occluded: bool) {
        self.occluded.set(occluded);
        self.run_motion();
    }

    fn paused(&self) -> bool {
        self.hidden.get() || self.unfocused.get() || self.occluded.get() || self.idle.get()
    }

    /// Starts or stops the background motion: Grafito with `Backdrop.paused` and the
    /// sphere with its timer.
    fn run_motion(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let paused = self.paused();
        ui.global::<Backdrop>().set_paused(paused);
        let p = self.prefs.borrow();
        let spin = !paused
            && !p.performance
            && self.sphere_at.get().is_none()
            && kind_for(&p) == Kind::Sphere;
        drop(p);
        if !spin {
            self.sphere_timer.stop();
        } else if !self.sphere_timer.running() {
            let step = Duration::from_millis(1000 / backdrop::SPHERE_FPS as u64);
            let weak = Rc::downgrade(self);
            self.sphere_timer
                .start(slint::TimerMode::Repeated, step, move || {
                    if let Some(a) = weak.upgrade() {
                        a.sphere_clock.set(a.sphere_clock.get() + step);
                        a.paint_sphere();
                    }
                });
        }
    }

    fn apply(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let p = self.prefs.borrow().clone();
        let mut c = Colors::for_style(p.style, accent_override(&p, self.image_accent.get()));
        if matches!(kind_for(&p), Kind::Photo(_)) {
            c = c.over_photo();
        }
        self.colors.set(c);
        let pal = ui.global::<Palette>();
        pal.set_background(color(c.background));
        pal.set_background_deep(color(c.background_deep));
        pal.set_surface1(color(c.surface1));
        pal.set_surface2(color(c.surface2));
        pal.set_surface3(color(c.surface3));
        pal.set_border(color(c.border));
        pal.set_border_strong(color(c.border_strong));
        pal.set_text(color(c.text));
        pal.set_text_secondary(color(c.text_secondary));
        pal.set_text_muted(color(c.text_muted));
        pal.set_text_disabled(color(c.text_disabled));
        pal.set_accent(color(c.accent.accent));
        pal.set_accent_hover(color(c.accent.hover));
        pal.set_on_accent(color(c.accent.on_accent));
        pal.set_accent_container(color(c.accent.container));
        pal.set_on_accent_container(color(c.accent.on_container));
        pal.set_glow(color(c.accent.glow));
        pal.set_success(color(c.success));
        pal.set_warning(color(c.warning));
        pal.set_danger(color(c.danger));
        pal.set_info(color(c.info));
        pal.set_panel_base(color(c.panel_base));
        pal.set_hairline(color(c.hairline));
        pal.set_scrim(color(c.scrim));
        pal.set_on_danger(color(c.on_danger));
        pal.set_window_close(color(c.window_close));
        let brand: Vec<slint::Color> = brand_tones(c.accent.accent)
            .into_iter()
            .map(color)
            .collect();
        pal.set_brand(slint::ModelRc::new(slint::VecModel::from(brand)));
        let (control, card, panel) = p.style.radii();
        let th = ui.global::<Theme>();
        th.set_radius_control(control);
        th.set_radius_card(card);
        th.set_radius_panel(panel);
        th.set_card_border(p.style.card_border());
        th.set_motion(!p.performance);
        // Background: it has to be repainted.
        self.painted.set((0.0, 0.0, 0.0));
        self.paint_backdrop();
    }

    /// The window changed size: UI scale and, without hurry, the background.
    pub fn resized(self: &Rc<Self>, w: f32, h: f32) {
        self.size.set((w, h));
        self.rescale(w, h);
        if self.painted.get().2 == 0.0 {
            self.paint_backdrop();
            return;
        }
        // While the edge is being dragged, the old image is stretched.
        let weak = Rc::downgrade(self);
        self.repaint.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(120),
            move || {
                if let Some(a) = weak.upgrade() {
                    a.paint_backdrop();
                }
            },
        );
    }

    /// `UiScale`: the whole UI scales with the window relative to 1280 × 800. It is done
    /// with the window's scale factor (system × UI).
    fn rescale(&self, w: f32, h: f32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let current = ui.window().scale_factor();
        if (current - self.applied_scale.get()).abs() > 1e-4 {
            // The system changed it (another screen, another DPI).
            self.base_scale.set(current);
        }
        let base = self.base_scale.get();
        // Size at the system scale.
        let (sw, sh) = (w * current / base, h * current / base);
        let u = ui_scale_for(sw, sh, base);
        let target = base * u;
        ui.global::<Theme>().set_ui_scale(u);
        ui.global::<Theme>().set_hairline(hairline_for(target));
        self.applied_scale.set(target);
        if (target - current).abs() > 1e-4 {
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                    scale_factor: target,
                });
            // Slint keeps the logical size when the scale changes: the same physical size,
            // measured with the new scale (what winit would do).
            let k = current / target;
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::Resized {
                    size: slint::LogicalSize::new(w * k, h * k),
                });
            self.reshape_text_later();
        }
    }

    /// With the software renderer, Slint 1.19 leaves part of the text shaped at the
    /// previous scale when the scale changes while the window is being set up: letters
    /// larger or smaller than their box, and cut off at the bottom (seen when opening at
    /// 125 %, 150 % and 200 %, or with the window below 1280 × 800). Another scale change,
    /// once everything is set up, shapes it again: a round trip on the next turn of the
    /// loop and again after 150 ms (when the compositor imposes the size, the first one
    /// arrives ahead of time). Several changes in a row give a single one.
    fn reshape_text_later(&self) {
        for (timer, ms) in self.reshape.iter().zip([0, 150]) {
            let weak = self.ui.clone();
            timer.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis(ms),
                move || {
                    let Some(ui) = weak.upgrade() else { return };
                    let scale = ui.window().scale_factor();
                    for s in [scale * 1.001, scale] {
                        ui.window().dispatch_event(
                            slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: s },
                        );
                    }
                    // Slint drops the shaped texts without repainting them, and one that is not
                    // painted again no longer notices that it changes (its language, say). The
                    // background, there and back, repaints the whole window.
                    let bd = ui.global::<Backdrop>();
                    let hidden = bd.get_hidden();
                    bd.set_hidden(!hidden);
                    bd.set_hidden(hidden);
                },
            );
        }
    }

    fn paint_backdrop(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (w, h) = self.size.get();
        if w < 1.0 || h < 1.0 {
            return;
        }
        let scale = ui.window().scale_factor();
        if self.painted.get() == (w, h, scale) {
            return;
        }
        self.painted.set((w, h, scale));
        let p = self.prefs.borrow().clone();
        let c = self.colors.get();
        let bd = ui.global::<Backdrop>();
        let (wf, hf, sf) = (w as f64, h as f64, scale as f64);
        let blur = if p.performance { 0.0 } else { p.blur };
        match kind_for(&p) {
            Kind::Plain => {
                bd.set_kind(BackdropKind::Plain);
                bd.set_base(slint::Image::default());
            }
            Kind::Atmosphere => {
                bd.set_kind(BackdropKind::Atmosphere);
                bd.set_base(slint::Image::default());
            }
            Kind::Aurora => {
                bd.set_kind(BackdropKind::Image);
                bd.set_dim(-1.0);
                bd.set_base(backdrop::aurora(c.accent.glow, c.background_deep, wf, hf, sf).image());
            }
            Kind::Landscape => {
                bd.set_kind(BackdropKind::Image);
                bd.set_dim(p.dim as f32);
                let mut px = backdrop::landscape(wf, hf, sf, blur);
                px.tame(backdrop::brightest_grey(p.dim));
                bd.set_base(px.image());
            }
            Kind::Photo(path) => {
                bd.set_kind(BackdropKind::Image);
                bd.set_dim(p.dim as f32);
                match backdrop::photo(&path, wf, hf, sf, blur) {
                    Ok(mut px) => {
                        // Whatever the veil: the slider has to darken the photo.
                        px.tame(backdrop::brightest_grey(0.0));
                        bd.set_base(px.image())
                    }
                    Err(e) => {
                        // Like `errorBuilder`: the halo background.
                        tracing::warn!(path = %path.display(), error = %e, "no se pudo leer la imagen de fondo");
                        bd.set_base(
                            backdrop::aurora(c.accent.glow, c.background_deep, wf, hf, sf).image(),
                        );
                    }
                }
            }
            Kind::Sphere => {
                bd.set_kind(BackdropKind::Sphere);
                bd.set_dim(-1.0);
                bd.set_base(backdrop::sebaspi_base(c.accent.accent, wf, hf, sf).image());
                self.paint_sphere();
            }
        }
        self.run_motion();
    }

    fn paint_sphere(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if kind_for(&self.prefs.borrow()) != Kind::Sphere {
            return;
        }
        let (w, h) = self.size.get();
        if w < 1.0 {
            return;
        }
        let t = self
            .sphere_at
            .get()
            .unwrap_or_else(|| self.sphere_clock.get().as_secs_f64());
        let scale = ui.window().scale_factor() as f64;
        let f = self.sphere.borrow_mut().frame(
            t,
            w as f64,
            h as f64,
            scale,
            self.colors.get().accent.accent,
        );
        let bd = ui.global::<Backdrop>();
        bd.set_sphere(f.image());
        bd.set_sphere_x(f.x as f32);
        bd.set_sphere_y(f.y as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escala_de_ui_como_flutter() {
        assert_eq!(ui_scale_for(1280.0, 800.0, 1.0), 1.0);
        assert_eq!(ui_scale_for(960.0, 600.0, 1.0), 0.8);
        assert_eq!(ui_scale_for(1600.0, 800.0, 1.0), 1.0);
        assert_eq!(ui_scale_for(1920.0, 1200.0, 1.0), 1.5);
        assert_eq!(ui_scale_for(4000.0, 3000.0, 1.0), 1.5);
        // A 200 % la escala total tampoco baja de 0,8.
        assert_eq!(ui_scale_for(384.0, 240.0, 2.0), 0.4);
    }

    #[test]
    fn fondo_segun_estilo_e_imagen() {
        let mut p = UiPrefs::default();
        assert_eq!(kind_for(&p), Kind::Plain);
        p.style = Style::Graphite;
        assert_eq!(kind_for(&p), Kind::Atmosphere);
        p.style = Style::Sebaspi;
        assert_eq!(kind_for(&p), Kind::Sphere);
        // Image chosen but it no longer exists: the style's.
        p.background_image = true;
        p.background_path = Some("/no/existe.png".into());
        assert_eq!(kind_for(&p), Kind::Sphere);
        let img = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("img/shard-512.png");
        p.background_path = Some(img.clone());
        assert_eq!(kind_for(&p), Kind::Photo(img));
    }

    #[test]
    fn acento_del_estilo_preset_o_imagen() {
        let mut p = UiPrefs::default();
        assert_eq!(accent_override(&p, Some(1)), None);
        p.accent = AccentMode::Preset;
        assert_eq!(accent_override(&p, Some(1)), Some(0xFF35D69B));
        p.accent = AccentMode::Auto;
        assert_eq!(
            accent_override(&p, Some(1)),
            None,
            "sin imagen elegida no hay acento automático"
        );
        p.background_image = true;
        p.background_path = Some("/x.png".into());
        assert_eq!(accent_override(&p, Some(7)), Some(7));
    }
}
