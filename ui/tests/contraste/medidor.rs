//! The contrast meter: takes the painted window and its item tree and says, for each text,
//! icon, focus ring and control edge, the contrast between what is painted and the background
//! right around it.
//!
//! Every window is mounted twice and both get the same events:
//!
//! * the *seen* one is painted as the app paints it;
//! * in the *ground* one the ink (glyphs, strokes, rings, dots) is transparent, so it gives
//!   the exact background under and around each glyph, whatever is stacked there: surfaces,
//!   veils, opacity, gradients or a photo.
//!
//! Once per geometry the ground window is also painted with the ink in magenta. What
//! changes is the coverage of each pixel, known without asking which colour the text has:
//! a text of the same colour as its background is found too (and reads 1:1) instead of
//! looking like no text at all.
//!
//! Only pixels that the glyph covers whole count as its colour, so antialiasing cannot
//! lower the contrast; the scale is high enough for every stem to have them. The background
//! is taken by tiles of about one character and the worst tile wins, and inside a tile the
//! tenth of its pixels closest to the glyph: over a photo or a gradient a mean would hide
//! the letters that cannot be read.

use std::collections::HashMap;
use std::rc::Rc;

use i_slint_core::accessibility::AccessibleStringProperty;
use i_slint_core::graphics::{Brush, Color, Rgba8Pixel, SharedPixelBuffer};
use i_slint_core::item_rendering::HasFont;
use i_slint_core::item_tree::{ItemRc, ParentItemTraversalMode};
use i_slint_core::items::{
    BasicBorderRectangle, BorderRectangle, ClippedImage, ComplexText, ImageItem, Opacity, Path,
    Rectangle, SimpleText, StyledTextItem, TextInput,
};
use i_slint_core::properties::Property;
use i_slint_core::window::{PopupWindowLocation, WindowInner};
use slint::ComponentHandle;

pub type Rgb = [u8; 3];

/// The colour the ink is found with. Far from anything the app paints.
const MAGENTA: Rgb = [255, 0, 255];

