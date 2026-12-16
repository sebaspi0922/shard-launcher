//! Las miniaturas de la pestaña Capturas no pasan de un tope de bytes por
//! muchas capturas que haya: 1000 de 16:9 a 600 px eran unos 800 MB. Las que
//! no caben se quedan con el paisaje y no se vuelven a pedir. Una captura
//! nueva siempre tiene miniatura: al pasar del tope se sueltan las de las más
//! viejas. Las de capturas borradas desde fuera dejan de contar.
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

/// Capturas con miniatura en la rejilla y si son justo las primeras filas
/// (la lista va de la más nueva a la más vieja).
fn miniaturas_en_prefijo(ui: &MainWindow) -> (usize, bool) {
    let items = ui.global::<ScreenshotsState>().get_items();
    let con: Vec<bool> = items
        .iter()
        .map(|it| it.image.size().width == THUMB_WIDTH)
        .collect();
    let n = con.iter().filter(|c| **c).count();
    (n, con[..n].iter().all(|c| *c))
}

fn n_pedidas(rec: &Recorder) -> usize {
    rec.take()
        .iter()
        .filter(|c| c.starts_with("image "))
        .count()
}

fn nueva(i: usize) -> ScreenshotInfo {
    ScreenshotInfo {
        file: format!("nueva-{i}.png"),
        path: PathBuf::from(format!("/tmp/shard-test/screenshots/nueva-{i}.png")),
        size: 2_000_000,
        modified: Some(fixtures::NOW + 60 + i as i64),
    }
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

    // Llega una captura nueva con el tope lleno: su miniatura entra y se
    // suelta la de la más vieja que la tenía (vuelve al paisaje).
    let mut actual = lista.clone();
    actual.insert(0, nueva(0));
    shots.listed(ID, Ok(actual.clone()));
    assert_eq!(n_pedidas(&rec), 1, "solo se pide la miniatura de la nueva");
    shots.image_loaded(
        &actual[0].path,
        THUMB_WIDTH,
        Some(Pixels::new(THUMB_WIDTH, 400)),
    );
    let items = ui.global::<ScreenshotsState>().get_items();
    assert_eq!(
        items.row_data(0).unwrap().image.size().width,
        THUMB_WIDTH,
        "la captura nueva tiene miniatura"
    );
    let (n_nueva, bytes) = bytes_de_miniaturas(&ui);
    assert!(bytes <= THUMBS_MAX_BYTES, "{bytes} bytes sobre el tope");
    assert_eq!(n_nueva, n, "entra una y sale una");
    assert_eq!(
        miniaturas_en_prefijo(&ui),
        (n, true),
        "las que muestran el paisaje son las más viejas"
    );
    assert_eq!(n_pedidas(&rec), 0, "la soltada no se vuelve a pedir");

    shots.deleted(ID, &lista[0].file, Ok(()));
    let pedidas_tras_borrar = rec
        .take()
        .iter()
        .filter(|c| c.starts_with("image "))
        .count();
    assert_eq!(
        pedidas_tras_borrar, 0,
        "tras borrar una captura se piden de nuevo {pedidas_tras_borrar} que no cupieron"
    );
    let (n2, bytes) = bytes_de_miniaturas(&ui);
    assert!(bytes <= THUMBS_MAX_BYTES);
    assert_eq!(n2, n - 1, "se va la borrada y no entra ninguna otra");

    // Se borran 10 capturas con miniatura desde fuera y llegan 3 nuevas: los
    // bytes de las borradas no cuentan, así que no se suelta ninguna más.
    let mut restantes = actual.clone();
    restantes.remove(1); // la que se borró desde el launcher
    restantes.drain(1..11);
    let mut con_nuevas = vec![nueva(3), nueva(2), nueva(1)];
    con_nuevas.extend(restantes);
    shots.listed(ID, Ok(con_nuevas.clone()));
    assert_eq!(n_pedidas(&rec), 3, "se piden las 3 nuevas");
    for s in &con_nuevas[..3] {
        shots.image_loaded(&s.path, THUMB_WIDTH, Some(Pixels::new(THUMB_WIDTH, 400)));
    }
    let (n3, bytes) = bytes_de_miniaturas(&ui);
    assert!(bytes <= THUMBS_MAX_BYTES);
    assert_eq!(
        n3,
        n2 - 10 + 3,
        "las borradas desde fuera ya no ocupan tope"
    );
    assert_eq!(miniaturas_en_prefijo(&ui), (n3, true));
}
