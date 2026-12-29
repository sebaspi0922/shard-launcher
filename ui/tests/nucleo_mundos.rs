//! Worlds and screenshots against the real core (`lcore` in a temporary folder, no network):
//! real clicks and keyboard on the UI, the work in tokio (`CoreWorlds`, `CoreScreenshots`) and
//! the results coming back through `invoke_from_event_loop`. It checks what is left on disk
//! (`level.dat`, `datapacks/`, `screenshots/`).
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and
//! real time so the event loop runs.

mod comun;
use comun::*;

use std::path::Path;
use std::sync::Arc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use lcore::world::{Difficulty, GameMode};
use lcore::{Core, Options};
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::screenshots::{CoreScreenshots, Screenshots};
use shard_ui::worlds::{CoreWorlds, Worlds};
use shard_ui::{InstanceTab, MainWindow, ScreenshotsState, WorldsState, fixtures};
use slint::{ComponentHandle, Model};

const ID: &str = "survival-amigos";

fn button(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .last()
        .unwrap_or_else(|| panic!("no hay botón «{label}»"))
}

// --- minimal level.dat (uncompressed NBT, which the core also reads) ------

fn name(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn tag(out: &mut Vec<u8>, kind: u8, key: &str) {
    out.push(kind);
    name(out, key);
}

/// `{ Data: { LevelName, GameType, Difficulty, hardcore, allowCommands,
/// LastPlayed, Version: { Name } } }`.
fn level_dat(level_name: &str) -> Vec<u8> {
    let mut b = Vec::new();
    tag(&mut b, 10, "");
    tag(&mut b, 10, "Data");
    tag(&mut b, 8, "LevelName");
    name(&mut b, level_name);
    tag(&mut b, 3, "GameType");
    b.extend_from_slice(&0i32.to_be_bytes());
    tag(&mut b, 1, "Difficulty");
    b.push(2);
    tag(&mut b, 1, "hardcore");
    b.push(0);
    tag(&mut b, 1, "allowCommands");
    b.push(0);
    tag(&mut b, 4, "LastPlayed");
    b.extend_from_slice(&1_700_000_000_000i64.to_be_bytes());
    tag(&mut b, 10, "Version");
    tag(&mut b, 8, "Name");
    name(&mut b, "1.21.4");
    b.push(0);
    b.push(0);
    b.push(0);
    b
}

fn png(path: &Path, w: u32, h: u32) {
    image::RgbaImage::from_pixel(w, h, image::Rgba([40, 90, 160, 255]))
        .save(path)
        .unwrap();
}

/// A world whose folder was deleted in the file manager: deleting it in Shard takes it off the
/// list.
fn deleting_a_world_that_is_gone_takes_it_off_the_list(
    ui: &MainWindow,
    game: &Path,
    worlds: &Worlds,
) {
    let world = game.join("saves/Suelto");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), level_dat("Suelto")).unwrap();
    let count = |w: &slint::Weak<MainWindow>, n: usize| {
        w.unwrap().global::<WorldsState>().get_items().row_count() == n
    };
    worlds.load();
    let w = ui.as_weak();
    wait("the world", move || count(&w, 1));
    std::fs::remove_dir_all(&world).unwrap();
    ui.global::<WorldsState>().invoke_delete();
    let w = ui.as_weak();
    wait_hasta("the list without the world that is gone", 5, move || {
        count(&w, 0)
    });
}

/// Viewing in 3D a world that has nothing to show says why. It does not get to the browser.
fn a_world_that_can_not_be_seen_in_3d_says_why(ui: &MainWindow, game: &Path, worlds: &Worlds) {
    let world = game.join("saves/Viejo");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), level_dat("Viejo")).unwrap();
    worlds.load();
    let w = ui.as_weak();
    wait("the world", move || {
        w.unwrap().global::<WorldsState>().get_items().row_count() == 1
    });
    ui.global::<WorldsState>().invoke_view_3d();
    let w = ui.as_weak();
    wait("the reason", move || {
        let ui = w.unwrap();
        ui.get_toast_message().contains("1.13") && !ui.global::<WorldsState>().get_opening_3d()
    });
    std::fs::remove_dir_all(&world).unwrap();
}

