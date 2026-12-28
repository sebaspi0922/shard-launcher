//! Procedural art from `app/lib/ui/widgets/art.dart`, ported 1:1: same hash, same
//! random generator as Dart and same HCT colors, so the landscapes come out the same
//! as in Flutter. It is rasterized on the CPU.

use material_colors::{color::Rgb, hct::Hct};

/// FNV-1a over UTF-16 units, like `stableHash` in Dart.
pub fn stable_hash(s: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for unit in s.encode_utf16() {
        h ^= unit as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

pub fn hue_for(id: &str) -> f64 {
    (stable_hash(id) % 360) as f64
}

/// `dart:math` `Random(seed)` de la VM (multiply-with-carry de 64 bits).
pub struct DartRandom(u64);

impl DartRandom {
    pub fn new(seed: i64) -> Self {
        let mut n = seed as u64;
        n = (!n).wrapping_add(n << 21);
        n ^= n >> 24;
        n = n.wrapping_mul(265);
        n ^= n >> 14;
        n = n.wrapping_mul(21);
        n ^= n >> 28;
        n = n.wrapping_add(n << 31);
        if n == 0 {
            n = 0x5a17;
        }
        let mut r = Self(n);
        for _ in 0..4 {
            r.next_state();
        }
        r
    }

    fn next_state(&mut self) {
        const A: u64 = 0xffffda61;
        let lo = self.0 & 0xFFFF_FFFF;
        let hi = self.0 >> 32;
        self.0 = A.wrapping_mul(lo).wrapping_add(hi);
    }

    pub fn next_int(&mut self, max: u32) -> u32 {
        let max = max as u64;
        if max.isolate_lowest_one() == max {
            self.next_state();
            return (self.0 & 0xFFFF_FFFF & (max - 1)) as u32;
        }
        loop {
            self.next_state();
            let rnd32 = self.0 & 0xFFFF_FFFF;
            let result = rnd32 % max;
            if rnd32 - result + max <= 1 << 32 {
                return result as u32;
            }
        }
    }

    pub fn next_double(&mut self) -> f64 {
        let a = self.next_int(1 << 26) as f64;
        let b = self.next_int(1 << 27) as f64;
        (a * (1u64 << 27) as f64 + b) / (1u64 << 53) as f64
    }
}

/// Color lineal simple (0–255 por canal, alfa 0–1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const fn hex(argb: u32) -> Self {
        Self {
            r: ((argb >> 16) & 0xff) as f64,
            g: ((argb >> 8) & 0xff) as f64,
            b: (argb & 0xff) as f64,
            a: ((argb >> 24) & 0xff) as f64 / 255.0,
        }
    }
    pub fn alpha(self, a: f64) -> Self {
        Self { a, ..self }
    }
    pub fn lerp(self, o: Self, t: f64) -> Self {
        Self {
            r: self.r + (o.r - self.r) * t,
            g: self.g + (o.g - self.g) * t,
            b: self.b + (o.b - self.b) * t,
            a: self.a + (o.a - self.a) * t,
        }
    }
}

impl From<Rgba> for slint::Color {
    fn from(c: Rgba) -> Self {
        slint::Color::from_argb_u8(
            (c.a * 255.0).round() as u8,
            c.r.round() as u8,
            c.g.round() as u8,
            c.b.round() as u8,
        )
    }
}

pub fn tone(hue: f64, chroma: f64, tone: f64) -> Rgba {
    let rgb: Rgb = Hct::from(hue.rem_euclid(360.0), chroma, tone).into();
    Rgba {
        r: rgb.red as f64,
        g: rgb.green as f64,
        b: rgb.blue as f64,
        a: 1.0,
    }
}

struct Biome {
    hue: f64,
    chroma: f64,
    tone: f64,
    top_hue: f64,
    top_chroma: f64,
    top_tone: f64,
}

