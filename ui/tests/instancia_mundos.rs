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
use lcore::world_viewer::WorldViewError;
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::screenshots::Screenshots;
use shard_ui::worlds::{VIEWER_TEXTS, ViewerFailure, Worlds};
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState, WorldsState, i18n};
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

/// The world in 3D opens in the browser with the texts of the window, one at a time and also with
/// the game open. What fails is said, and it can be asked for again.
fn a_world_is_seen_in_3d() {
    let a = app();
    worlds_loaded(&a);
    let st = a.ui.global::<WorldsState>();
    st.set_running(true);
    settle();
    let view = || {
        click(&by_id(&a.ui, "world-3d")[0]);
        settle();
        a.rec.take()
    };
    let asked = [format!("view-3d {ID} Mundo de verano es Mapa")];
    assert_eq!(view(), asked);
    assert!(st.get_opening_3d());
    let enabled = || by_id(&a.ui, "world-3d")[0].accessible_enabled();
    assert_eq!(enabled(), Some(false));
    assert!(view().is_empty(), "it was asked for twice");
    a.worlds.viewer_opened(Ok(()));
    settle();
    assert_eq!(toast(&a.ui), "");
    assert_eq!(enabled(), Some(true));

    for (failure, said) in [
        (
            ViewerFailure::World(WorldViewError::NoChunks),
            "Todavía no hay nada que ver",
        ),
        (
            ViewerFailure::World(WorldViewError::TooOld),
            "antes de Minecraft 1.13",
        ),
        (ViewerFailure::Browser, "No se pudo abrir el navegador"),
    ] {
        assert_eq!(view(), asked);
        a.worlds.viewer_opened(Err(failure));
        settle();
        assert!(toast(&a.ui).contains(said), "{}", toast(&a.ui));
        assert!(a.ui.get_toast_error());
    }

    // The page speaks the language that the window shows, also after changing it in Settings.
    for lang in i18n::LANGS {
        a.ctl.set_language(lang);
        settle();
        let map = i18n::text(lang, "worldViewerMap");
        assert_eq!(
            view(),
            [format!("view-3d {ID} Mundo de verano {lang} {map}")]
        );
        a.worlds.viewer_opened(Ok(()));
    }
    a.ctl.set_language("es");

    // There is nothing to show of a world that can't be read.
    let mut worlds = fixtures::worlds::sample_worlds();
    worlds[0].error = Some("cut".into());
    a.worlds.listed(ID, Ok(worlds));
    a.rec.take();
    settle();
    assert_eq!(enabled(), Some(false));
    assert!(view().is_empty());
}

/// The page of the world in 3D gets the texts that it uses, and no others.
fn the_page_in_3d_has_its_texts() {
    let page = concat!(env!("CARGO_MANIFEST_DIR"), "/../core/src/world_viewer/page");
    let mut used = std::collections::BTreeSet::new();
    for file in std::fs::read_dir(page).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        for (at, _) in text.match_indices("worldViewer") {
            let key: String = text[at..]
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            // Without more, it is the object that the tests of the drawing use.
            if key != "worldViewer" {
                used.insert(key);
            }
        }
    }
    let given: std::collections::BTreeSet<String> =
        VIEWER_TEXTS.iter().map(|key| key.to_string()).collect();
    assert_eq!(used, given);
    for lang in i18n::LANGS {
        for key in VIEWER_TEXTS {
            assert_ne!(i18n::text(lang, key), key, "{lang}");
        }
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

/// The viewer on the third screenshot, in a window of 1280 × 800.
fn viewer() -> App {
    let a = app();
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 800.0));
    open(&a, InstanceTab::Screenshots);
    a.shots
        .listed(ID, Ok(fixtures::screenshots::sample_screenshots()));
    settle();
    click(&by_id(&a.ui, "shot")[2]);
    assert!(a.ui.global::<ScreenshotsState>().get_viewer_open());
    a
}

/// Tab does not take the keyboard away from the viewer: the arrows and Esc still work.
fn the_viewer_keeps_the_keyboard_after_tab() {
    let a = viewer();
    let st = a.ui.global::<ScreenshotsState>();
    for _ in 0..3 {
        teclado::tab(&a.ui);
    }
    key(&a.ui, Key::RightArrow);
    settle();
    assert_eq!(st.get_viewer_index(), 3, "the arrow after Tab");
    teclado::esc(&a.ui);
    assert!(!st.get_viewer_open(), "Esc after Tab");
}

/// Tab goes through the buttons of the viewer and nothing behind it.
fn tab_stays_in_the_viewer() {
    let a = viewer();
    let stops: Vec<String> = teclado::recorrer_con_tab_focos(&a.ui, 40)
        .into_iter()
        .map(|f| f.id)
        .filter(|id| id != "viewer")
        .collect();
    assert_eq!(
        stops,
        [
            "viewer-open",
            "viewer-delete",
            "viewer-close",
            "viewer-prev",
            "viewer-next"
        ]
    );
}

