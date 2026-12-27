//! Icons of the instance's Content tab: when the images of 150 files arrive, the rows end
//! up as if the list had been rebuilt (same order, texts and image for each one), without
//! rebuilding it once per icon. Anything from another instance is discarded.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::NoActions;

use std::rc::Rc;

use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_content::{ICON_PX, InstContent, Item};
use shard_ui::instance::InstanceDetail;
use shard_ui::{ContentRow, InstContentState, InstanceTab, MainWindow};
use slint::{ComponentHandle, Model, Rgba8Pixel, SharedPixelBuffer};

const ID: &str = "survival-amigos";
const N: usize = 150;

struct App {
    ui: MainWindow,
    detail: Rc<InstanceDetail>,
    content: Rc<InstContent>,
    rec: Recorder,
}

fn url(i: usize) -> String {
    format!("https://cdn.modrinth.com/data/p{i}/icon.png")
}

fn items() -> Vec<Item> {
    (0..N)
        .map(|i| Item {
            kind: "mod".into(),
            file: format!("mod-{i:03}-1.0.jar"),
            enabled: i % 7 != 0,
            source: "modrinth".into(),
            project_name: Some(format!("Mod {i:03}")),
            version_number: Some("1.0".into()),
            size: 1024 * (i as u64 + 1),
            is_dir: false,
        })
        .collect()
}

/// Tab of `ID` with `N` files with icons listed and their images requested (none delivered
/// yet).
fn app() -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl, Box::new(rec.clone()));
    let content = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Content));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    let items = items();
    let icons = items
        .iter()
        .enumerate()
        .map(|(i, c)| (c.key(), url(i)))
        .collect();
    content.listed(ID, Ok(items));
    content.icons_loaded(ID, icons);
    let pedidas = rec.take();
    assert_eq!(
        pedidas
            .iter()
            .filter(|s| s.starts_with("content-icon "))
            .count(),
        N
    );
    App {
        ui,
        detail,
        content,
        rec,
    }
}

/// Plain icon whose red is `i`: it shows which row it went to.
fn icono(i: usize) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut b = SharedPixelBuffer::<Rgba8Pixel>::new(ICON_PX, ICON_PX);
    b.make_mut_slice().fill(Rgba8Pixel {
        r: i as u8,
        g: 40,
        b: 200,
        a: 255,
    });
    b
}

fn filas(a: &App) -> Vec<ContentRow> {
    a.ui.global::<InstContentState>()
        .get_rows()
        .iter()
        .collect()
}

/// Red of a row's icon (`None` = no image).
fn rojo(r: &ContentRow) -> Option<u8> {
    let px = r.icon.to_rgba8()?;
    Some(px.as_slice()[0].r)
}

/// Forces the whole list to be rebuilt (change the filter and come back) and returns what
/// is shown.
fn rehecha(a: &App) -> Vec<ContentRow> {
    let st = a.ui.global::<InstContentState>();
    st.invoke_select_filter("mod".into());
    st.invoke_select_filter("all".into());
    filas(a)
}

fn mismas(a: &[ContentRow], b: &[ContentRow]) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        assert_eq!(
            (&x.key, &x.name, &x.details, x.enabled, x.has_icon, rojo(x)),
            (&y.key, &y.name, &y.details, y.enabled, y.has_icon, rojo(y))
        );
    }
}

