//! Interaction tests of the detail's Content tab (phase 3): real clicks and keyboard; what
//! is requested from the core is recorded (`fixtures::Recorder`) and the test delivers the
//! results to the controller, as `CoreContent` would. Assertions about what was requested
//! and about the UI.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::*;
use comun::{all_by_label as by_label, click_y_settle as click};

use std::rc::Rc;

use i_slint_backend_testing::AccessibleRole;
use shard_ui::change_version::{ChangeVersion, Current};
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder, inst_content as fx};
use shard_ui::inst_content::InstContent;
use shard_ui::instance::InstanceDetail;
use shard_ui::{InstContentState, InstanceTab, LoadState, MainWindow, Tips};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model};

const ID: &str = "survival-amigos";

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    content: Rc<InstContent>,
    rec: Recorder,
}

/// Detail of «Survival con amigos» on the Content tab, with what was requested on opening
/// already checked and not delivered.
fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Content));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    settle();
    assert_eq!(
        rec.take(),
        [
            format!("load-instance {ID}"),
            format!("content-list {ID}"),
            format!("content-updates {ID}"),
            format!("content-icons {ID}")
        ]
    );
    App {
        ui,
        ctl,
        detail,
        content,
        rec,
    }
}

/// With everything from the fake bridge delivered.
fn loaded(lang: &str) -> App {
    let a = app(lang);
    fx::deliver(&a.content, ID);
    settle();
    // It requested the images of the 8 known icons (the unknown one has none).
    let asked = a.rec.take();
    assert_eq!(asked.len(), 8, "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|s| s.starts_with("content-icon https://cdn.modrinth.com/data/test/"))
    );
    a
}

fn key(ui: &MainWindow, text: &str) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: text.into() });
    settle();
}

fn type_text(ui: &MainWindow, text: &str) {
    for ch in text.chars() {
        key(ui, &ch.to_string());
    }
}

fn st(a: &App) -> InstContentState<'_> {
    a.ui.global::<InstContentState>()
}

/// Names of the visible rows (in order).
fn names(a: &App) -> Vec<String> {
    st(a)
        .get_rows()
        .iter()
        .map(|r| r.name.to_string())
        .collect()
}

/// What the status line says when there is nothing to update («» = there is).
fn status(a: &App) -> String {
    by_id(&a.ui, "content-status")
        .first()
        .and_then(|e| e.accessible_label())
        .unwrap_or_default()
        .to_string()
}

fn toast(a: &App) -> String {
    a.ui.get_toast_message().to_string()
}

fn failure(kind: &str, message: &str) -> Failure {
    Failure {
        kind: kind.into(),
        cause: None,
        message: message.into(),
        detail: format!("{kind}: detalle"),
    }
}

fn carga_lista_iconos_y_avisos() {
    let a = app("es");
    // While the list arrives: spinner, no rows or notices.
    assert_eq!(st(&a).get_load(), LoadState::Loading);
    assert_eq!(by_id(&a.ui, "content-loading").len(), 1);
    assert!(by_id(&a.ui, "banner").is_empty());
    assert_eq!(status(&a), "Buscando actualizaciones…");
    // Looking for updates: the refresh button is busy.
    assert!(st(&a).get_updates_loading());
    click(&by_label(&a.ui, "Buscar actualizaciones")[0]);
    assert!(a.rec.take().is_empty(), "ocupado: no repite la consulta");

    fx::deliver(&a.content, ID);
    settle();
    a.rec.take();
    // Everything but datapacks; counters per type.
    assert_eq!(names(&a).len(), 9);
    let counts: Vec<i32> = st(&a).get_filters().iter().map(|p| p.count).collect();
    assert_eq!(counts, [9, 7, 1, 1]);
    assert_eq!(by_id(&a.ui, "filter").len(), 4);
    // Two notices: 2 updates and 1 unknown file.
    let banners = by_id(&a.ui, "banner");
    assert_eq!(banners.len(), 2);
    assert_eq!(
        banners[0].accessible_label().unwrap(),
        "2 actualizaciones disponibles"
    );
    assert_eq!(
        banners[1].accessible_label().unwrap(),
        "1 archivo de origen desconocido"
    );
    assert_eq!(status(&a), "");
    // Project icons where there are any; the unknown one, that of its type.
    let rows: Vec<_> = st(&a).get_rows().iter().collect();
    assert!(rows.iter().filter(|r| !r.unknown).all(|r| r.has_icon));
    let unknown = rows.iter().find(|r| r.unknown).unwrap();
    assert!(!unknown.has_icon);
    assert_eq!(unknown.name, "mi-mod-casero.jar");
    assert_eq!(unknown.details, "48 KB");
    // The source only when it is not the usual one here (Modrinth).
    assert_eq!(rows[0].details, "0.119.2+1.21.4 · 2,2 MB");
    assert_eq!(rows[4].details, "6.0.0 · 5,9 MB · CurseForge");
    // Only Sodium and Fresh Animations have a new version.
    let with_update: Vec<_> = rows
        .iter()
        .filter(|r| !r.update.is_empty())
        .map(|r| (r.name.to_string(), r.update.to_string()))
        .collect();
    assert_eq!(
        with_update,
        [
            ("Sodium".into(), "0.6.14+mc1.21.4".into()),
            ("Fresh Animations".into(), "1.9.4".into())
        ]
    );

    // The button leaves out the `+mc1.21.4` that the installed one already says; its name and
    // its tooltip do not.
    assert_eq!(rows[1].update_label, "0.6.14");
    assert_eq!(by_label(&a.ui, "Actualizar a 0.6.14+mc1.21.4").len(), 1);

    // Refresh: updates and icons again (the list does not).
    click(&by_label(&a.ui, "Buscar actualizaciones")[0]);
    assert_eq!(
        a.rec.take(),
        [
            format!("content-updates {ID}"),
            format!("content-icons {ID}")
        ]
    );
    assert!(st(&a).get_updates_loading());
    // The old count stays until the answer.
    assert_eq!(by_id(&a.ui, "banner").len(), 2);
    // An error when searching: the line says it (no toast).
    a.content
        .updates_loaded(ID, Err(failure("network", "Sin conexión")));
    settle();
    assert!(!st(&a).get_updates_loading());
    assert_eq!(by_id(&a.ui, "banner").len(), 1);
    assert_eq!(status(&a), "No se pudieron buscar actualizaciones");
    assert_eq!(toast(&a), "");
    // Nothing new. JourneyMap comes from CurseForge, where Shard does not look.
    a.content.updates_loaded(ID, Ok(vec![]));
    settle();
    assert_eq!(status(&a), "Sin actualizaciones en Modrinth");
    let mut items = fx::sample_content();
    items.retain(|c| c.source != "curseforge");
    a.content.listed(ID, Ok(items));
    settle();
    assert_eq!(status(&a), "Sin actualizaciones");
}

