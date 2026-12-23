//! The Library with editions: the word on card, row and detail, and chips to filter by
//! edition. The data line of the detail. It leaves screenshots in
//! `target/ediciones-capturas/` (or `EDICIONES_CAPTURAS`) for review.

mod comun;
use comun::{by_id, click_y_settle, juego_de, mixta, settle, teclado};

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_settings::InstSettings;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Record;
use shard_ui::prefs::UiPrefs;
use shard_ui::{Fmt, InstanceState, InstancesState, MainWindow, Route, Tips};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model};

/// Saves what the Library asks to save in `ui.json`.
struct Guarda(Rc<RefCell<Vec<UiPrefs>>>);

impl Actions for Guarda {
    fn play(&self, _: &str) {}
    fn save_prefs(&self, prefs: &UiPrefs) {
        self.0.borrow_mut().push(prefs.clone());
    }
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("EDICIONES_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/ediciones-capturas")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn snap(ui: &MainWindow, path: &Path) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    let buf = ui.window().take_snapshot().expect("captura");
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(buf.as_bytes())
        .unwrap();
}

fn solo_java() -> Vec<Record> {
    fixtures::sample_instances()
}

fn ui_items(ui: &MainWindow) -> Vec<(String, String, String)> {
    let st = ui.global::<InstancesState>();
    st.get_items()
        .iter()
        .map(|i| {
            (
                i.name.to_string(),
                i.edition.to_string(),
                i.meta.to_string(),
            )
        })
        .collect()
}

fn pills(ui: &MainWindow) -> Vec<String> {
    labels(ui, "edition-pill")
}

fn pill(ui: &MainWindow, label: &str) -> i_slint_backend_testing::ElementHandle {
    by_id(ui, "edition-pill")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some(label))
        .unwrap_or_else(|| panic!("no hay la píldora «{label}»"))
}

/// The accessible labels of the elements with that id.
fn labels(ui: &MainWindow, id: &str) -> Vec<String> {
    by_id(ui, id)
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect()
}

fn first_card_y(ui: &MainWindow) -> f32 {
    by_id(ui, "card")[0].absolute_position().y
}

