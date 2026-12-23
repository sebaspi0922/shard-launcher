//! Built-in styles and theme colors (`app/lib/ui/theme/{styles,tokens}.dart`): palette of
//! each style, own or chosen accent and derived HCT tones. `controller` copies the result
//! to the `Palette` and `Theme` globals.

use material_colors::{hct::Hct, palette::TonalPalette};

/// `AppStyle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    /// Warm black and the brand's amber, on a plain background. The default for new
    /// installs.
    #[default]
    Shard,
    /// Neutral flat gray, white accent and rings that derive from it.
    Graphite,
    /// Black with gold and a spinning ASCII sphere.
    Sebaspi,
    /// Landscape of blocks at sunset.
    Landscape,
    /// Soft halos of the accent.
    Aurora,
}

impl Style {
    pub const ALL: [Style; 5] = [
        Style::Shard,
        Style::Graphite,
        Style::Sebaspi,
        Style::Landscape,
        Style::Aurora,
    ];

    /// Nombre en `ui.json` (`AppStyle.name`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Shard => "shard",
            Self::Graphite => "graphite",
            Self::Sebaspi => "sebaspi",
            Self::Landscape => "landscape",
            Self::Aurora => "aurora",
        }
    }

    /// Style of a name in `ui.json`; an unknown one is the default. A file without the key
    /// is Grafito: `prefs::parse` decides that.
    pub fn parse(name: &str) -> Self {
        match name {
            "graphite" => Self::Graphite,
            "sebaspi" => Self::Sebaspi,
            "landscape" => Self::Landscape,
            "aurora" => Self::Aurora,
            _ => Self::Shard,
        }
    }

    /// Shard keeps its amber whatever accent is saved: the brand is black and amber.
    pub fn fixed_accent(self) -> bool {
        self == Self::Shard
    }

    /// Own accent of the style (ARGB).
    pub fn accent(self) -> u32 {
        match self {
            Self::Shard => SHARD_AMBER,
            Self::Graphite => 0xFFFFFFFF,
            Self::Sebaspi => 0xFFF1C40F,
            Self::Landscape => 0xFFFFA94D,
            Self::Aurora => 0xFF35D69B,
        }
    }

    /// Radios (control, tarjeta, panel).
    pub fn radii(self) -> (f32, f32, f32) {
        match self {
            Self::Shard => (8.0, 10.0, 12.0),
            Self::Graphite => (8.0, 8.0, 10.0),
            _ => (8.0, 12.0, 16.0),
        }
    }

    /// Whether cards and panels draw their edge: Shard separates them by tone.
    pub fn card_border(self) -> bool {
        self != Self::Shard
    }
}

/// The brand's amber.
pub const SHARD_AMBER: u32 = 0xFFF9AE24;

/// `AccentSet`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentSet {
    pub accent: u32,
    pub hover: u32,
    pub on_accent: u32,
    pub container: u32,
    pub on_container: u32,
    pub glow: u32,
}

fn argb(rgb: material_colors::color::Rgb) -> u32 {
    0xFF00_0000 | ((rgb.red as u32) << 16) | ((rgb.green as u32) << 8) | rgb.blue as u32
}

fn hct(argb_: u32) -> Hct {
    Hct::new(material_colors::color::Rgb::from_u32(argb_ & 0x00FF_FFFF))
}

impl AccentSet {
    /// `AccentSet.fromSeed`: tones of the seed with chroma 40–90.
    pub fn from_seed(seed: u32) -> Self {
        let h = hct(seed);
        let p = TonalPalette::of(h.get_hue(), h.get_chroma().clamp(40.0, 90.0));
        let soft = TonalPalette::of(h.get_hue(), 24.0);
        Self {
            accent: argb(p.tone(74)),
            hover: argb(p.tone(82)),
            on_accent: argb(p.tone(12)),
            container: argb(soft.tone(26)),
            on_container: argb(p.tone(90)),
            glow: argb(p.tone(60)),
        }
    }
}

/// `AppColors` (ARGB).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub background: u32,
    pub background_deep: u32,
    pub surface1: u32,
    pub surface2: u32,
    pub surface3: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    /// Text, icons and marks of what is off: at least 3:1 on every surface.
    pub text_disabled: u32,
    pub accent: AccentSet,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    pub info: u32,
    /// Base casi opaca bajo tarjetas; 0 = superficies de cristal.
    pub panel_base: u32,
    /// 1 px frame over images (avatars and icons).
    pub hairline: u32,
    /// Veil behind a dialog.
    pub scrim: u32,
    /// Text and icons on a `danger` fill.
    pub on_danger: u32,
    /// Close button of the title bar under the pointer.
    pub window_close: u32,
}