/// The picture fills the space under the header, with the arrows at half its height.
fn the_viewer_shows_the_picture_large() {
    let a = viewer();
    let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(1920, 1080);
    a.shots.image_loaded(
        std::path::Path::new("/tmp/shard-test/screenshots/shot-2.png"),
        0,
        Some(px),
    );
    settle();
    let e = |id: &str| by_id(&a.ui, id).remove(0);
    let middle = |e: &ElementHandle| e.absolute_position().y + e.size().height / 2.0;
    let picture = e("viewer-image");
    let size = picture.size();
    assert!(
        size.height > 400.0,
        "the picture is {} x {} in a window of 1280 x 800",
        size.width,
        size.height
    );
    assert!((size.width / size.height - 16.0 / 9.0).abs() < 0.01);
    for id in ["viewer-prev", "viewer-next"] {
        let away = (middle(&e(id)) - middle(&picture)).abs();
        assert!(away < 4.0, "{id} is {away} px from the middle");
    }
}

/// The switch of a datapack keeps the focus after using it: Tab goes on from there.
fn a_datapack_switch_keeps_the_focus() {
    use comun::teclado;
    let a = app();
    worlds_loaded(&a);
    let mut packs = fixtures::worlds::sample_datapacks();
    let on_first = |f: &teclado::Foco| f.rol == "Switch" && f.etiqueta.contains(&packs[0].name);
    let before = teclado::tab_hasta(&a.ui, 80, on_first).expect("Tab reaches the switch");
    a.rec.take();
    teclado::espacio(&a.ui);
    let world = "Mundo de verano";
    let name = packs[0].name.clone();
    assert_eq!(
        a.rec.take(),
        [format!("set-datapack {ID} {world} {name} false")]
    );
    a.worlds.datapack_done(ID, world, Ok(()));
    packs[0].enabled = false;
    a.worlds.datapacks_listed(ID, world, Ok(packs));
    settle();
    let state = a.ui.global::<WorldsState>().get_datapacks();
    assert!(!state.row_data(0).unwrap().enabled);
    let after = teclado::focused(&a.ui);
    assert_eq!(after, Some(before), "the focus is lost");
}

/// A double click on a thumbnail opens that picture: the second one does not press the arrow of
/// the viewer that appears under the pointer.
fn a_double_click_on_a_thumbnail_opens_that_picture() {
    let a = viewer();
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    settle();
    let next = edges(&by_id(&a.ui, "viewer-next")[0]);
    teclado::esc(&a.ui);
    let (i, point) = by_id(&a.ui, "shot")
        .iter()
        .map(edges)
        .enumerate()
        .find_map(|(i, s)| shared_point(s, next).map(|p| (i, p)))
        .expect("a thumbnail under the arrow");
    double_click_at(&a.ui, point);
    let st = a.ui.global::<ScreenshotsState>();
    assert!(st.get_viewer_open());
    assert_eq!(st.get_viewer_index(), i as i32, "another picture");
}

/// Only that second click is ignored: one that goes to the arrow, far from the first, moves on.
fn a_quick_click_on_the_arrow_after_opening_a_picture_moves_on() {
    let a = viewer();
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    settle();
    let next = edges(&by_id(&a.ui, "viewer-next")[0]);
    let arrow = ((next[0] + next[2]) / 2.0, (next[1] + next[3]) / 2.0);
    teclado::esc(&a.ui);
    let (i, s) = by_id(&a.ui, "shot")
        .iter()
        .map(edges)
        .enumerate()
        .find(|(_, s)| arrow.0 > s[0] && arrow.0 < s[2] && arrow.1 > s[1] && arrow.1 < s[3])
        .expect("a thumbnail under the arrow");
    click_at(&a.ui, (s[0] + 20.0, s[1] + 20.0));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(350);
    let st = a.ui.global::<ScreenshotsState>();
    assert_eq!(st.get_viewer_index(), i as i32);
    click_at(&a.ui, arrow);
    settle();
    assert_eq!(
        st.get_viewer_index(),
        i as i32 + 1,
        "the click on the arrow was lost"
    );
}

/// The panel of a world with a damaged `level.dat` names that file and does not blame the disk.
fn a_damaged_level_dat_is_not_a_disk_error() {
    for lang in ["es", "en"] {
        let a = app_in(lang);
        open(&a, InstanceTab::Worlds);
        let mut w = fixtures::worlds::sample_worlds().remove(0);
        let why = lcore::notice::level_dat_no_data();
        w.error = Some(why.message.clone());
        w.error_notice = Some(why);
        a.worlds.listed(ID, Ok(vec![w]));
        settle();
        let shown = |key| {
            let text = i18n::text(lang, key);
            ElementHandle::find_by_accessible_label(&a.ui, &text).count()
        };
        assert_eq!(shown("errIo"), 0, "{lang}: it blames the disk");
        assert!(
            shown("worldUnreadable") >= 2,
            "{lang}: the row and the panel"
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
    a_world_is_seen_in_3d();
    the_page_in_3d_has_its_texts();
    mundos_modo_dificultad_hardcore_y_trucos();
    mundos_renombrar_y_borrar();
    a_world_being_deleted_says_so_and_is_deleted_once();
    pressing_the_open_tab_reads_the_worlds_again();
    a_world_that_was_not_deleted_is_said_on_any_page();
    mundos_datapacks();
    mundo_ilegible_en_el_idioma_de_la_interfaz();
    a_damaged_level_dat_is_not_a_disk_error();
    mundos_con_el_juego_abierto_y_estados();
    capturas_rejilla_y_visor();
    the_viewer_keeps_the_keyboard_after_tab();
    tab_stays_in_the_viewer();
    the_viewer_shows_the_picture_large();
    a_datapack_switch_keeps_the_focus();
    a_double_click_on_a_thumbnail_opens_that_picture();
    a_quick_click_on_the_arrow_after_opening_a_picture_moves_on();
}
