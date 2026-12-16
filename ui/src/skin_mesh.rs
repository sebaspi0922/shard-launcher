//! Modelo 3D del jugador (port 1:1 de `app/lib/ui/skins/skin_mesh.dart`) y su
//! pintado (`_SkinPainter` y `_CapePainter` de skin_viewer.dart).
//!
//! Cada píxel de la textura es un cuadrilátero; se proyectan en ortográfica
//! y se rasterizan en CPU sin antialias, como `drawVertices` de Skia: un
//! píxel se pinta si su centro cae dentro (filas y bordes redondeados al
//! centro, vértices en 1/64 px) y está más cerca que lo ya pintado ahí.
//! Slint no pinta triángulos con textura: el resultado es una imagen RGBA.

use crate::skin::SkinTexture;
use slint::{Rgba8Pixel, SharedPixelBuffer};

/// Cámara: giro horizontal (`yaw`) y vertical (`pitch`), en radianes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub yaw: f64,
    pub pitch: f64,
}

/// Ángulo inicial del visor: tres cuartos, algo desde arriba.
pub const DEFAULT_CAMERA: Camera = Camera {
    yaw: -0.5,
    pitch: 0.16,
};

/// Giro horizontal por píxel arrastrado (`onPanUpdate` del visor).
pub const DRAG_YAW: f64 = 0.012;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Top,
    Bottom,
    Right,
    Front,
    Left,
    Back,
}

const FACES: [Face; 6] = [
    Face::Top,
    Face::Bottom,
    Face::Right,
    Face::Front,
    Face::Left,
    Face::Back,
];

/// Luz fija por cara (da volumen sin depender del ángulo).
fn shade(f: Face) -> f64 {
    match f {
        Face::Top => 1.0,
        Face::Bottom => 0.55,
        Face::Front | Face::Back => 0.9,
        Face::Right | Face::Left => 0.74,
    }
}

#[derive(Clone, Copy)]
struct V3 {
    x: f64,
    y: f64,
    z: f64,
}

const fn v3(x: f64, y: f64, z: f64) -> V3 {
    V3 { x, y, z }
}

/// Giro de una pieza alrededor de un pivote (brazos abiertos, capa caída).
#[derive(Clone, Copy)]
struct Pose {
    pivot: V3,
    roll: f64,
    pitch: f64,
}

impl Pose {
    fn apply(&self, p: V3) -> V3 {
        let (mut x, mut y, mut z) = (p.x - self.pivot.x, p.y - self.pivot.y, p.z - self.pivot.z);
        if self.roll != 0.0 {
            let (c, s) = (self.roll.cos(), self.roll.sin());
            (x, y) = (x * c - y * s, x * s + y * c);
        }
        if self.pitch != 0.0 {
            let (c, s) = (self.pitch.cos(), self.pitch.sin());
            (y, z) = (y * c - z * s, y * s + z * c);
        }
        v3(x + self.pivot.x, y + self.pivot.y, z + self.pivot.z)
    }
}

#[derive(Clone, Copy)]
struct Box3 {
    x: f64,
    y: f64,
    z: f64,
    w: i32,
    h: i32,
    d: i32,
    u: i32,
    v: i32,
    inflate: f64,
    mirror: bool,
    opaque: bool,
    swap_front_back: bool,
    pose: Option<Pose>,
    cape: bool,
}

const BASE: Box3 = Box3 {
    x: 0.0,
    y: 0.0,
    z: 0.0,
    w: 0,
    h: 0,
    d: 0,
    u: 0,
    v: 0,
    inflate: 0.0,
    mirror: false,
    opaque: true,
    swap_front_back: false,
    pose: None,
    cape: false,
};

/// Piezas del jugador (y de la capa, si hay).
fn boxes(slim: bool, legacy: bool, cape: bool) -> Vec<Box3> {
    let aw = if slim { 3 } else { 4 };
    let awf = aw as f64;
    let right_arm = Some(Pose {
        pivot: v3(-4.5, 22.5, 0.0),
        roll: -0.07,
        pitch: 0.0,
    });
    let left_arm = Some(Pose {
        pivot: v3(4.5, 22.5, 0.0),
        roll: 0.07,
        pitch: 0.0,
    });
    let outer = Box3 {
        inflate: 0.25,
        opaque: false,
        ..BASE
    };
    let mut out = vec![
        // Cabeza y sombrero.
        Box3 {
            x: -4.0,
            y: 24.0,
            z: -4.0,
            w: 8,
            h: 8,
            d: 8,
            ..BASE
        },
        Box3 {
            x: -4.0,
            y: 24.0,
            z: -4.0,
            w: 8,
            h: 8,
            d: 8,
            u: 32,
            inflate: 0.5,
            opaque: false,
            ..BASE
        },
        // Cuerpo.
        Box3 {
            x: -4.0,
            y: 12.0,
            z: -2.0,
            w: 8,
            h: 12,
            d: 4,
            u: 16,
            v: 16,
            ..BASE
        },
        // Brazos.
        Box3 {
            x: -4.0 - awf,
            y: 12.0,
            z: -2.0,
            w: aw,
            h: 12,
            d: 4,
            u: 40,
            v: 16,
            pose: right_arm,
            ..BASE
        },
    ];
    let left = Box3 {
        x: 4.0,
        y: 12.0,
        z: -2.0,
        w: aw,
        h: 12,
        d: 4,
        pose: left_arm,
        ..BASE
    };
    out.push(if legacy {
        Box3 {
            u: 40,
            v: 16,
            mirror: true,
            ..left
        }
    } else {
        Box3 {
            u: 32,
            v: 48,
            ..left
        }
    });
    // Piernas.
    let leg = Box3 {
        y: 0.0,
        z: -2.0,
        w: 4,
        h: 12,
        d: 4,
        ..BASE
    };
    out.push(Box3 {
        x: -4.0,
        v: 16,
        ..leg
    });
    out.push(if legacy {
        Box3 {
            x: 0.0,
            v: 16,
            mirror: true,
            ..leg
        }
    } else {
        Box3 {
            x: 0.0,
            u: 16,
            v: 48,
            ..leg
        }
    });
    // Capas exteriores (solo en la plantilla de 64×64).
    if !legacy {
        out.extend([
            Box3 {
                x: -4.0 - awf,
                y: 12.0,
                z: -2.0,
                w: aw,
                h: 12,
                d: 4,
                u: 40,
                v: 32,
                pose: right_arm,
                ..outer
            },
            Box3 {
                x: 4.0,
                y: 12.0,
                z: -2.0,
                w: aw,
                h: 12,
                d: 4,
                u: 48,
                v: 48,
                pose: left_arm,
                ..outer
            },
            Box3 {
                x: -4.0,
                y: 0.0,
                z: -2.0,
                w: 4,
                h: 12,
                d: 4,
                u: 0,
                v: 32,
                ..outer
            },
            Box3 {
                x: 0.0,
                y: 0.0,
                z: -2.0,
                w: 4,
                h: 12,
                d: 4,
                u: 0,
                v: 48,
                ..outer
            },
            // La chaqueta, al final: su borde de abajo y el de arriba del
            // pantalón (inflados) están en el mismo plano, y gana la última,
            // como en el juego.
            Box3 {
                x: -4.0,
                y: 12.0,
                z: -2.0,
                w: 8,
                h: 12,
                d: 4,
                u: 16,
                v: 32,
                ..outer
            },
        ]);
    }
    if cape {
        out.push(Box3 {
            x: -5.0,
            y: 8.0,
            z: -3.2,
            w: 10,
            h: 16,
            d: 1,
            swap_front_back: true,
            cape: true,
            pose: Some(Pose {
                pivot: v3(0.0, 24.0, -2.2),
                roll: 0.0,
                pitch: 0.14,
            }),
            ..BASE
        });
    }
    out
}

