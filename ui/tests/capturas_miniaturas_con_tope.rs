//! The thumbnails of the Screenshots tab do not exceed a byte cap however many screenshots
//! there are: 1000 of 16:9 at 600 px were about 800 MB. Those that do not fit keep the
//! landscape placeholder and are not requested again. A new screenshot always has a
//! thumbnail: past the cap, those of the oldest ones are released. Those of screenshots
//! deleted from outside stop counting.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::NoActions;

use std::path::PathBuf;

use lcore::world::ScreenshotInfo;
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::{Pixels, Screenshots, THUMB_WIDTH, THUMBS_MAX_BYTES};
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState};
use slint::{ComponentHandle, Model};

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

/// Bytes of the thumbnails that the grid shows (the placeholder landscapes do not measure
/// `THUMB_WIDTH` wide).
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

/// Screenshots with a thumbnail in the grid and whether they are exactly the first rows
/// (the list goes from the newest to the oldest).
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

    // 600×400 = 0.96 MB each: 260 are ~250 MB, more than the cap.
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
    // The ones that are seen are the first ones in the list.
    let items = ui.global::<ScreenshotsState>().get_items();
    assert_eq!(items.row_data(0).unwrap().image.size().width, THUMB_WIDTH);
    assert_ne!(
        items.row_data(CAPTURAS - 1).unwrap().image.size().width,
        THUMB_WIDTH
    );
    // Those that did not fit are not requested again however much the list is rebuilt
    // (deleting a screenshot rebuilds it whole).
    assert!(
        rec.take().iter().all(|c| !c.starts_with("image ")),
        "no se vuelve a pedir lo que no cupo"
    );

    // A new screenshot arrives with the cap full: its thumbnail goes in and that of the oldest
    // one that had it is released (it goes back to the landscape placeholder).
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

    // 10 screenshots with a thumbnail are deleted from outside and 3 new ones arrive: the bytes
    // of the deleted ones do not count, so no more are released.
    let mut restantes = actual.clone();
    restantes.remove(1); // the one that was deleted from the launcher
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

    a_long_list_does_not_paint_a_landscape_per_screenshot(&ui, &ctl, &shots, &rec);
}

/// Painting a landscape takes the window's thread, so one for each screenshot of a long list
/// froze the window for seconds. Only a few dozen cells fit on the screen.
fn a_long_list_does_not_paint_a_landscape_per_screenshot(
    ui: &MainWindow,
    ctl: &Controller,
    shots: &Screenshots,
    rec: &Recorder,
) {
    // Their landscapes do not fit together in the cache of 64 MiB.
    const MANY: usize = 480;
    let list: Vec<_> = (0..MANY)
        .map(|i| ScreenshotInfo {
            file: format!("many-{i}.png"),
            path: PathBuf::from(format!("/tmp/shard-test/screenshots/many-{i}.png")),
            size: 2_000_000,
            modified: Some(fixtures::NOW - i as i64 * 60),
        })
        .collect();
    let painted = |step: &dyn Fn()| {
        let before = ctl.landscapes_painted();
        step();
        ctl.landscapes_painted() - before
    };

    // One of the biggest cells of the grid (300 px wide), known before the list arrives.
    shots.listed(ID, Ok(Vec::new()));
    ui.global::<ScreenshotsState>()
        .invoke_cell_size(298.0, 185.5);

    let opened = painted(&|| shots.listed(ID, Ok(list.clone())));
    // Going to another tab and back reads the same list again.
    let again = painted(&|| shots.listed(ID, Ok(list.clone())));
    // The thumbnails arrive out of order: that of the newest one, with the cap already full.
    let thumb = |s: &ScreenshotInfo| {
        shots.image_loaded(&s.path, THUMB_WIDTH, Some(Pixels::new(THUMB_WIDTH, 400)));
    };
    list[1..].iter().for_each(thumb);
    let late = painted(&|| thumb(&list[0]));
    rec.take();
    assert!(
        opened < 100 && again < 100 && late < 100,
        "landscapes painted with {MANY} screenshots: {opened} when opening, {again} when coming \
         back and {late} when a late thumbnail arrives"
    );
}