/// The answer about the updates arrives with the pointer already over the list: the rows stay
/// where they were, and so do the buttons of the line, away from the switches.
fn la_linea_no_mueve_la_lista() {
    let a = app("es");
    a.content.listed(ID, Ok(fx::sample_content()));
    settle();
    let top = || by_id(&a.ui, "content-list")[0].absolute_position().y;
    let span = |id: &str| {
        let e = &by_id(&a.ui, id)[0];
        let x = e.absolute_position().x;
        (x, x + e.size().width)
    };
    let start = top();
    let switches = span("content-switch").0;
    let identify = span("identify-play");
    assert!(identify.1 < switches, "{identify:?}, switches {switches}");

    a.content.updates_loaded(ID, Ok(fx::sample_updates()));
    settle();
    assert_eq!(top(), start, "with updates");
    // A click meant for «Identificar» does not land on «Actualizar todo».
    let update = span("update-all-play");
    assert!(
        update.1 <= identify.0 || identify.1 <= update.0,
        "{update:?} over {identify:?}"
    );
    for id in ["update-all-play", "identify-play"] {
        assert!(span(id).1 < switches, "{id}: {:?}", span(id));
    }
    // While it works, the button keeps its place.
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert!(st(&a).get_updating_all());
    assert_eq!(span("update-all-play"), update);

    a.content.updates_loaded(ID, Ok(vec![]));
    settle();
    assert_eq!(top(), start, "without updates");
    a.content
        .updates_loaded(ID, Err(failure("network", "Sin conexión")));
    settle();
    assert_eq!(top(), start, "after an error");
}

/// «Quitar filtros»: the type and the text go, everything is back and the cursor is in the
/// search field. With the keyboard: a click leaves the focus where it was, in the field.
fn sin_coincidencias_se_quitan_los_filtros() {
    let a = loaded("es");
    click(&by_label(&a.ui, "Shaders")[0]);
    click(&by_id(&a.ui, "content-search")[0]);
    type_text(&a.ui, "zz");
    assert!(names(&a).is_empty());
    assert_eq!(by_id(&a.ui, "content-no-matches").len(), 1);
    teclado::tab_hasta(&a.ui, 10, |f| f.etiqueta == "Quitar filtros")
        .expect("Tab reaches «Quitar filtros»");
    teclado::enter(&a.ui);
    assert_eq!(names(&a).len(), 9);
    assert_eq!(st(&a).get_filter(), "all");
    let search = &by_id(&a.ui, "content-search")[0];
    assert_eq!(search.accessible_value().unwrap_or_default(), "");
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.id).as_deref(),
        Some("content-search")
    );
    assert!(a.rec.take().is_empty(), "no file is touched");
}

