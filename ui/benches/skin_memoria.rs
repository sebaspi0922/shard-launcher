//! Residual memory of the skin viewer: PSS of the process with Skins open and
//! after leaving (Linux, `/proc/self/smaps_rollup`). No window or network.
//!
//! It paints like the viewer at scale 2: the main one (draggable) and the front and
//! the back, and stores the images as its per-slot cache does. Prints one
//! `MEM fase=... pss_kb=... zbuf_kb=...` line per phase; `cargo bench -p shard-ui
//! --bench skin_memoria` (without criterion: it measures memory, not time).

use shard_ui::skin::sample_skin;
use shard_ui::skin_mesh::{Camera, DEFAULT_CAMERA, DRAG_YAW, render_buffer};
use slint::Image;

/// Logical sizes of the main viewer and the small ones (maximized window).
const PRINCIPAL: (f64, f64) = (600.0, 740.0);
const PEQUENO: (f64, f64) = (114.0, 280.0);
const ESCALA: f64 = 2.0;

fn pss_kb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    s.lines().find_map(|l| {
        l.strip_prefix("Pss:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

fn fase(nombre: &str) {
    let zbuf_kb = shard_ui::skin_mesh::profundidad_retenida() / 1024;
    match pss_kb() {
        Some(pss) => println!("MEM fase={nombre} pss_kb={pss} zbuf_kb={zbuf_kb}"),
        None => println!("MEM fase={nombre} pss_kb=n/d zbuf_kb={zbuf_kb}"),
    }
}

fn main() {
    let textura = sample_skin();
    fase("inicio");

    // Enter Skins: the three viewers and a 60-step drag of the main one.
    let mut cache: Vec<Image> = Vec::new();
    let (w, h) = PRINCIPAL;
    cache.push(Image::from_rgba8(render_buffer(
        &textura,
        None,
        false,
        DEFAULT_CAMERA,
        w,
        h,
        ESCALA,
        true,
    )));
    for yaw in [0.0, std::f64::consts::PI] {
        let (w, h) = PEQUENO;
        cache.push(Image::from_rgba8(render_buffer(
            &textura,
            None,
            false,
            Camera { yaw, pitch: 0.0 },
            w,
            h,
            ESCALA,
            false,
        )));
    }
    for paso in 0..60 {
        let cam = Camera {
            yaw: DEFAULT_CAMERA.yaw + paso as f64 * 4.0 * DRAG_YAW,
            ..DEFAULT_CAMERA
        };
        cache[0] = Image::from_rgba8(render_buffer(
            &textura, None, false, cam, w, h, ESCALA, true,
        ));
    }
    fase("skins_abierto");

    // Leave Skins (Inicio): the app notifies with `route_changed`.
    shard_ui::skin_mesh::soltar_profundidad();
    fase("tras_salir");

    // What remains without the cache images (`Skins` stores them, not the viewer).
    drop(cache);
    fase("sin_imagenes");
}