const BIOMES: [Biome; 6] = [
    Biome {
        hue: 135.0,
        chroma: 34.0,
        tone: 34.0,
        top_hue: 128.0,
        top_chroma: 52.0,
        top_tone: 52.0,
    },
    Biome {
        hue: 80.0,
        chroma: 30.0,
        tone: 60.0,
        top_hue: 85.0,
        top_chroma: 34.0,
        top_tone: 74.0,
    },
    Biome {
        hue: 230.0,
        chroma: 10.0,
        tone: 70.0,
        top_hue: 230.0,
        top_chroma: 6.0,
        top_tone: 94.0,
    },
    Biome {
        hue: 40.0,
        chroma: 46.0,
        tone: 42.0,
        top_hue: 55.0,
        top_chroma: 40.0,
        top_tone: 58.0,
    },
    Biome {
        hue: 140.0,
        chroma: 26.0,
        tone: 32.0,
        top_hue: 350.0,
        top_chroma: 40.0,
        top_tone: 78.0,
    },
    Biome {
        hue: 150.0,
        chroma: 28.0,
        tone: 22.0,
        top_hue: 145.0,
        top_chroma: 40.0,
        top_tone: 36.0,
    },
];

/// Colour of a rectangle: the same everywhere, by height or by pixel. Heights and pixels are
/// given by their centre, in physical px.
enum Paint {
    Solid(Rgba),
    Row(Box<dyn Fn(f64) -> Rgba>),
    Pixel(Box<dyn Fn(f64, f64) -> Rgba>),
}

struct Rect {
    l: f64,
    t: f64,
    r: f64,
    b: f64,
    paint: Paint,
}

/// RGBA canvas on the CPU with "source over" blending and edge coverage. It keeps the
/// rectangles and paints them row by row: the colours are blended in `f64`, and a whole hero
/// of those would take 13 MB.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    rects: Vec<Rect>,
}

fn blend(p: &mut [f64; 4], c: Rgba, cover: f64) {
    let a = c.a * cover;
    if a <= 0.0 {
        return;
    }
    let [r, g, b, under] = *p;
    let out_a = a + under * (1.0 - a);
    let mix = |v: f64, p: f64| (v * a + p * under * (1.0 - a)) / out_a;
    *p = [mix(c.r, r), mix(c.g, g), mix(c.b, b), out_a];
}

/// `v.round()` as a byte, without the call to libm that `round` is on x86-64.
fn byte(v: f64) -> u8 {
    let v = v.max(0.0);
    let whole = v as u32;
    (whole + u32::from(v - whole as f64 >= 0.5)).min(255) as u8
}

/// `f`, without repeating it while the pixel does not change: a row is a few runs of the same
/// colour.
fn by_runs<T: Copy>(f: impl Fn([f64; 4]) -> T) -> impl FnMut([f64; 4]) -> T {
    let mut last = ([0.0; 4], f([0.0; 4]));
    move |p| {
        if p != last.0 {
            last = (p, f(p));
        }
        last.1
    }
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            rects: Vec::new(),
        }
    }

    /// Rectangle with fractional coverage at the edges (antialiasing).
    pub fn rect(&mut self, l: f64, t: f64, r: f64, b: f64, color: Rgba) {
        self.push(l, t, r, b, Paint::Solid(color));
    }

    fn push(&mut self, l: f64, t: f64, r: f64, b: f64, paint: Paint) {
        self.rects.push(Rect { l, t, r, b, paint });
    }

    /// Paints into `out`, RGBA and not premultiplied.
    fn paint(&self, out: &mut [u8]) {
        let mut row = vec![[0.0; 4]; self.w];
        for (y, out) in out.chunks_exact_mut((self.w * 4).max(1)).enumerate() {
            row.fill([0.0; 4]);
            for rect in &self.rects {
                rect.paint_row(y as f64, &mut row);
            }
            let mut bytes = by_runs(|p| [byte(p[0]), byte(p[1]), byte(p[2]), byte(p[3] * 255.0)]);
            for (out, p) in out.as_chunks_mut::<4>().0.iter_mut().zip(&row) {
                *out = bytes(*p);
            }
        }
    }

    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = vec![0; self.w * self.h * 4];
        self.paint(&mut out);
        out
    }

    pub fn image(&self) -> slint::Image {
        let mut px = slint::SharedPixelBuffer::new(self.w as u32, self.h as u32);
        self.paint(px.make_mut_bytes());
        slint::Image::from_rgba8(px)
    }
}