fn filtros_texto_y_anadir() {
    let a = loaded("es");
    // «Mods» pill.
    click(&by_label(&a.ui, "Mods")[0]);
    assert_eq!(st(&a).get_filter(), "mod");
    assert_eq!(names(&a).len(), 7);
    // «Añadir» with a filter searches that type.
    click(&by_label(&a.ui, "Shaders")[0]);
    assert_eq!(names(&a), ["Complementary Shaders - Reimagined"]);
    click(&by_label(&a.ui, "Añadir")[0]);
    assert_eq!(a.rec.take(), [format!("content-browse {ID} shader")]);
    // Text: in the project or the file, case-insensitive.
    click(&by_label(&a.ui, "Todo")[0]);
    click(&by_id(&a.ui, "content-search")[0]);
    type_text(&a.ui, "FAB");
    assert_eq!(
        names(&a),
        [
            "Fabric API",
            "Sodium",
            "Iris Shaders",
            "Lithium",
            "AppleSkin"
        ]
    );
    type_text(&a.ui, "ric-api");
    assert_eq!(names(&a), ["Fabric API"]);
    // Nothing matches: it says so, which is not the same as having nothing.
    type_text(&a.ui, "zz");
    assert!(names(&a).is_empty());
    assert_eq!(by_id(&a.ui, "content-no-matches").len(), 1);
    assert!(by_id(&a.ui, "content-empty").is_empty());
    // With «Todo», «Añadir» searches mods.
    click(&by_label(&a.ui, "Añadir")[0]);
    assert_eq!(a.rec.take(), [format!("content-browse {ID} mod")]);

    // Another tab and back: new state (no filter or text) and data requested again, like
    // Flutter.
    a.detail.select_tab(InstanceTab::Worlds);
    a.detail.select_tab(InstanceTab::Content);
    settle();
    assert_eq!(st(&a).get_filter(), "all");
    assert_eq!(
        a.rec.take(),
        [
            format!("content-list {ID}"),
            format!("content-updates {ID}"),
            format!("content-icons {ID}")
        ]
    );
    assert_eq!(st(&a).get_load(), LoadState::Loading);
    // A result from another instance does not get mixed in.
    a.content.listed("vanilla-puro", Ok(vec![]));
    assert_eq!(st(&a).get_load(), LoadState::Loading);
    fx::deliver(&a.content, ID);
    settle();
    assert_eq!(names(&a).len(), 9);
}

/// Pressing the tab that is already open does not leave a text in the box that the list ignores.
fn pressing_the_open_tab_keeps_box_and_list_together() {
    let a = loaded("es");
    click(&by_id(&a.ui, "content-search")[0]);
    type_text(&a.ui, "sodium");
    assert_eq!(names(&a), ["Sodium"]);
    let tab = by_label(&a.ui, "Contenido")
        .into_iter()
        .find(|e| e.accessible_role() == Some(AccessibleRole::Tab))
        .expect("the Content tab");
    click(&tab);
    fx::deliver(&a.content, ID);
    settle();
    let text = by_id(&a.ui, "content-search")[0]
        .accessible_value()
        .unwrap_or_default();
    let expected = if text.is_empty() { 9 } else { 1 };
    assert_eq!(names(&a).len(), expected, "the box says «{text}»");
}

/// The file is not in the row: it is in the tooltip of the name and in the description. What
/// can be identified says so in its own text.
fn archivo_en_el_globo_y_origen_desconocido() {
    let a = loaded("es");
    let name = &by_id(&a.ui, "txt-content-name")[0];
    let (p, s) = (name.absolute_position(), name.size());
    a.ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0),
    });
    settle();
    slint::platform::update_timers_and_animations();
    let tips = a.ui.global::<Tips>();
    assert!(tips.get_shown());
    assert_eq!(tips.get_text(), "fabric-api-0.119.2+1.21.4.jar");
    assert_eq!(
        by_id(&a.ui, "content-row")[0]
            .accessible_description()
            .unwrap(),
        "fabric-api-0.119.2+1.21.4.jar"
    );

    assert!(by_id(&a.ui, "txt-content-unknown").is_empty());
    click(&by_id(&a.ui, "content-search")[0]);
    type_text(&a.ui, "casero");
    let unknown = by_id(&a.ui, "txt-content-unknown");
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0].accessible_label().unwrap(), "Origen desconocido");
}

fn activar_desactivar_con_vuelta_atras() {
    let a = loaded("es");
    // AppleSkin is disabled: the row says so to screen readers, with its file.
    let description = || {
        by_id(&a.ui, "content-row")[0]
            .accessible_description()
            .unwrap()
    };
    click(&by_id(&a.ui, "content-search")[0]);
    type_text(&a.ui, "apple");
    let row = st(&a).get_rows().row_data(0).unwrap();
    assert!(!row.enabled);
    assert_eq!(
        description(),
        "Desactivado · appleskin-fabric-mc1.21.4-3.0.6.jar"
    );
    let sw = &by_id(&a.ui, "content-switch")[0];
    assert_eq!(sw.accessible_checked(), Some(false));
    // The switch is named like its mod, on or off: «Disable, on» would say the opposite.
    assert_eq!(sw.accessible_label().unwrap(), row.name);
    click(sw);
    assert_eq!(sw.accessible_label().unwrap(), row.name);
    let key = "mod/appleskin-fabric-mc1.21.4-3.0.6.jar";
    assert_eq!(a.rec.take(), [format!("content-enable {ID} {key} true")]);
    // Right away, without waiting for the core.
    assert!(st(&a).get_rows().row_data(0).unwrap().enabled);
    assert_eq!(description(), "appleskin-fabric-mc1.21.4-3.0.6.jar");
    // The core fails: it goes back (the switch too) and shows a notice.
    a.content.enabled_set(
        ID,
        key,
        true,
        Err(failure("io", "No se pudo leer o escribir un archivo.")),
    );
    settle();
    assert!(!st(&a).get_rows().row_data(0).unwrap().enabled);
    assert_eq!(
        by_id(&a.ui, "content-switch")[0].accessible_checked(),
        Some(false)
    );
    assert_eq!(toast(&a), "No se pudo leer o escribir un archivo.");
    assert!(a.ui.get_toast_error());
    // The disk is also read: the file may have been renamed before the failure.
    assert_eq!(a.rec.take(), [format!("content-list {ID}")]);
    // On success there is no notice and it stays as requested.
    click(&by_id(&a.ui, "content-switch")[0]);
    a.rec.take();
    a.ui.set_toast_message("".into());
    a.content.enabled_set(ID, key, true, Ok(()));
    settle();
    assert!(st(&a).get_rows().row_data(0).unwrap().enabled);
    assert_eq!(toast(&a), "");
}

