//! Slint side of the parity harness: paints each scene with Slint's software renderer,
//! with no window or GPU (reproducible in CI), with the data from `fixtures`
//! (= fake_bridge.dart), 1280 × 800 at scale 1, and exports the capture and the boxes of
//! the key elements with the same names as the references in `tools/paridad/ref` (taken
//! from Flutter before the cut).
//!
//!   PARIDAD_OUT=dir PARIDAD_SCENES=all|a,b cargo test -p shard-ui --test paridad
//!
//! Without `PARIDAD_OUT` it writes to `target/paridad/slint`. The comparison (SSIM, boxes,
//! report) is done by `tools/paridad.sh`.
//!
//! To check the layout on other screens (this is not parity: there is no Flutter
//! reference), `PARIDAD_VIEWPORT=ANCHOxALTO[@ESCALA]` paints the scenes in a window of
//! that physical size with that system scale:
//!
//!   PARIDAD_VIEWPORT=3440x1440@1.5 PARIDAD_OUT=dir cargo test -p shard-ui --test paridad
//!
//! `PARIDAD_MACOS=1` paints them as on macOS, where the window keeps the system frame.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
mod escenas;
use comun::by_id;
use escenas::{SCENES, Scene, asentar, iniciar_plataforma, montar, write_png};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use i_slint_backend_testing::ElementHandle;
use shard_ui::MainWindow;
use slint::ComponentHandle;

fn rect(e: &ElementHandle) -> [f32; 4] {
    let p = e.absolute_position();
    let s = e.size();
    [p.x, p.y, s.width, s.height]
}

/// Boxes with the names from the Flutter reference.
fn boxes(ui: &MainWindow, wanted: &[String]) -> BTreeMap<String, [f32; 4]> {
    let mut out = BTreeMap::new();
    // Fase 3 onward: any box of the reference is looked up by its exact `accessible-id` or, if
    // it ends in `-<n>`, as the n-th element with the id without the number (`world-2` =
    // third `world`).
    for name in wanted {
        // `*-btn`: compared without the width (text); the id does not carry it.
        let name = name.as_str();
        let (key, name) = (name.to_owned(), name.strip_suffix("-btn").unwrap_or(name));
        let exact = by_id(ui, name);
        let found = match exact.first() {
            Some(e) => Some(e.clone()),
            None => name.rsplit_once('-').and_then(|(kind, n)| {
                let n: usize = n.parse().ok()?;
                by_id(ui, kind).get(n).cloned()
            }),
        };
        if let Some(e) = found {
            let r = rect(&e);
            if r[3] > 1.0 {
                out.insert(key, r);
            }
        }
    }
    for name in [
        "rail",
        "titlebar",
        "pill",
        "txt-title",
        "txt-count",
        "search",
        "view-toggle",
        "trash",
        "new",
        "empty",
        "txt-greeting",
        "txt-subtitle",
        "txt-hero-name",
        "txt-recent",
        "hero",
        "hero-icon",
        "hero-play-btn",
        "hero-picker-btn",
        "hero-failure",
        "no-instances",
        "session",
        "running",
        "servers",
        "update-banner",
        "crash-banner",
        "modpack-banner",
        "modpack-background",
        // Fase 2.
        "panel",
        "txt-panel-title",
        "dialog",
        "txt-dialog-title",
        "txt-doctor-status",
        "field",
        "field-2",
        "code",
        "outlined",
        "filled",
        "cancel",
        "progress",
        "chip",
        "empty-action",
        "excerpt",
        "steps",
        "wizard",
        "change",
        "source",
        "reset",
        "apply",
        "capes",
        // Fase 4.
        "txt-subtitle",
        "import",
        "target",
        "txt-results",
        "sheet",
        "sheet-icon",
        "txt-sheet-title",
        "sheet-select",
        "txt-installed",
        "txt-versions",
        "latest-play",
        "add",
    ] {
        if let Some(e) = by_id(ui, name).first() {
            let r = rect(e);
            // Hidden notices measure 0 in height (Flutter does not count them).
            if r[3] > 1.0 {
                out.insert(name.to_owned(), r);
            }
        }
    }
    for (kind, name) in [
        ("filter", "filter"),
        ("select", "select"),
        ("kind-pill", "kind"),
    ] {
        for (i, e) in by_id(ui, kind).iter().enumerate() {
            out.insert(format!("{name}-{i}"), rect(e));
        }
    }
    for kind in [
        "account",
        "action",
        "stage",
        "skin-side",
        "model",
        "cape",
        "index-item",
        "group",
        "panel",
        "seg",
        "switch",
        "slider",
        "option",
        "swatch",
        "java",
        "install",
        "diag",
        "apply-fix",
        "plan-item",
        "step",
        "choice",
        "feature",
        "source",
        "summary-row",
        "text-btn",
    ] {
        for (i, e) in by_id(ui, kind).iter().enumerate() {
            out.insert(format!("{kind}-{i}"), rect(e));
        }
    }
    for kind in ["card", "row", "recent", "version", "server"] {
        let items = by_id(ui, kind);
        let icons = by_id(ui, &format!("{kind}-icon"));
        let plays = by_id(ui, &format!("{kind}-play"));
        for (i, e) in items.iter().enumerate() {
            out.insert(format!("{kind}-{i}"), rect(e));
            if let Some(icon) = icons.get(i) {
                out.insert(format!("{kind}-{i}-icon"), rect(icon));
            }
            if let Some(play) = plays.get(i) {
                out.insert(format!("{kind}-{i}-play"), rect(play));
            }
        }
    }
    out
}

