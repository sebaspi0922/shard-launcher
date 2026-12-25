//! Worlds and Screenshots: an open dialog is about the item it was opened for. If that item is
//! gone when a list or a deletion comes back, the dialog closes; it never passes to another one.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::click_y_settle as click;
use comun::*;

use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::Screenshots;
use shard_ui::worlds::Worlds;
use shard_ui::{InstanceTab, MainWindow, WorldsState};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";
const FIRST: &str = "Mundo de verano";

struct App {
    ui: MainWindow,
    worlds: Rc<Worlds>,
    shots: Rc<Screenshots>,
    rec: Recorder,
    _ctl: Rc<Controller>,
    _detail: Rc<InstanceDetail>,
}

fn app(tab: InstanceTab) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1400.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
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
    detail.open(ID, Some(tab));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    worlds.listed(ID, Ok(fixtures::worlds::sample_worlds()));
    worlds.datapacks_listed(ID, FIRST, Ok(fixtures::worlds::sample_datapacks()));
    settle();
    App {
        ui,
        worlds,
        shots,
        rec,
        _ctl: ctl,
        _detail: detail,
    }
}

fn button(ui: &MainWindow, label: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .last()
}

/// Presses the dialog's button if the dialog is still there, and returns what the core was
/// asked to change.
fn press(a: &App, dialog: &str, label: &str) -> Vec<String> {
    a.rec.take();
    if !by_id(&a.ui, dialog).is_empty() {
        click(&button(&a.ui, label).unwrap());
    }
    a.rec
        .take()
        .into_iter()
        .filter(|l| {
            ["delete-", "rename-", "remove-"]
                .iter()
                .any(|p| l.starts_with(p))
        })
        .collect()
}

/// Deleting a big world takes a while and it stays in the list: the person presses Delete again,
/// and the first deletion ends with that dialog open.
fn delete_pressed_twice() -> Vec<String> {
    let a = app(InstanceTab::Worlds);
    click(&by_id(&a.ui, "delete-world")[0]);
    let first = press(&a, "confirm-delete-world", "Borrar para siempre");
    assert_eq!(first, [format!("delete-world {ID} {FIRST} {FIRST}")]);
    click(&by_id(&a.ui, "delete-world")[0]);
    assert_eq!(by_id(&a.ui, "confirm-delete-world").len(), 1);
    a.worlds.deleted(ID, FIRST, FIRST, Ok(()));
    settle();
    press(&a, "confirm-delete-world", "Borrar para siempre")
}

/// The world was removed from outside and the list is read again with its dialog open.
fn delete_after_reload() -> Vec<String> {
    let a = app(InstanceTab::Worlds);
    click(&by_id(&a.ui, "delete-world")[0]);
    let rest = fixtures::worlds::sample_worlds()[1..].to_vec();
    a.worlds.listed(ID, Ok(rest));
    settle();
    press(&a, "confirm-delete-world", "Borrar para siempre")
}

fn rename_after_reload() -> Vec<String> {
    let a = app(InstanceTab::Worlds);
    click(&by_id(&a.ui, "rename")[0]);
    let rest = fixtures::worlds::sample_worlds()[1..].to_vec();
    a.worlds.listed(ID, Ok(rest));
    settle();
    press(&a, "dialog", "Guardar")
}

fn remove_pack_after_reload() -> Vec<String> {
    let a = app(InstanceTab::Worlds);
    click(&button_first(&a.ui, "Quitar"));
    assert_ne!(a.ui.global::<WorldsState>().get_remove_pack(), "");
    let rest = fixtures::worlds::sample_worlds()[1..].to_vec();
    a.worlds.listed(ID, Ok(rest));
    settle();
    press(&a, "confirm-remove-datapack", "Quitar")
}

fn button_first(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap()
}

fn screenshot_deleted_twice() -> Vec<String> {
    let a = app(InstanceTab::Screenshots);
    let shots = fixtures::screenshots::sample_screenshots();
    a.shots.listed(ID, Ok(shots.clone()));
    a.shots.view(0);
    settle();
    click(&button(&a.ui, "Eliminar").unwrap());
    let first = press(&a, "confirm-delete-shot", "Eliminar");
    assert_eq!(first, [format!("delete-screenshot {ID} {}", shots[0].file)]);
    click(&button(&a.ui, "Eliminar").unwrap());
    assert_eq!(by_id(&a.ui, "confirm-delete-shot").len(), 1);
    a.shots.deleted(ID, &shots[0].file, Ok(()));
    settle();
    press(&a, "confirm-delete-shot", "Eliminar")
}

#[test]
fn a_dialog_never_passes_to_another_item() {
    plataforma();
    let wrong: Vec<(&str, Vec<String>)> = [
        ("delete pressed twice", delete_pressed_twice()),
        ("delete, list read again", delete_after_reload()),
        ("rename, list read again", rename_after_reload()),
        ("remove pack, list read again", remove_pack_after_reload()),
        ("screenshot deleted twice", screenshot_deleted_twice()),
    ]
    .into_iter()
    .filter(|(_, asked)| !asked.is_empty())
    .collect();
    assert!(wrong.is_empty(), "asked for another item: {wrong:#?}");
}
