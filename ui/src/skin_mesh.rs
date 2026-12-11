//! Modelo 3D del jugador (port 1:1 de `app/lib/ui/skins/skin_mesh.dart`) y su
//! pintado (`_SkinPainter` y `_CapePainter` de skin_viewer.dart).
//!
//! Cada píxel de la textura es un cuadrilátero; se proyectan en ortográfica
//! y se rasterizan en CPU sin antialias, como `drawVertices` de Skia: un
//! píxel se pinta si su centro cae dentro (filas y bordes redondeados al
//! centro, vértices en 1/64 px) y está más cerca que lo ya pintado ahí.
//! Slint no pinta triángulos con textura: el resultado es una imagen RGBA.

use crate::skin::SkinTexture;

/// Cámara: giro horizontal (`yaw`) y vertical (`pitch`), en radianes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub yaw: f64,
    pub pitch: f64,
}

/// Ángulo inicial del visor: tres cuartos, algo desde arriba.
pub const DEFAULT_CAMERA: Camera = Camera { yaw: -0.5, pitch: 0.16 };

/// Giro por píxel arrastrado (`onPanUpdate` del visor).
pub const DRAG_YAW: f64 = 0.012;
pub const DRAG_PITCH: f64 = 0.008;

/// Límite del giro vertical al arrastrar.
pub fn clamp_pitch(p: f64) -> f64 {
    p.clamp(-0.6, 0.8)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Top,
    Bottom,
    Right,
    Front,
    Left,
    Back,
}

