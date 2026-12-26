//! Interaction tests of the Mundos and Capturas tabs of the instance detail (fase 3): real
//! clicks and keyboard on the UI; what is requested from the core is recorded
//! (`fixtures::Recorder`) and the test delivers the results to the controller, as
//! `CoreWorlds`/`CoreScreenshots` would. Assertions are on what was requested from the core
//! and on the UI state.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::click_y_settle as click;
use comun::*;

use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::screenshots::Screenshots;
use shard_ui::worlds::Worlds;
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState, WorldsState};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, Model};

const ID: &str = "survival-amigos";

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    worlds: Rc<Worlds>,
    shots: Rc<Screenshots>,
    rec: Recorder,
}

fn app() -> App {
    app_in("es")
}

fn app_in(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    // Add: the whole world panel in view (the element search does not see what the Flickable
    // leaves out).
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1400.0));
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let worlds = Worlds::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    let shots = Screenshots::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    ui.show().unwrap();
    App {
        ui,
        ctl,
        detail,
        worlds,
        shots,
        rec,
    }
}

/// Instance detail on `tab`, with the full instance already loaded.
fn open(a: &App, tab: InstanceTab) {
    a.detail.open(ID, Some(tab));
    a.detail
        .loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    settle();
}

/// Button (or segment) with that accessible name.
fn button(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .last()
        .unwrap_or_else(|| panic!("no hay botón «{label}»"))
}

fn key(ui: &MainWindow, text: impl Into<slint::SharedString>) {
    let t = text.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: t });
}

fn fail(kind: &str, message: &str) -> Failure {
    Failure {
        kind: kind.into(),
        cause: None,
        message: message.into(),
        detail: format!("{kind}: algo"),
    }
}

fn toast(ui: &MainWindow) -> String {
    ui.get_toast_message().to_string()
}

/// Worlds loaded with the sample data and the datapacks of the first one.
fn worlds_loaded(a: &App) {
    open(a, InstanceTab::Worlds);
    assert_eq!(
        a.rec.take(),
        [format!("load-instance {ID}"), format!("worlds {ID}")]
    );
    let st = a.ui.global::<WorldsState>();
    assert!(st.get_loading());
    a.worlds.listed(ID, Ok(fixtures::worlds::sample_worlds()));
    assert_eq!(a.rec.take(), [format!("datapacks {ID} Mundo de verano")]);
    a.worlds.datapacks_listed(
        ID,
        "Mundo de verano",
        Ok(fixtures::worlds::sample_datapacks()),
    );
    settle();
}

fn mundos_lista_y_seleccion() {
    let a = app();
    worlds_loaded(&a);
    let st = a.ui.global::<WorldsState>();
    assert!(!st.get_loading());
    assert_eq!(by_id(&a.ui, "world").len(), 3);
    assert_eq!(st.get_selected(), 0);
    assert_eq!(by_id(&a.ui, "datapack").len(), 3);
    // Card: mode · difficulty and how long ago · size.
    let w = st.get_items().row_data(2).unwrap();
    assert_eq!(
        (w.mode, w.difficulty, w.hardcore, w.size.as_str()),
        (0, 3, true, "311 MB")
    );

    // Choosing another world requests its datapacks and changes the panel.
    click(&by_id(&a.ui, "world")[1]);
    assert_eq!(st.get_selected(), 1);
    assert_eq!(a.rec.take(), [format!("datapacks {ID} Creativo-pruebas")]);
    assert!(st.get_datapacks_loading());
    a.worlds
        .datapacks_listed(ID, "Creativo-pruebas", Ok(vec![]));
    settle();
    assert_eq!(by_id(&a.ui, "datapacks-empty").len(), 1);
    // An old response (from another world) is not mixed in.
    a.worlds.datapacks_listed(
        ID,
        "Mundo de verano",
        Ok(fixtures::worlds::sample_datapacks()),
    );
    settle();
    assert_eq!(by_id(&a.ui, "datapack").len(), 0);

    // When returning to the tab it reloads and keeps the selected one.
    a.detail.select_tab(InstanceTab::Content);
    a.detail.select_tab(InstanceTab::Worlds);
    assert_eq!(a.rec.take(), [format!("worlds {ID}")]);
    a.worlds.listed(ID, Ok(fixtures::worlds::sample_worlds()));
    assert_eq!(st.get_selected(), 1);
    a.rec.take();

    // Open the world folder.
    click(&by_id(&a.ui, "world-folder")[0]);
    let game_dir = fixtures::detail::sample_detail(ID).unwrap().game_dir;
    let world_dir = game_dir.join("saves").join("Creativo-pruebas");
    assert_eq!(
        a.rec.take(),
        [format!("open-folder {}", world_dir.display())]
    );
}

