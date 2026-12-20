//! Screenshots tab: a thumbnail that fails (broken screenshot) is not requested again each
//! time another arrives; it is when listing again. The rows of those that arrive change one
//! at a time and the others stay as they were.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::NoActions;

use std::path::Path;

use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::{Pixels, Screenshots, THUMB_WIDTH};
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";

/// Side of the "good" thumbnails of the test (the filler landscape does not measure this).
const LADO: u32 = 4;

fn miniatura() -> Pixels {
    Pixels::new(LADO, LADO)
}

/// Thumbnails requested since the last time, by file name.
fn pedidas(rec: &Recorder) -> Vec<String> {
    rec.take()
        .iter()
        .filter_map(|l| l.strip_prefix("image "))
        .map(|l| {
            let (ruta, ancho) = l.rsplit_once(' ').unwrap();
            assert_eq!(ancho, THUMB_WIDTH.to_string());
            Path::new(ruta)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn con_miniatura(ui: &MainWindow) -> Vec<bool> {
    use slint::Model;
    let filas = ui.global::<ScreenshotsState>().get_items();
    filas.iter().map(|f| f.image.size().width == LADO).collect()
}

#[test]
fn una_captura_que_falla_no_se_pide_en_cada_llegada() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let shots = Screenshots::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Screenshots));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);

    let lista = fixtures::screenshots::sample_screenshots();
    let rotas = [2usize, 5];
    rec.take();
    shots.listed(ID, Ok(lista.clone()));
    let todas: Vec<_> = lista
        .iter()
        .map(|s| s.path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        pedidas(&rec),
        todas,
        "al listar se piden todas, en el orden de la lista"
    );
    assert_eq!(con_miniatura(&ui), vec![false; lista.len()]);

    // They arrive out of order; the broken ones fail. No arrival requests anything again.
    let mut esperado = vec![false; lista.len()];
    for i in [4usize, 2, 0, 7, 5, 8, 1, 3, 6] {
        let rota = rotas.contains(&i);
        shots.image_loaded(&lista[i].path, THUMB_WIDTH, (!rota).then(miniatura));
        esperado[i] = !rota;
        assert_eq!(
            pedidas(&rec),
            Vec::<String>::new(),
            "tras la llegada de {i}"
        );
        assert_eq!(con_miniatura(&ui), esperado, "tras la llegada de {i}");
    }

    // When listing again they are tried again, and only the missing ones.
    shots.listed(ID, Ok(lista.clone()));
    assert_eq!(pedidas(&rec), vec![todas[2].clone(), todas[5].clone()]);
    assert_eq!(con_miniatura(&ui), esperado);

    // If this time they decode, they go into their row and are no longer requested.
    for i in rotas {
        shots.image_loaded(&lista[i].path, THUMB_WIDTH, Some(miniatura()));
    }
    assert_eq!(con_miniatura(&ui), vec![true; lista.len()]);
    shots.listed(ID, Ok(lista));
    assert_eq!(pedidas(&rec), Vec::<String>::new());
}
