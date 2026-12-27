//! Content icons: each icon that arrives paints only the rows that show it, with the image
//! scaled to the size at which it is seen, and the icon cache has a cap. What is requested
//! from the core is recorded (`Recorder`) and the test delivers the icons, as
//! `content_backend` would.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

use std::rc::Rc;

use shard_ui::content::{
    CARD_ICON, Content, Filters, ICONS_CAP, PAGE, Page, Project, Rgba, SHEET_ICON, scale_icon_px,
};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::{ContentState, MainWindow, ProjectItem, Route};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model};

struct App {
    ui: MainWindow,
    content: Rc<Content>,
    rec: Recorder,
}

fn app() -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let content = Content::new(&ui, ctl, Box::new(rec.clone()));
    ui.show().unwrap();
    ui.set_route(Route::Content);
    content.shown();
    rec.take();
    App { ui, content, rec }
}

fn url(n: u32, i: u32) -> String {
    format!("https://cdn.modrinth.com/data/p{n}-{i}/icon.png")
}

/// A page of `PAGE` projects with different icons (`n` = search).
fn pagina(n: u32) -> Page {
    let base = fixtures::sample_projects().remove(0);
    let items = (0..PAGE)
        .map(|i| Project {
            id: format!("p{n}-{i}"),
            title: format!("Proyecto {n}-{i}"),
            icon_url: Some(url(n, i)),
            ..base.clone()
        })
        .collect();
    Page {
        items,
        total: PAGE * 50,
    }
}

/// Square icon of a single color, or with stripes if it is not square.
fn icono(w: u32, h: u32, semilla: u8) -> Rgba {
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.extend([(x * 255 / w) as u8, (y * 255 / h) as u8, semilla, 255]);
        }
    }
    Rgba {
        width: w,
        height: h,
        pixels,
    }
}

/// New search answered with page `n`.
fn buscar(a: &App, n: u32) {
    if n > 0 {
        a.content.set_filters(
            Filters {
                text: format!("q{n}"),
                ..a.content.filters()
            },
            false,
        );
    }
    a.content
        .page(a.content.search_state().generation(), Ok(pagina(n)));
}

fn filas(a: &App) -> Vec<ProjectItem> {
    let items = a.ui.global::<ContentState>().get_items();
    (0..items.row_count())
        .map(|i| items.row_data(i).unwrap())
        .collect()
}

fn pixeles(img: &slint::Image) -> Vec<u8> {
    img.to_rgba8().unwrap().as_bytes().to_vec()
}

fn pedidos(rec: &Recorder) -> Vec<String> {
    rec.take()
        .into_iter()
        .filter_map(|x| x.strip_prefix("icon ").map(str::to_owned))
        .collect()
}

fn llega_a_su_fila() {
    let a = app();
    buscar(&a, 0);
    assert_eq!(
        pedidos(&a.rec).len(),
        PAGE as usize,
        "se piden los iconos de la página"
    );
    let antes = filas(&a);
    assert!(antes.iter().all(|f| !f.has_icon));

    // A single one arrives: only its row changes, with the image at the size of the card.
    a.content.icon_loaded(&url(0, 3), Some(icono(128, 128, 9)));
    let despues = filas(&a);
    assert!(despues[3].has_icon);
    assert_eq!(
        (despues[3].icon.size().width, despues[3].icon.size().height),
        (CARD_ICON as u32, CARD_ICON as u32)
    );
    for (i, (x, y)) in antes
        .iter()
        .zip(&despues)
        .enumerate()
        .filter(|(i, _)| *i != 3)
    {
        assert_eq!(
            (&x.id, &x.title, x.has_icon),
            (&y.id, &y.title, y.has_icon),
            "fila {i}"
        );
    }
    assert_eq!(despues[3].title, antes[3].title);

    // Without an icon (it failed or has none): the row keeps its initials.
    a.content.icon_loaded(&url(0, 4), None);
    assert!(!filas(&a)[4].has_icon);
}

fn no_rehace_la_pantalla() {
    let a = app();
    buscar(&a, 0);
    let refrescos = a.content.refresh_count();
    for i in 0..PAGE {
        a.content
            .icon_loaded(&url(0, i), Some(icono(96, 96, i as u8)));
    }
    assert_eq!(
        a.content.refresh_count(),
        refrescos,
        "un icono no repinta toda la pantalla"
    );
    let f = filas(&a);
    assert!(f.iter().all(|f| f.has_icon));
    let ids: Vec<_> = f.iter().map(|f| f.id.to_string()).collect();
    assert_eq!(
        ids,
        (0..PAGE).map(|i| format!("p0-{i}")).collect::<Vec<_>>(),
        "mismo orden"
    );
}

fn mismo_icono_en_dos_filas() {
    let a = app();
    let mut p = pagina(0);
    p.items[5].icon_url = p.items[2].icon_url.clone();
    a.content.page(a.content.search_state().generation(), Ok(p));
    assert_eq!(
        pedidos(&a.rec).len(),
        PAGE as usize - 1,
        "una sola petición por URL"
    );
    a.content.icon_loaded(&url(0, 2), Some(icono(128, 128, 1)));
    let f = filas(&a);
    assert!(f[2].has_icon && f[5].has_icon);
    assert_eq!(pixeles(&f[2].icon), pixeles(&f[5].icon));
}