/// The brightest ground (WCAG luminance) a landscape or a photo leaves behind the page:
/// `text_muted` reads at 4.5:1 on it.
pub const GROUND_MAX: f64 = 0.053;
const BLACK: u32 = 0xFF000000;
/// Share of the page colour under the glass over a photo.
const PHOTO_FILM: f64 = 0.8;

/// `c` with the opacity `share`.
fn film(c: u32, share: f64) -> u32 {
    (c & 0x00FF_FFFF) | (((share * 255.0).round() as u32) << 24)
}

/// `fg` painted over `bg`, both ARGB and both maybe translucent.
fn blend(fg: u32, bg: u32) -> u32 {
    let (fa, ba) = ((fg >> 24) as f64 / 255.0, (bg >> 24) as f64 / 255.0);
    let oa = fa + ba * (1.0 - fa);
    if oa == 0.0 {
        return 0;
    }
    let ch = |s: u32| {
        let (f, b) = (((fg >> s) & 0xff) as f64, ((bg >> s) & 0xff) as f64);
        (((f * fa + b * ba * (1.0 - fa)) / oa).round() as u32) << s
    };
    (((oa * 255.0).round() as u32) << 24) | ch(16) | ch(8) | ch(0)
}

/// `hairline`, `scrim`, `on_danger` and `window_close` of the styles that do not set their
/// own: the values the screens used as literals before they became tokens.
const HAIRLINE: u32 = 0x24FFFFFF;
const SCRIM: u32 = 0x80000000;
const ON_DANGER: u32 = 0xFF2B0A0A;
const WINDOW_CLOSE: u32 = 0xFFE5484D;

impl Colors {
    /// Shard: warm black (OKLCH hue 70, chroma 0.008, +0.04 of lightness per surface) and
    /// the amber as is. Fixed values: `AccentSet::from_seed` would move #F9AE24 to tone 74.
    /// Opaque surfaces, no glass.
    pub fn shard() -> Self {
        let text_secondary = 0xFFB8B4AD;
        Self {
            background: 0xFF14110E,
            background_deep: 0xFF0C0A07,
            surface1: 0xFF1D1A17,
            surface2: 0xFF272320,
            surface3: 0xFF302D2A,
            border: 0xFF3D3A36,
            border_strong: 0xFF7D7873,
            text: 0xFFEEEBE5,
            text_secondary,
            text_muted: 0xFF9C9792,
            text_disabled: 0xFF86817C,
            accent: AccentSet {
                accent: SHARD_AMBER,
                hover: 0xFFFFC14D,
                on_accent: 0xFF14100A,
                container: 0xFF342711,
                on_container: 0xFFF4D29B,
                glow: SHARD_AMBER,
            },
            success: 0xFF4CC38A,
            // A warning is amber text or a dot, never a filled amber button.
            warning: SHARD_AMBER,
            danger: 0xFFF8846F,
            // No cyan: information reads as secondary text.
            info: text_secondary,
            panel_base: 0,
            hairline: 0x14FFF4E2,
            scrim: 0x8C000000,
            on_danger: 0xFF1A0905,
            window_close: WINDOW_CLOSE,
        }
    }

    /// `AppColors.fromSeed`.
    pub fn from_seed(seed: u32) -> Self {
        let h = hct(seed);
        let tint = TonalPalette::of(h.get_hue(), 10.0);
        let t = |tone| argb(tint.tone(tone));
        Self {
            background: t(6),
            background_deep: t(4),
            // White glass on a thin black film. The film takes light and not hue, so the
            // landscape keeps its colour behind a card, and the lighter the glass, the more
            // of it: text still reads over the lights of the landscape.
            surface1: blend(0x0FFFFFFF, film(BLACK, 0.15)),
            surface2: blend(0x17FFFFFF, film(BLACK, 0.22)),
            surface3: blend(0x21FFFFFF, film(BLACK, 0.30)),
            border: 0x1FFFFFFF,
            border_strong: 0x6CFFFFFF,
            text: t(96),
            text_secondary: t(82),
            text_muted: t(72),
            text_disabled: t(62),
            accent: AccentSet::from_seed(seed),
            success: 0xFF4ADE80,
            warning: 0xFFFBBF24,
            danger: 0xFFFF9292,
            info: 0xFF7DD3FC,
            panel_base: 0,
            hairline: HAIRLINE,
            scrim: SCRIM,
            on_danger: ON_DANGER,
            window_close: WINDOW_CLOSE,
        }
    }