#[test]
fn biblioteca_con_ediciones() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    let out = out_dir();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let guardado = Rc::new(RefCell::new(Vec::new()));
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(|| fixtures::NOW),
        Box::new(Guarda(guardado.clone())),
    );
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let _settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    ctl.set_instances(mixta());
    let st = ui.global::<InstancesState>();

    // 1. All: each card with its badge and its version without the edition.
    assert_eq!(pills(&ui), ["Todas", "Java", "Bedrock", "Horizon"]);
    let items = ui_items(&ui);
    assert_eq!(items.len(), 5);
    let meta = |nombre: &str| {
        items
            .iter()
            .find(|i| i.0 == nombre)
            .map(|i| (i.1.clone(), i.2.clone()))
            .unwrap()
    };
    assert_eq!(
        meta("Survival con amigos"),
        ("bedrock".into(), "BedrockOnLinux".into())
    );
    assert_eq!(
        meta("Skyblock técnico"),
        ("horizon".into(), "26.3 · nightly 2026-12-13".into())
    );
    assert_eq!(
        meta("Create: Aeronáutica"),
        ("java".into(), "1.20.1 · Forge".into())
    );
    // The word of the edition is on each card: no colour stands in for it.
    let mut palabras = labels(&ui, "card-edition");
    palabras.sort();
    assert_eq!(palabras, ["Bedrock", "Horizon", "Java", "Java", "Java"]);
    let con_chips = first_card_y(&ui);
    snap(&ui, &out.join("biblioteca-todas.png"));

    // 2. The pill filters, and it is remembered.
    click_y_settle(&pill(&ui, "Bedrock"));
    assert_eq!(
        ui_items(&ui)
            .iter()
            .map(|i| i.0.as_str())
            .collect::<Vec<_>>(),
        ["Survival con amigos"]
    );
    assert_eq!(st.get_edition(), "bedrock");
    assert_eq!(st.get_total(), 5, "el contador sigue siendo el total");
    assert_eq!(
        guardado
            .borrow()
            .iter()
            .map(|p| p.library_edition.as_str())
            .collect::<Vec<_>>(),
        ["bedrock"]
    );
    snap(&ui, &out.join("biblioteca-filtro-bedrock.png"));

    // 3. The filter combines with the search; with no matches the usual notice comes out.
    st.invoke_search("create".into());
    assert!(ui_items(&ui).is_empty());
    assert_eq!(by_id(&ui, "no-results").len(), 1);
    click_y_settle(&pill(&ui, "Java"));
    assert_eq!(ui_items(&ui).len(), 1, "Create es Java");
    st.invoke_search("".into());
    click_y_settle(&pill(&ui, "Todas"));
    assert_eq!(ui_items(&ui).len(), 5);
    assert_eq!(guardado.borrow().last().unwrap().library_edition, "all");

    // With the keyboard the arrows filter too, and the pill they reach keeps the focus.
    teclado::quitar_foco(&ui);
    teclado::tab_hasta(&ui, 40, |f| f.id == "edition-pill").expect("Tab reaches the pills");
    for edition in ["java", "bedrock"] {
        teclado::derecha(&ui, &[]);
        assert_eq!(st.get_edition(), edition);
        assert_eq!(
            teclado::focused(&ui).map(|f| f.id).as_deref(),
            Some("edition-pill"),
            "focus after {edition}"
        );
    }
    click_y_settle(&pill(&ui, "Todas"));

    // 4. In list view: «Java · 1.21.4 · Fabric», a single line.
    st.set_grid(false);
    st.invoke_grid_changed(false);
    assert_eq!(by_id(&ui, "row").len(), 5);
    snap(&ui, &out.join("biblioteca-lista.png"));
    st.set_grid(true);
    st.invoke_grid_changed(true);

    // 5. At startup the last filter from the prefs is taken; if that edition is no longer there,
    //    everything is shown and the preference is kept.
    ctl.set_prefs(UiPrefs {
        library_edition: "horizon".into(),
        ..Default::default()
    });
    assert_eq!(ui_items(&ui).len(), 1);
    assert_eq!(st.get_edition(), "horizon");
    ctl.set_instances(
        mixta()
            .into_iter()
            .filter(|r| r.edition != "horizon")
            .collect(),
    );
    assert_eq!(ui_items(&ui).len(), 4, "sin Horizon se ve todo");
    assert_eq!(st.get_edition(), "all");
    assert_eq!(
        ctl.model.borrow().edition,
        "horizon",
        "la preferencia sigue"
    );
    ctl.set_prefs(UiPrefs::default());

    // With only Bedrock there is nothing to filter, but the word is still news.
    ctl.set_instances(
        mixta()
            .into_iter()
            .filter(|r| r.edition == "bedrock")
            .collect(),
    );
    assert!(pills(&ui).is_empty());
    assert_eq!(labels(&ui, "card-edition"), ["Bedrock"]);

    // 6. With a single edition there is no chip row and the body goes up its 48 px. Only Java:
    //    nobody has to be told, neither on the cards nor in a detail.
    ctl.set_instances(solo_java());
    assert!(pills(&ui).is_empty());
    assert!(!st.get_show_editions());
    let sin_chips = first_card_y(&ui);
    assert_eq!(con_chips - sin_chips, 48.0, "la fila ocupa 36 + 12 px");
    snap(&ui, &out.join("biblioteca-solo-java.png"));
    assert!(labels(&ui, "card-edition").is_empty());
    detail.open("vanilla-puro", None);
    detail.loaded(
        "vanilla-puro",
        Ok(fixtures::detail::sample_detail("vanilla-puro").unwrap()),
    );
    settle();
    assert!(labels(&ui, "tag-edition").is_empty());
    assert_eq!(
        labels(&ui, "header-line"),
        ["1.21.4 · Vanilla · 10 h 40 min · ayer"]
    );
    detail.close();

    // 7. Detail: the edition before the version, on the data line.
    ctl.set_instances(mixta());
    let ficha = |id: &str, file: &str| {
        let mut d = fixtures::detail::sample_detail(id).unwrap();
        if let Some(g) = juego_de(id) {
            d.instance.game = g;
        }
        detail.open(id, None);
        detail.loaded(id, Ok(d));
        snap(&ui, &out.join(file));
        let state = ui.global::<InstanceState>();
        let tag = by_id(&ui, "tag-edition");
        assert_eq!(tag.len(), 1, "la palabra de la edición en la cabecera");
        (
            tag[0].accessible_label().unwrap().to_string(),
            state.get_item().meta.to_string(),
            state.get_loader_version().to_string(),
        )
    };
    // On Bedrock and Horizon the engine or build already appears in the version: they are not
    // repeated.
    assert_eq!(
        ficha("survival-amigos", "ficha-bedrock.png"),
        ("Bedrock".into(), "BedrockOnLinux".into(), "".into())
    );
    assert_eq!(
        labels(&ui, "header-line"),
        ["BedrockOnLinux · 86 h 12 min · hace 2 horas"]
    );
    assert_eq!(
        ficha("skyblock-tecnico", "ficha-horizon.png"),
        (
            "Horizon".into(),
            "26.3 · nightly 2026-12-13".into(),
            "".into()
        )
    );
    let (edicion, meta, loader_version) = ficha("create-aeronautica", "ficha-java.png");
    assert_eq!(
        (edicion.as_str(), meta.as_str()),
        ("Java", "1.20.1 · Forge")
    );
    assert_eq!(
        loader_version, "47.3.0",
        "en Java, la versión del loader sigue"
    );
    // Never played: no «0 min» next to it.
    ficha("quilt-pruebas", "ficha-sin-jugar.png");
    assert_eq!(
        labels(&ui, "header-line"),
        ["1.21.5 · Quilt · Sin jugar todavía"]
    );

    // An unknown Bedrock engine has no version: no loose separator.
    let fmt = ui.global::<Fmt>();
    assert_eq!(
        fmt.invoke_dot("".into(), "hace 2 horas".into()),
        "hace 2 horas"
    );
    assert_eq!(fmt.invoke_dot("1.21.4".into(), "".into()), "1.21.4");

    // 8. In English.
    ctl.set_language("en");
    settle();
    assert_eq!(
        labels(&ui, "header-line"),
        ["1.21.5 · Quilt · Not played yet"]
    );
    detail.close();
    ui.set_route(Route::Instances);
    assert_eq!(pills(&ui), ["All", "Java", "Bedrock", "Horizon"]);
    snap(&ui, &out.join("biblioteca-todas-en.png"));

    // 9. A custom loader (what the importer creates) keeps its name in the line.
    let mut importada = solo_java().remove(0);
    importada.loader = "custom".into();
    importada.meta = "1.19.2".into();
    let meta_de_la_primera = |ui: &MainWindow| {
        ui.global::<InstancesState>()
            .get_items()
            .row_data(0)
            .unwrap()
            .meta
            .to_string()
    };
    ctl.set_instances(vec![importada]);
    assert_eq!(meta_de_la_primera(&ui), "1.19.2 · Custom");
    ctl.set_language("es");
    assert_eq!(meta_de_la_primera(&ui), "1.19.2 · Personalizado");

    // 10. A recent has room for a Horizon nightly and what follows it: nothing is cut, so there
    //     is no tooltip.
    ctl.set_instances(mixta());
    ui.set_route(Route::Home);
    settle();
    let recent = by_id(&ui, "recent")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some("Skyblock técnico"))
        .expect("the third recent");
    let (p, size) = (recent.absolute_position(), recent.size());
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(p.x + size.width / 2.0, p.y + size.height / 2.0),
    });
    settle();
    assert!(!ui.global::<Tips>().get_shown());
    assert_eq!(
        labels(&ui, "recent-line")[2],
        "26.3 · nightly 2026-12-13 · hace 2 meses"
    );
    ui.hide().unwrap();
}