fn quitar_con_confirmacion() {
    let a = loaded("es");
    // Cuarta fila: Lithium.
    click(&by_id(&a.ui, "content-remove")[3]);
    assert_eq!(st(&a).get_remove_name(), "Lithium");
    assert!(!by_label(&a.ui, "¿Quitar «Lithium»?").is_empty());
    // Escape closes without removing.
    key(&a.ui, "\u{1b}");
    assert!(by_id(&a.ui, "confirm-remove").is_empty());
    // «Cancelar» tampoco quita.
    click(&by_id(&a.ui, "content-remove")[3]);
    click(&by_label(&a.ui, "Cancelar")[0]);
    assert!(by_id(&a.ui, "confirm-remove").is_empty());
    assert!(a.rec.take().is_empty());
    // «Quitar» in the dialog (the last one with that label: those of the rows come earlier).
    click(&by_id(&a.ui, "content-remove")[3]);
    let dialog_btn = by_label(&a.ui, "Quitar").into_iter().last().unwrap();
    click(&dialog_btn);
    assert!(by_id(&a.ui, "confirm-remove").is_empty());
    assert_eq!(
        a.rec.take(),
        [format!(
            "content-remove {ID} mod/lithium-fabric-0.14.7+mc1.21.4.jar Lithium"
        )]
    );
    a.content.removed(ID, "Lithium", Ok(()));
    settle();
    assert_eq!(toast(&a), "«Lithium» quitado");
    assert_eq!(a.rec.take(), [format!("content-list {ID}")]);
    // Error: red notice and the disk is read (the core deletes the file and then writes the
    // index: it may fail with the file already deleted).
    a.content.removed(
        ID,
        "Lithium",
        Err(failure("io", "No se pudo leer o escribir un archivo.")),
    );
    settle();
    assert!(a.ui.get_toast_error());
    assert_eq!(a.rec.take(), [format!("content-list {ID}")]);
}

/// The new version of a removed file goes with it: neither the notice nor «Actualizar todo»
/// count it.
fn removing_a_mod_takes_its_update_away() {
    let a = loaded("es");
    let sodium = "mod/sodium-fabric-0.6.13+mc1.21.4.jar";
    let left: Vec<_> = fx::sample_updates()
        .into_iter()
        .filter(|u| u.key() == sodium)
        .collect();
    assert_eq!(left.len(), 1);
    a.content.updates_loaded(ID, Ok(left.clone()));
    settle();
    assert_eq!(st(&a).get_updates_count(), 1);
    // The second row is Sodium.
    click(&by_id(&a.ui, "content-remove")[1]);
    let accept = by_label(&a.ui, "Quitar").into_iter().last().unwrap();
    click(&accept);
    assert_eq!(
        a.rec.take(),
        [format!("content-remove {ID} {sodium} Sodium")]
    );
    a.content.removed(ID, "Sodium", Ok(()));
    a.content.listed(
        ID,
        Ok(fx::sample_content()
            .into_iter()
            .filter(|c| c.key() != sodium)
            .collect()),
    );
    a.rec.take();
    // The same with a check that started before removing it and answers now.
    a.content.updates_loaded(ID, Ok(left));
    settle();
    assert!(!names(&a).contains(&"Sodium".to_owned()));
    let count = st(&a).get_updates_count();
    if let Some(b) = by_id(&a.ui, "update-all-play").first() {
        click(b);
    }
    assert_eq!((count, a.rec.take()), (0, Vec::new()));
}