/// Each world says in its row how it is played, and in the detail only what is not already in view.
fn mundos_lo_que_dice_cada_uno() {
    let a = app();
    worlds_loaded(&a);
    let labels = |id: &str| -> Vec<String> {
        by_id(&a.ui, id)
            .iter()
            .map(|e| e.accessible_label().unwrap_or_default().to_string())
            .collect()
    };
    assert_eq!(
        labels("txt-world-mode"),
        [
            "Supervivencia · Normal",
            "Creativo · Pacífica",
            "Supervivencia · Difícil · Hardcore"
        ]
    );
    for (i, line) in [
        &[] as &[&str],
        &["Carpeta: Creativo-pruebas"],
        &["Guardado con 1.21.1"],
    ]
    .into_iter()
    .enumerate()
    {
        click(&by_id(&a.ui, "world")[i]);
        assert_eq!(labels("txt-world-line"), line);
    }
}

fn mundos_modo_dificultad_hardcore_y_trucos() {
    let a = app();
    worlds_loaded(&a);
    let st = a.ui.global::<WorldsState>();
    a.rec.take();

    click(&button(&a.ui, "Creativo"));
    assert_eq!(
        a.rec.take(),
        [format!(
            "update-world {ID} Mundo de verano WorldPatch {{ game_mode: Some(Creative), difficulty: None, hardcore: None, allow_commands: None }}"
        )]
    );
    // The core saves it: the new world replaces the previous one.
    let mut w = fixtures::worlds::sample_worlds().remove(0);
    w.game_mode = Some(lcore::world::GameMode::Creative);
    a.worlds.changed(ID, Ok(w));
    settle();
    assert_eq!(st.get_items().row_data(0).unwrap().mode, 1);

    click(&button(&a.ui, "Difícil"));
    assert!(a.rec.take()[0].contains("difficulty: Some(Hard)"));
    // The core fails: notice, and the segment goes back to «Normal».
    a.worlds.changed(
        ID,
        Err(fail("game_already_running", "El juego ya está abierto")),
    );
    settle();
    assert_eq!(toast(&a.ui), "El juego ya está abierto");
    assert_eq!(button(&a.ui, "Normal").accessible_checked(), Some(true));
    assert_eq!(button(&a.ui, "Difícil").accessible_checked(), Some(false));

    let switches = by_id(&a.ui, "switch");
    click(&switches[0]);
    assert!(a.rec.take()[0].contains("hardcore: Some(true)"));
    click(&switches[1]);
    assert!(a.rec.take()[0].contains("allow_commands: Some(true)"));
    // No good response yet: when it fails, the switch turns off.
    a.worlds.changed(ID, Err(fail("io", "Error de disco")));
    settle();
    assert_eq!(by_id(&a.ui, "switch")[1].accessible_checked(), Some(false));
}

