//! Fondos que Slint no sabe pintar y se rasterizan aquí, en CPU
//! (`app/lib/ui/shell/backdrop.dart`, `widgets/ascii_sphere.dart` y
//! `widgets/art.dart` `Backdrop`):
//!
//! - paisaje de bloques o imagen propia, con desenfoque (Slint no tiene
//!   filtro de blur: se desenfoca una vez al cambiar tamaño o ajuste);
//! - los dos halos del estilo «aurora»;
//! - halo y esfera ASCII del estilo «sebaspi» (la esfera, a 15 fps).
//!
//! Todo a escala física. El oscurecido va en Slint (un degradado encima).

use std::path::Path;

use ab_glyph::{Font, FontRef, PxScale, point};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::art;

/// Semilla del paisaje de fondo (`kBackdropLandscapeSeed`).
pub const LANDSCAPE_SEED: &str = "shard-ocaso";

/// Imagen RGBA sin premultiplicar.
pub struct Pixels {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Pixels {
    pub fn image(&self) -> Image {
        Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
            &self.px,
            self.w as u32,
            self.h as u32,
        ))
    }
}

fn physical(v: f64, scale: f64) -> usize {
    ((v * scale).round() as usize).max(1)
}

/// Tamaños de las tres pasadas de caja que aproximan una gaussiana de
/// `sigma` (como el desenfoque por software de Skia).
fn box_sizes(sigma: f64) -> [usize; 3] {
    let n = 3.0;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = ideal.floor() as i64;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m = ((12.0 * sigma * sigma - n * (wl * wl) as f64 - 4.0 * n * wl as f64 - 3.0 * n)
        / (-4.0 * wl as f64 - 4.0))
        .round() as i64;
    let mut out = [0; 3];
    for (i, o) in out.iter_mut().enumerate() {
        *o = (if (i as i64) < m { wl } else { wu }).max(1) as usize;
    }
    out
}

/// Una pasada de caja horizontal sobre una fila `src` (canales RGB
/// intercalados), con los bordes extendidos (`TileMode.clamp`). Las sumas
/// van en el mismo orden que siempre (la ventana inicial de izquierda a
/// derecha y luego `acc += entra - sale`), así que el resultado no cambia
/// ni un bit; solo los bordes llevan el recorte de índices.
fn box_fila(src: &[f32], dst: &mut [f32], radius: usize) {
    let w = src.len() / 3;
    let norm = 1.0 / (2 * radius + 1) as f32;
    let mut acc = [0f32; 3];
    for i in 0..=2 * radius {
        let x = i.saturating_sub(radius).min(w - 1);
        for (c, a) in acc.iter_mut().enumerate() {
            *a += src[x * 3 + c];
        }
    }
    // Donde ni el que entra ni el que sale necesitan recorte: `a..b`.
    let (a, b) = if w > 2 * radius + 1 {
        (radius, w - radius - 1)
    } else {
        (w, w)
    };
    let borde = |x: usize, acc: &mut [f32; 3], out: &mut [f32]| {
        let (hi, lo) = ((x + radius + 1).min(w - 1), x.saturating_sub(radius));
        for c in 0..3 {
            out[x * 3 + c] = acc[c] * norm;
            acc[c] += src[hi * 3 + c] - src[lo * 3 + c];
        }
    };
    for x in 0..a {
        borde(x, &mut acc, dst);
    }
    if a < b {
        let sale = src[(a - radius) * 3..].as_chunks::<3>().0.iter();
        let entra = src[(a + radius + 1) * 3..].as_chunks::<3>().0.iter();
        for ((o, e), s) in dst[a * 3..b * 3]
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(entra)
            .zip(sale)
        {
            for c in 0..3 {
                o[c] = acc[c] * norm;
                acc[c] += e[c] - s[c];
            }
        }
    }
    for x in b..w {
        borde(x, &mut acc, dst);
    }
}

/// Pasada vertical de una franja de columnas, con un acumulador por columna
/// y canal. Cada elemento suma en el mismo orden que la pasada horizontal
/// sobre la imagen traspuesta, pero las filas se leen y se escriben seguidas.
/// `src[y]` y `dst[y]` son el trozo de la franja en la fila `y`.
fn box_columnas(src: &[&mut [f32]], dst: &mut [&mut [f32]], radius: usize) {
    let h = src.len();
    let norm = 1.0 / (2 * radius + 1) as f32;
    let mut acc = vec![0f32; src[0].len()];
    for i in 0..=2 * radius {
        for (a, v) in acc
            .iter_mut()
            .zip(src[i.saturating_sub(radius).min(h - 1)].iter())
        {
            *a += v;
        }
    }
    for (y, out) in dst.iter_mut().enumerate() {
        let entra = &*src[(y + radius + 1).min(h - 1)];
        let sale = &*src[y.saturating_sub(radius)];
        for (((o, a), e), s) in out.iter_mut().zip(acc.iter_mut()).zip(entra).zip(sale) {
            *o = *a * norm;
            *a += e - s;
        }
    }
}

/// Las tres pasadas horizontales de las filas `px` (RGBA) de una imagen de
/// ancho `w`, fila a fila (cada una cabe en la caché): `a` y `b` son
/// búferes de trabajo de las mismas filas; el resultado queda en `b`.
fn filas_horizontales(px: &[u8], a: &mut [f32], b: &mut [f32], w: usize, radios: [usize; 3]) {
    for ((px, a), b) in px
        .chunks_exact(w * 4)
        .zip(a.chunks_exact_mut(w * 3))
        .zip(b.chunks_exact_mut(w * 3))
    {
        for (c, a) in px
            .as_chunks::<4>()
            .0
            .iter()
            .zip(a.as_chunks_mut::<3>().0.iter_mut())
        {
            a.copy_from_slice(&[c[0] as f32, c[1] as f32, c[2] as f32]);
        }
        box_fila(a, b, radios[0]);
        box_fila(b, a, radios[1]);
        box_fila(a, b, radios[2]);
    }
}