/// The same with a screenshot.
fn deleting_a_screenshot_that_is_gone_takes_it_off_the_list(
    ui: &MainWindow,
    game: &Path,
    shots: &Screenshots,
) {
    let file = game.join("screenshots/suelta.png");
    png(&file, 64, 36);
    let count = |w: &slint::Weak<MainWindow>, n: usize| {
        let ui = w.unwrap();
        ui.global::<ScreenshotsState>().get_items().row_count() == n
    };
    shots.load();
    let w = ui.as_weak();
    wait("the screenshot", move || count(&w, 1));
    shots.view(0);
    std::fs::remove_file(&file).unwrap();
    ui.global::<ScreenshotsState>().invoke_delete();
    let w = ui.as_weak();
    wait_hasta(
        "the list without the screenshot that is gone",
        5,
        move || count(&w, 0),
    );
}

/// The instance goes to the trash while the deletion of one of its worlds waits for a backup: the
/// person has already deleted all of it, so there is nothing to say about the world.
fn a_world_of_an_instance_already_deleted_is_not_an_error(
    ui: &MainWindow,
    core: &Core,
    game: &Path,
    worlds: &Worlds,
) {
    let world = game.join("saves/Suelto");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), level_dat("Suelto")).unwrap();
    worlds.load();
    let w = ui.as_weak();
    wait("the world", move || {
        w.unwrap().global::<WorldsState>().get_items().row_count() == 1
    });
    // A backup of this instance is being made.
    let locks = core.paths().root().join("locks");
    std::fs::create_dir_all(&locks).unwrap();
    let turn = std::fs::File::create(locks.join(format!("backup-{ID}.lock"))).unwrap();
    turn.lock().unwrap();
    ui.global::<WorldsState>().invoke_delete();
    ui.global::<shard_ui::InstanceState>().invoke_delete();
    let w = ui.as_weak();
    wait("the instance in the trash", move || {
        w.unwrap().get_toast_message().contains("papelera")
    });
    let said = ui.get_toast_message();
    drop(turn);
    let (w, first) = (ui.as_weak(), said.clone());
    let later = std::time::Instant::now() + std::time::Duration::from_secs(2);
    wait("the answer of the world", move || {
        std::time::Instant::now() > later || w.unwrap().get_toast_message() != first
    });
    assert_eq!(
        (ui.get_toast_message(), ui.get_toast_error()),
        (said, false),
        "the notice after deleting the instance"
    );
}