    /// `AppColors.graphite`.
    pub fn graphite(accent: Option<AccentSet>) -> Self {
        Self {
            background: 0xFF212121,
            background_deep: 0xFF171717,
            surface1: 0x0DFFFFFF,
            surface2: 0x14FFFFFF,
            surface3: 0x1CFFFFFF,
            border: 0x1FFFFFFF,
            border_strong: 0x69FFFFFF,
            text: 0xFFECECEC,
            text_secondary: 0xFFBEBEBE,
            text_muted: 0xFFACACAC,
            text_disabled: 0xFF8E8E8E,
            accent: accent.unwrap_or(AccentSet {
                accent: 0xFFFFFFFF,
                hover: 0xFFE6E6E6,
                on_accent: 0xFF0D0D0D,
                container: 0x29FFFFFF,
                on_container: 0xFFFFFFFF,
                glow: 0xFFAEBCFF,
            }),
            success: 0xFF1FC296,
            warning: 0xFFE0B04A,
            danger: 0xFFFF9B9B,
            info: 0xFF8FD4FF,
            panel_base: 0xEB212121,
            hairline: HAIRLINE,
            scrim: SCRIM,
            on_danger: ON_DANGER,
            window_close: WINDOW_CLOSE,
        }
    }

    /// `AppColors.gold`.
    pub fn gold(accent: Option<AccentSet>) -> Self {
        Self {
            background: 0xFF000000,
            background_deep: 0xFF000000,
            surface1: 0x0DFFFFFF,
            surface2: 0x14FFFFFF,
            surface3: 0x1FFFFFFF,
            border: 0x24FFFFFF,
            border_strong: 0x74FFFFFF,
            text: 0xFFE5E5E5,
            text_secondary: 0xFFBABABA,
            text_muted: 0xFFA6A6A6,
            text_disabled: 0xFF8C8C8C,
            accent: accent.unwrap_or(AccentSet {
                accent: 0xFFF1C40F,
                hover: 0xFFFAC814,
                on_accent: 0xFF121212,
                container: 0x2EF1C40F,
                on_container: 0xFFF8E187,
                glow: 0xFFF1C40F,
            }),
            success: 0xFF21C45D,
            warning: 0xFFF39C12,
            danger: 0xFFFF7F70,
            info: 0xFF7DD3FC,
            panel_base: 0xF0000000,
            hairline: HAIRLINE,
            scrim: SCRIM,
            on_danger: ON_DANGER,
            window_close: WINDOW_CLOSE,
        }
    }

    /// The style over a photo of the user, whose lights [`crate::backdrop::Pixels::tame`]
    /// keeps down to [`GROUND_MAX`]: the glass turns nearly opaque and dark, and what is
    /// written on the page goes one step brighter. Main text stays the brightest.
    pub fn over_photo(self) -> Self {
        let on_film = |c| blend(c, film(self.background, PHOTO_FILM));
        Self {
            surface1: on_film(self.surface1),
            surface2: on_film(self.surface2),
            surface3: on_film(self.surface3),
            border_strong: if self.border_strong >> 24 == 0xFF {
                self.text_muted
            } else {
                0x7AFFFFFF
            },
            text_secondary: blend(film(self.text, 0.5), self.text_secondary),
            text_muted: self.text_secondary,
            text_disabled: self.text_muted,
            accent: AccentSet {
                container: on_film(self.accent.container),
                ..self.accent
            },
            ..self
        }
    }

    /// `StyleSpec.palette`: colors of the style with the chosen accent (`None` = that of the
    /// style). Shard ignores it ([`Style::fixed_accent`]).
    pub fn for_style(style: Style, accent: Option<u32>) -> Self {
        match style {
            Style::Shard => Self::shard(),
            Style::Graphite => Self::graphite(accent.map(AccentSet::from_seed)),
            Style::Sebaspi => Self::gold(accent.map(AccentSet::from_seed)),
            Style::Landscape | Style::Aurora => Self::from_seed(accent.unwrap_or(style.accent())),
        }
    }
}

