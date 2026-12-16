//! Memoria residual del visor de skins: PSS del proceso con Skins abierto y
//! después de salir (Linux, `/proc/self/smaps_rollup`). Sin ventana ni red.
//!
//! Pinta como el visor a escala 2: el principal (arrastrable) y el frente y la
//! espalda, y guarda las imágenes como hace su caché por ranura. Imprime una
//! línea `MEM fase=… pss_kb=… zbuf_kb=…` por fase; `cargo bench -p shard-ui
//! --bench skin_memoria` (sin criterion: mide memoria, no tiempo).

use shard_ui::skin::sample_skin;
use shard_ui::skin_mesh::{Camera, DEFAULT_CAMERA, DRAG_YAW, render_buffer};
use slint::Image;

/// Tamaños lógicos del visor principal y de los pequeños (ventana maximizada).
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

    // Entrar en Skins: los tres visores y un arrastre de 60 pasos del principal.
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

    // Salir de Skins (Inicio): la app avisa con `route_changed`.
    shard_ui::skin_mesh::soltar_profundidad();
    fase("tras_salir");

    // Lo que queda sin las imágenes de la caché (las guarda `Skins`, no el visor).
    drop(cache);
    fase("sin_imagenes");
}