#[test]
fn mundos_y_capturas_con_el_nucleo_real() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().join("datos")),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    rt.block_on(fixtures::seed(&core)).unwrap();
    let game = core.instance_game_dir(ID).unwrap();
    let world = game.join("saves/Mundo A");
    std::fs::create_dir_all(world.join("datapacks")).unwrap();
    std::fs::write(world.join("level.dat"), level_dat("Mundo A")).unwrap();
    std::fs::write(world.join("datapacks/a.zip"), b"zip").unwrap();
    std::fs::create_dir_all(game.join("screenshots")).unwrap();
    png(&game.join("screenshots/uno.png"), 1280, 720);
    let backend = Backend::new(core.clone(), rt.handle().clone());

    let ui = MainWindow::new().unwrap();
    // Add: the whole panel in view.
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1400.0));
    ui.set_animate_background(false);
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    let ctl = Controller::new(&ui, "es", Box::new(now), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let worlds = Worlds::new(
        &ui,
        &detail,
        Box::new(CoreWorlds(backend.clone())),
        Box::new(now),
    );
    let shots = Screenshots::new(
        &ui,
        &detail,
        Box::new(CoreScreenshots(backend.clone())),
        Box::new(|_| 0),
    );
    ui.show().unwrap();
    let list = |core: &Core| rt.block_on(core.list_worlds(ID)).unwrap();

    // Worlds: the list and the datapacks of the first one.
    detail.open(ID, Some(InstanceTab::Worlds));
    let s = ui.as_weak();
    wait("mundos", move || {
        s.unwrap().global::<WorldsState>().get_items().row_count() == 1
    });
    let s = ui.as_weak();
    wait("datapacks", move || {
        s.unwrap()
            .global::<WorldsState>()
            .get_datapacks()
            .row_count()
            == 1
    });
    let w = ui.global::<WorldsState>().get_items().row_data(0).unwrap();
    assert_eq!(
        (w.name.as_str(), w.mode, w.difficulty, w.version.as_str()),
        // The world and the instance are both 1.21.4: there is no version to say.
        ("Mundo A", 0, 2, "")
    );

    // Modo creativo y trucos: quedan en level.dat.
    click(&button(&ui, "Creativo"));
    let s = ui.as_weak();
    wait("modo", move || {
        s.unwrap()
            .global::<WorldsState>()
            .get_items()
            .row_data(0)
            .unwrap()
            .mode
            == 1
    });
    click(&button(&ui, "Fácil"));
    let s = ui.as_weak();
    wait("dificultad", move || {
        s.unwrap()
            .global::<WorldsState>()
            .get_items()
            .row_data(0)
            .unwrap()
            .difficulty
            == 1
    });
    click(&by_id(&ui, "switch")[1]);
    let s = ui.as_weak();
    wait("trucos", move || {
        s.unwrap()
            .global::<WorldsState>()
            .get_items()
            .row_data(0)
            .unwrap()
            .cheats
    });
    let w = &list(&core)[0];
    assert_eq!(
        (w.game_mode, w.difficulty, w.cheats),
        (Some(GameMode::Creative), Some(Difficulty::Easy), Some(true))
    );

    // Rename with the keyboard (the folder does not change).
    click(&by_id(&ui, "rename")[0]);
    let s = ui.as_weak();
    wait("diálogo", move || {
        s.unwrap().global::<WorldsState>().get_rename_open()
    });
    type_line(&ui, "Mundo nuevo");
    let s = ui.as_weak();
    wait("nombre", move || {
        s.unwrap()
            .global::<WorldsState>()
            .get_items()
            .row_data(0)
            .unwrap()
            .name
            == "Mundo nuevo"
    });
    assert_eq!(
        (list(&core)[0].name.as_str(), list(&core)[0].folder.as_str()),
        ("Mundo nuevo", "Mundo A")
    );

    // Disable and remove the datapack.
    let sw = ElementHandle::find_by_accessible_label(&ui, "a.zip")
        .find(|e| e.accessible_role() == Some(AccessibleRole::Switch))
        .unwrap();
    click(&sw);
    let s = ui.as_weak();
    wait("desactivado", move || {
        !s.unwrap()
            .global::<WorldsState>()
            .get_datapacks()
            .row_data(0)
            .is_some_and(|p| p.enabled)
    });
    assert!(world.join("datapacks/.disabled/a.zip").exists());
    click(
        &ElementHandle::find_by_accessible_label(&ui, "Quitar")
            .next()
            .unwrap(),
    );
    let s = ui.as_weak();
    wait("confirmación", move || {
        s.unwrap().global::<WorldsState>().get_remove_pack() == "a.zip"
    });
    click(&button(&ui, "Quitar"));
    let s = ui.as_weak();
    wait("sin datapacks", move || {
        s.unwrap()
            .global::<WorldsState>()
            .get_datapacks()
            .row_count()
            == 0
    });
    assert!(
        rt.block_on(core.list_datapacks(ID, "Mundo A"))
            .unwrap()
            .is_empty()
    );

    // Add: what «Añadir datapacks» does after the file picker.
    let zips = [dir.path().join("b.zip"), dir.path().join("c.txt")];
    std::fs::write(&zips[0], b"zip").unwrap();
    std::fs::write(&zips[1], b"no").unwrap();
    let r = rt.block_on(shard_ui::worlds::add_all(&core, ID, "Mundo A", &zips));
    assert!(r.is_err(), "c.txt no es un datapack");
    assert!(
        world.join("datapacks/b.zip").exists(),
        "b.zip se copia igual"
    );

    a_repeated_datapack_is_not_invalid_input(&rt, &core, &zips[0]);

    // Delete the world for good.
    click(&by_id(&ui, "delete-world")[0]);
    click(&button(&ui, "Borrar para siempre"));
    let s = ui.as_weak();
    wait("sin mundos", move || {
        s.unwrap().global::<WorldsState>().get_items().row_count() == 0
    });
    assert_eq!(ui.get_toast_message(), "Mundo «Mundo nuevo» borrado");
    assert!(!world.exists());

    // Screenshots: real thumbnail (600 wide) and viewer with the full image.
    detail.select_tab(InstanceTab::Screenshots);
    let s = ui.as_weak();
    wait("miniatura", move || {
        s.unwrap()
            .global::<ScreenshotsState>()
            .get_items()
            .row_data(0)
            .is_some_and(|i| i.image.size().width == 600)
    });
    #[cfg(target_os = "linux")]
    a_folder_that_nothing_opens_is_said(&ui, ctl.clone(), dir.path());
    click(&by_id(&ui, "shot")[0]);
    let s = ui.as_weak();
    wait("imagen completa", move || {
        s.unwrap()
            .global::<ScreenshotsState>()
            .get_viewer_image()
            .size()
            .width
            == 1280
    });
    click(&button(&ui, "Eliminar"));
    let s = ui.as_weak();
    wait("confirmación", move || {
        s.unwrap().global::<ScreenshotsState>().get_confirm_delete()
    });
    click(&button(&ui, "Eliminar"));
    let s = ui.as_weak();
    wait("sin capturas", move || {
        let ui = s.unwrap();
        let st = ui.global::<ScreenshotsState>();
        st.get_items().row_count() == 0 && !st.get_viewer_open()
    });
    assert!(!game.join("screenshots/uno.png").exists());

    deleting_a_screenshot_that_is_gone_takes_it_off_the_list(&ui, &game, &shots);
    detail.select_tab(InstanceTab::Worlds);
    a_world_that_can_not_be_seen_in_3d_says_why(&ui, &game, &worlds);
    deleting_a_world_that_is_gone_takes_it_off_the_list(&ui, &game, &worlds);
    a_world_of_an_instance_already_deleted_is_not_an_error(&ui, &core, &game, &worlds);
}

