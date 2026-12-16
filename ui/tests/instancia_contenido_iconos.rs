//! Iconos de la pestaña Contenido de la instancia: al llegar las imágenes de
//! 150 archivos, las filas quedan como si se hubiera rehecho la lista (mismo
//! orden, textos e imagen de cada una) sin rehacerla una vez por icono.
//! Lo de otra instancia se descarta.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

use std::rc::Rc;

use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_content::{ICON_PX, InstContent, Item};
use shard_ui::instance::InstanceDetail;
use shard_ui::{ContentRow, InstContentState, InstanceTab, MainWindow};
use slint::{ComponentHandle, Model, Rgba8Pixel, SharedPixelBuffer};

const ID: &str = "survival-amigos";
const N: usize = 150;

struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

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

/// Pestaña de `ID` con `N` archivos con icono listados y sus imágenes pedidas
/// (ninguna entregada todavía).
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

/// Icono liso cuyo rojo es `i`: se reconoce a qué fila fue.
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

/// Rojo del icono de una fila (`None` = sin imagen).
fn rojo(r: &ContentRow) -> Option<u8> {
    let px = r.icon.to_rgba8()?;
    Some(px.as_slice()[0].r)
}

/// Fuerza que la lista se rehaga entera (cambiar de filtro y volver) y
/// devuelve lo que se ve.
fn rehecha(a: &App) -> Vec<ContentRow> {
    let st = a.ui.global::<InstContentState>();
    st.invoke_select_filter(1);
    st.invoke_select_filter(0);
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

    // Sin iconos todavía: las 150 filas, en orden y sin imagen.
    let a = app();
    let antes = filas(&a);
    assert_eq!(antes.len(), N);
    assert!(antes.iter().all(|r| !r.has_icon));

    // Llegan en orden inverso, y el del 77 sin imagen (no se pudo decodificar).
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
        // Lo que no es el icono queda igual que antes de llegar.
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
    // Y es lo mismo que se ve al rehacer la lista entera.
    mismas(&vistas, &rehecha(&a));

    // Con un filtro de texto puesto solo se ven unas filas; los iconos que
    // llegan después son de todas y al quitar el filtro están todos.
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

    // Un icono que llega dos veces (p. ej. repetido) deja la última imagen.
    let c = app();
    c.content.icon_loaded(&url(3), Some(icono(3)));
    c.content.icon_loaded(&url(3), Some(icono(99)));
    assert_eq!(rojo(&filas(&c)[3]), Some(99));

    // Lo de otra instancia se descarta: no pide imágenes ni toca las filas.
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

    // Las imágenes de una instancia no se quedan al ver otra: al pasar a otra
    // no queda ninguna guardada, y una que llega tarde de la anterior se
    // descarta. Al volver a la misma instancia desde otra pestaña sí siguen.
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
}