/// Rectángulo de la UV de cada cara: (u, v, ancho, alto).
fn uv(b: &Box3, f: Face) -> (i32, i32, i32, i32) {
    let (u, v, w, h, d) = (b.u, b.v, b.w, b.h, b.d);
    let mut face = f;
    if b.mirror {
        face = match f {
            Face::Right => Face::Left,
            Face::Left => Face::Right,
            o => o,
        };
    }
    if b.swap_front_back {
        face = match face {
            Face::Front => Face::Back,
            Face::Back => Face::Front,
            o => o,
        };
    }
    match face {
        Face::Top => (u + d, v, w, d),
        Face::Bottom => (u + d + w, v, w, d),
        Face::Right => (u, v + d, d, h),
        Face::Front => (u + d, v + d, w, h),
        Face::Left => (u + d + w, v + d, d, h),
        Face::Back => (u + 2 * d + w, v + d, w, h),
    }
}

/// Esquinas de la cara vista desde fuera: arriba-izquierda, arriba-derecha y
/// abajo-izquierda (el frente mira a +z; la derecha del jugador es −x).
fn corners(b: &Box3, f: Face) -> (V3, V3, V3) {
    let i = b.inflate;
    let (x0, y0, z0) = (b.x - i, b.y - i, b.z - i);
    let (x1, y1, z1) = (
        b.x + b.w as f64 + i,
        b.y + b.h as f64 + i,
        b.z + b.d as f64 + i,
    );
    match f {
        Face::Front => (v3(x0, y1, z1), v3(x1, y1, z1), v3(x0, y0, z1)),
        Face::Back => (v3(x1, y1, z0), v3(x0, y1, z0), v3(x1, y0, z0)),
        Face::Right => (v3(x0, y1, z0), v3(x0, y1, z1), v3(x0, y0, z0)),
        Face::Left => (v3(x1, y1, z1), v3(x1, y1, z0), v3(x1, y0, z1)),
        Face::Top => (v3(x0, y1, z0), v3(x1, y1, z0), v3(x0, y1, z1)),
        Face::Bottom => (v3(x0, y0, z1), v3(x1, y0, z1), v3(x0, y0, z0)),
    }
}

/// Un píxel de la textura en pantalla: esquina, vectores de sus lados,
/// profundidad en el centro (mayor = más cerca) y cuánto cambia a lo largo
/// de cada lado, y color ARGB ya iluminado.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub x: f64,
    pub y: f64,
    pub ux: f64,
    pub uy: f64,
    pub vx: f64,
    pub vy: f64,
    pub depth: f64,
    pub uz: f64,
    pub vz: f64,
    pub color: u32,
}

/// Píxeles de pantalla por píxel del modelo. El modelo mide ~33 de alto y,
/// girado, ~20 de ancho: se deja margen.
pub fn skin_scale(w: f64, h: f64) -> f64 {
    (h / 40.0).min(w / 24.0)
}

/// Aplica la luz de la cara a un color ARGB.
fn lit(argb: u32, k: f64) -> u32 {
    let ch = |s: u32| ((((argb >> s) & 0xFF) as f64 * k).round() as u32) << s;
    (argb & 0xFF00_0000) | ch(16) | ch(8) | ch(0)
}

/// Cuadriláteros visibles del jugador dentro de `w × h`, en el orden de las
/// piezas.
pub fn build_mesh(
    skin: &SkinTexture,
    cape: Option<&SkinTexture>,
    slim: bool,
    cam: Camera,
    w: f64,
    h: f64,
) -> Vec<Quad> {
    let mut quads = Vec::new();
    build_mesh_into(&mut quads, skin, cape, slim, cam, w, h);
    quads
}

/// [`build_mesh`] en un `Vec` que se reutiliza (se vacía antes).
fn build_mesh_into(
    quads: &mut Vec<Quad>,
    skin: &SkinTexture,
    cape: Option<&SkinTexture>,
    slim: bool,
    cam: Camera,
    w: f64,
    h: f64,
) {
    quads.clear();
    let scale = skin_scale(w, h);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (cyaw, syaw) = (cam.yaw.cos(), cam.yaw.sin());
    let (cp, sp) = (cam.pitch.cos(), cam.pitch.sin());
    let project = |p: V3| {
        let y = p.y - 16.0;
        let x1 = p.x * cyaw + p.z * syaw;
        let z1 = -p.x * syaw + p.z * cyaw;
        let y2 = y * cp - z1 * sp;
        let z2 = y * sp + z1 * cp;
        (cx + x1 * scale, cy - y2 * scale, z2)
    };
    for b in boxes(slim, skin.legacy(), cape.is_some()) {
        let tex = if b.cape { cape.expect("capa") } else { skin };
        for f in FACES {
            let (mut tl, mut tr, mut bl) = corners(&b, f);
            if let Some(pose) = b.pose {
                (tl, tr, bl) = (pose.apply(tl), pose.apply(tr), pose.apply(bl));
            }
            let (ax, ay, az) = project(tl);
            let (bx, by, bz) = project(tr);
            let (qx, qy, qz) = project(bl);
            // Cara de espaldas a la cámara: no se dibuja.
            if (bx - ax) * (qy - ay) - (by - ay) * (qx - ax) <= 0.0 {
                continue;
            }
            let (fu, fv, fw, fh) = uv(&b, f);
            let (fwf, fhf) = (fw as f64, fh as f64);
            let (ux, uy, uz) = ((bx - ax) / fwf, (by - ay) / fwf, (bz - az) / fwf);
            let (vx, vy, vz) = ((qx - ax) / fhf, (qy - ay) / fhf, (qz - az) / fhf);
            let k = shade(f);
            for j in 0..fh {
                for i in 0..fw {
                    let ti = if b.mirror { fw - 1 - i } else { i };
                    let mut argb = tex.at(fu + ti, fv + j);
                    if b.opaque {
                        argb |= 0xFF00_0000;
                    } else if argb >> 24 == 0 {
                        continue;
                    }
                    let (fi, fj) = (i as f64, j as f64);
                    quads.push(Quad {
                        x: ax + ux * fi + vx * fj,
                        y: ay + uy * fi + vy * fj,
                        ux,
                        uy,
                        vx,
                        vy,
                        depth: az + uz * (fi + 0.5) + vz * (fj + 0.5),
                        uz,
                        vz,
                        color: lit(argb, k),
                    });
                }
            }
        }
    }
}