/// Without a file manager, or without xdg-open: the notice says where the folder is.
#[cfg(target_os = "linux")]
fn a_folder_that_nothing_opens_is_said(ui: &MainWindow, ctl: std::rc::Rc<Controller>, dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    shard_ui::backend::install(ctl);
    let bin = dir.join("bin");
    std::fs::create_dir(&bin).unwrap();
    // SAFETY: the only test of this process, and nothing else reads the variables here.
    unsafe { std::env::set_var("PATH", &bin) };
    let (program, opened) = (bin.join("xdg-open"), dir.join("opened"));
    let answer = |code: u8| {
        let script = format!(
            "#!/bin/sh\necho \"$1\" >> '{}'\nexit {code}\n",
            opened.display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let press = || {
        ui.set_toast_message("".into());
        ui.set_toast_error(false);
        click(&by_id(ui, "shots-folder")[0]);
    };
    let said = |what: &str| {
        let s = ui.as_weak();
        wait(what, move || {
            let ui = s.unwrap();
            ui.get_toast_error() && ui.get_toast_message().contains("screenshots")
        });
    };

    press();
    said("the notice without xdg-open");
    answer(3);
    press();
    said("the notice when xdg-open finds no program");
    answer(0);
    press();
    let list = opened.clone();
    wait("the folder opened", move || {
        std::fs::read_to_string(&list).is_ok_and(|t| t.lines().count() == 2)
    });
    let later = std::time::Instant::now() + std::time::Duration::from_millis(400);
    wait("a late notice", move || std::time::Instant::now() > later);
    assert_eq!(ui.get_toast_message(), "");
}

/// Adding a datapack the world already has: the notice does not say that some input is wrong.
fn a_repeated_datapack_is_not_invalid_input(rt: &tokio::runtime::Runtime, core: &Core, zip: &Path) {
    let e = rt
        .block_on(core.add_datapack(ID, "Mundo A", zip))
        .unwrap_err();
    assert!(e.to_string().contains("already exists"), "{e}");
    let f = shard_ui::errors::Failure::new("es", &e);
    assert_ne!(f.message, shard_ui::i18n::text("es", "errInvalidInput"));
}
