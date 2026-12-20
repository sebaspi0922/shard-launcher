//! Original viewer painting (before reusing buffers and before switching to integer
//! arithmetic on the edges), only to check that the new one gives the same image pixel by
//! pixel.
use super::{Camera, Pixels, Quad, build_mesh, skin_scale};
use crate::skin::SkinTexture;

fn nuevo(w: f64, h: f64, s: f64) -> Pixels {
    let (width, height) = (
        (w * s).round().max(0.0) as u32,
        (h * s).round().max(0.0) as u32,
    );
    Pixels {
        width,
        height,
        rgba: vec![0; (width * height * 4) as usize],
    }
}

fn blend_ref(p: &mut Pixels, x: i64, y: i64, argb: u32) {
    if x < 0 || y < 0 || x >= p.width as i64 || y >= p.height as i64 {
        return;
    }
    let i = ((y * p.width as i64 + x) * 4) as usize;
    let fa = (argb >> 24) as f64 / 255.0;
    if fa >= 1.0 {
        p.rgba[i..i + 4].copy_from_slice(&[(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, 255]);
        return;
    }
    let ba = p.rgba[i + 3] as f64 / 255.0;
    let oa = fa + ba * (1.0 - fa);
    if oa == 0.0 {
        return;
    }
    let fg = [(argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF];
    for (c, f) in fg.into_iter().enumerate() {
        let b = p.rgba[i + c] as f64;
        p.rgba[i + c] = ((f as f64 * fa + b * ba * (1.0 - fa)) / oa).round() as u8;
    }
    p.rgba[i + 3] = (oa * 255.0).round() as u8;
}

fn depth_at(q: &Quad) -> impl Fn(f64, f64) -> f64 + '_ {
    let inv = 1.0 / (q.ux * q.vy - q.uy * q.vx);
    move |x, y| {
        let (dx, dy) = (x - q.x, y - q.y);
        let a = (dx * q.vy - dy * q.vx) * inv;
        let b = (q.ux * dy - q.uy * dx) * inv;
        let (ca, cb) = (a.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
        let margin = if ca != a || cb != b { 0.02 } else { 0.0 };
        q.depth + q.uz * (ca - 0.5) + q.vz * (cb - 0.5) - margin
    }
}

/// Triangle without antialiasing, like the Skia rasterizer: vertices in 1/64 px, rows whose
/// center falls inside and in each row the pixels from `round(x_left)` to `round(x_right)`
/// (not including this one). `plot` receives each covered pixel.
fn triangle_ref(width: u32, height: u32, p: [(f64, f64); 3], mut plot: impl FnMut(i64, i64)) {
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
            let (a, b) = if p[e].1 <= p[(e + 1) % 3].1 {
                (p[e], p[(e + 1) % 3])
            } else {
                (p[(e + 1) % 3], p[e])
            };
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

/// Paints the player in `w × h` logical at `scale_factor` (transparent background), with
/// the elliptical shadow under the feet if `shadow`.
#[allow(clippy::too_many_arguments)]
pub fn render_referencia(
    skin: &SkinTexture,
    cape: Option<&SkinTexture>,
    slim: bool,
    cam: Camera,
    w: f64,
    h: f64,
    scale_factor: f64,
    shadow: bool,
) -> Pixels {
    let s = scale_factor;
    let mut out = nuevo(w, h, s);
    if w <= 0.0 || h <= 0.0 {
        return out;
    }
    if shadow {
        // `RadialGradient` black 0.45 → 0 over the oval's rect: radius = half the short side, so it
        // is a circle inside the oval.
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
                    blend_ref(&mut out, x, y, a << 24);
                }
            }
        }
    }
    // A little overlap (0.04 logical px on each side of the quadrilateral) so seams are not
    // visible.
    const E: f64 = 0.04;
    // Depth of what is painted at each pixel. Sorting the quadrilaterals by their center is
    // not enough: a nearly edge-on face (that of an inner cube or a neighboring cube) can have
    // its center closer than the pixel that covers it and it leaked in as thin lines over the
    // outer layer. Opaque goes in the order of the parts (in a tie the last one wins);
    // translucent after, from back to front, and without writing depth.
    let (pw, ph, inv_s) = (out.width, out.height, 1.0 / s);
    let mut zbuf = vec![f64::NEG_INFINITY; (pw * ph) as usize];
    let (opaque, mut translucent): (Vec<Quad>, Vec<Quad>) = build_mesh(skin, cape, slim, cam, w, h)
        .into_iter()
        .partition(|q| q.color >> 24 == 0xFF);
    translucent.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    for q in opaque.into_iter().chain(translucent) {
        // Outward in the quadrilateral's space, not toward the top left of the screen: if u points
        // left or v points up, that pushed the edge inward and left a crack.
        let (eu, ev) = (E / q.ux.hypot(q.uy), E / q.vx.hypot(q.vy));
        let (x0, y0) = (q.x - q.ux * eu - q.vx * ev, q.y - q.uy * eu - q.vy * ev);
        let (ux, uy, vx, vy) = (
            q.ux * (1.0 + 2.0 * eu),
            q.uy * (1.0 + 2.0 * eu),
            q.vx * (1.0 + 2.0 * ev),
            q.vy * (1.0 + 2.0 * ev),
        );
        let a = (x0 * s, y0 * s);
        let b = ((x0 + ux) * s, (y0 + uy) * s);
        let c = ((x0 + vx) * s, (y0 + vy) * s);
        let d = ((x0 + ux + vx) * s, (y0 + uy + vy) * s);
        let opaque = q.color >> 24 == 0xFF;
        let depth = depth_at(&q);
        let mut plot = |x: i64, y: i64| {
            let i = (y * pw as i64 + x) as usize;
            let z = depth((x as f64 + 0.5) * inv_s, (y as f64 + 0.5) * inv_s);
            if z < zbuf[i] - 1e-6 {
                return;
            }
            if opaque {
                zbuf[i] = z;
            }
            blend_ref(&mut out, x, y, q.color);
        };
        triangle_ref(pw, ph, [a, b, c], &mut plot);
        triangle_ref(pw, ph, [b, d, c], &mut plot);
    }
    out
}