#[test]
fn iconos_150() {
    i_slint_backend_testing::init_no_event_loop();

    // No icons yet: the 150 rows, in order and without an image.
    let a = app();
    let antes = filas(&a);
    assert_eq!(antes.len(), N);
    assert!(antes.iter().all(|r| !r.has_icon));

    // They arrive in reverse order, and the one for 77 has no image (it could not be decoded).
    let refrescos = a.content.refresh_count();
    for i in (0..N).rev() {
        a.content.icon_loaded(&url(i), (i != 77).then(|| icono(i)));
    }
    assert!(
        a.content.refresh_count() - refrescos <= 3,
        "{} refrescos completos para {N} iconos",
        a.content.refresh_count() - refrescos
    );
    let vistas = filas(&a);
    assert_eq!(vistas.len(), N);
    for (i, r) in vistas.iter().enumerate() {
        assert_eq!(r.key, format!("mod/mod-{i:03}-1.0.jar"), "mismo orden");
        assert_eq!(r.name, format!("Mod {i:03}"));
        assert_eq!(r.enabled, i % 7 != 0);
        assert_eq!(r.has_icon, i != 77, "fila {i}");
        assert_eq!(
            rojo(r),
            (i != 77).then_some(i as u8),
            "fila {i}: la imagen de su proyecto"
        );
        // Whatever is not the icon stays the same as before they arrived.
        assert_eq!(
            (&r.details, &r.name, r.enabled, &r.update, r.updating),
            (
                &antes[i].details,
                &antes[i].name,
                antes[i].enabled,
                &antes[i].update,
                antes[i].updating
            )
        );
    }
    // And it is the same as what you see when the whole list is rebuilt.
    mismas(&vistas, &rehecha(&a));

    // With a text filter set only some rows are shown; the icons that arrive later are for all
    // of them, and when the filter is removed they are all there.
    let b = app();
    b.ui.global::<InstContentState>()
        .invoke_query("mod 01".into());
    let visibles = filas(&b);
    assert_eq!(visibles.len(), 10);
    let refrescos = b.content.refresh_count();
    for i in 0..N {
        b.content.icon_loaded(&url(i), Some(icono(i)));
    }
    assert!(b.content.refresh_count() - refrescos <= 3);
    let con_filtro = filas(&b);
    assert_eq!(
        con_filtro
            .iter()
            .map(|r| r.name.to_string())
            .collect::<Vec<_>>(),
        visibles
            .iter()
            .map(|r| r.name.to_string())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        con_filtro.iter().map(rojo).collect::<Vec<_>>(),
        (10..20).map(|i| Some(i as u8)).collect::<Vec<_>>()
    );
    b.ui.global::<InstContentState>().invoke_query("".into());
    let todas = filas(&b);
    assert_eq!(todas.len(), N);
    assert!(
        todas
            .iter()
            .enumerate()
            .all(|(i, r)| rojo(r) == Some(i as u8))
    );

    // An icon that arrives twice (e.g. repeated) keeps the last image.
    let c = app();
    c.content.icon_loaded(&url(3), Some(icono(3)));
    c.content.icon_loaded(&url(3), Some(icono(99)));
    assert_eq!(rojo(&filas(&c)[3]), Some(99));

    // Anything from another instance is discarded: it requests no images and does not touch
    // the rows.
    let d = app();
    let antes = filas(&d);
    d.content.icons_loaded(
        "otra-instancia",
        vec![(
            "mod/mod-000-1.0.jar".into(),
            "https://cdn.modrinth.com/data/otra/icon.png".into(),
        )],
    );
    assert!(d.rec.take().is_empty());
    mismas(&antes, &filas(&d));

    // The images of one instance do not stay when viewing another: when switching to another
    // one, none is kept, and a late one from the previous instance is discarded. When going
    // back to the same instance from another tab they are still there.
    let e = app();
    for i in 0..N {
        e.content.icon_loaded(&url(i), Some(icono(i)));
    }
    let una = (ICON_PX * ICON_PX * 4) as usize;
    assert_eq!(e.content.images_bytes(), N * una);
    e.detail.select_tab(InstanceTab::Settings);
    e.detail.select_tab(InstanceTab::Content);
    assert_eq!(e.content.images_bytes(), N * una, "misma instancia");
    e.detail
        .open("create-aeronautica", Some(InstanceTab::Content));
    assert_eq!(e.content.images_bytes(), 0, "otra instancia");
    e.content.icon_loaded(&url(0), Some(icono(0)));
    assert_eq!(e.content.images_bytes(), 0, "imagen tardía de la anterior");

    // An image that could not be downloaded is asked for again by the Refresh button ("new
    // versions and icons") and on coming back to the tab; the ones that are there are not.
    let f = app();
    let icons = || {
        let of = |(i, c): (usize, &Item)| (c.key(), url(i));
        items().iter().enumerate().map(of).collect()
    };
    for i in 0..N {
        f.content.icon_loaded(&url(i), (i != 77).then(|| icono(i)));
    }
    f.rec.take();
    f.ui.global::<InstContentState>().invoke_refresh();
    assert!(f.rec.take().contains(&format!("content-icons {ID}")));
    f.content.icons_loaded(ID, icons());
    assert_eq!(f.rec.take(), [format!("content-icon {}", url(77))]);
    f.content.icons_loaded(ID, icons());
    assert!(f.rec.take().is_empty(), "it is already on its way");
    f.content.icon_loaded(&url(77), None);
    f.detail.select_tab(InstanceTab::Settings);
    f.detail.select_tab(InstanceTab::Content);
    f.content.listed(ID, Ok(items()));
    f.rec.take();
    f.content.icons_loaded(ID, icons());
    assert_eq!(f.rec.take(), [format!("content-icon {}", url(77))]);

    // Leaving for another instance and coming back asks again for the icons that were on their
    // way: the failure of one of the two requests does not take away the image of the other.
    let g = app();
    g.detail
        .open("create-aeronautica", Some(InstanceTab::Content));
    g.detail.open(ID, Some(InstanceTab::Content));
    g.content.listed(ID, Ok(items()));
    g.rec.take();
    g.content.icons_loaded(ID, icons());
    assert_eq!(g.rec.take().len(), N);
    g.content.icon_loaded(&url(5), None);
    g.content.icon_loaded(&url(5), Some(icono(5)));
    g.content.icon_loaded(&url(6), Some(icono(6)));
    g.content.icon_loaded(&url(6), None);
    let rows = filas(&g);
    assert_eq!([rojo(&rows[5]), rojo(&rows[6])], [Some(5), Some(6)]);
    mismas(&rows, &rehecha(&g));
}