impl Rect {
    /// Blends the part of the rectangle that is in row `y`.
    fn paint_row(&self, y: f64, row: &mut [[f64; 4]]) {
        let cy = self.b.min(y + 1.0) - self.t.max(y);
        let x0 = self.l.max(0.0).floor() as usize;
        let x1 = self.r.min(row.len() as f64).ceil() as usize;
        if cy <= 0.0 || x0 >= x1 {
            return;
        }
        let color = match &self.paint {
            Paint::Pixel(color) => {
                for (x, p) in (x0..).zip(&mut row[x0..x1]) {
                    blend(p, color(x as f64 + 0.5, y + 0.5), self.cover(x) * cy);
                }
                return;
            }
            Paint::Row(color) => color(y + 0.5),
            Paint::Solid(color) => *color,
        };
        // Only the first and the last pixel can be half covered.
        for x in [x0, x1 - 1].into_iter().take(x1 - x0) {
            blend(&mut row[x], color, self.cover(x) * cy);
        }
        let Some(inside) = row.get_mut(x0 + 1..x1 - 1) else {
            return;
        };
        if color.a * cy == 1.0 {
            inside.fill([color.r, color.g, color.b, 1.0]);
        } else {
            let mut blended = by_runs(|mut p| {
                blend(&mut p, color, cy);
                p
            });
            for p in inside {
                *p = blended(*p);
            }
        }
    }

    /// Part of the width of pixel `x` that the rectangle covers.
    fn cover(&self, x: usize) -> f64 {
        let x = x as f64;
        (self.r.min(x + 1.0) - self.l.max(x)).clamp(0.0, 1.0)
    }
}

/// The sun of a landscape: its centre and half its side, from the two first draws of `rnd`.
fn place_sun(rnd: &mut DartRandom, w: f64, h: f64) -> (f64, f64, f64) {
    (
        w * (0.6 + rnd.next_double() * 0.28),
        h * (0.2 + rnd.next_double() * 0.12),
        (w.min(h) * 0.045).clamp(5.0, 18.0),
    )
}

/// The sky of a landscape: its colour at the top and at the bottom.
fn sky(hash: u32) -> (Rgba, Rgba) {
    let hue = (hash % 360) as f64;
    (tone(hue, 36.0, 18.0), tone(hue + 25.0, 44.0, 46.0))
}

/// The sun of a landscape, in logical px, and the colour of the sky at its height.
pub struct Sun {
    pub x: f64,
    pub y: f64,
    pub half: f64,
    pub sky: Rgba,
}

/// Where [`landscape`] paints the sun of `seed` at that logical size.
pub fn sun(seed: &str, w: f64, h: f64) -> Sun {
    let hash = stable_hash(seed);
    let (x, y, half) = place_sun(&mut DartRandom::new(hash as i64), w, h);
    let (top, bottom) = sky(hash);
    Sun {
        x,
        y,
        half,
        sky: top.lerp(bottom, y / h),
    }
}