fn actualizar_uno_y_todos() {
    let a = loaded("es");
    // New version: Sodium and Fresh Animations (this one, out of view).
    assert_eq!(st(&a).get_rows().row_data(7).unwrap().update, "1.9.4");
    let btn = &by_label(&a.ui, "Actualizar a 0.6.14+mc1.21.4")[0];
    click(btn);
    let key = "mod/sodium-fabric-0.6.13+mc1.21.4.jar";
    assert_eq!(a.rec.take(), [format!("content-update {ID} {key} Sodium")]);
    assert!(st(&a).get_rows().row_data(1).unwrap().updating);
    // Busy: another click does not repeat.
    click(&by_label(&a.ui, "Actualizar a 0.6.14+mc1.21.4")[0]);
    assert!(a.rec.take().is_empty());
    a.content
        .updated(ID, key, "Sodium", Ok(Some(("0.6.14+mc1.21.4".into(), 0))));
    settle();
    assert_eq!(toast(&a), "Sodium actualizado a 0.6.14+mc1.21.4");
    assert!(!st(&a).get_rows().row_data(1).unwrap().updating);
    // Recarga lista, actualizaciones e iconos.
    assert_eq!(
        a.rec.take(),
        [
            format!("content-list {ID}"),
            format!("content-updates {ID}"),
            format!("content-icons {ID}")
        ]
    );
    a.content.updates_loaded(ID, Ok(fx::sample_updates()));
    settle();

    // «Actualizar todo»: all that there are, at once.
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert_eq!(
        a.rec.take(),
        [format!(
            "content-update-all {ID} {key},resourcepack/FreshAnimations_v1.9.3.zip"
        )]
    );
    assert!(st(&a).get_updating_all());
    assert!(st(&a).get_rows().iter().all(|r| r.updating));
    // Meanwhile, the button is off and does nothing.
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert!(a.rec.take().is_empty());
    a.content.updated_all(ID, 2, 0, 0);
    settle();
    assert_eq!(toast(&a), "2 archivos actualizados");
    assert!(!a.ui.get_toast_error());
    assert!(!st(&a).get_updating_all());
    a.rec.take();
    // A library that the new version needs and has no version for this instance.
    a.content.updated_all(ID, 2, 0, 1);
    settle();
    assert_eq!(
        toast(&a),
        "2 archivos actualizados. 1 mod falta, está desactivado o no es compatible"
    );
    assert!(a.ui.get_toast_error());
    a.rec.take();
    a.content.updated_all(ID, 1, 1, 0);
    settle();
    assert_eq!(toast(&a), "1 actualizado, 1 con error");
    assert!(a.ui.get_toast_error());

    // Without the backup of before nothing is updated: the notice gives the reason.
    a.content.updates_loaded(ID, Ok(fx::sample_updates()));
    settle();
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert!(st(&a).get_updating_all());
    a.content
        .update_all_failed(ID, 2, &failure("io", "No queda espacio en el disco"));
    settle();
    assert_eq!(toast(&a), "No queda espacio en el disco");
    assert!(a.ui.get_toast_error());
    assert!(!st(&a).get_updating_all());
}

/// «Actualizar todo» takes as long as the backup and the downloads: looking at another tab
/// meanwhile and coming back neither hides that it is running nor lets it start twice.
fn actualizar_todo_sigue_al_cambiar_de_pestana() {
    let a = loaded("es");
    click(&by_id(&a.ui, "update-all-play")[0]);
    let asked = a.rec.take();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].starts_with("content-update-all "), "{asked:?}");

    a.detail.select_tab(InstanceTab::Worlds);
    settle();
    a.detail.select_tab(InstanceTab::Content);
    fx::deliver(&a.content, ID);
    settle();
    a.rec.take();
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert!(a.rec.take().is_empty(), "a second update was started");
    assert!(st(&a).get_updating_all());

    // The result of another instance does not end this one.
    a.content.updated_all("create-aeronautica", 1, 0, 0);
    settle();
    assert!(st(&a).get_updating_all());
    a.content.updated_all(ID, 2, 0, 0);
    settle();
    assert!(!st(&a).get_updating_all());
}

fn identificar_desconocidos() {
    let a = loaded("es");
    click(&by_id(&a.ui, "identify-play")[0]);
    assert_eq!(a.rec.take(), [format!("content-identify {ID}")]);
    assert!(st(&a).get_identifying());
    click(&by_id(&a.ui, "identify-play")[0]);
    assert!(a.rec.take().is_empty());
    a.content.identified(ID, Ok((1, 1)));
    settle();
    assert_eq!(toast(&a), "Reconocidos: 1. Sin reconocer: 1.");
    assert!(!st(&a).get_identifying());
    assert_eq!(
        a.rec.take(),
        [
            format!("content-list {ID}"),
            format!("content-updates {ID}"),
            format!("content-icons {ID}")
        ]
    );
    // Core error: notice with its text.
    click(&by_id(&a.ui, "identify-play")[0]);
    a.content
        .identified(ID, Err(failure("offline", "Sin conexión")));
    settle();
    assert_eq!(toast(&a), "Sin conexión");
    assert!(a.ui.get_toast_error());
}

/// Identifying reads every file and asks Modrinth: like the updates, it is still running after
/// looking at another tab, and the result of another instance does not end it.
fn identify_stays_running_after_changing_tab() {
    let a = loaded("es");
    click(&by_id(&a.ui, "identify-play")[0]);
    assert_eq!(a.rec.take(), [format!("content-identify {ID}")]);

    a.detail.select_tab(InstanceTab::Worlds);
    settle();
    a.detail.select_tab(InstanceTab::Content);
    fx::deliver(&a.content, ID);
    settle();
    a.rec.take();
    click(&by_id(&a.ui, "identify-play")[0]);
    assert!(a.rec.take().is_empty(), "a second pass was started");
    assert!(st(&a).get_identifying());

    a.content.identified("create-aeronautica", Ok((1, 0)));
    settle();
    assert!(st(&a).get_identifying());
    a.content.identified(ID, Ok((1, 1)));
    settle();
    assert!(!st(&a).get_identifying());
}