/// Names of the boxes of the Flutter reference for `scene`.
fn ref_box_names(refs: &Path, scene: &str) -> Vec<String> {
    std::fs::read_to_string(refs.join(format!("{scene}.json")))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| {
            v.get("boxes")
                .and_then(|b| b.as_object())
                .map(|o| o.keys().cloned().collect())
        })
        .unwrap_or_default()
}

/// `PARIDAD_VIEWPORT`: physical size and system scale of the window.
fn viewport() -> Option<(u32, u32, f32)> {
    let v = std::env::var("PARIDAD_VIEWPORT").ok()?;
    let (size, scale) = v.split_once('@').unwrap_or((&v, "1"));
    let (w, h) = size
        .split_once('x')
        .expect("PARIDAD_VIEWPORT=ANCHOxALTO[@ESCALA]");
    Some((
        w.parse().expect("ancho"),
        h.parse().expect("alto"),
        scale.parse().expect("escala"),
    ))
}

fn render(scene: &Scene, refs: &Path, out: &Path) {
    let m = montar(scene, refs, viewport());
    (scene.setup)(&m.ctx());
    let ui = &m.ui;
    asentar(ui);
    let snap = ui.window().take_snapshot().expect("captura");
    write_png(&out.join(format!("{}.png", scene.name)), &snap);
    let json = serde_json::json!({ "boxes": boxes(ui, &ref_box_names(refs, scene.name)) });
    std::fs::write(
        out.join(format!("{}.json", scene.name)),
        serde_json::to_string_pretty(&json).unwrap(),
    )
    .unwrap();
    ui.hide().unwrap();
}

#[test]
fn escenas_de_paridad() {
    iniciar_plataforma();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let refs = root.join("tools/paridad/ref");
    let out = std::env::var_os("PARIDAD_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target/paridad/slint"));
    std::fs::create_dir_all(&out).unwrap();
    let wanted = std::env::var("PARIDAD_SCENES").unwrap_or_else(|_| "all".into());
    let mut done = 0;
    for scene in SCENES {
        if wanted == "all" || wanted.split(',').any(|w| w == scene.name) {
            render(scene, &refs, &out);
            done += 1;
        }
    }
    assert!(done > 0, "ninguna escena coincide con {wanted}");
    println!("{done} escenas en {}", out.display());
}