/// Las tres pasadas verticales de una franja de columnas, que parten de `b`,
/// y el paso de vuelta a bytes en `px`. Las columnas no dependen unas de
/// otras, así que cada franja va por su cuenta. El resultado queda en `px`.
fn franja_vertical(
    b: &mut [&mut [f32]],
    a: &mut [&mut [f32]],
    px: &mut [&mut [u8]],
    radios: [usize; 3],
) {
    box_columnas(b, a, radios[0]);
    box_columnas(a, b, radios[1]);
    box_columnas(b, a, radios[2]);
    for (a, px) in a.iter().zip(px.iter_mut()) {
        for (c, a) in px
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(a.as_chunks::<3>().0.iter())
        {
            for k in 0..3 {
                c[k] = a[k].round().clamp(0.0, 255.0) as u8;
            }
            c[3] = 255;
        }
    }
}

/// Parte las filas (de `w` píxeles de `n` elementos) de `buf` en `franjas`
/// franjas de `ancho` píxeles: para cada una, su trozo de cada fila.
fn en_franjas<T>(
    buf: &mut [T],
    w: usize,
    n: usize,
    franjas: usize,
    ancho: usize,
) -> Vec<Vec<&mut [T]>> {
    let mut trozos: Vec<Vec<&mut [T]>> = (0..franjas).map(|_| Vec::new()).collect();
    for fila in buf.chunks_exact_mut(w * n) {
        let mut resto = fila;
        for t in trozos.iter_mut() {
            let (cabeza, cola) = resto.split_at_mut((ancho * n).min(resto.len()));
            t.push(cabeza);
            resto = cola;
        }
    }
    trozos
}

/// Hilos que merece repartir el desenfoque de `w`×`h` píxeles: a una imagen
/// chica no le compensa lanzar ninguno.
fn hilos_para(w: usize, h: usize) -> usize {
    if w * h < 1 << 16 {
        return 1;
    }
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(h / 8)
        .min(w / 8)
        .max(1)
}

/// Desenfoque gaussiano (aprox. de tres cajas) de una imagen opaca.
pub fn blur(p: &mut Pixels, sigma: f64) {
    blur_con_hilos(p, sigma, hilos_para(p.w, p.h));
}

/// Como `blur`, con las filas y las franjas de columnas repartidas en
/// `hilos` hilos. Cada elemento se suma en el mismo orden sea cual sea el
/// reparto: el resultado no depende de `hilos`.
fn blur_con_hilos(p: &mut Pixels, sigma: f64, hilos: usize) {
    if sigma <= 0.5 || p.w == 0 || p.h == 0 {
        return;
    }
    let (w, h) = (p.w, p.h);
    let radios = box_sizes(sigma).map(|s| (s - 1) / 2);
    // Solo dos búferes: cada pasada lee de uno y escribe en el otro.
    let mut a = vec![0f32; w * h * 3];
    let mut b = vec![0f32; w * h * 3];
    let hilos = hilos.clamp(1, h.min(w));

    // Horizontal: las filas son independientes; cada hilo, un grupo de filas.
    let filas = h.div_ceil(hilos);
    std::thread::scope(|sc| {
        let trozos =
            p.px.chunks(filas * w * 4)
                .zip(a.chunks_mut(filas * w * 3))
                .zip(b.chunks_mut(filas * w * 3));
        for ((px, a), b) in trozos {
            if hilos == 1 {
                filas_horizontales(px, a, b, w, radios);
            } else {
                sc.spawn(move || filas_horizontales(px, a, b, w, radios));
            }
        }
    });

    // Vertical: las columnas son independientes; cada hilo, una franja.
    let ancho = w.div_ceil(hilos);
    let trozos_b = en_franjas(&mut b, w, 3, hilos, ancho);
    let trozos_a = en_franjas(&mut a, w, 3, hilos, ancho);
    let trozos_px = en_franjas(&mut p.px, w, 4, hilos, ancho);
    std::thread::scope(|sc| {
        for ((mut b, mut a), mut px) in trozos_b.into_iter().zip(trozos_a).zip(trozos_px) {
            if b[0].is_empty() {
                continue;
            }
            if hilos == 1 {
                franja_vertical(&mut b, &mut a, &mut px, radios);
            } else {
                sc.spawn(move || franja_vertical(&mut b, &mut a, &mut px, radios));
            }
        }
    });
}

/// Paisaje de fondo del estilo «landscape» a pantalla completa.
pub fn landscape(w: f64, h: f64, scale: f64, sigma: f64) -> Pixels {
    let cv = art::landscape(LANDSCAPE_SEED, 26.0, w, h, scale);
    let mut px = cv.to_bgra();
    for p in px.as_chunks_mut::<4>().0.iter_mut() {
        p.swap(0, 2);
        // Bajo el paisaje hay un fondo opaco: la viñeta ya va mezclada.
        p[3] = 255;
    }
    let mut p = Pixels {
        w: cv.w,
        h: cv.h,
        px,
    };
    blur(&mut p, sigma * scale);
    p
}

/// Imagen propia recortada para cubrir la ventana (`BoxFit.cover`) y
/// desenfocada.
pub fn photo(
    path: &Path,
    w: f64,
    h: f64,
    scale: f64,
    sigma: f64,
) -> Result<Pixels, image::ImageError> {
    let img = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?
        .to_rgba8();
    let (pw, ph) = (physical(w, scale) as u32, physical(h, scale) as u32);
    let (iw, ih) = (img.width() as f64, img.height() as f64);
    let k = (pw as f64 / iw).max(ph as f64 / ih);
    let (cw, ch) = (
        (pw as f64 / k).round().max(1.0) as u32,
        (ph as f64 / k).round().max(1.0) as u32,
    );
    let (cx, cy) = (
        (img.width().saturating_sub(cw)) / 2,
        (img.height().saturating_sub(ch)) / 2,
    );
    let crop = image::imageops::crop_imm(&img, cx, cy, cw.min(img.width()), ch.min(img.height()));
    let out = image::imageops::resize(&*crop, pw, ph, image::imageops::FilterType::Triangle);
    let mut p = Pixels {
        w: pw as usize,
        h: ph as usize,
        px: out.into_raw(),
    };
    // Lo transparente se ve sobre el fondo profundo (aquí, negro).
    for c in p.px.as_chunks_mut::<4>().0.iter_mut() {
        let a = c[3] as u32;
        for v in &mut c[..3] {
            *v = (*v as u32 * a / 255) as u8;
        }
        c[3] = 255;
    }
    blur(&mut p, sigma * scale);
    Ok(p)
}