fn vacio_error_e_ingles() {
    // Empty: state with «Explorar contenido», which searches mods.
    let a = app("es");
    a.content.listed(ID, Ok(vec![]));
    a.content.updates_loaded(ID, Ok(vec![]));
    settle();
    assert_eq!(by_id(&a.ui, "content-empty").len(), 1);
    assert!(by_id(&a.ui, "banner").is_empty());
    assert_eq!(status(&a), "", "nothing to update: no line");
    click(&by_label(&a.ui, "Explorar contenido")[0]);
    assert_eq!(a.rec.take(), [format!("content-browse {ID} mod")]);
    // That «Añadir» opens Content for the instance is checked by
    // `contenido_anadir_con_destino.rs` (there is no Content screen here).

    // Datapacks are listed in Mundos, but they are updated from here.
    let a = app("es");
    let mut pack = fx::sample_content().remove(0);
    pack.kind = "datapack".into();
    pack.file = "terralith-2.5.8.zip".into();
    a.content.listed(ID, Ok(vec![pack]));
    let mut update = fx::sample_updates().remove(0);
    update.kind = "datapack".into();
    update.file = "terralith-2.5.8.zip".into();
    a.content.updates_loaded(ID, Ok(vec![update]));
    settle();
    assert_eq!(by_id(&a.ui, "content-empty").len(), 1);
    assert_eq!(
        by_id(&a.ui, "banner")[0].accessible_label().unwrap(),
        "1 actualización disponible"
    );
    assert_eq!(by_id(&a.ui, "content-refresh").len(), 1);
    a.rec.take();
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert_eq!(
        a.rec.take(),
        [format!(
            "content-update-all {ID} datapack/terralith-2.5.8.zip"
        )]
    );

    // Error when reading: the note with its text and its detail.
    let a = app("es");
    a.content.listed(
        ID,
        Err(failure(
            "instance_not_found",
            "No se encontró la instancia.",
        )),
    );
    settle();
    assert_eq!(st(&a).get_load(), LoadState::Failed);
    assert!(!by_label(&a.ui, "No se encontró la instancia.").is_empty());
    assert_eq!(by_id(&a.ui, "content-error").len(), 1);
    assert_eq!(st(&a).get_error_detail(), "instance_not_found: detalle");

    // English: ARB texts in en.
    let a = loaded("en");
    assert_eq!(
        by_id(&a.ui, "banner")[0].accessible_label().unwrap(),
        "2 updates available"
    );
    assert!(!by_label(&a.ui, "Resource packs").is_empty());
    a.content.updated_all(ID, 1, 0, 0);
    settle();
    assert_eq!(toast(&a), "1 file updated");
}

/// A dialog gives the keyboard back when it closes: after «Cancel» to the button that opened it,
/// and after removing the file, whose button is gone, to somewhere in the list. Without it the
/// next Tab starts again at the rail.
fn the_keyboard_goes_back_to_the_list_after_a_dialog() {
    use comun::teclado;
    let a = loaded("es");
    let on_remove = |f: &teclado::Foco| f.etiqueta == "Quitar";
    teclado::tab_hasta(&a.ui, 80, on_remove).expect("Tab reaches «Quitar» of a row");
    let mut lost = Vec::new();

    // The file whose button has the focus, to come back to the same one.
    teclado::enter(&a.ui);
    let name = st(&a).get_remove_name();
    assert!(!name.is_empty(), "Enter asks before removing");
    teclado::esc(&a.ui);
    assert!(by_id(&a.ui, "confirm-remove").is_empty());
    let after = teclado::focused(&a.ui);
    if !after.as_ref().is_some_and(on_remove) {
        lost.push(format!("cancelled: {after:?}"));
        teclado::tab_hasta(&a.ui, 80, on_remove).expect("Tab reaches «Quitar» again");
    }

    teclado::enter(&a.ui);
    assert_eq!(st(&a).get_remove_name(), name, "the same row");
    let on_button =
        |f: &teclado::Foco| f.rol == "Button" && f.etiqueta == "Quitar" && f.ancho > 60.0;
    teclado::tab_hasta(&a.ui, 5, on_button).expect("Tab reaches «Quitar» of the dialog");
    a.rec.take();
    teclado::enter(&a.ui);
    let asked = a.rec.take();
    assert!(
        asked.len() == 1 && asked[0].starts_with("content-remove "),
        "{asked:?}"
    );
    a.content.removed(ID, &name, Ok(()));
    let mut left = fx::sample_content();
    left.retain(|c| !asked[0].contains(&c.file));
    a.content.listed(ID, Ok(left));
    settle();
    teclado::tab(&a.ui);
    let next = teclado::focused(&a.ui).expect("Tab goes somewhere");
    if next.etiqueta == "Instancias" {
        lost.push("removed: the next Tab starts at the rail".into());
    }
    assert!(lost.is_empty(), "the focus is lost: {lost:#?}");
}

/// What is being updated is not turned off or removed at the same time; the other rows are.
fn a_file_being_updated_is_left_alone() {
    let a = loaded("es");
    let on = |id: &str| -> Vec<bool> {
        by_id(&a.ui, id)
            .iter()
            .map(|b| b.accessible_enabled().unwrap())
            .collect()
    };
    let in_view = on("content-remove").len();
    let without = |names: &[&str]| -> Vec<bool> {
        let rows = st(&a).get_rows();
        // Only the ones in view are in the accessibility tree.
        rows.iter()
            .take(in_view)
            .map(|r| !names.contains(&&*r.name))
            .collect()
    };
    click(&by_label(&a.ui, "Actualizar a 0.6.14+mc1.21.4")[0]);
    assert_eq!(on("content-switch"), without(&["Sodium"]));
    assert_eq!(on("content-remove"), without(&["Sodium"]));
    a.content.updated(
        ID,
        "mod/sodium-fabric-0.6.13+mc1.21.4.jar",
        "Sodium",
        Ok(None),
    );
    settle();
    assert_eq!(on("content-switch"), vec![true; in_view]);
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert_eq!(
        on("content-switch"),
        without(&["Sodium", "Fresh Animations"])
    );
}

