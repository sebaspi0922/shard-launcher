//! Pestaña Capturas: una miniatura que falla (captura rota) no se vuelve a
//! pedir cada vez que llega otra; sí al volver a listar. Las filas de las que
//! llegan cambian de una en una y las demás se quedan como estaban.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

use std::path::Path;

use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::{Pixels, Screenshots, THUMB_WIDTH};
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState};
use slint::ComponentHandle;

struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

const ID: &str = "survival-amigos";

/// Lado de las miniaturas «buenas» de la prueba (el paisaje de relleno no mide esto).
const LADO: u32 = 4;

fn miniatura() -> Pixels {
    Pixels::new(LADO, LADO)
}

/// Miniaturas pedidas desde la última vez, por el nombre del archivo.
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

    // Llegan en desorden; las rotas fallan. Ninguna llegada pide otra vez nada.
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

    // Al volver a listar sí se intentan otra vez, y solo las que faltan.
    shots.listed(ID, Ok(lista.clone()));
    assert_eq!(pedidas(&rec), vec![todas[2].clone(), todas[5].clone()]);
    assert_eq!(con_miniatura(&ui), esperado);

    // Si esta vez se decodifican, entran en su fila y ya no se piden más.
    for i in rotas {
        shots.image_loaded(&lista[i].path, THUMB_WIDTH, Some(miniatura()));
    }
    assert_eq!(con_miniatura(&ui), vec![true; lista.len()]);
    shots.listed(ID, Ok(lista));
    assert_eq!(pedidas(&rec), Vec::<String>::new());
}