fn misma_imagen_que_siempre() {
    // Not square: it is cropped to the central square and shrunk with a bilinear filter, like
    // Flutter's `cacheWidth`.
    let a = app();
    buscar(&a, 0);
    let src = icono(200, 100, 7);
    a.content.icon_loaded(&url(0, 0), Some(src.clone()));
    let img = image::RgbaImage::from_raw(200, 100, src.pixels).unwrap();
    let centro = image::imageops::crop_imm(&img, 50, 0, 100, 100).to_image();
    let lado = CARD_ICON as u32;
    let esperado =
        image::imageops::resize(&centro, lado, lado, image::imageops::FilterType::Triangle);
    assert_eq!(pixeles(&filas(&a)[0].icon), esperado.into_raw());

    // Already the requested size: it passes as is.
    let exacto = icono(lado, lado, 3);
    a.content.icon_loaded(&url(0, 1), Some(exacto.clone()));
    assert_eq!(pixeles(&filas(&a)[1].icon), exacto.pixels);
}

fn la_ficha_recibe_su_icono() {
    let a = app();
    buscar(&a, 0);
    a.content.open_sheet("p0-1");
    let st = a.ui.global::<ContentState>();
    assert!(a.content.sheet_open() && !st.get_sheet_has_icon());
    a.content.icon_loaded(&url(0, 1), Some(icono(128, 128, 5)));
    assert!(st.get_sheet_has_icon());
    assert_eq!(st.get_sheet_icon().size().width, 64);
    assert!(filas(&a)[1].has_icon, "y también su tarjeta");
    // Un icono ajeno no toca la ficha.
    let ficha = pixeles(&st.get_sheet_icon());
    a.content.icon_loaded(&url(0, 2), Some(icono(128, 128, 6)));
    assert_eq!(pixeles(&st.get_sheet_icon()), ficha);
}

fn memoria_con_tope() {
    let a = app();
    let mut max = 0;
    for n in 0..15 {
        buscar(&a, n);
        for i in 0..PAGE {
            a.content
                .icon_loaded(&url(n, i), Some(icono(96, 96, i as u8)));
        }
        // Those of the page that is seen are still there.
        assert!(filas(&a).iter().all(|f| f.has_icon), "página {n}");
        max = max.max(a.content.icons_bytes());
    }
    // With the cap full, card and detail scaled (scale 1) take `tope x (tarjeta² + ficha²) x 4`
    // bytes; a 25 % margin is left, which still fails if there is no cap (300 icons would be
    // 50 % more).
    let lleno = ICONS_CAP * 4 * ((CARD_ICON * CARD_ICON + SHEET_ICON * SHEET_ICON) as usize);
    assert!(
        max < lleno * 5 / 4,
        "caché de iconos: {max} bytes, con el tope lleno {lleno}"
    );
    assert!(
        max > lleno / 2,
        "la caché no guarda los iconos: {max} bytes"
    );

    // Going back to an old search: what was released is requested again and looks the same.
    a.rec.take();
    buscar(&a, 0);
    let pedidos = pedidos(&a.rec);
    assert!(!pedidos.is_empty() && pedidos.len() <= PAGE as usize);
    assert!(pedidos.iter().all(|u| (0..PAGE).any(|i| *u == url(0, i))));
    for u in &pedidos {
        a.content.icon_loaded(u, Some(icono(96, 96, 1)));
    }
    assert!(filas(&a).iter().all(|f| f.has_icon));
}

fn cambio_de_escala() {
    let a = app();
    buscar(&a, 0);
    for i in 0..PAGE {
        a.content
            .icon_loaded(&url(0, i), Some(icono(128, 128, i as u8)));
    }
    a.rec.take();
    a.ui.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
    a.content.refresh();
    // They are still seen while being read again at twice the pixels, once each.
    assert!(filas(&a).iter().all(|f| f.has_icon));
    a.content.refresh();
    let pedidos = pedidos(&a.rec);
    assert_eq!(pedidos.len(), PAGE as usize);
    for u in &pedidos {
        a.content.icon_loaded(u, Some(icono(128, 128, 2)));
    }
    let f = filas(&a);
    let lado = 2 * CARD_ICON as u32;
    assert!(f.iter().all(|f| f.has_icon && f.icon.size().width == lado));
    a.content.refresh();
    assert!(
        a.rec.take().iter().all(|x| !x.starts_with("icon ")),
        "ya no hay nada que leer"
    );
}