/// Vanilla loads no mods: its empty tab does not say to add them as if it did.
fn a_vanilla_instance_is_not_told_to_add_mods() {
    let a = app("es");
    let general = shard_ui::i18n::text("es", "contentEmptyBody");
    for (id, takes_mods) in [(ID, true), ("vanilla-puro", false)] {
        a.detail.open(id, Some(InstanceTab::Content));
        a.detail
            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
        a.content.listed(id, Ok(vec![]));
        settle();
        assert_eq!(by_id(&a.ui, "content-empty").len(), 1, "{id}");
        assert_eq!(!by_label(&a.ui, &general).is_empty(), takes_mods, "{id}");
    }
}

/// In Java the shaders need a mod that loads them, such as Iris: the empty tab of a Vanilla
/// instance names them, if it does, together with the loader.
fn a_vanilla_instance_is_not_told_to_add_shaders() {
    for lang in ["es", "en"] {
        let a = app(lang);
        a.detail.open("vanilla-puro", Some(InstanceTab::Content));
        let detail = fixtures::detail::sample_detail("vanilla-puro").unwrap();
        a.detail.loaded("vanilla-puro", Ok(detail));
        a.content.listed("vanilla-puro", Ok(vec![]));
        settle();
        let text = shard_ui::i18n::text(lang, "contentEmptyBodyVanilla");
        assert!(!by_label(&a.ui, &text).is_empty(), "{lang}: not shown");
        for sentence in text.split(". ") {
            assert!(
                !sentence.contains("shader") || sentence.contains("loader"),
                "{lang}: {sentence}"
            );
        }
    }
}

/// The connection failed for a moment: the button that looks for icons again asks for the one
/// that did not come.
fn an_icon_that_failed_is_asked_for_again_in_the_tab() {
    let a = loaded("es");
    let url = "https://cdn.test/review.png";
    let icons = || vec![("mod/a.jar".to_owned(), url.to_owned())];
    a.content.icons_loaded(ID, icons());
    a.content.icon_loaded(url, None);
    a.rec.take();
    // The answer to «Buscar actualizaciones», which asks for the icons too.
    a.content.icons_loaded(ID, icons());
    assert_eq!(a.rec.take(), [format!("content-icon {url}")]);
}

/// «Actualizar todo» with one file already on its way: it takes the others, and that one is not
/// asked for twice.
fn update_all_skips_the_file_already_being_updated() {
    let a = loaded("es");
    click(&by_label(&a.ui, "Actualizar a 0.6.14+mc1.21.4")[0]);
    let key = "mod/sodium-fabric-0.6.13+mc1.21.4.jar";
    assert_eq!(a.rec.take(), [format!("content-update {ID} {key} Sodium")]);
    click(&by_id(&a.ui, "update-all-play")[0]);
    assert_eq!(
        a.rec.take(),
        [format!(
            "content-update-all {ID} resourcepack/FreshAnimations_v1.9.3.zip"
        )],
        "Sodium is already being updated"
    );

    // With nothing else to update there is nothing to ask for.
    let a = loaded("es");
    let mut only = fx::sample_updates();
    only.truncate(1);
    a.content.updates_loaded(ID, Ok(only));
    settle();
    click(&by_label(&a.ui, "Actualizar a 0.6.14+mc1.21.4")[0]);
    assert_eq!(a.rec.take(), [format!("content-update {ID} {key} Sodium")]);
    if let Some(all) = by_id(&a.ui, "update-all-play").first() {
        click(all);
    }
    assert!(a.rec.take().is_empty(), "Sodium is already being updated");
}

/// With every update already on its way, «Actualizar todo» has nothing to do: it cannot be pressed.
fn update_all_is_not_offered_when_everything_is_being_updated() {
    let a = loaded("es");
    let mut only = fx::sample_updates();
    only.truncate(1);
    a.content.updates_loaded(ID, Ok(only));
    settle();
    let enabled = || by_id(&a.ui, "update-all-play")[0].accessible_enabled();
    assert_eq!(enabled(), Some(true));
    click(&by_label(&a.ui, "Actualizar a 0.6.14+mc1.21.4")[0]);
    assert_eq!(
        enabled(),
        Some(false),
        "«Actualizar todo» can be pressed and does nothing"
    );
}

