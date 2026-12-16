//! Las miniaturas de la pestaña Capturas no pasan de un tope de bytes por
//! muchas capturas que haya: 1000 de 16:9 a 600 px eran unos 800 MB. Las que
//! no caben se quedan con el paisaje y no se vuelven a pedir.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

use std::path::PathBuf;

use lcore::world::ScreenshotInfo;
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::{Pixels, Screenshots, THUMB_WIDTH, THUMBS_MAX_BYTES};
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState};
use slint::{ComponentHandle, Model};

struct NoActions;

impl Actions for NoActions {
    fn play(&self, _: &str) {}
}

const ID: &str = "survival-amigos";
const CAPTURAS: usize = 260;

fn lista() -> Vec<ScreenshotInfo> {
    (0..CAPTURAS)
        .map(|i| ScreenshotInfo {
            file: format!("captura-{i}.png"),
            path: PathBuf::from(format!("/tmp/shard-test/screenshots/captura-{i}.png")),
            size: 2_000_000,
            modified: Some(fixtures::NOW - i as i64 * 60),
        })
        .collect()
}

/// Bytes de las miniaturas que muestra la rejilla (los paisajes de reserva
/// no miden `THUMB_WIDTH` de ancho).
fn bytes_de_miniaturas(ui: &MainWindow) -> (usize, usize) {
    let items = ui.global::<ScreenshotsState>().get_items();
    let mut bytes = 0;
    let mut n = 0;
    for it in items.iter() {
        let s = it.image.size();
        if s.width == THUMB_WIDTH {
            bytes += s.width as usize * s.height as usize * 4;
            n += 1;
        }
    }
    (n, bytes)
}

#[test]
fn las_miniaturas_de_las_capturas_tienen_tope() {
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
    rec.take();

    let lista = lista();
    shots.listed(ID, Ok(lista.clone()));
    let pedidas = rec
        .take()
        .iter()
        .filter(|c| c.starts_with("image "))
        .count();
    assert_eq!(pedidas, CAPTURAS, "pide la miniatura de todas");

    // 600×400 = 0,96 MB cada una: 260 son ~250 MB, más que el tope.
    for s in &lista {
        shots.image_loaded(&s.path, THUMB_WIDTH, Some(Pixels::new(THUMB_WIDTH, 400)));
        let (_, bytes) = bytes_de_miniaturas(&ui);
        assert!(
            bytes <= THUMBS_MAX_BYTES,
            "las miniaturas suman {bytes} bytes (tope {THUMBS_MAX_BYTES})"
        );
    }
    let (n, bytes) = bytes_de_miniaturas(&ui);
    assert!(
        (100..CAPTURAS).contains(&n),
        "salen las primeras ({n}) y no todas"
    );
    assert!(
        bytes + 600 * 400 * 4 > THUMBS_MAX_BYTES,
        "se llena el tope: {bytes} bytes"
    );
    // Las que se ven son las primeras de la lista.
    let items = ui.global::<ScreenshotsState>().get_items();
    assert_eq!(items.row_data(0).unwrap().image.size().width, THUMB_WIDTH);
    assert_ne!(
        items.row_data(CAPTURAS - 1).unwrap().image.size().width,
        THUMB_WIDTH
    );
    // Las que no cupieron no se vuelven a pedir por mucho que se rehaga la
    // lista (borrar una captura la rehace entera).
    assert!(
        rec.take().iter().all(|c| !c.starts_with("image ")),
        "no se vuelve a pedir lo que no cupo"
    );
    shots.deleted(ID, &lista[0].file, Ok(()));
    let pedidas = rec
        .take()
        .iter()
        .filter(|c| c.starts_with("image "))
        .count();
    assert_eq!(
        pedidas, 0,
        "tras borrar una captura se piden de nuevo {pedidas} que no cupieron"
    );
    let (n2, bytes) = bytes_de_miniaturas(&ui);
    assert!(bytes <= THUMBS_MAX_BYTES);
    assert_eq!(n2, n - 1, "se va la borrada y no entra ninguna otra");
}