/// Imagen RGBA sin premultiplicar (para `slint::Image::from_rgba8`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Tamaño en píxeles de la imagen de `w × h` lógicos a `scale_factor`.
pub fn pixel_size(w: f64, h: f64, scale_factor: f64) -> (u32, u32) {
    (
        (w * scale_factor).round().max(0.0) as u32,
        (h * scale_factor).round().max(0.0) as u32,
    )
}

impl Pixels {
    fn new(w: f64, h: f64, s: f64) -> Self {
        let (width, height) = pixel_size(w, h, s);
        Self {
            width,
            height,
            rgba: vec![0; (width * height * 4) as usize],
        }
    }

    /// `argb` sobre el píxel (x, y).
    fn blend(&mut self, x: i64, y: i64, argb: u32) {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return;
        }
        let i = ((y * self.width as i64 + x) * 4) as usize;
        blend(&mut self.rgba[i..i + 4], argb);
    }
}

/// `argb` sobre el píxel RGBA `px` (4 bytes).
fn blend(px: &mut [u8], argb: u32) {
    let fa = (argb >> 24) as f64 / 255.0;
    if fa >= 1.0 {
        px.copy_from_slice(&[(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, 255]);
        return;
    }
    let ba = px[3] as f64 / 255.0;
    let oa = fa + ba * (1.0 - fa);
    if oa == 0.0 {
        return;
    }
    let fg = [(argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF];
    for (c, f) in fg.into_iter().enumerate() {
        let b = px[c] as f64;
        px[c] = ((f as f64 * fa + b * ba * (1.0 - fa)) / oa).round() as u8;
    }
    px[3] = (oa * 255.0).round() as u8;
}

/// Borde de un triángulo en enteros de 1/64 px, recorrido fila a fila sin
/// divisiones: `x = a.x + (b.x − a.x)·(yc − a.y)/(b.y − a.y)` en el centro
/// `yc` de la fila, redondeado al píxel (`floor(x + ½)`). Con los vértices
/// en 1/64 el cociente exacto da siempre el mismo píxel que la cuenta en
/// coma flotante: esta solo podría fallar a ~1e-12 de un empate, y los
/// empates exactos los acierta.
struct Edge {
    q: i64,
    rem: i64,
    den: i64,
    step_q: i64,
    step_r: i64,
}

impl Edge {
    /// De `a` a `b` (con `a.y < b.y`), situado en la fila `row`.
    fn new(a: (i64, i64), b: (i64, i64), row: i64) -> Self {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let den = 64 * dy;
        let num = a.0 * dy + dx * (64 * row + 32 - a.1) + 32 * dy;
        let step = 64 * dx;
        Self {
            q: num.div_euclid(den),
            rem: num.rem_euclid(den),
            den,
            step_q: step.div_euclid(den),
            step_r: step.rem_euclid(den),
        }
    }

    /// Pasa a la fila siguiente.
    fn next(&mut self) {
        self.q += self.step_q;
        self.rem += self.step_r;
        // Sin salto: el acarreo es impredecible y cuesta más que restar.
        let carry = (self.rem >= self.den) as i64;
        self.rem -= carry * self.den;
        self.q += carry;
    }
}

/// Triángulo sin antialias, como el rasterizador de Skia: vértices en
/// 1/64 px (aquí ya enteros en esa unidad), filas cuyo centro cae dentro y
/// en cada fila los píxeles de `round(x_izq)` a `round(x_der)` (sin incluir
/// este). Se recorre fila a fila con [`Tri::at`].
struct Tri {
    /// Filas visibles `[first, last)`; la mitad de arriba llega hasta `split`.
    first: i64,
    last: i64,
    split: i64,
    ancho: i64,
    long: Edge,
    short: Edge,
    /// Vértices en orden de y: el borde corto de abajo va de `v1` a `v2`.
    v1: (i64, i64),
    v2: (i64, i64),
    row: i64,
}

impl Tri {
    /// `None` si ninguna fila cae dentro de la imagen.
    fn new(width: u32, height: u32, mut p: [(i64, i64); 3]) -> Option<Self> {
        p.sort_by_key(|v| v.1);
        let [v0, v1, v2] = p;
        let row_of = |y: i64| (y + 32) >> 6;
        let (top, mid, bot) = (row_of(v0.1), row_of(v1.1), row_of(v2.1));
        let (first, last) = (top.max(0), bot.min(height as i64));
        if first >= last {
            return None;
        }
        let long = Edge::new(v0, v2, first);
        // Mitad de arriba (borde de v0 a v1) y, si no hay, la de abajo.
        let split = mid.min(last);
        let short = if first < split {
            Edge::new(v0, v1, first)
        } else {
            Edge::new(v1, v2, first)
        };
        Some(Self {
            first,
            last,
            split,
            ancho: width as i64,
            long,
            short,
            v1,
            v2,
            row: first,
        })
    }

    /// Tramo `[x0, x1)` de `row` (ya recortado), que debe ser la fila siguiente
    /// a la anterior consultada.
    fn at(&mut self, row: i64) -> Option<(i64, i64)> {
        if row < self.first || row >= self.last {
            return None;
        }
        debug_assert_eq!(row, self.row);
        let (l, r) = (
            self.long.q.min(self.short.q).max(0),
            self.long.q.max(self.short.q).min(self.ancho),
        );
        self.long.next();
        self.short.next();
        self.row += 1;
        // Cambio al borde de abajo (de v1 a v2), si queda alguna fila.
        if self.row == self.split && self.row < self.last {
            self.short = Edge::new(self.v1, self.v2, self.row);
        }
        (l < r).then_some((l, r))
    }
}

/// Memoria que se reutiliza entre fotogramas: el visor pinta cada fotograma
/// del arrastre en el hilo de la interfaz.
#[derive(Default)]
struct Scratch {
    quads: Vec<Quad>,
    /// Índices de los translúcidos, del fondo al frente.
    translucent: Vec<u32>,
    zbuf: Vec<f64>,
    shadow: Option<Shadow>,
}

/// Alfa de la sombra bajo los pies: solo depende del tamaño, no de la cámara.
struct Shadow {
    key: (u32, u32, u64, u64, u64),
    x0: usize,
    y0: usize,
    ancho: usize,
    alfa: Vec<u8>,
}

impl Shadow {
    fn new(pw: u32, ph: u32, w: f64, h: f64, s: f64) -> Self {
        // `RadialGradient` negro 0,45 → 0 sobre el rect del óvalo: radio =
        // la mitad del lado corto, así que es un círculo dentro del óvalo.
        let k = skin_scale(w, h);
        let (fx, fy) = (w / 2.0 * s, (h / 2.0 + 16.0 * k) * s);
        let r = (15.0 * k).min(3.6 * k) / 2.0 * s;
        let (x0, x1) = (
            ((fx - r).floor() as i64).clamp(0, pw as i64) as usize,
            ((fx + r).ceil() as i64).clamp(0, pw as i64) as usize,
        );
        let (y0, y1) = (
            ((fy - r).floor() as i64).clamp(0, ph as i64) as usize,
            ((fy + r).ceil() as i64).clamp(0, ph as i64) as usize,
        );
        let (ancho, alto) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let mut alfa = vec![0; ancho * alto];
        for y in y0..y0 + alto {
            for x in x0..x0 + ancho {
                let d = ((x as f64 + 0.5 - fx).powi(2) + (y as f64 + 0.5 - fy).powi(2)).sqrt() / r;
                if d < 1.0 {
                    let a = (0.45 * (1.0 - d) * 255.0).round() as u32;
                    // Sobre un píxel transparente: negro con ese alfa.
                    let mut px = [0u8; 4];
                    blend(&mut px, a << 24);
                    debug_assert_eq!(px[..3], [0, 0, 0]);
                    alfa[(y - y0) * ancho + (x - x0)] = px[3];
                }
            }
        }
        Self {
            key: (pw, ph, w.to_bits(), h.to_bits(), s.to_bits()),
            x0,
            y0,
            ancho,
            alfa,
        }
    }

    /// Pinta la sombra en `out` (RGBA de `pw` de ancho, todo a cero).
    fn paint(&self, out: &mut [u8], pw: usize) {
        if self.ancho == 0 {
            return;
        }
        for (j, fila) in self.alfa.chunks_exact(self.ancho).enumerate() {
            let at = ((self.y0 + j) * pw + self.x0) * 4;
            for (px, &a) in out[at..at + self.ancho * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(fila)
            {
                px[3] = a;
            }
        }
    }
}

/// Por encima de esto (en píxeles) no se guarda el búfer de profundidad.
const ZBUF_KEEP: usize = 4 << 20;

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::default();
}

/// Suelta el búfer de profundidad del hilo. Se guarda entre fotogramas para
/// no reservar 15 MB (a escala 2) en cada paso del arrastre, pero fuera de
/// Skins nadie lo usa: la interfaz lo suelta al salir de la pantalla.
pub fn soltar_profundidad() {
    // Si ya hay un pintado en curso (no pasa: se pinta y se vuelve) no se toca.
    SCRATCH.with(|sc| {
        if let Ok(mut sc) = sc.try_borrow_mut() {
            sc.zbuf = Vec::new();
        }
    });
}

/// Bytes que el búfer de profundidad de este hilo tiene reservados.
pub fn profundidad_retenida() -> usize {
    SCRATCH.with(|sc| sc.borrow().zbuf.capacity() * size_of::<f64>())
}

/// Pinta el jugador en `w × h` lógicos a `scale_factor` (fondo transparente),
/// con la sombra elíptica bajo los pies si `shadow`.
#[allow(clippy::too_many_arguments)]
pub fn render(
    skin: &SkinTexture,
    cape: Option<&SkinTexture>,
    slim: bool,
    cam: Camera,
    w: f64,
    h: f64,
    scale_factor: f64,
    shadow: bool,
) -> Pixels {
    let mut out = Pixels::new(w, h, scale_factor);
    let (pw, ph) = (out.width, out.height);
    render_into(
        &mut out.rgba,
        pw,
        ph,
        skin,
        cape,
        slim,
        cam,
        w,
        h,
        scale_factor,
        shadow,
    );
    out
}

/// Como [`render`], pero directo en el búfer de Slint: sin imagen
/// intermedia ni copia después.
#[allow(clippy::too_many_arguments)]
pub fn render_buffer(
    skin: &SkinTexture,
    cape: Option<&SkinTexture>,
    slim: bool,
    cam: Camera,
    w: f64,
    h: f64,
    scale_factor: f64,
    shadow: bool,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let (pw, ph) = pixel_size(w, h, scale_factor);
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(pw, ph);
    render_into(
        buf.make_mut_bytes(),
        pw,
        ph,
        skin,
        cape,
        slim,
        cam,
        w,
        h,
        scale_factor,
        shadow,
    );
    buf
}

/// Pinta sobre `out` (RGBA de `pw × ph`, todo a cero).
#[allow(clippy::too_many_arguments)]
fn render_into(
    out: &mut [u8],
    pw: u32,
    ph: u32,
    skin: &SkinTexture,
    cape: Option<&SkinTexture>,
    slim: bool,
    cam: Camera,
    w: f64,
    h: f64,
    s: f64,
    shadow: bool,
) {
    debug_assert_eq!(out.len(), pw as usize * ph as usize * 4);
    if w <= 0.0 || h <= 0.0 || pw == 0 || ph == 0 {
        return;
    }
    SCRATCH.with(|sc| {
        let sc = &mut *sc.borrow_mut();
        if shadow {
            let key = (pw, ph, w.to_bits(), h.to_bits(), s.to_bits());
            if sc.shadow.as_ref().is_none_or(|sh| sh.key != key) {
                sc.shadow = Some(Shadow::new(pw, ph, w, h, s));
            }
            sc.shadow.as_ref().expect("sombra").paint(out, pw as usize);
        }
        build_mesh_into(&mut sc.quads, skin, cape, slim, cam, w, h);
        // Profundidad de lo pintado en cada píxel. Ordenar los cuadriláteros
        // por su centro no basta: una cara casi de canto (la de un cubo
        // interior o la de un cubo vecino) puede tener el centro más cerca
        // que el píxel que la tapa y se colaba en finas líneas sobre la capa
        // exterior. Lo opaco va en el orden de las piezas (en un empate gana
        // la última); lo translúcido después, del fondo al frente, y sin
        // escribir profundidad.
        let Scratch {
            quads,
            translucent,
            zbuf,
            ..
        } = sc;
        // Se limpia solo el rectángulo del modelo (con holgura): fuera de él
        // no se lee ni se escribe.
        let n = pw as usize * ph as usize;
        if zbuf.len() != n {
            zbuf.clear();
            zbuf.resize(n, f64::NEG_INFINITY);
        }
        let (mut lo, mut hi) = (
            (f64::INFINITY, f64::INFINITY),
            (f64::NEG_INFINITY, f64::NEG_INFINITY),
        );
        for q in quads.iter() {
            let (ex, ey) = (q.ux.abs() + q.vx.abs(), q.uy.abs() + q.vy.abs());
            lo = (lo.0.min(q.x - ex), lo.1.min(q.y - ey));
            hi = (hi.0.max(q.x + ex), hi.1.max(q.y + ey));
        }
        // Acotado en píxeles; con nada que pintar, rectángulo vacío.
        let clamp = |v: f64, max: u32| (v.clamp(0.0, max as f64)) as usize;
        let (cx0, cx1) = (
            clamp((lo.0 * s).floor() - 2.0, pw),
            clamp((hi.0 * s).ceil() + 2.0, pw),
        );
        let (cy0, cy1) = (
            clamp((lo.1 * s).floor() - 2.0, ph),
            clamp((hi.1 * s).ceil() + 2.0, ph),
        );
        if cx0 < cx1 {
            for row in cy0..cy1 {
                zbuf[row * pw as usize + cx0..row * pw as usize + cx1].fill(f64::NEG_INFINITY);
            }
        }
        translucent.clear();
        translucent
            .extend((0..quads.len() as u32).filter(|&i| quads[i as usize].color >> 24 != 0xFF));
        translucent.sort_by(|&a, &b| quads[a as usize].depth.total_cmp(&quads[b as usize].depth));
        let inv_s = 1.0 / s;
        for q in quads
            .iter()
            .filter(|q| q.color >> 24 == 0xFF)
            .chain(translucent.iter().map(|&i| &quads[i as usize]))
        {
            fill_quad(out, zbuf, pw, ph, s, inv_s, q);
        }
        if zbuf.capacity() > ZBUF_KEEP {
            *zbuf = Vec::new();
        }
    });
}

/// Pinta un cuadrilátero (dos triángulos) con su profundidad por píxel.
fn fill_quad(out: &mut [u8], zbuf: &mut [f64], pw: u32, ph: u32, s: f64, inv_s: f64, q: &Quad) {
    // Un poco de solape (0,04 px lógicos por cada lado del cuadrilátero)
    // para que no se vean costuras.
    const E: f64 = 0.04;
    // Hacia fuera en el espacio del cuadrilátero, no hacia arriba a la
    // izquierda de la pantalla: si u apunta a la izquierda o v hacia
    // arriba, eso metía el borde hacia dentro y dejaba una grieta.
    let (eu, ev) = (E / q.ux.hypot(q.uy), E / q.vx.hypot(q.vy));
    let (x0, y0) = (q.x - q.ux * eu - q.vx * ev, q.y - q.uy * eu - q.vy * ev);
    let (ux, uy, vx, vy) = (
        q.ux * (1.0 + 2.0 * eu),
        q.uy * (1.0 + 2.0 * eu),
        q.vx * (1.0 + 2.0 * ev),
        q.vy * (1.0 + 2.0 * ev),
    );
    // Vértices en 1/64 px.
    let fix = |x: f64, y: f64| {
        (
            ((x * s) * 64.0).round() as i64,
            ((y * s) * 64.0).round() as i64,
        )
    };
    let a = fix(x0, y0);
    let b = fix(x0 + ux, y0 + uy);
    let c = fix(x0 + vx, y0 + vy);
    let d = fix(x0 + ux + vx, y0 + uy + vy);
    let opaque = q.color >> 24 == 0xFF;
    let rgba = [
        (q.color >> 16) as u8,
        (q.color >> 8) as u8,
        q.color as u8,
        255,
    ];
    // Profundidad en el punto (x, y) del plano del cuadrilátero, acotada a
    // su borde: en una cara casi de canto, un píxel del solape caería
    // lejísimos en el plano y saldría delante de todo. El determinante es
    // positivo: las caras de espaldas no llegan aquí.
    let inv = 1.0 / (q.ux * q.vy - q.uy * q.vx);
    let width = pw as usize;
    // Coordenadas del cuadrilátero (a, b) de un píxel: lineales en (x, fila).
    let h = 0.5 * inv_s;
    let (ax, ay, a0) = (
        inv * q.vy * inv_s,
        -inv * q.vx * inv_s,
        inv * ((h - q.x) * q.vy - (h - q.y) * q.vx),
    );
    let (bx, by, b0) = (
        -inv * q.uy * inv_s,
        inv * q.ux * inv_s,
        inv * (q.ux * (h - q.y) - q.uy * (h - q.x)),
    );
    let zx = q.uz * ax + q.vz * bx;
    // Margen (en coordenadas del cuadrilátero) para fiarse de la cuenta
    // lineal: mucho mayor que su error y que la distancia a un borde donde
    // el acotado o el solape cambian la profundidad.
    const EPS: f64 = 1e-6;
    // Los cuadriláteros muy deformados (de canto) no usan el atajo.
    let linear = opaque
        && [ax, ay, a0, bx, by, b0].iter().all(|v| v.abs() < 1e3)
        && [q.depth, q.uz, q.vz, zx].iter().all(|v| v.is_finite());
    let mut span = |row: i64, x0: i64, x1: i64| {
        let yl = (row as f64 + 0.5) * inv_s;
        let (dyvx, uxdy) = ((yl - q.y) * q.vx, q.ux * (yl - q.y));
        let at = row as usize * width;
        let (pxs, zs) = (
            &mut out[at * 4..(at + width) * 4],
            &mut zbuf[at..at + width],
        );
        // Un píxel con la cuenta exacta (acotado y margen incluidos).
        let exact = |pxs: &mut [u8], zs: &mut [f64], x: i64| {
            let (px, z0) = (
                &mut pxs[x as usize * 4..x as usize * 4 + 4],
                &mut zs[x as usize],
            );
            let dx = (x as f64 + 0.5) * inv_s - q.x;
            let a = (dx * q.vy - dyvx) * inv;
            let b = (uxdy - q.uy * dx) * inv;
            let (ca, cb) = (a.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
            // Fuera del borde (el solape) pierde ante la cara que de verdad
            // cubre el píxel aunque estén en el mismo plano.
            let margin = if ca != a || cb != b { 0.02 } else { 0.0 };
            let z = q.depth + q.uz * (ca - 0.5) + q.vz * (cb - 0.5) - margin;
            if z < *z0 - 1e-6 {
                return;
            }
            if opaque {
                *z0 = z;
                px.copy_from_slice(&rgba);
            } else {
                blend(px, q.color);
            }
        };
        if !linear {
            for x in x0..x1 {
                exact(pxs, zs, x);
            }
            return;
        }
        let rowf = row as f64;
        let (ar, br) = (a0 + ay * rowf, b0 + by * rowf);
        // Dentro de [EPS, 1 − EPS] en las dos coordenadas: el acotado no
        // actúa, no hay margen y la profundidad es lineal. Las dos son
        // lineales en x, así que el tramo así es un intervalo y solo puede
        // fallar en los extremos de la fila.
        let inside = |x: i64| {
            let x = x as f64;
            let (a, b) = (ar + ax * x, br + bx * x);
            let ok = EPS..=1.0 - EPS;
            ok.contains(&a) && ok.contains(&b)
        };
        let mut i = x0;
        while i < x1 && !inside(i) {
            exact(pxs, zs, i);
            i += 1;
        }
        let mut j = x1;
        while j > i && !inside(j - 1) {
            j -= 1;
        }
        if i < j {
            // La profundidad crece `zx` por píxel (la suma acumula un error
            // de ~1e-13, muy por debajo del 1e-6 de la comparación).
            let mut z = q.depth + q.uz * (ar - 0.5) + q.vz * (br - 0.5) + zx * i as f64;
            for (px, z0) in pxs[i as usize * 4..j as usize * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&mut zs[i as usize..j as usize])
            {
                // Aquí todo es finito (el atajo no se usa si no), así que
                // `z` nunca es NaN.
                if z >= *z0 - 1e-6 {
                    *z0 = z;
                    px.copy_from_slice(&rgba);
                }
                z += zx;
            }
        }
        for x in j..x1 {
            exact(pxs, zs, x);
        }
    };
    let (mut t1, mut t2) = (Tri::new(pw, ph, [a, b, c]), Tri::new(pw, ph, [b, d, c]));
    let (Some(from), Some(to)) = (
        [&t1, &t2]
            .iter()
            .filter_map(|t| t.as_ref().map(|t| t.first))
            .min(),
        [&t1, &t2]
            .iter()
            .filter_map(|t| t.as_ref().map(|t| t.last))
            .max(),
    ) else {
        return;
    };
    // Los dos triángulos comparten la diagonal: casi siempre sus tramos de
    // una fila se tocan, y se pintan de una vez (más ancho, menos vueltas).
    // Si no, cada uno por separado y en el mismo orden de siempre.
    for row in from..to {
        let s1 = t1.as_mut().and_then(|t| t.at(row));
        let s2 = t2.as_mut().and_then(|t| t.at(row));
        match (s1, s2) {
            (Some((l1, r1)), Some((l2, r2))) if r1 == l2 => span(row, l1, r2),
            (Some((l1, r1)), Some((l2, r2))) if r2 == l1 => span(row, l2, r1),
            (s1, s2) => {
                if let Some((l, r)) = s1 {
                    span(row, l, r);
                }
                if let Some((l, r)) = s2 {
                    span(row, l, r);
                }
            }
        }
    }
}

/// Miniatura del frente de una capa (10×16 en 1,1), pixelada, en `w × h`.
pub fn cape_preview(cape: &SkinTexture, w: f64, h: f64, scale_factor: f64) -> Pixels {
    let s = scale_factor;
    let mut out = Pixels::new(w, h, s);
    let px = w / 10.0;
    let round = |v: f64| (v * s + 0.5).floor() as i64;
    for y in 0..16 {
        for x in 0..10 {
            let argb = cape.at(1 + x, 1 + y);
            if argb >> 24 == 0 {
                continue;
            }
            let (l, t) = (x as f64 * px, y as f64 * px);
            for py in round(t)..round(t + px + 0.5) {
                for pxl in round(l)..round(l + px + 0.5) {
                    out.blend(pxl, py, argb | 0xFF00_0000);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod referencia;

#[cfg(test)]
mod tests {
    use super::referencia::render_referencia;
    use super::*;
    use crate::skin::{SAMPLE_CAPE_1, sample_cape, sample_skin};

    const FRONT: Camera = Camera {
        yaw: 0.0,
        pitch: 0.0,
    };

    #[test]
    fn de_frente_solo_se_ven_las_caras_frontales() {
        let skin = sample_skin();
        let front = build_mesh(&skin, None, true, FRONT, 400.0, 600.0).len();
        let turned = build_mesh(
            &skin,
            None,
            true,
            Camera {
                yaw: -0.6,
                pitch: 0.2,
            },
            400.0,
            600.0,
        )
        .len();
        // Cara 8×8 + cuerpo 8×12 + brazos 2×(3×12) + piernas 2×(4×12), más
        // lo opaco de las capas exteriores.
        assert!(front >= 64 + 96 + 72 + 96, "{front}");
        assert!(turned > front);
        let cape = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        let back = build_mesh(
            &skin,
            Some(&cape),
            true,
            Camera {
                yaw: std::f64::consts::PI,
                pitch: 0.0,
            },
            400.0,
            600.0,
        )
        .len();
        assert!(back > front);
    }

    #[test]
    fn el_render_cabe_y_escala() {
        let skin = sample_skin();
        let one = render(&skin, None, true, DEFAULT_CAMERA, 100.0, 150.0, 1.0, true);
        assert_eq!((one.width, one.height), (100, 150));
        let two = render(&skin, None, true, DEFAULT_CAMERA, 100.0, 150.0, 2.0, true);
        assert_eq!((two.width, two.height), (200, 300));
        let opaque = |p: &Pixels| p.rgba.chunks(4).filter(|c| c[3] == 255).count();
        // A doble escala, unas cuatro veces los píxeles del modelo.
        let ratio = opaque(&two) as f64 / opaque(&one) as f64;
        assert!((3.6..4.4).contains(&ratio), "{ratio}");
        // Las esquinas quedan transparentes.
        assert_eq!(one.rgba[3], 0);
    }

    #[test]
    fn miniatura_de_capa() {
        let cape = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        let p = cape_preview(&cape, 50.0, 80.0, 1.0);
        assert_eq!((p.width, p.height), (50, 80));
        assert!(p.rgba.chunks(4).all(|c| c[3] == 255));
    }

    /// Skin de prueba: capa interior amarilla pura y capa exterior opaca
    /// con un color distinto por región (sombrero, chaqueta, mangas y
    /// perneras), para ver a simple vista qué región cae en cada cara.
    fn skin_por_regiones() -> SkinTexture {
        const BASE: u32 = 0xFFFFFF00;
        let mut argb = vec![0u32; 64 * 64];
        let mut fill = |u: usize, v: usize, w: usize, h: usize, d: usize, c: u32| {
            for y in v..v + d + h {
                for x in u..u + 2 * (w + d) {
                    if y < v + d && (x < u + d || x >= u + d + 2 * w) {
                        continue;
                    }
                    argb[y * 64 + x] = c;
                }
            }
        };
        // Capa interior: cabeza, cuerpo, brazos y piernas.
        for (u, v, w, h, d) in [
            (0, 0, 8, 8, 8),
            (16, 16, 8, 12, 4),
            (40, 16, 4, 12, 4),
            (32, 48, 4, 12, 4),
            (0, 16, 4, 12, 4),
            (16, 48, 4, 12, 4),
        ] {
            fill(u, v, w, h, d, BASE);
        }
        // Capa exterior, opaca: sombrero, chaqueta, mangas y perneras.
        for (u, v, w, h, d, c) in [
            (32, 0, 8, 8, 8, 0xFFE04040),
            (16, 32, 8, 12, 4, 0xFF20A040),
            (40, 32, 4, 12, 4, 0xFF2080E0),
            (48, 48, 4, 12, 4, 0xFF8040C0),
            (0, 32, 4, 12, 4, 0xFF2040A0),
            (0, 48, 4, 12, 4, 0xFF40C0C0),
        ] {
            fill(u, v, w, h, d, c);
        }
        SkinTexture {
            width: 64,
            height: 64,
            argb,
        }
    }

    /// Píxeles de la capa interior (amarilla) que se ven en un render.
    fn interior_visible(p: &Pixels) -> usize {
        p.rgba
            .chunks(4)
            .filter(|c| c[3] > 0 && c[2] < 8 && c[0] > 60 && c[0].abs_diff(c[1]) < 8)
            .count()
    }

    /// Con la capa exterior opaca en todo el cuerpo, la interior no se ve
    /// desde ningún ángulo: ni costuras ni caras escondidas pintadas encima.
    #[test]
    fn la_capa_exterior_opaca_tapa_la_interior() {
        let skin = skin_por_regiones();
        let dump = std::env::var_os("SHARD_SKIN_DUMP").map(std::path::PathBuf::from);
        let mut fallos = Vec::new();
        for slim in [false, true] {
            // Cada 5° de giro, toda la inclinación permitida y dos escalas.
            for (i, (yaw, pitch, scale)) in (0..72)
                .flat_map(|y| [-0.6, 0.0, 0.3, 0.8].map(move |p| (y, p)))
                .flat_map(|(y, p)| [1.0, 1.5].map(move |s| ((y * 5) as f64, p, s)))
                .enumerate()
            {
                let cam = Camera {
                    yaw: yaw.to_radians(),
                    pitch,
                };
                let p = render(&skin, None, slim, cam, 300.0, 420.0, scale, false);
                if let Some(dir) = &dump {
                    std::fs::create_dir_all(dir).unwrap();
                    let f = std::fs::File::create(dir.join(format!(
                        "{}_{i:03}.png",
                        if slim { "slim" } else { "clasico" }
                    )))
                    .unwrap();
                    let mut enc = png::Encoder::new(f, p.width, p.height);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    enc.write_header()
                        .unwrap()
                        .write_image_data(&p.rgba)
                        .unwrap();
                }
                let n = interior_visible(&p);
                if n > 0 {
                    fallos.push(format!(
                        "slim={slim} yaw={yaw}° pitch={pitch} escala={scale}: {n} px"
                    ));
                }
            }
        }
        assert!(
            fallos.is_empty(),
            "se ve la capa interior en {} vistas:\n{}",
            fallos.len(),
            fallos.join("\n")
        );
    }

    /// Cuadriláteros de Flutter (`tools/paridad/flutter/skin_mesh_ref_test.dart`).
    /// Sus imágenes ya no sirven de referencia: Flutter pinta en orden de
    /// pintor y tiene las costuras que arregla la profundidad por píxel. Las
    /// imágenes las cubren los goldens de abajo.
    #[test]
    fn igual_que_flutter() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let refs: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("skin_mesh_ref.json")).unwrap())
                .unwrap();
        let skin = sample_skin();
        let legacy = SkinTexture {
            width: 64,
            height: 32,
            argb: skin.argb[..64 * 32].to_vec(),
        };
        let cape = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        for case in refs["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let f = |k: &str| case[k].as_f64().unwrap();
            let tex = if case["legacy"].as_bool().unwrap() {
                &legacy
            } else {
                &skin
            };
            let cape = case["cape"].as_bool().unwrap().then_some(&cape);
            let cam = Camera {
                yaw: f("yaw"),
                pitch: f("pitch"),
            };
            let quads = build_mesh(
                tex,
                cape,
                case["slim"].as_bool().unwrap(),
                cam,
                f("w"),
                f("h"),
            )
            .len();
            assert_eq!(
                quads as u64,
                case["quads"].as_u64().unwrap(),
                "{name}: cuadriláteros"
            );
        }
    }

    /// Vistas frontal, trasera y 3/4 en clásico y slim, con y sin capa, de
    /// la skin por regiones (y la antigua de 64×32). Regenerar:
    /// `SHARD_UPDATE_GOLDENS=1 cargo test -p shard-ui --lib skin_mesh`.
    #[test]
    fn goldens_del_visor() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/visor");
        let update = std::env::var_os("SHARD_UPDATE_GOLDENS").is_some();
        let skin = skin_por_regiones();
        let legacy = SkinTexture {
            width: 64,
            height: 32,
            argb: sample_skin().argb[..64 * 32].to_vec(),
        };
        let cape = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        let back = Camera {
            yaw: std::f64::consts::PI,
            pitch: 0.0,
        };
        let views = [
            ("frente", FRONT),
            ("espalda", back),
            ("tres_cuartos", DEFAULT_CAMERA),
        ];
        let mut cases = Vec::new();
        for (model, slim) in [("clasico", false), ("slim", true)] {
            for (view, cam) in views {
                for with_cape in [false, true] {
                    let name = format!("{model}_{view}{}", if with_cape { "_capa" } else { "" });
                    cases.push((name, &skin, slim, cam, with_cape));
                }
            }
        }
        cases.push((
            "antigua_tres_cuartos".into(),
            &legacy,
            false,
            DEFAULT_CAMERA,
            false,
        ));
        let mut fallos = Vec::new();
        for (name, tex, slim, cam, with_cape) in cases {
            let got = render(
                tex,
                with_cape.then_some(&cape),
                slim,
                cam,
                150.0,
                210.0,
                1.0,
                false,
            );
            let path = dir.join(format!("{name}.png"));
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                let mut enc =
                    png::Encoder::new(std::fs::File::create(&path).unwrap(), got.width, got.height);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header()
                    .unwrap()
                    .write_image_data(&got.rgba)
                    .unwrap();
                continue;
            }
            let want = SkinTexture::decode(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(
                (got.width, got.height),
                (want.width, want.height),
                "{name}: tamaño"
            );
            // Margen para el redondeo de coma flotante entre plataformas.
            let differ = got
                .rgba
                .chunks(4)
                .zip(&want.argb)
                .filter(|(g, w)| {
                    let w = [
                        (**w >> 16) as u8,
                        (**w >> 8) as u8,
                        **w as u8,
                        (**w >> 24) as u8,
                    ];
                    (g[3] > 0 || w[3] > 0) && g.iter().zip(w).any(|(a, b)| a.abs_diff(b) > 6)
                })
                .count();
            if differ as f64 > 0.001 * (got.width * got.height) as f64 {
                fallos.push(format!("{name}: {differ} píxeles distintos"));
            }
        }
        assert!(fallos.is_empty(), "{}", fallos.join("\n"));
    }

    /// Skin de prueba con texels semitransparentes repartidos (también en
    /// las capas interiores, que se pintan opacas): ejercita la mezcla y el
    /// orden de los translúcidos.
    fn skin_translucida() -> SkinTexture {
        let mut skin = sample_skin();
        for (i, p) in skin.argb.iter_mut().enumerate() {
            if *p >> 24 == 0xFF && (i * 7 + i / 64) % 3 == 0 {
                *p = (*p & 0x00FF_FFFF) | 0x8000_0000;
            }
        }
        skin
    }

    /// El pintado da exactamente los píxeles del original (`referencia`),
    /// con tres texturas, brazos clásicos y slim, con y sin capa y sin
    /// sombra, y ángulos de frente, de espalda, de canto y de lado a lado.
    /// Cada render cambia de tamaño respecto al anterior (se reutilizan
    /// búferes y la sombra) y también se repiten los tamaños.
    #[test]
    fn el_pintado_es_identico_al_original() {
        let (clasica, translucida) = (sample_skin(), skin_translucida());
        let antigua = SkinTexture {
            width: 64,
            height: 32,
            argb: clasica.argb[..64 * 32].to_vec(),
        };
        let capa = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        let tamanos = [
            (100.0, 140.0, 1.0, true),
            (97.0, 131.0, 1.5, false),
            (150.0, 210.0, 2.0, true),
        ];
        let yaws: [f64; 12] = [
            0.0, 0.5, 30.0, 89.5, 90.0, 90.5, 135.0, 180.0, 269.5, 270.0, 300.0, 359.5,
        ];
        let mut fallos = Vec::new();
        let mut n = 0;
        for (nombre, tex) in [
            ("clasica", &clasica),
            ("antigua", &antigua),
            ("translucida", &translucida),
        ] {
            for slim in [false, true] {
                for con_capa in [false, true] {
                    for (i, yaw) in yaws.into_iter().enumerate() {
                        let pitch = [0.0, 0.16, -0.5, 0.8][i % 4];
                        let cam = Camera {
                            yaw: yaw.to_radians(),
                            pitch,
                        };
                        let (w, h, s, sombra) = tamanos[(n + i) % tamanos.len()];
                        n += 1;
                        let capa = con_capa.then_some(&capa);
                        let nuevo = render(tex, capa, slim, cam, w, h, s, sombra);
                        let viejo = render_referencia(tex, capa, slim, cam, w, h, s, sombra);
                        if nuevo != viejo {
                            fallos.push(format!("{nombre} slim={slim} capa={} yaw={yaw}° pitch={pitch} {w}×{h} @{s}", capa.is_some()));
                        }
                    }
                }
            }
        }
        assert!(
            fallos.is_empty(),
            "distinto del original en {} de {n} vistas:\n{}",
            fallos.len(),
            fallos.join("\n")
        );
    }

    /// `render_buffer` (directo a Slint) es `render` con otra envoltura.
    #[test]
    fn el_buffer_es_el_mismo_raster() {
        let skin = skin_translucida();
        let capa = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        for (cam, slim, sombra, s) in [
            (DEFAULT_CAMERA, false, true, 1.0),
            (
                Camera {
                    yaw: 2.0,
                    pitch: -0.3,
                },
                true,
                false,
                1.5,
            ),
        ] {
            let a = render(&skin, Some(&capa), slim, cam, 120.0, 170.0, s, sombra);
            let b = render_buffer(&skin, Some(&capa), slim, cam, 120.0, 170.0, s, sombra);
            assert_eq!((b.width(), b.height()), (a.width, a.height));
            assert_eq!(b.as_bytes(), &a.rgba[..]);
        }
    }

    /// Un lienzo vacío o sin tamaño sale vacío y sin fallar, como antes.
    #[test]
    fn sin_tamano_no_pinta() {
        let skin = sample_skin();
        for (w, h) in [(0.0, 100.0), (100.0, 0.0), (-5.0, 100.0), (0.2, 0.2)] {
            let nuevo = render(&skin, None, false, DEFAULT_CAMERA, w, h, 1.0, true);
            assert_eq!(
                nuevo,
                render_referencia(&skin, None, false, DEFAULT_CAMERA, w, h, 1.0, true),
                "{w}×{h}"
            );
            let b = render_buffer(&skin, None, false, DEFAULT_CAMERA, w, h, 1.0, true);
            assert_eq!((b.width(), b.height()), (nuevo.width, nuevo.height));
        }
    }
}