const FACES: [Face; 6] = [Face::Top, Face::Bottom, Face::Right, Face::Front, Face::Left, Face::Back];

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
    let right_arm = Some(Pose { pivot: v3(-4.5, 22.5, 0.0), roll: -0.07, pitch: 0.0 });
    let left_arm = Some(Pose { pivot: v3(4.5, 22.5, 0.0), roll: 0.07, pitch: 0.0 });
    let outer = Box3 { inflate: 0.25, opaque: false, ..BASE };
    let mut out = vec![
        // Cabeza y sombrero.
        Box3 { x: -4.0, y: 24.0, z: -4.0, w: 8, h: 8, d: 8, ..BASE },
        Box3 { x: -4.0, y: 24.0, z: -4.0, w: 8, h: 8, d: 8, u: 32, inflate: 0.5, opaque: false, ..BASE },
        // Cuerpo.
        Box3 { x: -4.0, y: 12.0, z: -2.0, w: 8, h: 12, d: 4, u: 16, v: 16, ..BASE },
        // Brazos.
        Box3 { x: -4.0 - awf, y: 12.0, z: -2.0, w: aw, h: 12, d: 4, u: 40, v: 16, pose: right_arm, ..BASE },
    ];
    let left = Box3 { x: 4.0, y: 12.0, z: -2.0, w: aw, h: 12, d: 4, pose: left_arm, ..BASE };
    out.push(if legacy { Box3 { u: 40, v: 16, mirror: true, ..left } } else { Box3 { u: 32, v: 48, ..left } });
    // Piernas.
    let leg = Box3 { y: 0.0, z: -2.0, w: 4, h: 12, d: 4, ..BASE };
    out.push(Box3 { x: -4.0, v: 16, ..leg });
    out.push(if legacy { Box3 { x: 0.0, v: 16, mirror: true, ..leg } } else { Box3 { x: 0.0, u: 16, v: 48, ..leg } });
    // Capas exteriores (solo en la plantilla de 64×64).
    if !legacy {
        out.extend([
            Box3 { x: -4.0 - awf, y: 12.0, z: -2.0, w: aw, h: 12, d: 4, u: 40, v: 32, pose: right_arm, ..outer },
            Box3 { x: 4.0, y: 12.0, z: -2.0, w: aw, h: 12, d: 4, u: 48, v: 48, pose: left_arm, ..outer },
            Box3 { x: -4.0, y: 0.0, z: -2.0, w: 4, h: 12, d: 4, u: 0, v: 32, ..outer },
            Box3 { x: 0.0, y: 0.0, z: -2.0, w: 4, h: 12, d: 4, u: 0, v: 48, ..outer },
            // La chaqueta, al final: su borde de abajo y el de arriba del
            // pantalón (inflados) están en el mismo plano, y gana la última,
            // como en el juego.
            Box3 { x: -4.0, y: 12.0, z: -2.0, w: 8, h: 12, d: 4, u: 16, v: 32, ..outer },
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
            pose: Some(Pose { pivot: v3(0.0, 24.0, -2.2), roll: 0.0, pitch: 0.14 }),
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
    let (x1, y1, z1) = (b.x + b.w as f64 + i, b.y + b.h as f64 + i, b.z + b.d as f64 + i);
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

impl Quad {
    /// Profundidad en el punto de pantalla (x, y) del plano del cuadrilátero,
    /// acotada a su borde: en una cara casi de canto, un píxel del solape
    /// caería lejísimos en el plano y saldría delante de todo.
    fn depth_at(&self) -> impl Fn(f64, f64) -> f64 + '_ {
        // El determinante es positivo: las caras de espaldas no llegan aquí.
        let inv = 1.0 / (self.ux * self.vy - self.uy * self.vx);
        move |x, y| {
            let (dx, dy) = (x - self.x, y - self.y);
            let a = (dx * self.vy - dy * self.vx) * inv;
            let b = (self.ux * dy - self.uy * dx) * inv;
            let (ca, cb) = (a.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
            // Fuera del borde (el solape) pierde ante la cara que de verdad
            // cubre el píxel aunque estén en el mismo plano.
            let margin = if ca != a || cb != b { 0.02 } else { 0.0 };
            self.depth + self.uz * (ca - 0.5) + self.vz * (cb - 0.5) - margin
        }
    }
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
pub fn build_mesh(skin: &SkinTexture, cape: Option<&SkinTexture>, slim: bool, cam: Camera, w: f64, h: f64) -> Vec<Quad> {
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
    let mut quads = Vec::new();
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
    quads
}

/// Imagen RGBA sin premultiplicar (para `slint::Image::from_rgba8`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    fn new(w: f64, h: f64, s: f64) -> Self {
        let (width, height) = ((w * s).round().max(0.0) as u32, (h * s).round().max(0.0) as u32);
        Self { width, height, rgba: vec![0; (width * height * 4) as usize] }
    }

    /// `argb` sobre el píxel (x, y).
    fn blend(&mut self, x: i64, y: i64, argb: u32) {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return;
        }
        let i = ((y * self.width as i64 + x) * 4) as usize;
        let fa = (argb >> 24) as f64 / 255.0;
        if fa >= 1.0 {
            self.rgba[i..i + 4].copy_from_slice(&[(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, 255]);
            return;
        }
        let ba = self.rgba[i + 3] as f64 / 255.0;
        let oa = fa + ba * (1.0 - fa);
        if oa == 0.0 {
            return;
        }
        let fg = [(argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF];
        for (c, f) in fg.into_iter().enumerate() {
            let b = self.rgba[i + c] as f64;
            self.rgba[i + c] = ((f as f64 * fa + b * ba * (1.0 - fa)) / oa).round() as u8;
        }
        self.rgba[i + 3] = (oa * 255.0).round() as u8;
    }

}

/// Triángulo sin antialias, como el rasterizador de Skia: vértices en
/// 1/64 px, filas cuyo centro cae dentro y en cada fila los píxeles de
/// `round(x_izq)` a `round(x_der)` (sin incluir este). `plot` recibe cada
/// píxel cubierto.
fn triangle(width: u32, height: u32, p: [(f64, f64); 3], mut plot: impl FnMut(i64, i64)) {
    let q = |v: f64| (v * 64.0).round() / 64.0;
    let p = p.map(|(x, y)| (q(x), q(y)));
    let round = |v: f64| (v + 0.5).floor() as i64;
    let top = round(p.iter().map(|v| v.1).fold(f64::INFINITY, f64::min));
    let bot = round(p.iter().map(|v| v.1).fold(f64::NEG_INFINITY, f64::max));
    for row in top.max(0)..bot.min(height as i64) {
        let yc = row as f64 + 0.5;
        let mut xs = [0.0; 2];
        let mut n = 0;
        for e in 0..3 {
            let (a, b) = if p[e].1 <= p[(e + 1) % 3].1 { (p[e], p[(e + 1) % 3]) } else { (p[(e + 1) % 3], p[e]) };
            if round(a.1) <= row && row < round(b.1) && n < 2 {
                xs[n] = a.0 + (b.0 - a.0) * (yc - a.1) / (b.1 - a.1);
                n += 1;
            }
        }
        if n < 2 {
            continue;
        }
        let (l, r) = (round(xs[0].min(xs[1])), round(xs[0].max(xs[1])));
        for x in l.max(0)..r.min(width as i64) {
            plot(x, row);
        }
    }
}

/// Pinta el jugador en `w × h` lógicos a `scale_factor` (fondo transparente),
/// con la sombra elíptica bajo los pies si `shadow`.
#[allow(clippy::too_many_arguments)]
pub fn render(skin: &SkinTexture, cape: Option<&SkinTexture>, slim: bool, cam: Camera, w: f64, h: f64, scale_factor: f64, shadow: bool) -> Pixels {
    let s = scale_factor;
    let mut out = Pixels::new(w, h, s);
    if w <= 0.0 || h <= 0.0 {
        return out;
    }
    if shadow {
        // `RadialGradient` negro 0,45 → 0 sobre el rect del óvalo: radio =
        // la mitad del lado corto, así que es un círculo dentro del óvalo.
        let k = skin_scale(w, h);
        let (fx, fy) = (w / 2.0 * s, (h / 2.0 + 16.0 * k) * s);
        let r = (15.0 * k).min(3.6 * k) / 2.0 * s;
        let (x0, x1) = ((fx - r).floor() as i64, (fx + r).ceil() as i64);
        let (y0, y1) = ((fy - r).floor() as i64, (fy + r).ceil() as i64);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((x as f64 + 0.5 - fx).powi(2) + (y as f64 + 0.5 - fy).powi(2)).sqrt() / r;
                if d < 1.0 {
                    let a = (0.45 * (1.0 - d) * 255.0).round() as u32;
                    out.blend(x, y, a << 24);
                }
            }
        }
    }
    // Un poco de solape (0,04 px lógicos por cada lado del cuadrilátero)
    // para que no se vean costuras.
    const E: f64 = 0.04;
    // Profundidad de lo pintado en cada píxel. Ordenar los cuadriláteros por
    // su centro no basta: una cara casi de canto (la de un cubo interior o
    // la de un cubo vecino) puede tener el centro más cerca que el píxel que
    // la tapa y se colaba en finas líneas sobre la capa exterior. Lo opaco va
    // en el orden de las piezas (en un empate gana la última); lo translúcido
    // después, del fondo al frente, y sin escribir profundidad.
    let (pw, ph, inv_s) = (out.width, out.height, 1.0 / s);
    let mut zbuf = vec![f64::NEG_INFINITY; (pw * ph) as usize];
    let (opaque, mut translucent): (Vec<Quad>, Vec<Quad>) = build_mesh(skin, cape, slim, cam, w, h).into_iter().partition(|q| q.color >> 24 == 0xFF);
    translucent.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    for q in opaque.into_iter().chain(translucent) {
        // Hacia fuera en el espacio del cuadrilátero, no hacia arriba a la
        // izquierda de la pantalla: si u apunta a la izquierda o v hacia
        // arriba, eso metía el borde hacia dentro y dejaba una grieta.
        let (eu, ev) = (E / q.ux.hypot(q.uy), E / q.vx.hypot(q.vy));
        let (x0, y0) = (q.x - q.ux * eu - q.vx * ev, q.y - q.uy * eu - q.vy * ev);
        let (ux, uy, vx, vy) = (q.ux * (1.0 + 2.0 * eu), q.uy * (1.0 + 2.0 * eu), q.vx * (1.0 + 2.0 * ev), q.vy * (1.0 + 2.0 * ev));
        let a = (x0 * s, y0 * s);
        let b = ((x0 + ux) * s, (y0 + uy) * s);
        let c = ((x0 + vx) * s, (y0 + vy) * s);
        let d = ((x0 + ux + vx) * s, (y0 + uy + vy) * s);
        let opaque = q.color >> 24 == 0xFF;
        let depth = q.depth_at();
        let mut plot = |x: i64, y: i64| {
            let i = (y * pw as i64 + x) as usize;
            let z = depth((x as f64 + 0.5) * inv_s, (y as f64 + 0.5) * inv_s);
            if z < zbuf[i] - 1e-6 {
                return;
            }
            if opaque {
                zbuf[i] = z;
            }
            out.blend(x, y, q.color);
        };
        triangle(pw, ph, [a, b, c], &mut plot);
        triangle(pw, ph, [b, d, c], &mut plot);
    }
    out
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
mod tests {
    use super::*;
    use crate::skin::{SAMPLE_CAPE_1, sample_cape, sample_skin};

    const FRONT: Camera = Camera { yaw: 0.0, pitch: 0.0 };

    #[test]
    fn de_frente_solo_se_ven_las_caras_frontales() {
        let skin = sample_skin();
        let front = build_mesh(&skin, None, true, FRONT, 400.0, 600.0).len();
        let turned = build_mesh(&skin, None, true, Camera { yaw: -0.6, pitch: 0.2 }, 400.0, 600.0).len();
        // Cara 8×8 + cuerpo 8×12 + brazos 2×(3×12) + piernas 2×(4×12), más
        // lo opaco de las capas exteriores.
        assert!(front >= 64 + 96 + 72 + 96, "{front}");
        assert!(turned > front);
        let cape = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        let back = build_mesh(&skin, Some(&cape), true, Camera { yaw: std::f64::consts::PI, pitch: 0.0 }, 400.0, 600.0).len();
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
    fn el_arrastre_no_pasa_de_los_limites() {
        assert_eq!(clamp_pitch(2.0), 0.8);
        assert_eq!(clamp_pitch(-2.0), -0.6);
        assert_eq!(clamp_pitch(0.1), 0.1);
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
        for (u, v, w, h, d) in [(0, 0, 8, 8, 8), (16, 16, 8, 12, 4), (40, 16, 4, 12, 4), (32, 48, 4, 12, 4), (0, 16, 4, 12, 4), (16, 48, 4, 12, 4)] {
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
        SkinTexture { width: 64, height: 64, argb }
    }

    /// Píxeles de la capa interior (amarilla) que se ven en un render.
    fn interior_visible(p: &Pixels) -> usize {
        p.rgba.chunks(4).filter(|c| c[3] > 0 && c[2] < 8 && c[0] > 60 && c[0].abs_diff(c[1]) < 8).count()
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
            for (i, (yaw, pitch, scale)) in (0..72).flat_map(|y| [-0.6, 0.0, 0.3, 0.8].map(move |p| (y, p))).flat_map(|(y, p)| [1.0, 1.5].map(move |s| ((y * 5) as f64, p, s))).enumerate() {
                let cam = Camera { yaw: yaw.to_radians(), pitch };
                let p = render(&skin, None, slim, cam, 300.0, 420.0, scale, false);
                if let Some(dir) = &dump {
                    std::fs::create_dir_all(dir).unwrap();
                    let f = std::fs::File::create(dir.join(format!("{}_{i:03}.png", if slim { "slim" } else { "clasico" }))).unwrap();
                    let mut enc = png::Encoder::new(f, p.width, p.height);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    enc.write_header().unwrap().write_image_data(&p.rgba).unwrap();
                }
                let n = interior_visible(&p);
                if n > 0 {
                    fallos.push(format!("slim={slim} yaw={yaw}° pitch={pitch} escala={scale}: {n} px"));
                }
            }
        }
        assert!(fallos.is_empty(), "se ve la capa interior en {} vistas:\n{}", fallos.len(), fallos.join("\n"));
    }

    /// Cuadriláteros de Flutter (`tools/paridad/flutter/skin_mesh_ref_test.dart`).
    /// Sus imágenes ya no sirven de referencia: Flutter pinta en orden de
    /// pintor y tiene las costuras que arregla la profundidad por píxel. Las
    /// imágenes las cubren los goldens de abajo.
    #[test]
    fn igual_que_flutter() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let refs: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("skin_mesh_ref.json")).unwrap()).unwrap();
        let skin = sample_skin();
        let legacy = SkinTexture { width: 64, height: 32, argb: skin.argb[..64 * 32].to_vec() };
        let cape = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        for case in refs["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let f = |k: &str| case[k].as_f64().unwrap();
            let tex = if case["legacy"].as_bool().unwrap() { &legacy } else { &skin };
            let cape = case["cape"].as_bool().unwrap().then_some(&cape);
            let cam = Camera { yaw: f("yaw"), pitch: f("pitch") };
            let quads = build_mesh(tex, cape, case["slim"].as_bool().unwrap(), cam, f("w"), f("h")).len();
            assert_eq!(quads as u64, case["quads"].as_u64().unwrap(), "{name}: cuadriláteros");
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
        let legacy = SkinTexture { width: 64, height: 32, argb: sample_skin().argb[..64 * 32].to_vec() };
        let cape = sample_cape(SAMPLE_CAPE_1.0, SAMPLE_CAPE_1.1);
        let back = Camera { yaw: std::f64::consts::PI, pitch: 0.0 };
        let views = [("frente", FRONT), ("espalda", back), ("tres_cuartos", DEFAULT_CAMERA)];
        let mut cases = Vec::new();
        for (model, slim) in [("clasico", false), ("slim", true)] {
            for (view, cam) in views {
                for with_cape in [false, true] {
                    let name = format!("{model}_{view}{}", if with_cape { "_capa" } else { "" });
                    cases.push((name, &skin, slim, cam, with_cape));
                }
            }
        }
        cases.push(("antigua_tres_cuartos".into(), &legacy, false, DEFAULT_CAMERA, false));
        let mut fallos = Vec::new();
        for (name, tex, slim, cam, with_cape) in cases {
            let got = render(tex, with_cape.then_some(&cape), slim, cam, 150.0, 210.0, 1.0, false);
            let path = dir.join(format!("{name}.png"));
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), got.width, got.height);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&got.rgba).unwrap();
                continue;
            }
            let want = SkinTexture::decode(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!((got.width, got.height), (want.width, want.height), "{name}: tamaño");
            // Margen para el redondeo de coma flotante entre plataformas.
            let differ = got
                .rgba
                .chunks(4)
                .zip(&want.argb)
                .filter(|(g, w)| {
                    let w = [(**w >> 16) as u8, (**w >> 8) as u8, **w as u8, (**w >> 24) as u8];
                    (g[3] > 0 || w[3] > 0) && g.iter().zip(w).any(|(a, b)| a.abs_diff(b) > 6)
                })
                .count();
            if differ as f64 > 0.001 * (got.width * got.height) as f64 {
                fallos.push(format!("{name}: {differ} píxeles distintos"));
            }
        }
        assert!(fallos.is_empty(), "{}", fallos.join("\n"));
    }
}