/// Turning a file off and on repaints its row, and only that: the line between it and the row
/// above stays, also in a window whose scale is not a whole number.
///
/// A snapshot always paints the whole window. This paints like the app does: on top of the
/// previous frame, and only what changed.
fn the_line_over_a_row_survives_its_switch((width, height): (usize, usize)) {
    use i_slint_core::renderer::RendererSealed;
    use slint::platform::software_renderer::{RepaintBufferType, SoftwareRenderer};

    let a = loaded("es");
    a.ui.window()
        .set_size(slint::PhysicalSize::new(width as u32, height as u32));
    a.ctl.appearance.resized(width as f32, height as f32);
    settle();
    let scale = a.ui.window().scale_factor();
    assert_ne!(scale.fract(), 0.0);

    let adapter = i_slint_core::window::WindowInner::from_pub(a.ui.window()).window_adapter();
    let screen = SoftwareRenderer::new_with_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
    screen.set_window_adapter(&adapter);
    let mut frame = vec![slint::Rgb8Pixel::default(); width * height];
    screen.render(&mut frame, width);

    let rows = by_id(&a.ui, "content-row");
    let list = &by_id(&a.ui, "content-list")[0];
    let (left, right) = (
        list.absolute_position().x,
        list.absolute_position().x + list.size().width,
    );
    let bottom = list.absolute_position().y + list.size().height;
    // Asked for without the pointer: its hover would repaint the row too.
    let mut broken = Vec::new();
    for (i, shown) in rows.iter().enumerate().skip(1) {
        let top = shown.absolute_position().y;
        if top + 68.0 > bottom {
            break;
        }
        let row = st(&a).get_rows().row_data(i).unwrap();
        st(&a).invoke_set_enabled(row.key.clone(), !row.enabled);
        for _ in 0..30 {
            i_slint_backend_testing::testing_backend::mock_elapsed_time(16);
            screen.render(&mut frame, width);
        }
        assert_ne!(st(&a).get_rows().row_data(i).unwrap().enabled, row.enabled);

        screen.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
        let mut whole = vec![slint::Rgb8Pixel::default(); width * height];
        screen.render(&mut whole, width);
        screen.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);

        // The line is the last pixel or two over the row.
        let y = (top * scale).round() as usize;
        let columns = (left * scale) as usize..(right * scale) as usize;
        let wrong = (y - 2..=y)
            .flat_map(|y| columns.clone().map(move |x| y * width + x))
            .filter(|&p| frame[p] != whole[p])
            .count();
        if wrong > 0 {
            broken.push((row.name.to_string(), wrong));
        }
        frame = whole;
    }
    assert!(
        broken.is_empty(),
        "{width}x{height}: pixels missing from the line over these rows: {broken:?}"
    );
}

/// One updated and some failed: the count of the updated ones has its singular.
fn one_updated_and_one_failed_is_singular() {
    for (lang, ok, want) in [
        ("es", 1, "1 actualizado, 1 con error"),
        ("es", 2, "2 actualizados, 1 con error"),
        ("en", 1, "1 updated, 1 failed"),
    ] {
        let a = loaded(lang);
        a.content.updated_all(ID, ok, 1, 0);
        settle();
        assert_eq!(toast(&a), want, "{lang}");
    }
}

/// «Cambiar versión» with this tab open: what was new for the old Minecraft is not what is new
/// for the other one, so it is looked for again.
fn cambiar_version_busca_otra_vez() {
    let a = loaded("es");
    let change = ChangeVersion::new(&a.ui, a.detail.clone(), Box::new(a.rec.clone()));
    // Everything is up to date for the Minecraft it has.
    a.content.updates_loaded(ID, Ok(vec![]));
    settle();
    let mut d = fixtures::detail::sample_detail(ID).unwrap();
    change.open(Current::from_detail(&d));
    a.rec.take();
    change.done(change.attempt(), Ok(("1.21.5".into(), "fabric".into())));
    settle();
    assert_eq!(a.rec.take(), [format!("load-instance {ID}")]);
    d.instance.game.mc = "1.21.5".into();
    a.detail.loaded(ID, Ok(d.clone()));
    settle();
    let checked = [
        format!("content-updates {ID}"),
        format!("content-icons {ID}"),
    ];
    assert_eq!(a.rec.take(), checked);
    // What was found for the old version is not offered while it looks.
    a.content.updates_loaded(ID, Ok(fx::sample_updates()));
    assert_eq!(st(&a).get_updates_count(), 2);
    d.instance.game.mc = "1.21.6".into();
    a.detail.loaded(ID, Ok(d.clone()));
    settle();
    assert_eq!(a.rec.take(), checked);
    assert_eq!(st(&a).get_updates_count(), 0);
    // Read again with the same version (its settings were saved): nothing to look for.
    a.detail.loaded(ID, Ok(d));
    settle();
    assert!(a.rec.take().is_empty());
}

#[test]
fn pestana_contenido() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    carga_lista_iconos_y_avisos();
    la_linea_no_mueve_la_lista();
    filtros_texto_y_anadir();
    sin_coincidencias_se_quitan_los_filtros();
    archivo_en_el_globo_y_origen_desconocido();
    activar_desactivar_con_vuelta_atras();
    quitar_con_confirmacion();
    removing_a_mod_takes_its_update_away();
    actualizar_uno_y_todos();
    one_updated_and_one_failed_is_singular();
    actualizar_todo_sigue_al_cambiar_de_pestana();
    identificar_desconocidos();
    identify_stays_running_after_changing_tab();
    vacio_error_e_ingles();
    the_keyboard_goes_back_to_the_list_after_a_dialog();
    a_file_being_updated_is_left_alone();
    update_all_skips_the_file_already_being_updated();
    update_all_is_not_offered_when_everything_is_being_updated();
    for size in [(1280, 720), (1120, 640)] {
        the_line_over_a_row_survives_its_switch(size);
    }
    a_vanilla_instance_is_not_told_to_add_mods();
    a_vanilla_instance_is_not_told_to_add_shaders();
    an_icon_that_failed_is_asked_for_again_in_the_tab();
    pressing_the_open_tab_keeps_box_and_list_together();
    cambiar_version_busca_otra_vez();
}