fn mundos_renombrar_y_borrar() {
    let a = app();
    worlds_loaded(&a);
    let st = a.ui.global::<WorldsState>();
    a.rec.take();

    // Rename: the name comes typed and selected; it is replaced when typing. Empty cannot be
    // saved.
    click(&by_id(&a.ui, "rename")[0]);
    assert!(st.get_rename_open());
    for _ in 0..1 {
        key(&a.ui, Key::Backspace);
    }
    settle();
    click(&button(&a.ui, "Guardar"));
    assert!(st.get_rename_open(), "vacío no se guarda");
    type_text(&a.ui, "  Verano 2  ");
    key(&a.ui, "\n");
    settle();
    assert!(!st.get_rename_open());
    assert_eq!(
        a.rec.take(),
        [format!("rename-world {ID} Mundo de verano Verano 2")]
    );
    let mut w = fixtures::worlds::sample_worlds().remove(0);
    w.name = "Verano 2".into();
    a.worlds.changed(ID, Ok(w));
    settle();
    assert_eq!(st.get_items().row_data(0).unwrap().name, "Verano 2");

    // «Cancelar» no renombra.
    click(&by_id(&a.ui, "rename")[0]);
    click(&button(&a.ui, "Cancelar"));
    assert!(!st.get_rename_open());
    assert!(a.rec.take().is_empty());

    // Delete with confirmation: notice, and the next one stays selected.
    click(&by_id(&a.ui, "delete-world")[0]);
    assert_eq!(by_id(&a.ui, "confirm-delete-world").len(), 1);
    click(&button(&a.ui, "Cancelar"));
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "delete-world")[0]);
    click(&button(&a.ui, "Borrar para siempre"));
    assert_eq!(
        a.rec.take(),
        [format!("delete-world {ID} Mundo de verano Verano 2")]
    );
    a.worlds.deleted(ID, "Mundo de verano", "Verano 2", Ok(()));
    settle();
    assert_eq!(toast(&a.ui), "Mundo «Verano 2» borrado");
    assert_eq!(st.get_items().row_count(), 2);
    assert_eq!(
        st.get_items().row_data(0).unwrap().folder,
        "Creativo-pruebas"
    );
    assert_eq!(a.rec.take(), [format!("datapacks {ID} Creativo-pruebas")]);

    // An error when deleting removes nothing.
    click(&by_id(&a.ui, "delete-world")[0]);
    click(&button(&a.ui, "Borrar para siempre"));
    a.rec.take();
    a.worlds.deleted(
        ID,
        "Creativo-pruebas",
        "Creativo de pruebas",
        Err(fail("io", "Error de disco")),
    );
    settle();
    assert_eq!(toast(&a.ui), "Error de disco");
    assert_eq!(st.get_items().row_count(), 2);
}

