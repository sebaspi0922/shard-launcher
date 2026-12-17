//! El primer fotograma no espera a la foto de fondo de Ajustes: la miniatura
//! se decodifica en otro hilo y las tarjetas de estilo se preparan al abrir
//! la pantalla. Lo que se ve al abrir Ajustes es lo mismo de antes.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.
mod comun;
use std::path::Path;
use std::time::{Duration, Instant};

use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::prefs::UiPrefs;
use shard_ui::settings::Settings;
use shard_ui::{MainWindow, Route, SettingsState};
use slint::{ComponentHandle, Model};

/// Foto de prueba de `ancho` × `alto` con degradados distintos por `semilla`.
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

/// La miniatura que debe verse: 360 px como mucho, en RGBA.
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

/// Corre el bucle de eventos `ms` milisegundos (para dar tiempo a los hilos).
fn esperar(ms: u64) {
    let hasta = Instant::now() + Duration::from_millis(ms);
    comun::wait_hasta("pasa el tiempo", 10, move || Instant::now() >= hasta);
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

    // Sin foto: crear Ajustes no prepara nada; las tarjetas salen al abrir.
    {
        let (ui, _ctl, _s, _rec) = app(None);
        let st = ui.global::<SettingsState>();
        assert_eq!(
            st.get_styles().row_count(),
            0,
            "las tarjetas de estilo esperan a abrir Ajustes"
        );
        abrir_ajustes(&ui);
        assert_eq!(st.get_styles().row_count(), 4);
        assert!(!st.get_has_image());
        assert!(mostrada(&ui).is_none());
    }

    // Con foto: tras crear Ajustes la miniatura aún no está (el primer
    // fotograma no la espera) y llega sola, igual que la de antes.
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
        assert_eq!(st.get_styles().row_count(), 4);
        assert_eq!(
            mostrada(&ui).unwrap(),
            esperada(&a),
            "al abrir se ve la misma miniatura"
        );
    }

    // Abrir Ajustes antes de que llegue: se muestra al llegar, sin repetir.
    {
        let (ui, _ctl, _s, _rec) = app(Some(&a));
        abrir_ajustes(&ui);
        comun::wait("llega la miniatura con Ajustes abierto", {
            let ui = ui.as_weak();
            move || ui.upgrade().is_some_and(|u| mostrada(&u).is_some())
        });
        assert_eq!(mostrada(&ui).unwrap(), esperada(&a));
    }

    // Elegir otra foto muestra la suya al momento y la miniatura tardía de
    // la anterior no la pisa.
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
}