/// Brand tones (`BrandMarkPainter`): HCT of the accent at 88/72/56/42.
pub fn brand_tones(accent: u32) -> [u32; 4] {
    let h = hct(accent);
    [88.0, 72.0, 56.0, 42.0].map(|t| argb(Hct::from(h.get_hue(), h.get_chroma(), t).into()))
}

/// Color with the hue shifted (`HSLColor.withHue(hue + delta)`), for the second halo of the
/// "aurora" background.
pub fn rotate_hue(argb_: u32, delta: f64) -> u32 {
    let (r, g, b) = (
        ((argb_ >> 16) & 0xff) as f64 / 255.0,
        ((argb_ >> 8) & 0xff) as f64 / 255.0,
        (argb_ & 0xff) as f64 / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d == 0.0 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs())
    };
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = (h.rem_euclid(360.0) + delta).rem_euclid(360.0);
    // HSLColor.toColor
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let q = |v: f64| (((v + m) * 255.0).round().clamp(0.0, 255.0)) as u32;
    (argb_ & 0xFF00_0000) | (q(r1) << 16) | (q(g1) << 8) | q(b1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estilos_por_nombre() {
        for style in Style::ALL {
            assert_eq!(Style::parse(style.name()), style);
        }
        assert_eq!(Style::parse("raro"), Style::Shard);
        assert_eq!(Style::default(), Style::Shard);
        assert_eq!(Style::ALL[0], Style::Shard);
    }

    #[test]
    fn shard_es_el_ambar_tal_cual_con_cualquier_acento() {
        for accent in accents() {
            let c = Colors::for_style(Style::Shard, accent);
            assert_eq!(c, Colors::shard(), "accent {accent:08X?}");
            assert_eq!(c.accent.accent, 0xFFF9AE24);
        }
        assert_eq!(Style::Shard.accent(), 0xFFF9AE24);
        assert_eq!(Style::Shard.radii(), (8.0, 10.0, 12.0));
    }

    #[test]
    fn shard_avisa_en_ambar_e_informa_sin_color() {
        let c = Colors::shard();
        assert_eq!(c.warning, c.accent.accent);
        assert_eq!(c.info, c.text_secondary);
        assert_eq!(c.accent.glow, c.accent.accent);
        assert_eq!(c.panel_base, 0, "opaque surfaces, no glass");
    }

    #[test]
    fn shard_texto_sobre_ambar_llega_a_7() {
        let a = Colors::shard().accent;
        for (name, fill) in [("accent", a.accent), ("hover", a.hover)] {
            let ratio = contrast(a.on_accent, fill);
            assert!(ratio >= 7.0, "on-accent on {name} is {ratio:.2}:1");
        }
        let ratio = contrast(a.on_container, a.container);
        assert!(ratio >= 7.0, "on-accent-container is {ratio:.2}:1");
    }

    #[test]
    fn shard_roles_de_texto_se_leen_en_todas_las_superficies() {
        let c = Colors::shard();
        for (ground, bg) in grounds(&c) {
            for (role, fg, min) in [
                ("text", c.text, 7.0),
                ("text-secondary", c.text_secondary, 4.5),
                ("text-muted", c.text_muted, 4.5),
                ("accent", c.accent.accent, 4.5),
                ("success", c.success, 4.5),
                ("danger", c.danger, 4.5),
                ("text-disabled", c.text_disabled, 3.0),
                ("border-strong", over(c.border_strong, bg), 3.0),
            ] {
                let ratio = contrast(fg, bg);
                assert!(ratio >= min, "{role} on {ground} is {ratio:.2}:1");
            }
        }
    }

    /// `#RRGGBB` or `#RRGGBBAA` of Slint as ARGB.
    fn slint_hex(hex: &str) -> u32 {
        let v = u32::from_str_radix(hex, 16).unwrap();
        match hex.len() {
            6 => 0xFF00_0000 | v,
            8 => v.rotate_right(8),
            _ => panic!("#{hex} is not a colour"),
        }
    }

    /// The defaults of `Palette` in theme.slint are Shard: they are what the frames before
    /// `apply()` show and what any window that never calls it paints.
    #[test]
    fn paleta_de_slint_por_defecto_es_shard() {
        let src = include_str!("../slint/theme.slint");
        let default = |name: &str| {
            let key = format!("in-out property <color> {name}: #");
            let at = src
                .find(&key)
                .unwrap_or_else(|| panic!("no {name} in Palette"))
                + key.len();
            slint_hex(&src[at..at + src[at..].find(';').unwrap()])
        };
        let c = Colors::shard();
        for (name, want) in [
            ("background", c.background),
            ("background-deep", c.background_deep),
            ("surface1", c.surface1),
            ("surface2", c.surface2),
            ("surface3", c.surface3),
            ("border", c.border),
            ("border-strong", c.border_strong),
            ("text", c.text),
            ("text-secondary", c.text_secondary),
            ("text-muted", c.text_muted),
            ("text-disabled", c.text_disabled),
            ("accent", c.accent.accent),
            ("accent-hover", c.accent.hover),
            ("on-accent", c.accent.on_accent),
            ("accent-container", c.accent.container),
            ("on-accent-container", c.accent.on_container),
            ("glow", c.accent.glow),
            ("success", c.success),
            ("warning", c.warning),
            ("danger", c.danger),
            ("info", c.info),
            ("panel-base", c.panel_base),
            ("hairline", c.hairline),
            ("scrim", c.scrim),
            ("on-danger", c.on_danger),
            ("window-close", c.window_close),
        ] {
            assert_eq!(default(name), want, "Palette.{name}");
        }
        let key = "in-out property <[color]> brand: [";
        let at = src.find(key).unwrap() + key.len();
        let brand: Vec<u32> = src[at..at + src[at..].find(']').unwrap()]
            .split(',')
            .map(|h| slint_hex(h.trim().trim_start_matches('#')))
            .collect();
        assert_eq!(brand, brand_tones(SHARD_AMBER));
        assert!(src.contains("in-out property <bool> card-border: false;"));
        assert!(!Style::default().card_border());
    }

    #[test]
    fn solo_shard_deja_las_tarjetas_sin_linea() {
        for style in Style::ALL {
            assert_eq!(style.card_border(), style != Style::Shard, "{style:?}");
        }
    }

    /// `border` is a divider: seen on every surface, but quiet.
    #[test]
    fn la_linea_de_shard_se_ve_sin_gritar() {
        let c = Colors::shard();
        for (ground, bg) in grounds(&c) {
            let ratio = contrast(c.border, bg);
            assert!(
                (1.2..=1.8).contains(&ratio),
                "border on {ground} is {ratio:.2}:1"
            );
        }
    }

    #[test]
    fn grafito_sin_acento_es_el_de_los_goldens() {
        let c = Colors::for_style(Style::Graphite, None);
        assert_eq!(c.accent.accent, 0xFFFFFFFF);
        assert_eq!(c.background, 0xFF212121);
    }

    #[test]
    fn marca_gris_con_acento_blanco() {
        // `Hct.from(hue, chroma, tone)` of white in Dart.
        assert_eq!(
            brand_tones(0xFFFFFFFF),
            [0xFFDCDDDD, 0xFFB0B1B1, 0xFF858687, 0xFF626364]
        );
    }

    /// `fg` painted over the opaque `bg` (ARGB).
    fn over(fg: u32, bg: u32) -> u32 {
        let a = (fg >> 24) as f64 / 255.0;
        let ch = |shift: u32| {
            let (f, b) = (((fg >> shift) & 0xff) as f64, ((bg >> shift) & 0xff) as f64);
            ((f * a + b * (1.0 - a)).round() as u32) << shift
        };
        0xFF00_0000 | ch(16) | ch(8) | ch(0)
    }

    /// WCAG 2.x contrast ratio of two opaque colours.
    fn contrast(a: u32, b: u32) -> f64 {
        let lum = |c: u32| {
            let lin = |shift: u32| {
                let v = ((c >> shift) & 0xff) as f64 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(16) + 0.7152 * lin(8) + 0.0722 * lin(0)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// The page and every surface as they reach the screen: the surfaces are translucent,
    /// so each one is painted over the page first. Two stack: a field (surface1) inside a
    /// dialog (surface2), and a hover row (surface2) inside a card (surface1).
    ///
    /// The seeded styles (Paisaje, Aurora) are measured against their flat background
    /// only: on screen their page is the art with a dimming layer, which this does not see.
    fn grounds(c: &Colors) -> [(&'static str, u32); 6] {
        let (s1, s2) = (
            over(c.surface1, c.background),
            over(c.surface2, c.background),
        );
        [
            ("background", c.background),
            ("surface1", s1),
            ("surface2", s2),
            ("surface3", over(c.surface3, c.background)),
            ("surface1 over surface2", over(c.surface1, s2)),
            ("surface2 over surface1", over(c.surface2, s1)),
        ]
    }

    #[test]
    fn texto_apagado_llega_a_4_5_en_todas_las_superficies() {
        // The style's own accent and every preset: in the seeded styles the accent tints
        // the greys.
        for (style, accent) in styles_and_accents() {
            let c = Colors::for_style(style, accent);
            for (ground, bg) in grounds(&c) {
                let ratio = contrast(c.text_muted, bg);
                assert!(
                    ratio >= 4.5,
                    "{style:?} with accent {accent:08X?}: text-muted {:08X} on {ground} {bg:08X} \
                     is {ratio:.2}:1",
                    c.text_muted
                );
            }
        }
    }

    /// Every accent a style can have: its own, the presets and those that were presets before.
    fn accents() -> impl Iterator<Item = Option<u32>> {
        std::iter::once(None)
            .chain(crate::settings::ACCENT_PRESETS.map(Some))
            .chain(crate::settings::PAST_ACCENT_PRESETS.map(Some))
    }

    fn styles_and_accents() -> impl Iterator<Item = (Style, Option<u32>)> {
        Style::ALL
            .into_iter()
            .flat_map(|s| accents().map(move |a| (s, a)))
    }

    #[test]
    fn lo_apagado_y_los_bordes_llegan_a_3_en_todas_las_superficies() {
        for (style, accent) in styles_and_accents() {
            let c = Colors::for_style(style, accent);
            for (ground, bg) in grounds(&c) {
                for (role, fg) in [
                    ("text-disabled", c.text_disabled),
                    ("border-strong", over(c.border_strong, bg)),
                ] {
                    let ratio = contrast(fg, bg);
                    assert!(
                        ratio >= 3.0,
                        "{style:?} with {accent:08X?}: {role} on {ground} {bg:08X} is {ratio:.2}:1"
                    );
                }
                let (muted, off) = (contrast(c.text_muted, bg), contrast(c.text_disabled, bg));
                assert!(off < muted, "{style:?}: what is off has to look off");
            }
        }
    }

    /// Over a photo: the page is as light as [`GROUND_MAX`] lets it be, in any hue.
    #[test]
    fn sobre_una_foto_se_lee_todo() {
        for (style, accent) in styles_and_accents() {
            let c = Colors::for_style(style, accent).over_photo();
            // The brightest grey, red and blue the page can have.
            for page in [0xFF414141, 0xFF8B0F0F, 0xFF2A3F90] {
                for (ground, bg) in grounds(&Colors {
                    background: page,
                    ..c
                }) {
                    for (role, fg, min) in [
                        ("text", c.text, 7.0),
                        ("text-secondary", c.text_secondary, 4.5),
                        ("text-muted", c.text_muted, 4.5),
                        ("text-disabled", c.text_disabled, 3.0),
                        ("border-strong", over(c.border_strong, bg), 3.0),
                    ] {
                        let ratio = contrast(fg, bg);
                        assert!(
                            ratio >= min,
                            "{style:?} {accent:08X?}: {role} on {ground} {bg:08X} is {ratio:.2}:1"
                        );
                    }
                }
            }
        }
    }

    /// The focus ring and the black line inside it: 9:1 between them, so on any art one of the two
    /// has 3:1 with what is behind.
    #[test]
    fn el_anillo_se_ve_sobre_todo() {
        let hues = (0..12).map(|i| Some(rotate_hue(0xFFFF0000, 30.0 * i as f64)));
        for accent in accents().chain(hues) {
            for style in Style::ALL {
                let ring = Colors::for_style(style, accent).accent.accent;
                let ratio = contrast(ring, BLACK);
                assert!(
                    ratio >= 9.0,
                    "{style:?} with {accent:08X?}: {ring:08X} is {ratio:.2}:1"
                );
            }
        }
    }

    #[test]
    fn girar_tono() {
        assert_eq!(rotate_hue(0xFFFF0000, 120.0), 0xFF00FF00);
        assert_eq!(rotate_hue(0x80FFFFFF, 50.0), 0x80FFFFFF);
    }
}