pub fn hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// Relative luminance (WCAG 2.x).
pub fn luminancia(c: Rgb) -> f64 {
    thread_local! {
        static LINEAL: [f64; 256] = std::array::from_fn(|i| {
            let v = i as f64 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
    }
    LINEAL
        .with(|l| 0.2126 * l[c[0] as usize] + 0.7152 * l[c[1] as usize] + 0.0722 * l[c[2] as usize])
}

fn contraste_l(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Contrast ratio of two opaque colours (WCAG 2.x).
pub fn contraste(a: Rgb, b: Rgb) -> f64 {
    contraste_l(luminancia(a), luminancia(b))
}

/// `c` painted over an opaque colour.
pub fn sobre(c: Color, f: Rgb) -> Rgb {
    let a = c.alpha() as f64 / 255.0;
    let k = |c: u8, f: u8| (c as f64 * a + f as f64 * (1.0 - a)).round() as u8;
    [k(c.red(), f[0]), k(c.green(), f[1]), k(c.blue(), f[2])]
}

/// The window as painted. `detras` is what shows through where the window paints nothing.
#[derive(Clone)]
pub struct Foto {
    pub buf: SharedPixelBuffer<Rgba8Pixel>,
    detras: Rgb,
}

impl Foto {
    pub fn de<C: ComponentHandle>(ui: &C, detras: Rgb) -> Self {
        Self {
            buf: ui.window().take_snapshot().expect("captura"),
            detras,
        }
    }

    fn en(&self, px: &[Rgba8Pixel], x: i32, y: i32) -> Rgb {
        let p = px[y as usize * self.buf.width() as usize + x as usize];
        if p.a == 255 {
            return [p.r, p.g, p.b];
        }
        let a = p.a as u32;
        let k = |c: u8, d: u8| ((c as u32 * a + d as u32 * (255 - a) + 127) / 255) as u8;
        [
            k(p.r, self.detras[0]),
            k(p.g, self.detras[1]),
            k(p.b, self.detras[2]),
        ]
    }

    pub fn dentro(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.buf.width() as i32 && y < self.buf.height() as i32
    }
}

/// Box in logical pixels: x, y, width, height.
pub type Caja = [f32; 4];

pub fn corta(a: Caja, b: Caja) -> Caja {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (r, s) = (
        (a[0] + a[2]).min(b[0] + b[2]),
        (a[1] + a[3]).min(b[1] + b[3]),
    );
    [x, y, (r - x).max(0.0), (s - y).max(0.0)]
}

pub fn contiene(c: Caja, x: f32, y: f32) -> bool {
    x >= c[0] && y >= c[1] && x < c[0] + c[2] && y < c[1] + c[3]
}

/// What is measured of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Clase {
    Texto,
    /// Glyph of the icon font, tick or spinner.
    Icono,
    /// Dot, bar or thumb that says something with its colour.
    Marca,
    /// Keyboard focus ring.
    Foco,
    /// Edge of a control (its border, or its fill if it has none).
    Borde,
    /// Edge of a disabled control: how many times fainter it is than when it is on. Without
    /// one, how far its fill is from what is around it.
    Apagado,
    /// Fill of a control under the pointer: how far it is from the same place at rest.
    Puntero,
}

impl Clase {
    pub fn nombre(self) -> &'static str {
        match self {
            Self::Texto => "texto",
            Self::Icono => "icono",
            Self::Marca => "marca",
            Self::Foco => "foco",
            Self::Borde => "borde",
            Self::Apagado => "apagado",
            Self::Puntero => "puntero",
        }
    }
}

/// Accessible properties of an element.
#[derive(Debug, Clone, Default)]
pub struct Acc {
    pub rol: String,
    pub etiqueta: String,
    pub apagado: bool,
    pub marcado: bool,
}

/// An item of the tree as it reaches the screen. The list is in painting order.
pub struct Nodo {
    pub item: ItemRc,
    pub padre: Option<usize>,
    /// Box in the window, without clipping.
    pub caja: Caja,
    /// The part of the window its ancestors let it paint in.
    pub recorte: Caja,
    /// Product of the `opacity` of its ancestors.
    pub opacidad: f32,
    /// Component names of the element, from the most specific to the built-in one.
    pub tipos: Vec<String>,
    pub acc: Option<Acc>,
    pub fondo: Option<Brush>,
    pub borde: Option<(f32, Brush)>,
    pub radio: f32,
    pub imagen: bool,
}

impl Nodo {
    pub fn visible(&self) -> Caja {
        corta(self.caja, self.recorte)
    }

    /// Its fill hides what is behind.
    pub fn macizo(&self) -> bool {
        self.fondo.as_ref().is_some_and(|b| opaco(b) == 255)
    }

    pub fn es(&self, tipo: &str) -> bool {
        self.tipos.iter().any(|t| t == tipo)
    }
}

fn opaco(b: &Brush) -> u8 {
    match b {
        Brush::SolidColor(c) => c.alpha(),
        // A gradient: enough to know that it paints.
        _ => 255,
    }
}

/// Every item that can paint, in painting order, the open popups last.
pub fn arbol<C: ComponentHandle>(ui: &C) -> Vec<Nodo> {
    let inner = WindowInner::from_pub(ui.window());
    inner.ensure_tree_instantiated();
    let size = ui.window().size().to_logical(ui.window().scale_factor());
    let todo = [0.0, 0.0, size.width, size.height];
    let mut out = Vec::new();
    baja(
        &ItemRc::new_root(inner.component()),
        None,
        (0.0, 0.0),
        todo,
        1.0,
        &mut out,
    );
    for p in inner.active_popups().iter() {
        if let PopupWindowLocation::ChildWindow(at) = &p.location {
            let root = ItemRc::new_root(p.component.clone());
            baja(&root, None, (at.x, at.y), todo, 1.0, &mut out);
        }
    }
    out
}

fn baja(
    item: &ItemRc,
    padre: Option<usize>,
    origen: (f32, f32),
    recorte: Caja,
    opacidad: f32,
    out: &mut Vec<Nodo>,
) {
    let g = item.geometry();
    let caja = [
        origen.0 + g.origin.x,
        origen.1 + g.origin.y,
        g.size.width,
        g.size.height,
    ];
    let infos = item.element_type_names_and_ids(0).unwrap_or_default();
    let acc = item.is_accessible().then(|| {
        let s = |p| item.accessible_string_property(p).unwrap_or_default();
        Acc {
            rol: format!("{:?}", item.accessible_role()),
            etiqueta: s(AccessibleStringProperty::Label).to_string(),
            apagado: s(AccessibleStringProperty::Enabled) == "false",
            marcado: s(AccessibleStringProperty::Checked) == "true"
                || s(AccessibleStringProperty::ItemSelected) == "true",
        }
    });
    let (mut fondo, mut borde, mut radio) = (None, None, 0.0);
    if let Some(r) = item.downcast::<Rectangle>() {
        fondo = Some(r.as_pin_ref().background());
    } else if let Some(r) = item.downcast::<BasicBorderRectangle>() {
        let r = r.as_pin_ref();
        fondo = Some(r.background());
        borde = Some((r.border_width().get(), r.border_color()));
        radio = r.border_radius().get();
    } else if let Some(r) = item.downcast::<BorderRectangle>() {
        let r = r.as_pin_ref();
        fondo = Some(r.background());
        borde = Some((r.border_width().get(), r.border_color()));
        radio = r.border_top_left_radius().get();
    }
    let imagen =
        item.downcast::<ImageItem>().is_some() || item.downcast::<ClippedImage>().is_some();
    let propia = item
        .downcast::<Opacity>()
        .map_or(1.0, |o| o.as_pin_ref().opacity());
    let opacidad = opacidad * propia;
    let i = out.len();
    out.push(Nodo {
        item: item.clone(),
        padre,
        caja,
        recorte,
        opacidad,
        tipos: infos.iter().map(|(t, _)| t.to_string()).collect(),
        acc,
        fondo: fondo.filter(|b| opaco(b) > 0),
        borde: borde.filter(|(w, b)| *w > 0.0 && opaco(b) > 0),
        radio,
        imagen,
    });
    let recorte = if item.borrow().as_ref().clips_children() {
        corta(recorte, caja)
    } else {
        recorte
    };
    let mut hijo = item.first_child();
    while let Some(h) = hijo {
        baja(&h, Some(i), (caja[0], caja[1]), recorte, opacidad, out);
        hijo = h.next_sibling();
    }
}

/// Ancestors of `i`, itself first.
pub fn linaje(n: &[Nodo], i: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(Some(i), move |&k| n[k].padre)
}

/// Ink of an item: what is painted over a background and has to stand out from it.
pub struct Tinta {
    pub clase: Clase,
    pub texto: String,
    /// Logical font size and weight (0 if it is not text).
    pub cuerpo: f32,
    pub peso: i32,
    /// Declared colour, only to name the token: nothing is measured with it.
    pub color: Brush,
}

/// The text item, or `None`.
fn tinta_de_texto(item: &ItemRc) -> Option<(String, Brush, i_slint_core::graphics::FontRequest)> {
    if let Some(t) = item.downcast::<SimpleText>() {
        let t = t.as_pin_ref();
        return Some((t.text().to_string(), t.color(), t.font_request(item)));
    }
    if let Some(t) = item.downcast::<ComplexText>() {
        let t = t.as_pin_ref();
        return Some((t.text().to_string(), t.color(), t.font_request(item)));
    }
    if let Some(t) = item.downcast::<StyledTextItem>() {
        let t = t.as_pin_ref();
        let texto = i_slint_core::styled_text::get_raw_text(&t.text()).into_owned();
        return Some((texto, t.default_color(), t.font_request(item)));
    }
    if let Some(t) = item.downcast::<TextInput>() {
        let t = t.as_pin_ref();
        return Some((t.text().to_string(), t.color(), t.font_request(item)));
    }
    None
}

/// The ink of node `i`, if it has any that must be readable. `es_senal` says whether the
/// opaque colour of a small shape signals something (accent, success, danger...), or, for a
/// dot (`true`), any colour that is not a surface.
pub fn tinta(n: &[Nodo], i: usize, es_senal: impl Fn(Color, bool) -> bool) -> Option<Tinta> {
    let nodo = &n[i];
    if nodo.opacidad <= 0.0 {
        return None;
    }
    let v = nodo.visible();
    // Cut by the edge of a list: what is left may not have a whole stem.
    if v[2] < 1.0 || v[3] < nodo.caja[3] * 0.6 {
        return None;
    }
    if let Some((texto, color, font)) = tinta_de_texto(&nodo.item) {
        if texto.trim().is_empty() {
            return None;
        }
        let icono = font
            .family
            .as_ref()
            .is_some_and(|f| f.starts_with("ShardIcons"));
        return Some(Tinta {
            clase: if icono { Clase::Icono } else { Clase::Texto },
            texto: if icono {
                texto
                    .chars()
                    .map(|c| format!("U+{:04X}", c as u32))
                    .collect()
            } else {
                texto
            },
            cuerpo: font.pixel_size.map_or(12.0, |s| s.get()),
            peso: font.weight.unwrap_or(400),
            color,
        });
    }
    let solo = |clase, color| {
        Some(Tinta {
            clase,
            texto: String::new(),
            cuerpo: 0.0,
            peso: 0,
            color,
        })
    };
    if let Some(p) = nodo.item.downcast::<Path>() {
        // The brand mark is a logo.
        if linaje(n, i).any(|k| n[k].es("BrandMark")) {
            return None;
        }
        let p = p.as_pin_ref();
        let color = if opaco(&p.stroke()) > 0 {
            p.stroke()
        } else {
            p.fill()
        };
        // The faint full circle under a spinner's arc.
        if opaco(&color) < 200 {
            return None;
        }
        return solo(Clase::Icono, color);
    }
    // The accent; the black line inside it is part of its ground.
    if nodo.es("FocusMark")
        && let Some((_, color)) = &nodo.borde
    {
        return solo(Clase::Foco, color.clone());
    }
    if nodo.borde.is_none()
        && let Some(Brush::SolidColor(c)) = &nodo.fondo
    {
        let (w, h) = (nodo.caja[2], nodo.caja[3]);
        let punto = w <= 10.0 && h <= 10.0;
        let corredera = linaje(n, i).take(2).any(|k| n[k].es("Slider")) && h <= 24.0;
        if w.min(h) >= 3.0
            && w.min(h) <= 24.0
            && (corredera || (c.alpha() == 255 && es_senal(*c, punto)))
            // A badge or a ticked box is the background of the ink it holds.
            && !n[i + 1..].iter().any(|m| {
                m.opacidad > 0.0
                    && contiene(
                        nodo.caja,
                        m.caja[0] + m.caja[2] / 2.0,
                        m.caja[1] + m.caja[3] / 2.0,
                    )
                    && (tinta_de_texto(&m.item).is_some_and(|t| !t.0.trim().is_empty())
                        || m.item.downcast::<Path>().is_some())
            })
        {
            return solo(Clase::Marca, Brush::SolidColor(*c));
        }
    }
    None
}

/// Changes a property for good. The compiler marks as constant the ones nothing changes (a
/// fixed token, for instance) and `set` refuses those.
fn pon<T: Clone + PartialEq>(p: &Property<T>, valor: T) {
    if !p.is_constant() {
        p.set(valor);
    } else {
        // SAFETY: a constant property has no binding and nobody depends on it, so nothing
        // points at it, and it is made of cells: replacing it whole is changing their value.
        // The old value is not dropped; a solid brush owns nothing.
        unsafe {
            std::ptr::write(std::ptr::from_ref(p).cast_mut(), Property::new(valor));
        }
    }
}

/// Paints the ink of an item in `color` (transparent = without it), for good: this breaks
/// the binding of its colour, so only the ground window gets it.
pub fn repintar(item: &ItemRc, clase: Clase, color: Color) {
    let b = Brush::SolidColor(color);
    if let Some(t) = item.downcast::<SimpleText>() {
        pon(&t.as_pin_ref().get_ref().color, b);
    } else if let Some(t) = item.downcast::<ComplexText>() {
        pon(&t.as_pin_ref().get_ref().color, b);
    } else if let Some(t) = item.downcast::<StyledTextItem>() {
        pon(&t.as_pin_ref().get_ref().default_color, b);
    } else if let Some(t) = item.downcast::<TextInput>() {
        let t = t.as_pin_ref().get_ref();
        pon(&t.color, b);
        pon(&t.selection_foreground_color, color);
        pon(&t.cursor_visible, false);
    } else if let Some(p) = item.downcast::<Path>() {
        let p = p.as_pin_ref();
        if opaco(&p.stroke()) > 0 || p.stroke_width().get() > 0.0 {
            pon(&p.get_ref().stroke, b);
        } else {
            pon(&p.get_ref().fill, b);
        }
    } else if clase == Clase::Foco {
        if let Some(r) = item.downcast::<BasicBorderRectangle>() {
            pon(&r.as_pin_ref().get_ref().border_color, b);
        } else if let Some(r) = item.downcast::<BorderRectangle>() {
            pon(&r.as_pin_ref().get_ref().border_color, b);
        }
    } else if let Some(r) = item.downcast::<Rectangle>() {
        pon(&r.as_pin_ref().get_ref().background, b);
    } else if let Some(r) = item.downcast::<BasicBorderRectangle>() {
        pon(&r.as_pin_ref().get_ref().background, b);
    } else if let Some(r) = item.downcast::<BorderRectangle>() {
        pon(&r.as_pin_ref().get_ref().background, b);
    }
}

/// How far from the ink its background is looked at, in logical pixels: what a glyph has to
/// stand out from is what touches it, not a border at the other end of its box.
const ALREDEDOR: f32 = 2.0;

/// The pixels with more ink than `corte` and the ones at `r` or less from them.
fn ensancha(cob: &[f32], corte: f32, ancho: usize, alto: usize, r: usize) -> Vec<bool> {
    let mut filas = vec![false; cob.len()];
    for y in 0..alto {
        // How far back the last ink pixel is, seen from each side.
        for alreves in [false, true] {
            let mut lejos = r + 1;
            for k in 0..ancho {
                let x = if alreves { ancho - 1 - k } else { k };
                let i = y * ancho + x;
                lejos = if cob[i] > corte { 0 } else { lejos + 1 };
                filas[i] |= lejos <= r;
            }
        }
    }
    let mut out = vec![false; cob.len()];
    for x in 0..ancho {
        for alreves in [false, true] {
            let mut lejos = r + 1;
            for k in 0..alto {
                let y = if alreves { alto - 1 - k } else { k };
                let i = y * ancho + x;
                lejos = if filas[i] { 0 } else { lejos + 1 };
                out[i] |= lejos <= r;
            }
        }
    }
    out
}

/// Boxes of `n` where what is seen is not the ink of `i` nor its background. `tintas` is all
/// the ink of the window.
fn ajeno(n: &[Nodo], i: usize, tintas: &HashMap<usize, Clase>) -> Vec<Caja> {
    let mia = n[i].visible();
    let area = |c: Caja| c[2] * c[3];
    let foco = tintas.get(&i) == Some(&Clase::Foco);
    // The layer of the window (page, menu, dialog, popup) an item is in.
    let capa = |k: usize| {
        let mut l: Vec<_> = linaje(n, k).collect();
        l.pop();
        (l.pop(), linaje(n, k).last())
    };
    let mi_capa = capa(i);
    (0..n.len())
        .filter(|&j| {
            let c = n[j].visible();
            let comun = corta(c, mia);
            if j == i || n[j].opacidad <= 0.0 || comun[2] <= 0.0 || comun[3] <= 0.0 {
                return false;
            }
            if let Some(clase) = tintas.get(&j) {
                // Inside a ring, or of a field whose box is much larger than its text (its
                // floating label sticks out of it), the rest is not its own; a text painted
                // later over another keeps its pixels.
                return *clase != Clase::Foco
                    && (j > i
                        || foco
                        || n[i].item.downcast::<TextInput>().is_some()
                        || (area(comun) > area(c) * 0.8 && area(mia) > area(c) * 1.5));
            }
            j > i
                && (n[j].imagen || n[j].fondo.as_ref().is_some_and(|b| opaco(b) > 200))
                && capa(j) != mi_capa
        })
        .map(|j| n[j].visible())
        .collect()
}

/// Where the glyph covers the pixel whole and which background surrounds it, by tiles.
/// It depends on the geometry only: one serves every style.
#[derive(Default)]
pub struct Mascara {
    baldosas: Vec<Baldosa>,
    /// Coverage of the best pixels (1 = whole), without the item's opacity.
    pub cobertura: f64,
}

#[derive(Default)]
struct Baldosa {
    solidos: Vec<(i32, i32)>,
    fondo: Vec<(i32, i32)>,
}

impl Mascara {
    /// `ground` is the window without the ink and `magenta` the same with it in magenta.
    /// `ajeno` are the boxes where what is seen is not this ink nor its background: other
    /// ink, or a menu over it.
    pub fn nueva(
        ground: &Foto,
        magenta: &Foto,
        nodo: &Nodo,
        t: &Tinta,
        ajeno: &[Caja],
        escala: f32,
    ) -> Self {
        // With what is right around it.
        let [x, y, w, h] = nodo.visible();
        let v = corta(
            [
                x - ALREDEDOR,
                y - ALREDEDOR,
                w + 2.0 * ALREDEDOR,
                h + 2.0 * ALREDEDOR,
            ],
            nodo.recorte,
        );
        let (x0, y0) = (
            (v[0] * escala).floor() as i32,
            (v[1] * escala).floor() as i32,
        );
        let (x1, y1) = (
            ((v[0] + v[2]) * escala).ceil() as i32,
            ((v[1] + v[3]) * escala).ceil() as i32,
        );
        let (x0, y0) = (x0.max(0), y0.max(0));
        let (x1, y1) = (
            x1.min(ground.buf.width() as i32),
            y1.min(ground.buf.height() as i32),
        );
        if x1 <= x0 || y1 <= y0 {
            return Self::default();
        }
        let (g, m) = (ground.buf.as_slice(), magenta.buf.as_slice());
        let ancho = (x1 - x0) as usize;
        let alto = (y1 - y0) as usize;
        let mut cob = vec![0f32; ancho * alto];
        let mut mejor = 0f32;
        let fuera = |x: i32, y: i32| {
            let (lx, ly) = ((x as f32 + 0.5) / escala, (y as f32 + 0.5) / escala);
            ajeno.iter().any(|&c| contiene(c, lx, ly))
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let k = y as usize * ground.buf.width() as usize + x as usize;
                if g[k] == m[k] {
                    continue;
                }
                if fuera(x, y) {
                    continue;
                }
                let (a, b) = (ground.en(g, x, y), magenta.en(m, x, y));
                let (mut num, mut den) = (0i32, 0i32);
                for c in 0..3 {
                    let d = MAGENTA[c] as i32 - a[c] as i32;
                    num += (b[c] as i32 - a[c] as i32) * d;
                    den += d * d;
                }
                let c = num as f32 / den.max(1) as f32 / nodo.opacidad;
                cob[(y - y0) as usize * ancho + (x - x0) as usize] = c;
                mejor = mejor.max(c);
            }
        }
        if mejor < 0.05 {
            // Nothing of it reaches the screen: covered, or clipped by a rounded corner.
            return Self::default();
        }
        let cerca = ensancha(
            &cob,
            mejor * 0.5,
            ancho,
            alto,
            (ALREDEDOR * escala).round() as usize,
        );
        // About one character: 1 em wide, one line high.
        let lado = if t.cuerpo > 0.0 { t.cuerpo } else { 12.0 } * escala;
        let (bw, bh) = (lado.ceil() as i32, (lado * 1.4).ceil() as i32);
        let umbral = mejor.min(1.0) * 0.93;
        let mut baldosas = Vec::new();
        let mut by = y0;
        while by < y1 {
            // A last strip too short for a line goes with the one before.
            let fy = if y1 - (by + bh) < bh / 2 { y1 } else { by + bh };
            let mut bx = x0;
            while bx < x1 {
                let fx = if x1 - (bx + bw) < bw / 2 { x1 } else { bx + bw };
                let mut b = Baldosa::default();
                for y in by..fy {
                    for x in bx..fx {
                        let k = (y - y0) as usize * ancho + (x - x0) as usize;
                        let c = cob[k];
                        if c >= umbral {
                            b.solidos.push((x, y));
                        }
                        if t.clase == Clase::Foco {
                            // The ring is compared with what was there before it.
                            if c >= umbral {
                                b.fondo.push((x, y));
                            }
                        } else if (x + y) % 2 == 0 && cerca[k] && !fuera(x, y) {
                            b.fondo.push((x, y));
                        }
                    }
                }
                if b.solidos.len() >= 4 && !b.fondo.is_empty() {
                    // Enough of them, evenly taken.
                    let algunos = |v: &mut Vec<(i32, i32)>| {
                        let paso = v.len().div_ceil(300);
                        *v = v.iter().copied().step_by(paso).collect();
                    };
                    algunos(&mut b.solidos);
                    algunos(&mut b.fondo);
                    baldosas.push(b);
                }
                bx = fx;
            }
            by = fy;
        }
        Self {
            baldosas,
            cobertura: mejor as f64,
        }
    }

    pub fn vacia(&self) -> bool {
        self.baldosas.is_empty()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Medida {
    pub ratio: f64,
    pub tinta: Rgb,
    pub fondo: Rgb,
}

/// The pixel at `parte` (0..1) of `v` sorted by luminance.
fn en_parte(v: &mut [(f64, Rgb)], parte: f64) -> (f64, Rgb) {
    let k = ((v.len() - 1) as f64 * parte).round() as usize;
    *v.select_nth_unstable_by(k, |a, b| a.0.total_cmp(&b.0)).1
}

/// Contrast of the ink of `m` as painted in `vista` over what `ground` has there.
pub fn medir_tinta(vista: &Foto, ground: &Foto, m: &Mascara, clase: Clase) -> Option<Medida> {
    let (v, g) = (vista.buf.as_slice(), ground.buf.as_slice());
    let mut todas: Vec<Medida> = Vec::new();
    for b in &m.baldosas {
        let mut solidos: Vec<_> = b
            .solidos
            .iter()
            .map(|&(x, y)| {
                let c = vista.en(v, x, y);
                (luminancia(c), c)
            })
            .collect();
        let mut fondo: Vec<_> = b
            .fondo
            .iter()
            .map(|&(x, y)| {
                let c = ground.en(g, x, y);
                (luminancia(c), c)
            })
            .collect();
        let (lt, ct) = en_parte(&mut solidos, 0.5);
        // The tenth of the background closest to the glyph: a single odd pixel does not
        // count, a patch of a photo does.
        fondo.sort_unstable_by(|a, b| (a.0 - lt).abs().total_cmp(&(b.0 - lt).abs()));
        let (lf, cf) = fondo[fondo.len() / 10];
        todas.push(Medida {
            ratio: contraste_l(lt, lf),
            tinta: ct,
            fondo: cf,
        });
    }
    todas.sort_by(|a, b| a.ratio.total_cmp(&b.ratio));
    // Of a text the worst character counts. The ring is 2 px thick: with half of it standing
    // out it has the area WCAG 2.4.13 asks for (a perimeter of 1 px).
    let k = match clase {
        Clase::Foco => todas.len().saturating_sub(1) / 2,
        _ => 0,
    };
    todas.get(k).copied()
}

/// Contrast of the edge of a control with what is outside it: its border or, if that says
/// less, its fill. At each point the best of the two counts (either one draws the shape)
/// and of all the points the tenth from the worst. `tapado` = something painted later is
/// there; `hueco` = the control itself opens its border there.
pub fn medir_borde(
    ground: &Foto,
    nodo: &Nodo,
    escala: f32,
    tapado: impl Fn(f32, f32) -> bool,
    hueco: impl Fn(f32, f32) -> bool,
) -> Option<Medida> {
    let g = ground.buf.as_slice();
    let [x, y, w, h] = nodo.caja;
    let bw = nodo.borde.as_ref().map_or(0.0, |b| b.0);
    let radio = nodo.radio.min(w / 2.0).min(h / 2.0);
    let mut puntos = Vec::new();
    // Point of the edge and unit vector to the outside.
    let mut lados: Vec<((f32, f32), (f32, f32))> = Vec::new();
    let mut d = radio;
    while d <= w - radio {
        lados.push(((x + d, y), (0.0, -1.0)));
        lados.push(((x + d, y + h), (0.0, 1.0)));
        d += 1.0;
    }
    d = radio;
    while d <= h - radio {
        lados.push(((x, y + d), (-1.0, 0.0)));
        lados.push(((x + w, y + d), (1.0, 0.0)));
        d += 1.0;
    }
    // Across the edge it counts whole pixels from where the renderer puts it, the nearest pixel
    // boundary: with less than one pixel per logical one, a border is a single row of them.
    let cruza = |lado: f32, n: f32, f: f32| {
        let (borde, k) = ((lado * escala).round() as i32, (f.abs() * escala) as i32);
        borde + if (n > 0.0) == (f > 0.0) { k } else { -1 - k }
    };
    for ((px, py), (nx, ny)) in lados {
        // Positive = outside.
        let lee = |f: f32| {
            let (lx, ly) = (px + nx * f, py + ny * f);
            let (ix, iy) = if nx == 0.0 {
                ((lx * escala) as i32, cruza(py, ny, f))
            } else {
                (cruza(px, nx, f), (ly * escala) as i32)
            };
            (contiene(nodo.recorte, lx, ly) && ground.dentro(ix, iy) && !tapado(lx, ly))
                .then(|| ground.en(g, ix, iy))
        };
        let (Some(fuera), Some(dentro)) = (lee(1.5), lee(-(bw + 1.0))) else {
            continue;
        };
        let mut mejor = (contraste(dentro, fuera), dentro, fuera);
        if bw > 0.0 {
            // The gap of a floating label is not border.
            if hueco(px - nx * bw / 2.0, py - ny * bw / 2.0) {
                continue;
            }
            let Some(borde) = lee(-bw / 2.0) else {
                continue;
            };
            let c = contraste(borde, fuera);
            if c >= mejor.0 {
                mejor = (c, borde, fuera);
            }
        }
        puntos.push(mejor);
    }
    if puntos.len() < 8 {
        return None;
    }
    puntos.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (ratio, tinta, fondo) = puntos[puntos.len() / 10];
    Some(Medida {
        ratio,
        tinta,
        fondo,
    })
}

/// What the software renderer cannot paint at this scale: it cuts the width of a border down to
/// whole pixels, and a line thinner than one lands on none of them or on one by its position.
pub fn menos_de_un_pixel(n: &[Nodo], escala: f32) -> Vec<usize> {
    let ralo = |v: f32| v > 0.0 && v * escala < 1.0;
    (0..n.len())
        .filter(|&i| {
            let ([_, _, w, h], v) = (n[i].caja, n[i].visible());
            n[i].opacidad > 0.0
                && v[2].max(v[3]) >= 8.0
                && (n[i].borde.as_ref().is_some_and(|b| ralo(b.0))
                    || n[i].fondo.is_some() && ralo(w.min(h)))
        })
        .collect()
}

/// Dividers that are there and not seen: what their neighbour paints later has every pixel of
/// them once both are rounded. Only the neighbour: under a menu or a dialog that is right.
pub fn lineas_tapadas(n: &[Nodo], escala: f32) -> Vec<usize> {
    let px = |[x, y, w, h]: Caja| [x, y, x + w, y + h].map(|v| (v * escala).round());
    (0..n.len())
        .filter(|&i| {
            let (v, [x, y, x2, y2]) = (n[i].visible(), px(n[i].caja));
            let linea = n[i].fondo.is_some() && v[2].min(v[3]) * escala < 2.0;
            linea
                && n[i].opacidad > 0.0
                && v[2].max(v[3]) >= 8.0
                && n[i + 1..].iter().any(|b| {
                    let [bx, by, bx2, by2] = px(b.caja);
                    b.padre == n[i].padre
                        && b.macizo()
                        && b.opacidad >= 1.0
                        && (bx <= x && by <= y && bx2 >= x2 && by2 >= y2)
                })
        })
        .collect()
}

/// How much the box changes between two paints of the same window, where it is not `tapado`.
/// The three quarters that change least do not count: they can be under the content of the
/// control.
pub fn medir_cambio(
    antes: &Foto,
    ahora: &Foto,
    caja: Caja,
    escala: f32,
    tapado: impl Fn(f32, f32) -> bool,
) -> Option<Medida> {
    let (a, b) = (antes.buf.as_slice(), ahora.buf.as_slice());
    let [x, y, w, h] = caja.map(|v| (v * escala).round() as i32);
    let mut puntos = Vec::new();
    // Every third pixel: a fill has no detail.
    for iy in (y..y + h).step_by(3) {
        for ix in (x..x + w).step_by(3) {
            let punto = ((ix as f32 + 0.5) / escala, (iy as f32 + 0.5) / escala);
            if antes.dentro(ix, iy) && ahora.dentro(ix, iy) && !tapado(punto.0, punto.1) {
                let (fondo, tinta) = (antes.en(a, ix, iy), ahora.en(b, ix, iy));
                puntos.push(Medida {
                    ratio: contraste(tinta, fondo),
                    tinta,
                    fondo,
                });
            }
        }
    }
    if puntos.is_empty() {
        return None;
    }
    puntos.sort_by(|a, b| a.ratio.total_cmp(&b.ratio));
    Some(puntos[(puntos.len() - 1) * 3 / 4])
}

/// The masks taken, by where the ink is (to a sixteenth) and what it says.
pub type Mascaras = HashMap<([i32; 4], String), Rc<Mascara>>;

/// A mounted pair: the seen window and the ground one.
pub struct Par<C: ComponentHandle> {
    pub vista: C,
    pub ground: C,
    pub escala: f32,
    pub detras: Rgb,
    pub mascaras: Mascaras,
}

/// What a paint of the pair gives.
pub struct Toma {
    pub nodos: Vec<Nodo>,
    pub tintas: Vec<(usize, Tinta, Rc<Mascara>)>,
    pub vista: Foto,
    pub ground: Foto,
}

impl<C: ComponentHandle> Par<C> {
    pub fn new(vista: C, ground: C) -> Self {
        let escala = vista.window().scale_factor();
        Self {
            vista,
            ground,
            escala,
            detras: [0, 0, 0],
            mascaras: HashMap::new(),
        }
    }

    /// Paints both windows as they are now. `quiero` leaves out the ink that is not going
    /// to be measured (its background is not cleaned either).
    pub fn tomar(
        &mut self,
        es_senal: impl Fn(Color, bool) -> bool,
        quiero: impl Fn(&[Nodo], usize) -> bool,
    ) -> Toma {
        let nodos = arbol(&self.vista);
        let gemelos = arbol(&self.ground);
        assert_eq!(
            nodos.len(),
            gemelos.len(),
            "las dos ventanas no tienen el mismo árbol"
        );
        let mut tintas = Vec::new();
        let mut faltan = Vec::new();
        let mut todas = HashMap::new();
        for i in 0..nodos.len() {
            let Some(t) = tinta(&nodos, i, &es_senal) else {
                continue;
            };
            let (n, m) = (&nodos[i], &gemelos[i]);
            assert!(
                n.caja
                    .iter()
                    .zip(&m.caja)
                    .all(|(a, b)| (a - b).abs() < 0.01),
                "{:?} {} no está en el mismo sitio en las dos ventanas: {:?} y {:?}",
                n.tipos,
                t.texto,
                n.caja,
                m.caja
            );
            let v = n.visible();
            let clave = (
                [v[0], v[1], v[2], v[3]].map(|c| (c * 16.0).round() as i32),
                format!("{}{:?}{}", t.texto, t.clase, n.opacidad),
            );
            todas.insert(i, t.clase);
            repintar(&m.item, t.clase, Color::from_argb_u8(0, 0, 0, 0));
            if quiero(&nodos, i) {
                if !self.mascaras.contains_key(&clave) {
                    faltan.push((clave.clone(), tintas.len()));
                }
                tintas.push((i, t, clave));
            }
        }
        let ground = Foto::de(&self.ground, self.detras);
        // The ring on its own: its corners are in the box of a round thumb, and in one paint
        // they would pass for ink of the thumb.
        let (anillos, resto): (Vec<_>, Vec<_>) = faltan
            .into_iter()
            .partition(|(_, k)| tintas[*k].1.clase == Clase::Foco);
        let mag = Color::from_rgb_u8(MAGENTA[0], MAGENTA[1], MAGENTA[2]);
        for faltan in [resto, anillos] {
            if faltan.is_empty() {
                continue;
            }
            for (_, k) in &faltan {
                let (i, t, _) = &tintas[*k];
                repintar(&gemelos[*i].item, t.clase, mag);
            }
            let magenta = Foto::de(&self.ground, self.detras);
            for (clave, k) in faltan {
                let (i, t, _) = &tintas[k];
                let ajeno = ajeno(&nodos, *i, &todas);
                let m = Mascara::nueva(&ground, &magenta, &nodos[*i], t, &ajeno, self.escala);
                self.mascaras.insert(clave, Rc::new(m));
                repintar(&gemelos[*i].item, t.clase, Color::from_argb_u8(0, 0, 0, 0));
            }
        }
        let vista = Foto::de(&self.vista, self.detras);
        Toma {
            tintas: tintas
                .into_iter()
                .map(|(i, t, c)| (i, t, self.mascaras[&c].clone()))
                .collect(),
            nodos,
            vista,
            ground,
        }
    }
}

/// The focused item's index in the list, if it is there.
pub fn enfocado<C: ComponentHandle>(ui: &C, n: &[Nodo]) -> Option<usize> {
    let mut cur = WindowInner::from_pub(ui.window())
        .focus_item
        .borrow()
        .upgrade();
    while let Some(it) = cur {
        if let Some(i) = n.iter().position(|x| x.item == it) {
            return Some(i);
        }
        cur = it.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    None
}