/// Deleting a world waits for the backup under way, which can take minutes. Meanwhile the page is
/// not as if nothing had been asked for, and asking again does not delete it twice: the second one
/// would end in an error, with the world already deleted.
fn a_world_being_deleted_says_so_and_is_deleted_once() {
    let a = app();
    worlds_loaded(&a);
    // Out of the way: what is under the pointer changes on its own.
    let paint = || {
        a.ui.window().dispatch_event(WindowEvent::PointerExited);
        settle();
        a.ui.window().take_snapshot().expect("snapshot")
    };
    let delete = || {
        // The button can be off meanwhile.
        click(&by_id(&a.ui, "delete-world")[0]);
        if a.ui.global::<WorldsState>().get_delete_open() {
            click(&button(&a.ui, "Borrar para siempre"));
        }
        a.rec.take()
    };
    let before = paint();
    assert!(
        before.as_bytes() == paint().as_bytes(),
        "the page changes on its own"
    );
    assert_eq!(
        delete(),
        [format!("delete-world {ID} Mundo de verano Mundo de verano")]
    );
    let mut wrong = Vec::new();
    if before.as_bytes() == paint().as_bytes() {
        wrong.push("nothing on the page says that it is being deleted".to_owned());
    }
    let again = delete();
    if !again.is_empty() {
        wrong.push(format!("asked for again: {again:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // If it fails it can be asked for again.
    let failed = Err(fail("io", "No se pudo borrar"));
    a.worlds
        .deleted(ID, "Mundo de verano", "Mundo de verano", failed);
    a.worlds.listed(ID, Ok(fixtures::worlds::sample_worlds()));
    settle();
    a.rec.take();
    assert_eq!(delete().len(), 1);
}

/// A world made in another program is not in the list: pressing the open tab reads it again.
fn pressing_the_open_tab_reads_the_worlds_again() {
    let a = app();
    worlds_loaded(&a);
    a.rec.take();
    let tab = ElementHandle::find_by_accessible_label(&a.ui, "Mundos")
        .find(|e| e.accessible_role() == Some(AccessibleRole::Tab))
        .expect("the Worlds tab");
    click(&tab);
    let asked = a.rec.take();
    assert!(asked.contains(&format!("worlds {ID}")), "{asked:?}");
}

/// Deleting a world can wait for a backup, and by then the person may be on another page: a failure
/// is said there too, with the world it is about.
fn a_world_that_was_not_deleted_is_said_on_any_page() {
    let disk = lcore::Error::Io {
        path: "x".into(),
        source: std::io::Error::other("x"),
    };
    let running = lcore::Error::InstanceRunning(ID.into());
    let cases = [
        (&disk, "No se pudo leer o escribir en el disco."),
        // Not "this instance": it is not the one in view.
        (
            &running,
            "El juego está abierto: ciérralo para editar el mundo.",
        ),
    ];
    for (error, reason) in cases {
        for on_another in [false, true] {
            let a = app();
            worlds_loaded(&a);
            click(&by_id(&a.ui, "delete-world")[0]);
            click(&button(&a.ui, "Borrar para siempre"));
            a.detail.close();
            if on_another {
                a.detail.open("vanilla-puro", Some(InstanceTab::Worlds));
            }
            settle();
            let failure = Err(Failure::new("es", error));
            a.worlds
                .deleted(ID, "Mundo de verano", "Mundo de verano", failure);
            settle();
            assert_eq!(
                (toast(&a.ui), a.ui.get_toast_error()),
                (
                    format!("El mundo «Mundo de verano» no se borró. {reason}"),
                    true
                ),
                "another instance: {on_another}"
            );
        }
    }
}

fn mundos_datapacks() {
    let a = app();
    worlds_loaded(&a);
    a.rec.take();
    let rows = by_id(&a.ui, "datapack");
    assert_eq!(rows.len(), 3);

    // Enable the disabled one: it is requested and the list is read again.
    let switch = |name: &str| {
        ElementHandle::find_by_accessible_label(&a.ui, name)
            .find(|e| e.accessible_role() == Some(AccessibleRole::Switch))
            .unwrap()
    };
    let sw = switch("sin-phantoms.zip");
    assert_eq!(sw.accessible_checked(), Some(false));
    click(&sw);
    assert_eq!(
        a.rec.take(),
        [format!(
            "set-datapack {ID} Mundo de verano sin-phantoms.zip true"
        )]
    );
    a.worlds
        .datapack_done(ID, "Mundo de verano", Err(fail("io", "Error de disco")));
    assert_eq!(toast(&a.ui), "Error de disco");
    assert_eq!(a.rec.take(), [format!("datapacks {ID} Mundo de verano")]);
    a.worlds.datapacks_listed(
        ID,
        "Mundo de verano",
        Ok(fixtures::worlds::sample_datapacks()),
    );
    settle();
    assert_eq!(
        switch("sin-phantoms.zip").accessible_checked(),
        Some(false),
        "vuelve a como está en disco"
    );

    // Remove with confirmation.
    let remove = ElementHandle::find_by_accessible_label(&a.ui, "Quitar")
        .next()
        .unwrap();
    click(&remove);
    assert_eq!(
        a.ui.global::<WorldsState>().get_remove_pack(),
        "Terralith_1.21_v2.5.8.zip"
    );
    click(&button(&a.ui, "Quitar"));
    assert_eq!(
        a.rec.take(),
        [format!(
            "remove-datapack {ID} Mundo de verano Terralith_1.21_v2.5.8.zip"
        )]
    );
    assert_eq!(a.ui.global::<WorldsState>().get_remove_pack(), "");

    // Add opens the file picker (in the core).
    click(&by_id(&a.ui, "add-datapacks")[0]);
    assert_eq!(
        a.rec.take(),
        [format!("add-datapacks {ID} Mundo de verano")]
    );
}

fn mundos_con_el_juego_abierto_y_estados() {
    let a = app();
    worlds_loaded(&a);
    let st = a.ui.global::<WorldsState>();
    a.rec.take();
    a.ctl.set_phase(ID, Phase::Running);
    settle();
    assert!(st.get_running());
    assert_eq!(by_id(&a.ui, "running-note").len(), 1);
    // Nothing can be edited.
    click(&button(&a.ui, "Creativo"));
    click(&by_id(&a.ui, "rename")[0]);
    click(&by_id(&a.ui, "switch")[0]);
    click(&by_id(&a.ui, "delete-world")[0]);
    click(&by_id(&a.ui, "add-datapacks")[0]);
    assert!(a.rec.take().is_empty());
    assert!(!st.get_rename_open() && !st.get_delete_open());
    // When the game closes, the list is read again.
    a.ctl.set_phase(ID, Phase::Idle);
    assert!(!st.get_running());
    assert_eq!(a.rec.take(), [format!("worlds {ID}")]);

    // No worlds: empty state; with an error and no data: the error.
    a.worlds.listed(ID, Ok(vec![]));
    settle();
    assert_eq!(by_id(&a.ui, "empty").len(), 1);
    a.detail.select_tab(InstanceTab::Worlds);
    a.worlds.listed(ID, Err(fail("io", "Error de disco")));
    settle();
    assert_eq!(by_id(&a.ui, "worlds-error").len(), 1);

    // Another instance: the results of the previous one are not mixed.
    a.detail.open("vanilla-puro", Some(InstanceTab::Worlds));
    a.worlds.listed(ID, Ok(fixtures::worlds::sample_worlds()));
    assert_eq!(st.get_items().row_count(), 0);
}

fn capturas_rejilla_y_visor() {
    let a = app();
    open(&a, InstanceTab::Screenshots);
    assert_eq!(
        a.rec.take(),
        [format!("load-instance {ID}"), format!("screenshots {ID}")]
    );
    let st = a.ui.global::<ScreenshotsState>();
    a.shots
        .listed(ID, Ok(fixtures::screenshots::sample_screenshots()));
    settle();
    // The nine thumbnails are requested (600 wide).
    let asked = a.rec.take();
    assert_eq!(asked.len(), 9);
    assert_eq!(asked[0], "image /tmp/shard-test/screenshots/shot-0.png 600");
    assert_eq!(by_id(&a.ui, "shot").len(), 9);
    let first = st.get_items().row_data(0).unwrap();
    assert_eq!(first.caption, "11 oct 2026 13:30");
    assert_eq!(
        st.get_items().row_data(7).unwrap().caption,
        "6 oct 2026 0:30"
    );
    // Meanwhile, the landscape at the cell size.
    assert_eq!(first.image.size().width, 274);
    // A thumbnail arrives: it replaces the landscape.
    let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(600, 375);
    a.shots.image_loaded(
        std::path::Path::new("/tmp/shard-test/screenshots/shot-0.png"),
        600,
        Some(px),
    );
    assert_eq!(st.get_items().row_data(0).unwrap().image.size().width, 600);

    // Abrir la carpeta.
    click(&by_id(&a.ui, "shots-folder")[0]);
    let game_dir = fixtures::detail::sample_detail(ID).unwrap().game_dir;
    let screenshots_dir = game_dir.join("screenshots");
    assert_eq!(
        a.rec.take(),
        [format!("open {}", screenshots_dir.display())]
    );

    // Viewer: click on the third, arrows, limits and Escape.
    click(&by_id(&a.ui, "shot")[2]);
    assert!(st.get_viewer_open());
    assert_eq!(st.get_viewer_index(), 2);
    assert_eq!(
        a.rec.take(),
        ["image /tmp/shard-test/screenshots/shot-2.png 0"]
    );
    key(&a.ui, Key::RightArrow);
    settle();
    assert_eq!(st.get_viewer_index(), 3);
    key(&a.ui, Key::LeftArrow);
    key(&a.ui, Key::LeftArrow);
    key(&a.ui, Key::LeftArrow);
    key(&a.ui, Key::LeftArrow);
    settle();
    assert_eq!(st.get_viewer_index(), 0);
    assert_eq!(button(&a.ui, "Anterior").accessible_enabled(), Some(false));
    click(&button(&a.ui, "Siguiente"));
    assert_eq!(st.get_viewer_index(), 1);
    a.rec.take();
    // The full image of another screenshot (it arrived late) is not set.
    let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(1920, 1080);
    a.shots.image_loaded(
        std::path::Path::new("/tmp/shard-test/screenshots/shot-3.png"),
        0,
        Some(px.clone()),
    );
    assert_eq!(st.get_viewer_image().size().width, 0);
    a.shots.image_loaded(
        std::path::Path::new("/tmp/shard-test/screenshots/shot-1.png"),
        0,
        Some(px),
    );
    assert_eq!(st.get_viewer_image().size().width, 1920);
    click(&button(&a.ui, "Abrir con el visor del sistema"));
    assert_eq!(
        a.rec.take(),
        ["open /tmp/shard-test/screenshots/shot-1.png"]
    );
    key(&a.ui, Key::Escape);
    settle();
    assert!(!st.get_viewer_open());

    // Delete from the viewer: confirmation, and it moves to the next one.
    click(&by_id(&a.ui, "shot")[8]);
    a.rec.take();
    click(&button(&a.ui, "Eliminar"));
    assert!(st.get_confirm_delete());
    click(&button(&a.ui, "Cancelar"));
    assert!(a.rec.take().is_empty());
    assert!(st.get_viewer_open());
    click(&button(&a.ui, "Eliminar"));
    click(&button(&a.ui, "Eliminar"));
    assert_eq!(
        a.rec.take(),
        [format!("delete-screenshot {ID} 2026-10-03_18.08.21.png")]
    );
    a.shots.deleted(ID, "2026-10-03_18.08.21.png", Ok(()));
    settle();
    assert_eq!(st.get_items().row_count(), 8);
    assert!(st.get_viewer_open());
    assert_eq!(st.get_viewer_index(), 7, "la última pasa a la anterior");
    // The keyboard goes back to the viewer after the confirmation.
    key(&a.ui, Key::LeftArrow);
    settle();
    assert_eq!(st.get_viewer_index(), 6);
    // An error removes nothing.
    a.shots.deleted(
        ID,
        "2026-10-04_18.07.21.png",
        Err(fail("io", "Error de disco")),
    );
    assert_eq!(toast(&a.ui), "Error de disco");
    assert_eq!(st.get_items().row_count(), 8);

    // If the only one is deleted, the viewer closes.
    a.shots.listed(
        ID,
        Ok(fixtures::screenshots::sample_screenshots()[..1].to_vec()),
    );
    settle();
    a.shots.view(0);
    a.shots.deleted(ID, "2026-10-11_18.00.21.png", Ok(()));
    settle();
    assert!(!st.get_viewer_open());
    assert_eq!(by_id(&a.ui, "empty").len(), 1);
}

/// A world whose `level.dat` cannot be read shows the reason in the interface language (the
/// core gives it in English with a `kind`), and its row does not say that nobody played it.
fn mundo_ilegible_en_el_idioma_de_la_interfaz() {
    for (lang, esperado) in [
        ("es", "level.dat está incompleto: le falta la sección Data"),
        ("en", "level.dat has no Data compound"),
    ] {
        let a = app_in(lang);
        open(&a, InstanceTab::Worlds);
        a.rec.take();
        let mut w = fixtures::worlds::sample_worlds().remove(0);
        let why = lcore::notice::level_dat_no_data();
        w.error = Some(why.message.clone());
        w.error_notice = Some(why);
        w.last_played_ms = None;
        a.worlds.listed(ID, Ok(vec![w]));
        settle();
        let item =
            a.ui.global::<WorldsState>()
                .get_items()
                .row_data(0)
                .unwrap();
        assert_eq!(item.error, esperado, "{lang}");
        assert!(!item.size.is_empty());
        assert!(
            ElementHandle::find_by_accessible_label(&a.ui, &item.size)
                .next()
                .is_some(),
            "{lang}: the row of an unreadable world only gives its size"
        );
    }
}

#[test]
fn mundos_y_capturas() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    mundos_lista_y_seleccion();
    mundos_lo_que_dice_cada_uno();
    mundos_modo_dificultad_hardcore_y_trucos();
    mundos_renombrar_y_borrar();
    a_world_being_deleted_says_so_and_is_deleted_once();
    pressing_the_open_tab_reads_the_worlds_again();
    a_world_that_was_not_deleted_is_said_on_any_page();
    mundos_datapacks();
    mundo_ilegible_en_el_idioma_de_la_interfaz();
    mundos_con_el_juego_abierto_y_estados();
    capturas_rejilla_y_visor();
}