/// Color de 0–255 + alfa 0–1 de un ARGB.
fn rgba(argb: u32) -> [f64; 4] {
    [
        ((argb >> 16) & 0xff) as f64,
        ((argb >> 8) & 0xff) as f64,
        (argb & 0xff) as f64,
        ((argb >> 24) & 0xff) as f64 / 255.0,
    ]
}

/// Mezcla `src` (alfa `a`) sobre `dst` opaco.
fn over(dst: &mut [f64; 3], src: [f64; 3], a: f64) {
    for k in 0..3 {
        dst[k] = src[k] * a + dst[k] * (1.0 - a);
    }
}

/// Degradado radial de Flutter (`RadialGradient`): centro en `Alignment`,
/// radio como fracción del lado más corto; de `color` (alfa `a0`) a negro
/// transparente, interpolando sin premultiplicar como Skia.
struct Radial {
    cx: f64,
    cy: f64,
    r: f64,
    color: [f64; 3],
    a0: f64,
    to_black: bool,
}

impl Radial {
    fn sample(&self, x: f64, y: f64) -> ([f64; 3], f64) {
        let t = (((x - self.cx).powi(2) + (y - self.cy).powi(2)).sqrt() / self.r).min(1.0);
        let c = if self.to_black {
            self.color.map(|v| v * (1.0 - t))
        } else {
            self.color
        };
        (c, self.a0 * (1.0 - t))
    }
}

fn paint(w: usize, h: usize, base: u32, layers: &[Radial]) -> Pixels {
    let b = rgba(base);
    let mut px = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
            let mut c = [b[0], b[1], b[2]];
            for l in layers {
                let (s, a) = l.sample(fx, fy);
                over(&mut c, s, a);
            }
            px.extend_from_slice(&[
                c[0].round() as u8,
                c[1].round() as u8,
                c[2].round() as u8,
                255,
            ]);
        }
    }
    Pixels { w, h, px }
}

/// Fondo «aurora» (`Backdrop` de art.dart): fondo profundo y dos halos del
/// acento, el segundo con el tono girado 50°.
pub fn aurora(glow: u32, deep: u32, w: f64, h: f64, scale: f64) -> Pixels {
    let (pw, ph) = (physical(w, scale), physical(h, scale));
    let (fw, fh) = (pw as f64, ph as f64);
    let short = fw.min(fh);
    let at = |ax: f64, ay: f64| (fw / 2.0 * (1.0 + ax), fh / 2.0 * (1.0 + ay));
    let g = rgba(glow);
    let g2 = rgba(crate::theme::rotate_hue(glow, 50.0));
    let (c1x, c1y) = at(-0.85, -1.1);
    let (c2x, c2y) = at(1.15, 1.2);
    paint(
        pw,
        ph,
        deep,
        &[
            Radial {
                cx: c1x,
                cy: c1y,
                r: 1.25 * short,
                color: [g[0], g[1], g[2]],
                a0: 0.20,
                to_black: true,
            },
            Radial {
                cx: c2x,
                cy: c2y,
                r: 1.1 * short,
                color: [g2[0], g2[1], g2[2]],
                a0: 0.10,
                to_black: true,
            },
        ],
    )
}

/// Radio y centro de la esfera (lógicos).
pub fn sphere_geometry(w: f64, h: f64) -> (f64, f64, f64) {
    ((h * 0.40).min(w * 0.30), w * 0.70, h * 0.53)
}

/// Fondo del estilo «sebaspi» sin la esfera: negro y halo del acento.
pub fn sebaspi_base(accent: u32, w: f64, h: f64, scale: f64) -> Pixels {
    let (pw, ph) = (physical(w, scale), physical(h, scale));
    let (r, cx, cy) = sphere_geometry(w, h);
    let a = rgba(accent);
    paint(
        pw,
        ph,
        0xFF000000,
        &[Radial {
            cx: cx * scale,
            cy: cy * scale,
            r: r * 1.6 * scale,
            color: [a[0], a[1], a[2]],
            a0: 0.10,
            to_black: false,
        }],
    )
}