fn relectura_fallida_conserva_el_icono() {
    let a = app();
    buscar(&a, 0);
    a.content.open_sheet("p0-1");
    for i in 0..PAGE {
        a.content
            .icon_loaded(&url(0, i), Some(icono(128, 128, i as u8)));
    }
    let antes = filas(&a);
    a.rec.take();
    a.ui.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
    a.content.refresh();
    let pedidos = pedidos(&a.rec);
    assert_eq!(pedidos.len(), PAGE as usize);
    // The re-read fails (cache deleted and no network, download error...).
    for u in &pedidos {
        a.content.icon_loaded(u, None);
    }
    let f = filas(&a);
    assert!(f.iter().all(|f| f.has_icon), "las filas conservan su icono");
    for (x, y) in antes.iter().zip(&f) {
        assert_eq!(pixeles(&x.icon), pixeles(&y.icon));
    }
    let st = a.ui.global::<ContentState>();
    assert!(
        st.get_sheet_has_icon() && st.get_sheet_project().has_icon,
        "y la ficha también"
    );
    // It does not insist on every refresh: it retries when the scale or the page changes.
    a.content.refresh();
    assert!(a.rec.take().iter().all(|x| !x.starts_with("icon ")));
}

/// An icon that could not be downloaded (the connection dropped for a moment) is asked for again
/// by the next search that shows it and on coming back to the page, not on every refresh.
fn a_failed_icon_is_asked_for_again() {
    let a = app();
    buscar(&a, 1);
    pedidos(&a.rec);
    for i in 0..PAGE {
        // Only the first one arrives; the others fail.
        a.content
            .icon_loaded(&url(1, i), (i == 0).then(|| icono(96, 96, 1)));
    }
    assert!(!filas(&a)[1].has_icon);
    a.content.refresh();
    assert!(pedidos(&a.rec).is_empty(), "not on every refresh");
    // The connection is back: another search, and the first one again.
    buscar(&a, 2);
    pedidos(&a.rec);
    buscar(&a, 1);
    assert_eq!(
        pedidos(&a.rec),
        (1..PAGE).map(|i| url(1, i)).collect::<Vec<_>>(),
        "only the ones that failed"
    );
    a.content.icon_loaded(&url(1, 1), None);
    a.content.shown();
    assert_eq!(pedidos(&a.rec), [url(1, 1)], "the rest are on their way");
}

fn llega_con_escala_vieja() {
    let a = app();
    buscar(&a, 0);
    a.rec.take();
    // Requested at scale 1; the window changes before it arrives.
    a.ui.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
    a.content
        .icon_scaled(&url(0, 0), scale_icon_px(icono(128, 128, 1), 1.0));
    assert!(
        filas(&a)[0].has_icon,
        "mientras tanto se ve a la escala vieja"
    );
    assert_eq!(
        pedidos(&a.rec),
        vec![url(0, 0)],
        "y se vuelve a pedir a la nueva"
    );
    a.content.icon_loaded(&url(0, 0), Some(icono(128, 128, 1)));
    assert_eq!(filas(&a)[0].icon.size().width, 2 * CARD_ICON as u32);
    a.content.refresh();
    assert!(
        pedidos(&a.rec).iter().all(|u| *u != url(0, 0)),
        "ya está a la escala buena"
    );
}

/// The connection failed for a moment: the page of the project and the next search ask for the
/// icon again.
fn an_icon_that_failed_is_asked_for_again() {
    let a = app();
    buscar(&a, 0);
    pedidos(&a.rec);
    for i in 0..PAGE {
        let icon = (i != 4).then(|| icono(96, 96, 1));
        a.content.icon_loaded(&url(0, i), icon);
    }
    a.content.refresh();
    assert!(pedidos(&a.rec).is_empty(), "not on every refresh");
    a.content.open_sheet("p0-4");
    assert_eq!(pedidos(&a.rec), [url(0, 4)]);
    a.content.icon_loaded(&url(0, 4), None);
    a.content.set_filters(
        Filters {
            text: "p0".into(),
            ..a.content.filters()
        },
        false,
    );
    a.content
        .page(a.content.search_state().generation(), Ok(pagina(0)));
    assert_eq!(pedidos(&a.rec), [url(0, 4)]);
}

#[test]
fn iconos_de_contenido() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    // Each check separately: if one fails, all the ones that fail are seen.
    let pruebas: [(&str, fn()); 11] = [
        ("llega_a_su_fila", llega_a_su_fila),
        ("no_rehace_la_pantalla", no_rehace_la_pantalla),
        ("mismo_icono_en_dos_filas", mismo_icono_en_dos_filas),
        ("misma_imagen_que_siempre", misma_imagen_que_siempre),
        ("la_ficha_recibe_su_icono", la_ficha_recibe_su_icono),
        ("memoria_con_tope", memoria_con_tope),
        ("cambio_de_escala", cambio_de_escala),
        (
            "relectura_fallida_conserva_el_icono",
            relectura_fallida_conserva_el_icono,
        ),
        (
            "a_failed_icon_is_asked_for_again",
            a_failed_icon_is_asked_for_again,
        ),
        ("llega_con_escala_vieja", llega_con_escala_vieja),
        (
            "an_icon_that_failed_is_asked_for_again",
            an_icon_that_failed_is_asked_for_again,
        ),
    ];
    let fallan: Vec<&str> = pruebas
        .iter()
        .filter(|(_, f)| std::panic::catch_unwind(f).is_err())
        .map(|(n, _)| *n)
        .collect();
    assert!(fallan.is_empty(), "fallan: {fallan:?}");
}