/// Block landscape (`_LandscapePainter.paint`). `scale` = physical pixels per logical
/// pixel.
pub fn landscape(seed: &str, block: f64, w: f64, h: f64, scale: f64) -> Canvas {
    let hash = stable_hash(seed);
    let sky_hue = (hash % 360) as f64;
    let biome = &BIOMES[((hash >> 9) as usize) % BIOMES.len()];
    let mut rnd = DartRandom::new(hash as i64);
    let (pw, ph) = ((w * scale).round() as usize, (h * scale).round() as usize);
    let mut cv = Canvas::new(pw, ph);
    let s = scale;

    let (sky_top, sky_bottom) = sky(hash);
    let (pw_f, ph_f) = (pw as f64, ph as f64);
    let gradient = move |y: f64| sky_top.lerp(sky_bottom, y / ph_f);
    cv.push(0.0, 0.0, pw_f, ph_f, Paint::Row(Box::new(gradient)));

    let sun = place_sun(&mut rnd, w, h);
    let r = sun.2;
    let halo = tone(sky_hue + 40.0, 40.0, 85.0);
    let (hx, hy, hr) = (sun.0 * s, sun.1 * s, r * 5.0 * s);
    let glow = move |x: f64, y: f64| {
        let d = ((x - hx).powi(2) + (y - hy).powi(2)).sqrt() / hr;
        if d >= 1.0 {
            halo.alpha(0.0)
        } else {
            halo.alpha(0.32 * (1.0 - d))
        }
    };
    cv.push(
        hx - hr,
        hy - hr,
        hx + hr,
        hy + hr,
        Paint::Pixel(Box::new(glow)),
    );
    let outer = tone(sky_hue + 40.0, 24.0, 90.0).alpha(0.9);
    cv.rect(
        (sun.0 - r) * s,
        (sun.1 - r) * s,
        (sun.0 + r) * s,
        (sun.1 + r) * s,
        outer,
    );
    let inner = tone(sky_hue + 40.0, 10.0, 98.0);
    let ir = r * 0.6;
    cv.rect(
        (sun.0 - ir) * s,
        (sun.1 - ir) * s,
        (sun.0 + ir) * s,
        (sun.1 + ir) * s,
        inner,
    );

    let layers = [(0.56, 0.14, 0.5), (0.70, 0.12, 0.22), (0.84, 0.08, 0.0)];
    let cols = (w / block).ceil() as usize + 1;
    for (i, (base, amp, fog)) in layers.into_iter().enumerate() {
        let shade = 1.0 - (2 - i) as f64 * 0.12;
        let fogged = |c: Rgba| c.lerp(sky_bottom, fog);
        let body = fogged(tone(biome.hue, biome.chroma, biome.tone * shade));
        let top = fogged(tone(
            biome.top_hue,
            biome.top_chroma,
            biome.top_tone * shade,
        ));
        let mut y = base + (rnd.next_double() - 0.5) * amp;
        let mut run: i32 = 0;
        for c in 0..cols {
            if run <= 0 {
                y += (rnd.next_int(5) as f64 - 2.0) * (block / h);
                y = y.clamp(base - amp, base + amp);
                run = 1 + rnd.next_int(3) as i32;
            }
            run -= 1;
            let py = (y * h / block).round() * block;
            let x = c as f64 * block;
            cv.rect(x * s, py * s, (x + block + 0.5) * s, h * s, body);
            cv.rect(
                x * s,
                py * s,
                (x + block + 0.5) * s,
                (py + block * 0.34) * s,
                top,
            );
        }
    }

    // Bottom vignette: transparent up to 45 % and black from 45 % down.
    let vignette = move |y: f64| {
        let t = ((y / ph_f - 0.45) / 0.55).clamp(0.0, 1.0);
        Rgba::hex(0xFF000000).alpha(0.45 * t)
    };
    cv.push(0.0, 0.0, pw_f, ph_f, Paint::Row(Box::new(vignette)));
    cv
}

/// Colors of the instance icon gradient (top-left, bottom-right).
pub fn icon_colors(id: &str) -> (Rgba, Rgba) {
    let hue = hue_for(id);
    // Tone 55 and not more: the white initials have to read on the light corner.
    (tone(hue + 25.0, 45.0, 55.0), tone(hue - 15.0, 45.0, 34.0))
}