/// Rampa de densidad, de vacío a lleno.
const RAMP: [char; 10] = [' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];
/// Segundos por vuelta.
pub const TURN_S: f64 = 90.0;
/// Fotogramas por segundo del giro.
pub const SPHERE_FPS: u32 = 15;
const FONT_PX: f32 = 12.0;
const LINE_HEIGHT: f32 = 1.15;

static MONO: &[u8] = include_bytes!("../fonts/JetBrainsMono-Regular.ttf");

/// Esfera ASCII que gira (`_SpherePainter`): una capa transparente del
/// tamaño de la esfera con los glifos del acento. Como Flutter, los glifos
/// se pintan una vez en un atlas y cada celda lo muestrea con filtro
/// bilineal (`drawAtlas` con `FilterQuality.medium`).
///
/// De un fotograma al siguiente solo gira la textura: lo que depende del
/// tamaño de la ventana (qué celdas caen dentro, su luz, su posición en
/// píxeles) se calcula una vez y el búfer de la capa se reutiliza.
pub struct Sphere {
    font: FontRef<'static>,
    /// Celda lógica (ancho, alto) y línea base dentro de la celda.
    cell: (f64, f64),
    baseline: f32,
    atlas: Option<Atlas>,
    layout: Option<Layout>,
    /// Dos capas que se turnan: Slint tiene en pantalla la del fotograma
    /// anterior mientras se pinta esta.
    layers: [Option<SharedPixelBuffer<Rgba8Pixel>>; 2],
    turn: usize,
    /// Columnas de píxeles de la celda en curso: (x, x del atlas, fracción).
    cols: Vec<(usize, i64, f32)>,
}

/// Atlas de cobertura: glifo `i` con origen en (i·ancho de celda, 0), a
/// escala física.
struct Atlas {
    scale: f64,
    w: usize,
    h: usize,
    cov: Vec<f32>,
    /// Qué columnas y filas tienen algo de tinta (el resto muestrea 0).
    col_ink: Vec<bool>,
    row_ink: Vec<bool>,
}

impl Atlas {
    fn ink_col(&self, x: i64) -> bool {
        x >= 0 && self.col_ink.get(x as usize).copied().unwrap_or(false)
    }

    fn ink_row(&self, y: i64) -> bool {
        y >= 0 && self.row_ink.get(y as usize).copied().unwrap_or(false)
    }

    /// Fila `y` del atlas, o `None` fuera de él.
    fn row(&self, y: i64) -> Option<&[f32]> {
        (y >= 0 && (y as usize) < self.h).then(|| &self.cov[y as usize * self.w..][..self.w])
    }
}

/// Una celda que cae dentro de la esfera, con lo que no depende del giro.
struct Cell {
    /// Origen de la celda en píxeles físicos de la capa.
    gx: f64,
    gy: f64,
    /// Píxeles que cubre, recortados a la capa: columnas `x0..x1`, filas `y0..y1`.
    x0: i64,
    x1: i64,
    y0: i64,
    y1: i64,
    /// Luz difusa (`0,12 + 0,88·difusa`), franja de latitud y los términos de
    /// la textura que solo dependen de la latitud.
    lit: f64,
    band: f64,
    lon0: f64,
    cos2: f64,
    lat5: f64,
}

/// Todo lo que fija el tamaño de la ventana y la escala.
struct Layout {
    key: [u64; 3],
    /// Esquina de la capa (lógica) y tamaño (físico).
    ox: f64,
    oy: f64,
    pw: usize,
    ph: usize,
    cells: Vec<Cell>,
}

/// Una capa ya pintada: imagen y su esquina en píxeles lógicos.
pub struct SphereFrame {
    pixels: SharedPixelBuffer<Rgba8Pixel>,
    pub x: f64,
    pub y: f64,
}

impl SphereFrame {
    pub fn width(&self) -> usize {
        self.pixels.width() as usize
    }

    pub fn height(&self) -> usize {
        self.pixels.height() as usize
    }

    /// RGBA sin premultiplicar.
    pub fn bytes(&self) -> &[u8] {
        self.pixels.as_bytes()
    }

    /// La capa como imagen de Slint (comparte el búfer, no lo copia).
    pub fn image(&self) -> Image {
        Image::from_rgba8(self.pixels.clone())
    }
}

impl Default for Sphere {
    fn default() -> Self {
        Self::new()
    }
}

impl Sphere {
    pub fn new() -> Self {
        let font = FontRef::try_from_slice(MONO).expect("JetBrains Mono");
        let upm = font.units_per_em().unwrap_or(1000.0);
        let (asc, desc) = (font.ascent_unscaled(), -font.descent_unscaled());
        let block = FONT_PX * LINE_HEIGHT;
        // Alto de línea fijo: Flutter reparte ascendente y descendente en
        // proporción a las métricas de la fuente y redondea el alto del
        // párrafo (13,8 → 14) poniendo lo que sobra encima de la línea base
        // (medido con TextPainter: alto 14, línea base 10,8636).
        let rounded = block.round();
        let baseline = asc / (asc + desc) * block + (rounded - block);
        let adv = RAMP
            .iter()
            .map(|c| font.h_advance_unscaled(font.glyph_id(*c)))
            .fold(0f32, f32::max)
            / upm
            * FONT_PX;
        Self {
            font,
            cell: (adv as f64, rounded as f64),
            baseline,
            atlas: None,
            layout: None,
            layers: [None, None],
            turn: 0,
            cols: Vec::new(),
        }
    }

    pub fn cell(&self) -> (f64, f64) {
        self.cell
    }

    /// Pinta el atlas de glifos si falta o es de otra escala.
    fn ensure_atlas(&mut self, scale: f64) {
        if self.atlas.as_ref().is_some_and(|a| a.scale == scale) {
            return;
        }
        let (cw, ch) = self.cell;
        let w = ((cw * RAMP.len() as f64 + 2.0) * scale).ceil() as usize;
        let h = (ch * scale).ceil() as usize;
        let mut cov = vec![0f32; w * h];
        let px = self
            .font
            .pt_to_px_scale(FONT_PX * scale as f32 * 72.0 / 96.0)
            .unwrap_or(PxScale::from(FONT_PX));
        for (i, c) in RAMP.iter().enumerate() {
            let origin = point((i as f64 * cw * scale) as f32, self.baseline * scale as f32);
            let g = self.font.glyph_id(*c).with_scale_and_position(px, origin);
            if let Some(og) = self.font.outline_glyph(g) {
                let b = og.px_bounds();
                og.draw(|x, y, v| {
                    let (gx, gy) = (b.min.x as i64 + x as i64, b.min.y as i64 + y as i64);
                    if gx >= 0 && gy >= 0 && (gx as usize) < w && (gy as usize) < h {
                        let o = &mut cov[gy as usize * w + gx as usize];
                        *o = (*o + v).min(1.0);
                    }
                });
            }
        }
        let mut col_ink = vec![false; w];
        let mut row_ink = vec![false; h];
        for (y, row) in cov.chunks_exact(w).enumerate() {
            for (x, v) in row.iter().enumerate() {
                if *v > 0.0 {
                    col_ink[x] = true;
                    row_ink[y] = true;
                }
            }
        }
        self.atlas = Some(Atlas {
            scale,
            w,
            h,
            cov,
            col_ink,
            row_ink,
        });
    }

    /// Calcula las celdas de la esfera para una ventana `w`×`h` lógica si el
    /// tamaño o la escala no son los de la última vez.
    fn ensure_layout(&mut self, w: f64, h: f64, scale: f64) {
        let key = [w.to_bits(), h.to_bits(), scale.to_bits()];
        if self.layout.as_ref().is_some_and(|l| l.key == key) {
            return;
        }
        let (r, cx, cy) = sphere_geometry(w, h);
        let (cw, ch) = self.cell;
        let cols = (2.0 * r / cw).floor() as i32;
        let rows = (2.0 * r / ch).floor() as i32;
        let left = cx - cols as f64 * cw / 2.0;
        let top = cy - rows as f64 * ch / 2.0;
        // Capa con un margen de una celda para los glifos que sobresalen.
        let (ox, oy) = ((left - cw).floor(), (top - ch).floor());
        let pw = physical((cols as f64 + 2.0) * cw + 2.0, scale);
        let ph = physical((rows as f64 + 2.0) * ch + 2.0, scale);
        let (lx, ly, lz) = (-0.55, -0.5, 0.67);
        let mut cells = Vec::new();
        for row in 0..rows {
            let y = top + (row as f64 + 0.5) * ch;
            let ny = (y - cy) / r;
            for col in 0..cols {
                let x = left + (col as f64 + 0.5) * cw;
                let nx = (x - cx) / r;
                let d = nx * nx + ny * ny;
                if d >= 1.0 {
                    continue;
                }
                let nz = (1.0 - d).sqrt();
                let lat = ny.asin();
                let diffuse = (nx * lx + ny * ly + nz * lz).max(0.0);
                // Celda en píxeles físicos de la capa.
                let (gx, gy) = ((x - cw / 2.0 - ox) * scale, (y - ch / 2.0 - oy) * scale);
                let (x0, y0) = (gx.floor() as i64, gy.floor() as i64);
                let (x1, y1) = (
                    (gx + cw * scale).ceil() as i64,
                    (gy + ch * scale).ceil() as i64,
                );
                cells.push(Cell {
                    gx,
                    gy,
                    x0: x0.max(0),
                    x1: x1.min(pw as i64),
                    y0: y0.max(0),
                    y1: y1.min(ph as i64),
                    lit: 0.12 + 0.88 * diffuse,
                    band: if (lat * 16.0).sin().abs() < 0.14 {
                        0.55
                    } else {
                        1.0
                    },
                    lon0: nx.atan2(nz),
                    cos2: (lat * 2.0).cos(),
                    lat5: lat * 5.0,
                });
            }
        }
        self.layout = Some(Layout {
            key,
            ox,
            oy,
            pw,
            ph,
            cells,
        });
    }

    /// Fotograma en `t` segundos de giro para una ventana `w`×`h` lógica.
    pub fn frame(&mut self, t: f64, w: f64, h: f64, scale: f64, accent: u32) -> SphereFrame {
        self.ensure_atlas(scale);
        self.ensure_layout(w, h, scale);
        let (atlas, layout) = (
            self.atlas.as_ref().expect("atlas"),
            self.layout.as_ref().expect("capa"),
        );
        let (cw, _) = self.cell;
        let theta = t * 2.0 * std::f64::consts::PI / TURN_S;
        let (pw, ph) = (layout.pw, layout.ph);
        let mut buf = match self.layers[self.turn].take() {
            Some(b) if b.width() as usize == pw && b.height() as usize == ph => b,
            _ => SharedPixelBuffer::new(pw as u32, ph as u32),
        };
        // Si Slint aún tuviera esta capa, `make_mut_bytes` hace una copia y la
        // que se ve no se toca.
        let px = buf.make_mut_bytes();
        px.fill(0);
        let a = rgba(accent);
        let rgb = [a[0] as u8, a[1] as u8, a[2] as u8];
        let cols = &mut self.cols;
        for c in &layout.cells {
            let lon = c.lon0 + theta;
            // Manchas que giran con la esfera y franjas de latitud.
            let tex = 0.5 + 0.35 * (lon * 3.0).sin() * c.cos2 + 0.15 * (lon * 7.0 + c.lat5).sin();
            let v = (c.lit * (0.4 + 0.6 * tex) * c.band).clamp(0.0, 1.0);
            let idx = (v * (RAMP.len() as f64 - 0.01)).floor() as usize;
            if idx == 0 {
                continue;
            }
            let alpha = 0.16 + 0.42 * v;
            // Origen del glifo en el atlas. Las columnas del atlas que
            // muestrea cada píxel de la celda no dependen de la fila.
            let src = idx as f64 * cw * scale;
            cols.clear();
            for pxx in c.x0..c.x1 {
                let fx = src + pxx as f64 + 0.5 - c.gx - 0.5;
                let x0 = fx.floor();
                let xi = x0 as i64;
                // Sin tinta en las dos columnas que mezcla, muestrea 0.
                if atlas.ink_col(xi) || atlas.ink_col(xi + 1) {
                    cols.push((pxx as usize, xi, (fx - x0) as f32));
                }
            }
            if cols.is_empty() {
                continue;
            }
            for py in c.y0..c.y1 {
                let fy = py as f64 + 0.5 - c.gy - 0.5;
                let y0 = fy.floor();
                let yi = y0 as i64;
                if !(atlas.ink_row(yi) || atlas.ink_row(yi + 1)) {
                    continue;
                }
                let ty = (fy - y0) as f32;
                let (top, bot) = (atlas.row(yi), atlas.row(yi + 1));
                let at = |row: Option<&[f32]>, x: i64| -> f32 {
                    match row {
                        Some(r) if x >= 0 && (x as usize) < atlas.w => r[x as usize],
                        _ => 0.0,
                    }
                };
                for &(pxx, xi, tx) in cols.iter() {
                    let t0 = at(top, xi) * (1.0 - tx) + at(top, xi + 1) * tx;
                    let t1 = at(bot, xi) * (1.0 - tx) + at(bot, xi + 1) * tx;
                    let cov = t0 * (1.0 - ty) + t1 * ty;
                    if cov <= 0.0 {
                        continue;
                    }
                    let o = (py as usize * pw + pxx) * 4;
                    let al = ((cov as f64 * alpha) * 255.0).round() as u8;
                    if al > px[o + 3] {
                        px[o..o + 3].copy_from_slice(&rgb);
                        px[o + 3] = al;
                    }
                }
            }
        }
        let frame = SphereFrame {
            pixels: buf.clone(),
            x: layout.ox,
            y: layout.oy,
        };
        self.layers[self.turn] = Some(buf);
        self.turn ^= 1;
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cajas_de_la_gaussiana() {
        // σ = 10: tres cajas de ~19 px (varianza total ≈ σ²).
        let s = box_sizes(10.0);
        let var: f64 = s.iter().map(|&w| ((w * w) as f64 - 1.0) / 12.0).sum();
        assert!((var - 100.0).abs() < 8.0, "{s:?} → {var}");
    }

    #[test]
    fn desenfocar_conserva_un_color_liso_y_reparte_un_borde() {
        let mut p = Pixels {
            w: 40,
            h: 10,
            px: [10u8, 200, 30, 255].repeat(400),
        };
        blur(&mut p, 4.0);
        assert!(
            p.px.as_chunks::<4>()
                .0
                .iter()
                .all(|c| *c == [10, 200, 30, 255])
        );
        let mut px = Vec::new();
        for _ in 0..10 {
            for x in 0..40 {
                px.extend_from_slice(&if x < 20 {
                    [0, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                });
            }
        }
        let mut p = Pixels { w: 40, h: 10, px };
        blur(&mut p, 4.0);
        let row: Vec<u8> = (0..40).map(|x| p.px[(5 * 40 + x) * 4]).collect();
        assert_eq!(row[0], 0);
        assert_eq!(row[39], 255);
        assert!(
            (100..156).contains(&row[19]) || (100..156).contains(&row[20]),
            "{row:?}"
        );
        assert!(row.windows(2).all(|w| w[0] <= w[1]));
    }

    // --- Desenfoque: igual al bit que el de antes de repartirlo en hilos ---

    /// El desenfoque de antes (cinco búferes, dos transposiciones, un
    /// recorte de índices en cada lectura), tal cual: referencia para
    /// comprobar que el nuevo da exactamente los mismos bytes.
    fn box_pass_viejo(src: &[f32], dst: &mut [f32], w: usize, h: usize, radius: usize) {
        let r = radius as isize;
        let norm = 1.0 / (2 * radius + 1) as f32;
        for y in 0..h {
            let row = &src[y * w * 3..(y + 1) * w * 3];
            let out = &mut dst[y * w * 3..(y + 1) * w * 3];
            let at = |x: isize, c: usize| row[(x.clamp(0, w as isize - 1) as usize) * 3 + c];
            let mut acc = [0f32; 3];
            for (c, a) in acc.iter_mut().enumerate() {
                for x in -r..=r {
                    *a += at(x, c);
                }
            }
            for x in 0..w as isize {
                for c in 0..3 {
                    out[x as usize * 3 + c] = acc[c] * norm;
                    acc[c] += at(x + r + 1, c) - at(x - r, c);
                }
            }
        }
    }

    fn transpose_viejo(src: &[f32], w: usize, h: usize) -> Vec<f32> {
        let mut out = vec![0f32; src.len()];
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    out[(x * h + y) * 3 + c] = src[(y * w + x) * 3 + c];
                }
            }
        }
        out
    }

    fn blur_viejo(p: &mut Pixels, sigma: f64) {
        if sigma <= 0.5 {
            return;
        }
        let (w, h) = (p.w, p.h);
        let mut a: Vec<f32> =
            p.px.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|c| [c[0] as f32, c[1] as f32, c[2] as f32])
                .collect();
        let mut b = vec![0f32; a.len()];
        let sizes = box_sizes(sigma);
        for s in sizes {
            box_pass_viejo(&a, &mut b, w, h, (s - 1) / 2);
            std::mem::swap(&mut a, &mut b);
        }
        let mut t = transpose_viejo(&a, w, h);
        let mut u = vec![0f32; t.len()];
        for s in sizes {
            box_pass_viejo(&t, &mut u, h, w, (s - 1) / 2);
            std::mem::swap(&mut t, &mut u);
        }
        let a = transpose_viejo(&t, h, w);
        for (i, c) in p.px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            for k in 0..3 {
                c[k] = a[i * 3 + k].round().clamp(0.0, 255.0) as u8;
            }
            c[3] = 255;
        }
    }

    /// La foto de antes (con la copia del recorte) y el desenfoque viejo.
    fn photo_de_referencia(path: &Path, w: f64, h: f64, scale: f64, sigma: f64) -> Pixels {
        let img = image::ImageReader::open(path)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap()
            .to_rgba8();
        let (pw, ph) = (physical(w, scale) as u32, physical(h, scale) as u32);
        let (iw, ih) = (img.width() as f64, img.height() as f64);
        let k = (pw as f64 / iw).max(ph as f64 / ih);
        let (cw, ch) = (
            (pw as f64 / k).round().max(1.0) as u32,
            (ph as f64 / k).round().max(1.0) as u32,
        );
        let (cx, cy) = (
            (img.width().saturating_sub(cw)) / 2,
            (img.height().saturating_sub(ch)) / 2,
        );
        let crop =
            image::imageops::crop_imm(&img, cx, cy, cw.min(img.width()), ch.min(img.height()))
                .to_image();
        let out = image::imageops::resize(&crop, pw, ph, image::imageops::FilterType::Triangle);
        let mut p = Pixels {
            w: pw as usize,
            h: ph as usize,
            px: out.into_raw(),
        };
        for c in p.px.as_chunks_mut::<4>().0.iter_mut() {
            let a = c[3] as u32;
            for v in &mut c[..3] {
                *v = (*v as u32 * a / 255) as u8;
            }
            c[3] = 255;
        }
        blur_viejo(&mut p, sigma * scale);
        p
    }

    /// Píxeles RGBA (con alfa cualquiera) a partir de una semilla.
    fn pixeles_al_azar(w: usize, h: usize, semilla: u64) -> Pixels {
        let mut x = semilla | 1;
        let px = (0..w * h * 4)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        Pixels { w, h, px }
    }

    fn config(cases: u32) -> proptest::test_runner::Config {
        proptest::test_runner::Config {
            cases,
            rng_seed: proptest::test_runner::RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Default::default()
        }
    }

    proptest::proptest! {
        #![proptest_config(config(48))]

        /// Para cualquier tamaño, sigma, píxeles y reparto en hilos, el
        /// desenfoque da los mismos bytes que el de referencia y es opaco.
        #[test]
        fn el_desenfoque_nuevo_es_el_viejo_al_bit(
            w in 1usize..300,
            h in 1usize..300,
            sigma in 0.0f64..60.0,
            semilla in proptest::prelude::any::<u64>(),
            hilos in 1usize..9,
        ) {
            let base = pixeles_al_azar(w, h, semilla);
            let mut viejo = Pixels { w, h, px: base.px.clone() };
            blur_viejo(&mut viejo, sigma);
            let mut nuevo = Pixels { w, h, px: base.px };
            blur_con_hilos(&mut nuevo, sigma, hilos);
            proptest::prop_assert!(viejo.px == nuevo.px, "{w}x{h} σ={sigma} hilos={hilos}");
            if sigma > 0.5 {
                proptest::prop_assert!(nuevo.px.as_chunks::<4>().0.iter().all(|c| c[3] == 255));
            }
        }
    }

    #[test]
    fn el_desenfoque_publico_es_el_viejo_en_imagenes_grandes() {
        // Por encima del umbral de hilos y con radios mayores que la imagen
        // en una dimensión (la caja no cabe y se recorta por los dos lados).
        for (w, h, sigma) in [
            (400, 300, 24.0),
            (700, 40, 30.0),
            (30, 700, 30.0),
            (1, 500, 5.0),
            (500, 1, 5.0),
            (301, 223, 9.5),
        ] {
            let base = pixeles_al_azar(w, h, (w * 31 + h) as u64);
            let mut viejo = Pixels {
                w,
                h,
                px: base.px.clone(),
            };
            blur_viejo(&mut viejo, sigma);
            let mut nuevo = Pixels { w, h, px: base.px };
            blur(&mut nuevo, sigma);
            assert!(viejo.px == nuevo.px, "{w}x{h} σ={sigma}");
        }
    }

    #[test]
    fn la_foto_es_la_de_antes_al_bit() {
        let dir = tempfile::tempdir().unwrap();
        // Varias formas de imagen: más ancha, más alta y menor que la ventana.
        for (i, (iw, ih)) in [(640u32, 360u32), (200, 500), (50, 40)]
            .into_iter()
            .enumerate()
        {
            let img = pixeles_al_azar(iw as usize, ih as usize, 7 + i as u64);
            let ruta = dir.path().join(format!("foto{i}.png"));
            image::RgbaImage::from_raw(iw, ih, img.px)
                .unwrap()
                .save(&ruta)
                .unwrap();
            for (w, h, scale, sigma) in [
                (320.0, 200.0, 1.0, 6.0),
                (150.0, 220.0, 1.5, 3.0),
                (400.0, 120.0, 1.0, 0.0),
            ] {
                let viejo = photo_de_referencia(&ruta, w, h, scale, sigma);
                let nuevo = photo(&ruta, w, h, scale, sigma).unwrap();
                assert_eq!((viejo.w, viejo.h), (nuevo.w, nuevo.h));
                assert!(
                    viejo.px == nuevo.px,
                    "{iw}x{ih} en {w}x{h} a {scale}x σ={sigma}"
                );
            }
        }
    }

    #[test]
    fn celda_de_jetbrains_mono() {
        let s = Sphere::new();
        let (w, h) = s.cell();
        assert!((w - 7.2).abs() < 0.01, "{w}");
        assert_eq!(h, 14.0);
        assert!((s.baseline - 10.8636).abs() < 0.01, "{}", s.baseline);
    }

    #[test]
    fn la_esfera_gira_y_tiene_glifos() {
        let mut s = Sphere::new();
        let a = s.frame(0.0, 1280.0, 800.0, 1.0, 0xFFF1C40F);
        let b = s.frame(10.0, 1280.0, 800.0, 1.0, 0xFFF1C40F);
        let lit = a
            .bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|c| c[3] > 0)
            .count();
        assert!(lit > 10_000, "{lit}");
        assert_ne!(a.bytes(), b.bytes());
        // Centrada en (0,70 w, 0,53 h).
        let (r, cx, cy) = sphere_geometry(1280.0, 800.0);
        assert!(
            (a.x + a.width() as f64 / 2.0 - cx).abs() < 8.0
                && (a.y + a.height() as f64 / 2.0 - cy).abs() < 10.0,
            "{} {}",
            a.x,
            a.y
        );
        assert!(a.width() as f64 >= 2.0 * r);
    }

    /// El pintado de antes de cachear la geometría y reutilizar los búferes,
    /// tal cual: referencia para comprobar que los fotogramas no cambian.
    fn frame_de_referencia(
        s: &mut Sphere,
        t: f64,
        w: f64,
        h: f64,
        scale: f64,
        accent: u32,
    ) -> (usize, usize, f64, f64, Vec<u8>) {
        let (r, cx, cy) = sphere_geometry(w, h);
        let (cw, ch) = s.cell;
        let theta = t * 2.0 * std::f64::consts::PI / TURN_S;
        let cols = (2.0 * r / cw).floor() as i32;
        let rows = (2.0 * r / ch).floor() as i32;
        let left = cx - cols as f64 * cw / 2.0;
        let top = cy - rows as f64 * ch / 2.0;
        let (ox, oy) = ((left - cw).floor(), (top - ch).floor());
        let pw = physical((cols as f64 + 2.0) * cw + 2.0, scale);
        let ph = physical((rows as f64 + 2.0) * ch + 2.0, scale);
        let mut px = vec![0u8; pw * ph * 4];
        let a = rgba(accent);
        let (lx, ly, lz) = (-0.55, -0.5, 0.67);
        s.ensure_atlas(scale);
        let at_ = s.atlas.as_ref().unwrap();
        let (aw, ah, atlas) = (at_.w, at_.h, at_.cov.clone());
        let sample = |u: f64, v: f64| -> f32 {
            let (fx, fy) = (u - 0.5, v - 0.5);
            let (x0, y0) = (fx.floor(), fy.floor());
            let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
            let at = |x: f64, y: f64| -> f32 {
                if x < 0.0 || y < 0.0 || x as usize >= aw || y as usize >= ah {
                    0.0
                } else {
                    atlas[y as usize * aw + x as usize]
                }
            };
            let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1.0, y0) * tx;
            let bot = at(x0, y0 + 1.0) * (1.0 - tx) + at(x0 + 1.0, y0 + 1.0) * tx;
            top * (1.0 - ty) + bot * ty
        };
        for row in 0..rows {
            let y = top + (row as f64 + 0.5) * ch;
            let ny = (y - cy) / r;
            for col in 0..cols {
                let x = left + (col as f64 + 0.5) * cw;
                let nx = (x - cx) / r;
                let d = nx * nx + ny * ny;
                if d >= 1.0 {
                    continue;
                }
                let nz = (1.0 - d).sqrt();
                let lon = nx.atan2(nz) + theta;
                let lat = ny.asin();
                let diffuse = (nx * lx + ny * ly + nz * lz).max(0.0);
                let tex = 0.5
                    + 0.35 * (lon * 3.0).sin() * (lat * 2.0).cos()
                    + 0.15 * (lon * 7.0 + lat * 5.0).sin();
                let band = if (lat * 16.0).sin().abs() < 0.14 {
                    0.55
                } else {
                    1.0
                };
                let v = ((0.12 + 0.88 * diffuse) * (0.4 + 0.6 * tex) * band).clamp(0.0, 1.0);
                let idx = (v * (RAMP.len() as f64 - 0.01)).floor() as usize;
                if idx == 0 {
                    continue;
                }
                let alpha = 0.16 + 0.42 * v;
                let (gx, gy) = ((x - cw / 2.0 - ox) * scale, (y - ch / 2.0 - oy) * scale);
                let src = idx as f64 * cw * scale;
                let (x0, y0) = (gx.floor() as i64, gy.floor() as i64);
                let (x1, y1) = (
                    (gx + cw * scale).ceil() as i64,
                    (gy + ch * scale).ceil() as i64,
                );
                for py in y0.max(0)..y1.min(ph as i64) {
                    for pxx in x0.max(0)..x1.min(pw as i64) {
                        let c = sample(src + pxx as f64 + 0.5 - gx, py as f64 + 0.5 - gy);
                        if c <= 0.0 {
                            continue;
                        }
                        let o = (py as usize * pw + pxx as usize) * 4;
                        let al = ((c as f64 * alpha) * 255.0).round() as u8;
                        if al > px[o + 3] {
                            px[o..o + 4].copy_from_slice(&[a[0] as u8, a[1] as u8, a[2] as u8, al]);
                        }
                    }
                }
            }
        }
        (pw, ph, ox, oy, px)
    }

    /// Los fotogramas de la esfera salen píxel a píxel como los del pintado
    /// de siempre: varios tamaños de ventana, escalas, acentos e instantes,
    /// sobre un mismo `Sphere` (que cambia de tamaño y vuelve atrás) y con
    /// la capa reutilizada.
    #[test]
    fn los_fotogramas_de_la_esfera_no_cambian() {
        let casos: [(f64, f64, f64, f64, u32); 9] = [
            (0.0, 1280.0, 800.0, 1.0, 0xFF6B4EFF),
            (3.0, 1280.0, 800.0, 1.0, 0xFF6B4EFF),
            (10.0, 1280.0, 800.0, 2.0, 0xFFF1C40F),
            (45.3, 1000.0, 700.0, 1.25, 0xFF35D69B),
            (89.9, 960.0, 600.0, 1.0, 0xFF6B4EFF),
            (12.34, 1920.0, 1200.0, 1.5, 0xFF6B4EFF),
            (1.0, 1280.0, 800.0, 1.0, 0xFF6B4EFF),
            (200.5, 801.0, 777.0, 1.0, 0xFFE0A030),
            // Ventana mínima: casi sin esfera.
            (7.0, 120.0, 90.0, 1.0, 0xFF6B4EFF),
        ];
        let mut esfera = Sphere::new();
        let mut referencia = Sphere::new();
        for ronda in 0..2 {
            for (t, w, h, escala, acento) in casos {
                let f = esfera.frame(t, w, h, escala, acento);
                let (pw, ph, x, y, px) =
                    frame_de_referencia(&mut referencia, t, w, h, escala, acento);
                let donde = format!("ronda {ronda}, t={t} {w}x{h} @{escala}");
                assert_eq!((f.width(), f.height(), f.x, f.y), (pw, ph, x, y), "{donde}");
                assert!(f.bytes() == px, "{donde}: los píxeles cambiaron");
            }
        }
        // Una secuencia seguida (la capa se reutiliza cada dos fotogramas).
        for k in 0..6 {
            let t = k as f64 / f64::from(SPHERE_FPS);
            let f = esfera.frame(t, 1280.0, 800.0, 1.0, 0xFF6B4EFF);
            let (.., px) = frame_de_referencia(&mut referencia, t, 1280.0, 800.0, 1.0, 0xFF6B4EFF);
            assert!(f.bytes() == px, "fotograma {k}");
        }
    }

    /// La imagen que se entrega no cambia cuando se pinta el fotograma
    /// siguiente (Slint la sigue mostrando mientras tanto).
    #[test]
    fn un_fotograma_ya_entregado_no_se_toca() {
        let mut esfera = Sphere::new();
        let a = esfera.frame(0.0, 1280.0, 800.0, 1.0, 0xFF6B4EFF);
        let copia = a.bytes().to_vec();
        let imagen = a.image();
        for k in 1..5 {
            esfera.frame(k as f64, 1280.0, 800.0, 1.0, 0xFF6B4EFF);
        }
        assert!(a.bytes() == copia, "el fotograma entregado cambió");
        let buf = imagen.to_rgba8().expect("rgba");
        assert!(buf.as_bytes() == copia, "la imagen entregada cambió");
    }

    #[test]
    fn aurora_ilumina_arriba_a_la_izquierda() {
        let p = aurora(0xFF35D69B, 0xFF0A0E0C, 64.0, 40.0, 1.0);
        let at = |x: usize, y: usize| p.px[(y * p.w + x) * 4 + 1];
        assert!(at(0, 0) > at(32, 39));
    }
}
