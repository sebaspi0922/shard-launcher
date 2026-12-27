//! The first frame does not wait for the Settings background photo: the thumbnail is decoded
//! on another thread and the style cards are prepared when the screen opens. What is seen
//! when opening Settings is the same as before.
//!
//! A single `#[test]`: the Slint test backend starts once per process.
mod comun;
use std::path::Path;
use std::time::{Duration, Instant};

use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::prefs::UiPrefs;
use shard_ui::settings::Settings;
use shard_ui::theme::Style;
use shard_ui::{MainWindow, Route, SettingsState};
use slint::{ComponentHandle, Model};

/// Test photo of `ancho` × `alto` with different gradients per `semilla`.
fn foto(dir: &Path, nombre: &str, ancho: u32, alto: u32, semilla: u8) -> std::path::PathBuf {
    let img = image::RgbImage::from_fn(ancho, alto, |x, y| {
        image::Rgb([
            (x * 255 / ancho) as u8 ^ semilla,
            (y * 255 / alto) as u8,
            semilla.wrapping_mul(7).wrapping_add((x + y) as u8),
        ])
    });
    let ruta = dir.join(nombre);
    img.save(&ruta).unwrap();
    ruta
}

/// The thumbnail that should be seen: at most 360 px, in RGBA.
fn esperada(ruta: &Path) -> (u32, u32, Vec<u8>) {
    let small = image::open(ruta).unwrap().thumbnail(360, 360).to_rgba8();
    (small.width(), small.height(), small.into_raw())
}

fn mostrada(ui: &MainWindow) -> Option<(u32, u32, Vec<u8>)> {
    let img = ui.global::<SettingsState>().get_image_thumb();
    let px = img.to_rgba8()?;
    Some((px.width(), px.height(), px.as_bytes().to_vec()))
}

fn app(
    fondo: Option<&Path>,
) -> (
    MainWindow,
    std::rc::Rc<Controller>,
    std::rc::Rc<Settings>,
    Recorder,
) {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(|| fixtures::NOW),
        Box::new(comun::NoActions),
    );
    if let Some(p) = fondo {
        ctl.set_prefs(UiPrefs {
            background_image: true,
            background_path: Some(p.to_owned()),
            ..UiPrefs::default()
        });
    }
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    (ui, ctl, settings, rec)
}

fn abrir_ajustes(ui: &MainWindow) {
    ui.set_route(Route::Settings);
    ui.invoke_route_changed(Route::Settings);
}

/// Runs the event loop for `ms` milliseconds (to give the threads time).
fn esperar(ms: u64) {
    let hasta = Instant::now() + Duration::from_millis(ms);
    comun::wait_hasta("pasa el tiempo", 10, move || Instant::now() >= hasta);
}

/// A phone stores the photo lying down and says in its EXIF data how to turn it.
fn the_thumbnail_of_a_phone_photo_is_upright(dir: &Path) {
    use image::ImageEncoder;
    // Orientation 6: a quarter turn to the right.
    let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let path = dir.join("phone.jpg");
    let mut jpeg = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&path).unwrap());
    jpeg.set_exif_metadata(exif.to_vec()).unwrap();
    jpeg.write_image(&[90; 64 * 32 * 3], 64, 32, image::ColorType::Rgb8.into())
        .unwrap();
    let (ui, _ctl, s, _rec) = app(None);
    s.background_imported(Ok(Some(path)));
    let (w, h, _) = mostrada(&ui).expect("the thumbnail");
    assert!(h > w, "the photo is taller than wide, not {w} x {h}");
}

#[test]
fn miniatura_fuera_del_hilo_de_la_ui_y_tarjetas_al_abrir() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    let dir = tempfile::tempdir().unwrap();
    let a = foto(dir.path(), "a.png", 1600, 1200, 3);
    let b = foto(dir.path(), "b.png", 900, 1400, 90);

    // Without a photo: creating Settings prepares nothing; the cards come out when opened.
    {
        let (ui, _ctl, _s, _rec) = app(None);
        let st = ui.global::<SettingsState>();
        assert_eq!(
            st.get_styles().row_count(),
            0,
            "las tarjetas de estilo esperan a abrir Ajustes"
        );
        abrir_ajustes(&ui);
        assert_eq!(st.get_styles().row_count(), Style::ALL.len());
        assert!(!st.get_has_image());
        assert!(mostrada(&ui).is_none());
    }

    // With a photo: after creating Settings the thumbnail is not there yet (the first frame
    // does not wait for it) and it arrives by itself, just like the earlier one.
    {
        let (ui, _ctl, _s, _rec) = app(Some(&a));
        assert!(
            mostrada(&ui).is_none(),
            "crear Ajustes no decodifica la foto en el hilo de la UI"
        );
        comun::wait("llega la miniatura", {
            let ui = ui.as_weak();
            move || ui.upgrade().is_some_and(|u| mostrada(&u).is_some())
        });
        assert_eq!(mostrada(&ui).unwrap(), esperada(&a));
        abrir_ajustes(&ui);
        let st = ui.global::<SettingsState>();
        assert!(st.get_has_image() && st.get_uses_image());
        assert_eq!(st.get_styles().row_count(), Style::ALL.len());
        assert_eq!(
            mostrada(&ui).unwrap(),
            esperada(&a),
            "al abrir se ve la misma miniatura"
        );
    }

    // Opening Settings before it arrives: it is shown on arrival, without repeating.
    {
        let (ui, _ctl, _s, _rec) = app(Some(&a));
        abrir_ajustes(&ui);
        comun::wait("llega la miniatura con Ajustes abierto", {
            let ui = ui.as_weak();
            move || ui.upgrade().is_some_and(|u| mostrada(&u).is_some())
        });
        assert_eq!(mostrada(&ui).unwrap(), esperada(&a));
    }

    // Choosing another photo shows its own right away and the late thumbnail of the previous
    // one does not overwrite it.
    {
        let (ui, _ctl, s, _rec) = app(Some(&a));
        s.background_imported(Ok(Some(b.clone())));
        assert_eq!(
            mostrada(&ui).unwrap(),
            esperada(&b),
            "la foto nueva se ve al momento"
        );
        esperar(400);
        assert_eq!(
            mostrada(&ui).unwrap(),
            esperada(&b),
            "la miniatura de la foto anterior no pisa a la nueva"
        );
    }
    the_thumbnail_of_a_phone_photo_is_upright(dir.path());
}