/// Initials like `InstanceIcon._initials`.
pub fn initials(name: &str) -> String {
    let s: String = name
        .split_whitespace()
        .take(2)
        .filter_map(|w| w.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    if s.is_empty() { "?".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_igual_que_dart() {
        // Valores de `stableHash` calculados en Dart (FNV-1a 32 bits).
        assert_eq!(stable_hash(""), 0x811c9dc5);
        assert_eq!(stable_hash("a"), 0xe40c292c);
    }

    #[test]
    fn random_igual_que_dart() {
        // `Random(42)`: nextInt(100) ×3 en la VM de Dart 3.15.
        let mut r = DartRandom::new(42);
        let got = [r.next_int(100), r.next_int(100), r.next_int(100)];
        assert_eq!(got, [87, 58, 4]);
        // Real seed of a card: `Random(stableHash('survival-amigos'))`.
        let mut r = DartRandom::new(stable_hash("survival-amigos") as i64);
        assert_eq!(r.next_double(), 0.4945766371811895);
        assert_eq!((r.next_int(5), r.next_int(3)), (1, 0));
    }

    /// The brightest pixel of a landscape is in the square where `sun` says.
    #[test]
    fn sun_is_where_it_is_painted() {
        for (seed, w, h) in [
            ("survival-amigos", 1140.0, 492.0),
            ("vanilla-puro", 836.0, 204.0),
        ] {
            let cv = landscape(seed, 18.0, w, h, 1.0);
            let px = cv.to_rgba();
            let light = |i: &usize| px[i * 4..][..3].iter().map(|&v| v as u32).sum::<u32>();
            let i = (0..cv.w * cv.h).max_by_key(light).unwrap();
            let (x, y) = ((i % cv.w) as f64 + 0.5, (i / cv.w) as f64 + 0.5);
            let sun = sun(seed, w, h);
            assert!(
                (x - sun.x).abs() <= sun.half && (y - sun.y).abs() <= sun.half,
                "{seed}: {x}, {y}"
            );
        }
    }

    /// The same pixels as painting every rectangle whole, one after the other.
    #[test]
    fn painting_by_rows_changes_no_pixel() {
        let reference = |cv: &Canvas| -> Vec<u8> {
            let mut px = vec![[0.0; 4]; cv.w * cv.h];
            for rect in &cv.rects {
                for (i, p) in px.iter_mut().enumerate() {
                    let (x, y) = (i % cv.w, (i / cv.w) as f64);
                    let cy = (rect.b.min(y + 1.0) - rect.t.max(y)).clamp(0.0, 1.0);
                    let color = match &rect.paint {
                        Paint::Solid(c) => *c,
                        Paint::Row(c) => c(y + 0.5),
                        Paint::Pixel(c) => c(x as f64 + 0.5, y + 0.5),
                    };
                    blend(p, color, rect.cover(x) * cy);
                }
            }
            px.iter()
                .flat_map(|p| [p[0], p[1], p[2], p[3] * 255.0])
                .map(|v| v.round().clamp(0.0, 255.0) as u8)
                .collect()
        };
        for (seed, w, h, scale) in [
            ("survival-amigos", 204.0, 88.0, 1.0),
            ("vanilla-puro", 141.3, 57.7, 1.5),
            ("create-aeronautica", 96.0, 96.0, 22.0 / 96.0),
            ("quilt-pruebas", 1.0, 1.0, 1.25),
        ] {
            let cv = landscape(seed, 18.0, w, h, scale);
            assert!(cv.to_rgba() == reference(&cv), "{seed}");
        }
        for v in [-3.0, 0.0, 0.49999999999999994, 0.5, 1.5, 254.5, 300.0] {
            assert_eq!(byte(v), v.round().clamp(0.0, 255.0) as u8, "{v}");
        }
    }

    #[test]
    fn iniciales() {
        assert_eq!(initials("Survival con amigos"), "SC");
        assert_eq!(initials("Create: Aeronáutica"), "CA");
        assert_eq!(initials("   "), "?");
    }
}
