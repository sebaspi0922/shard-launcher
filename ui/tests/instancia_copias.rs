//! F3 copias
//! Interaction tests of the Copias tab (backups_tab.dart): real clicks and keyboard on the
//! UI; what is requested from the core is recorded (`fixtures::Recorder`) and the test
//! delivers the results to the controller, as `CoreBackups` would. Assertions are on what
//! was requested and on the UI state, not on pixels.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::*;
use comun::{all_by_label as by_label, click_y_settle as click};

use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use lcore::backup::BackupEntry;
use lcore::instance::BackupSettings;
use shard_ui::backups::{Backups, Step};
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::notices::CrashNotice;
use shard_ui::{BackupsState, InstanceTab, MainWindow, Palette, Route, SelectMenu};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};

const ID: &str = "survival-amigos";

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    b: Rc<Backups>,
    rec: Recorder,
}

impl App {
    fn st(&self) -> BackupsState<'_> {
        self.ui.global::<BackupsState>()
    }

    fn item(&self, i: usize) -> shard_ui::BackupItem {
        self.st().get_items().row_data(i).expect("copia")
    }

    /// Texts of the elements with that id.
    fn labels(&self, id: &str) -> Vec<String> {
        by_id(&self.ui, id)
            .iter()
            .map(|e| e.accessible_label().unwrap_or_default().to_string())
            .collect()
    }
}

/// Detail of «Survival con amigos» in the Copias tab with the sample backups and settings
/// already loaded.
fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let b = Backups::new(&ui, detail.clone(), Box::new(rec.clone()));
    b.set_utc_offset(|_| fixtures::backups::UTC_OFFSET);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Backups));
    assert_eq!(
        rec.take(),
        [format!("load-instance {ID}"), format!("backups {ID}")]
    );
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    b.listed(ID, Ok(fixtures::backups::sample_backups()));
    settle();
    App {
        ui,
        ctl,
        detail,
        b,
        rec,
    }
}

fn failure(message: &str) -> Failure {
    Failure {
        kind: "io".into(),
        cause: None,
        message: message.into(),
        detail: "io: detalle".into(),
    }
}

fn entry(id: &str, pinned: bool, label: Option<&str>) -> BackupEntry {
    let mut e = fixtures::backups::sample_backups()
        .into_iter()
        .find(|e| e.id == id)
        .unwrap();
    e.pinned = pinned;
    e.label = label.map(Into::into);
    e
}

fn lista_resumen_y_ajustes() {
    let a = app("es");
    let st = a.st();
    assert_eq!(st.get_items().row_count(), 4);
    assert_eq!(st.get_total(), "4,3 GB");
    let first = a.item(0);
    assert_eq!(
        (
            first.title.as_str(),
            first.date.as_str(),
            first.size.as_str()
        ),
        ("Copia automática", "11 oct 2026 15:30", "1,2 GB")
    );
    assert_eq!(first.ago, 3 * 3600);
    assert!(first.automatic && !first.pinned);
    let second = a.item(1);
    assert_eq!(second.title, "Antes de la actualización 1.21.4");
    assert!(second.pinned && !second.automatic);
    assert_eq!(a.item(3).date, "20 sept 2026 18:30");
    assert_eq!(
        a.labels("pin"),
        ["Fijar", "Dejar de fijar", "Fijar", "Fijar"]
    );
    // An automatic backup only says so when a label took the place of its title.
    assert_eq!(
        a.labels("txt-backup-line")[0],
        "11 oct 2026 15:30 · hace 3 horas · 1,2 GB"
    );
    a.b.updated(ID, Ok(entry("backup-4", false, Some("Base"))));
    settle();
    assert_eq!(
        a.labels("txt-backup-line")[0],
        "Automática · 11 oct 2026 15:30 · hace 3 horas · 1,2 GB"
    );
    a.rec.take();
    // Instance settings: daily, keep 5.
    assert!(st.get_settings_ready() && st.get_auto());
    assert_eq!((st.get_interval(), st.get_keep()), (24, 5));
    let interval = by_id(&a.ui, "interval");
    assert_eq!(interval.len(), 1);
    assert_eq!(interval[0].accessible_value().unwrap(), "A diario");

    // When returning to the tab the list is read again (without emptying it).
    a.detail.select_tab(InstanceTab::Worlds);
    a.detail.select_tab(InstanceTab::Backups);
    assert_eq!(a.rec.take(), [format!("backups {ID}")]);
    assert_eq!(st.get_items().row_count(), 4);

    // Empty: empty state; with an error: the error note.
    a.b.listed(ID, Ok(vec![]));
    settle();
    assert_eq!(by_id(&a.ui, "empty").len(), 1);
    assert!(by_id(&a.ui, "list").is_empty());
    a.b.listed(ID, Err(failure("No se pudo leer")));
    settle();
    assert_eq!(st.get_error(), "No se pudo leer");
    assert!(by_id(&a.ui, "empty").is_empty());
    // A result from another instance does not count.
    a.b.listed("otra", Ok(fixtures::backups::sample_backups()));
    assert_eq!(st.get_items().row_count(), 0);
}

fn fijar_y_desfijar() {
    let a = app("es");
    click(&by_id(&a.ui, "pin")[0]);
    assert_eq!(a.rec.take(), [format!("backup-pin {ID} backup-4 true")]);
    a.b.updated(ID, Ok(entry("backup-4", true, None)));
    assert!(a.item(0).pinned);
    assert_eq!(a.rec.take(), [format!("backups {ID}")]);
    // La fijada ofrece «Dejar de fijar».
    click(&by_label(&a.ui, "Dejar de fijar")[0]);
    assert_eq!(a.rec.take(), [format!("backup-pin {ID} backup-4 false")]);
    // An error is reported and the list does not change.
    a.b.updated(ID, Err(failure("Sin permiso")));
    assert_eq!(a.ui.get_toast_message(), "Sin permiso");
    assert!(a.ui.get_toast_error());
    assert!(a.item(0).pinned);
    assert!(a.rec.take().is_empty());
}

/// Pinned and labelled at once: the core wrote the pin first and the label after, but the
/// label's answer arrives first. The pin's answer, which still has no label, is shown for a
/// moment; the list read after it leaves what is on disk.
fn fijar_y_etiquetar_con_respuestas_cruzadas() {
    let a = app("es");
    a.b.updated(ID, Ok(entry("backup-4", true, Some("Base"))));
    a.b.updated(ID, Ok(entry("backup-4", true, None)));
    let asked = a.rec.take();
    assert_eq!(asked.last(), Some(&format!("backups {ID}")), "{asked:?}");
    let mut disk = fixtures::backups::sample_backups();
    disk[0] = entry("backup-4", true, Some("Base"));
    a.b.listed(ID, Ok(disk));
    assert_eq!(a.item(0).title, "Base");
    assert!(a.item(0).pinned);
}

/// The scheduler or the CLI deleted a backup that the open tab still shows: a change to it fails,
/// and the list is read again.
fn a_change_to_a_backup_that_is_gone_reads_the_list_again() {
    let a = app("es");
    // What the core answers about a backup that does not exist.
    let gone = || Failure {
        kind: "invalid_input".into(),
        ..failure("Hay un dato que no es válido")
    };
    a.b.updated(ID, Err(gone()));
    assert_eq!(a.rec.take(), [format!("backups {ID}")], "pin or label");
    a.b.deleted(ID, Err(gone()));
    assert_eq!(a.rec.take(), [format!("backups {ID}")], "delete");
}

fn crear_con_etiqueta_fijada_y_progreso() {
    let a = app("es");
    let st = a.st();
    click(&by_id(&a.ui, "create-play")[0]);
    assert!(st.get_create_open());
    // The label field has focus when opened.
    type_text(&a.ui, "  Antes de Create ");
    click(&by_id(&a.ui, "pin-on-create")[0]);
    let dialog = &by_id(&a.ui, "create-dialog")[0];
    let create = by_id(&a.ui, "filled")
        .into_iter()
        .find(|e| e.absolute_position().y > dialog.absolute_position().y)
        .unwrap();
    click(&create);
    assert_eq!(
        a.rec.take(),
        [format!(
            "backup-create {ID} Some(\"Antes de Create\") pinned=true"
        )]
    );
    assert!(st.get_create_busy());
    // While one is being created, the dialog is not closed and no other is requested.
    click(&by_id(&a.ui, "cancel")[0]);
    key(&a.ui, "\n".into());
    assert!(st.get_create_open());
    assert!(a.rec.take().is_empty());
    // Progress of the `backup` stage (the `restore` one does not count here).
    a.b.progress("restore", 1, 2, false);
    assert!(st.get_progress() < 0.0);
    a.b.progress("backup", 32, 64, false);
    assert_eq!(
        (st.get_progress(), st.get_progress_text().as_str()),
        (0.5, "32 / 64")
    );
    assert_eq!(by_id(&a.ui, "progress").len(), 1);

    // Error: it shows in the dialog, which stays open.
    a.b.created(ID, Err(failure("Disco lleno")));
    settle();
    assert!(st.get_create_open() && !st.get_create_busy());
    assert_eq!(st.get_create_error(), "Disco lleno");

    // Retry with Enter: done, notice, and the list is read again.
    by_id(&a.ui, "field")[0].mock_single_click(PointerEventButton::Left);
    key(&a.ui, "\n".into());
    settle();
    assert_eq!(
        a.rec.take(),
        [format!(
            "backup-create {ID} Some(\"Antes de Create\") pinned=true"
        )]
    );
    a.b.created(ID, Ok(entry("backup-4", true, Some("Antes de Create"))));
    settle();
    assert!(!st.get_create_open());
    assert_eq!(a.ui.get_toast_message(), "Copia creada");
    assert_eq!(a.rec.take(), [format!("backups {ID}")]);

    // No label = `None`; Cancel closes without requesting anything.
    click(&by_id(&a.ui, "create-play")[0]);
    assert!(st.get_create_error().is_empty());
    click(&by_id(&a.ui, "cancel")[0]);
    assert!(!st.get_create_open());
    assert!(a.rec.take().is_empty());
}

/// Text of the restore dialog's line and colour of its main button.
fn aviso_y_boton(a: &App) -> (String, [u8; 3]) {
    let warn = by_id(&a.ui, "warn")[0].accessible_label().unwrap();
    let go = &by_id(&a.ui, "filled-play")[0];
    let (p, s) = (go.absolute_position(), go.size());
    let buf = a.ui.window().take_snapshot().unwrap();
    // Between the left edge and the text.
    let (x, y) = ((p.x + 8.0) as u32, (p.y + s.height / 2.0) as u32);
    let px = buf.as_slice()[(y * buf.width() + x) as usize];
    (warn.to_string(), [px.r, px.g, px.b])
}

/// Red and «no se puede recuperar» only when nothing is kept of what there is now.
fn restaurar_avisa_solo_sin_copia_previa() {
    let a = app("es");
    let rgb = |c: slint::Color| [c.red(), c.green(), c.blue()];
    let palette = a.ui.global::<shard_ui::Palette>();
    let (accent, danger) = (rgb(palette.get_accent()), rgb(palette.get_danger()));
    click(&by_id(&a.ui, "restore")[1]);
    assert_eq!(
        aviso_y_boton(&a),
        (
            "Lo que hay ahora en la instancia se sustituye por la copia.".into(),
            accent
        )
    );
    click(&by_id(&a.ui, "mode")[1]);
    assert_eq!(
        aviso_y_boton(&a),
        (
            "Los mundos vuelven a como estaban en la copia.".into(),
            accent
        )
    );
    click(&by_id(&a.ui, "safety")[0]);
    let sin_copia = "Sin una copia previa, lo que se sustituye no se puede recuperar.";
    assert_eq!(aviso_y_boton(&a), (sin_copia.into(), danger));
    click(&by_id(&a.ui, "mode")[0]);
    assert_eq!(aviso_y_boton(&a), (sin_copia.into(), danger));
}

fn restaurar_solo_mundos_con_copia_previa() {
    let a = app("es");
    let st = a.st();
    click(&by_id(&a.ui, "restore")[1]);
    assert!(st.get_restore_open());
    assert_eq!(st.get_restore_item().id, "backup-3");
    assert!(st.get_restore_safety() && !st.get_restore_worlds());
    assert_eq!(
        by_id(&a.ui, "filled-play")[0].accessible_label().unwrap(),
        "Restaurar todo"
    );
    // Worlds only.
    click(&by_id(&a.ui, "mode")[1]);
    assert!(st.get_restore_worlds());
    let go = &by_id(&a.ui, "filled-play")[0];
    assert_eq!(go.accessible_label().unwrap(), "Restaurar mundos");
    click(go);
    assert_eq!(
        a.rec.take(),
        [format!(
            "backup-restore {ID} backup-3 worlds safety=Some(\"Antes de restaurar\")"
        )]
    );
    assert_eq!(st.get_restore_step(), 1);
    // In progress: it does not close, the mode does not change.
    click(&by_id(&a.ui, "cancel")[0]);
    click(&by_id(&a.ui, "mode")[0]);
    assert!(st.get_restore_open() && st.get_restore_worlds());
    a.b.progress("backup", 10, 20, false);
    assert_eq!(st.get_progress(), 0.5);
    a.b.restore_step(ID, Step::Restore);
    assert_eq!(st.get_restore_step(), 2);
    assert!(st.get_progress() < 0.0);
    a.b.progress("restore", 3, 4, false);
    assert_eq!(st.get_progress_text(), "3 / 4");
    a.b.restored(ID, Ok(()));
    settle();
    assert!(!st.get_restore_open());
    assert_eq!(
        a.ui.get_toast_message(),
        "Copia «Antes de la actualización 1.21.4» restaurada"
    );
    // The detail (worlds, content) and the list (the previous backup) are read again.
    assert_eq!(
        a.rec.take(),
        [format!("load-instance {ID}"), format!("backups {ID}")]
    );

    // Everything, without a previous backup; an error stays in the dialog.
    click(&by_id(&a.ui, "restore")[0]);
    assert!(!st.get_restore_worlds() && st.get_restore_safety());
    click(&by_id(&a.ui, "safety")[0]);
    assert!(!st.get_restore_safety());
    click(&by_id(&a.ui, "filled-play")[0]);
    assert_eq!(
        a.rec.take(),
        [format!("backup-restore {ID} backup-4 full safety=None")]
    );
    assert_eq!(st.get_restore_step(), 2);
    a.b.restored(ID, Err(failure("El juego está abierto")));
    settle();
    assert!(st.get_restore_open());
    assert_eq!(
        (st.get_restore_step(), st.get_restore_error().as_str()),
        (0, "El juego está abierto")
    );
    click(&by_id(&a.ui, "cancel")[0]);
    assert!(!st.get_restore_open());

    // With the game open, nothing is restored or created.
    a.ctl.set_phase(ID, Phase::Running);
    settle();
    assert!(st.get_locked());
    assert_eq!(by_id(&a.ui, "restore")[0].accessible_enabled(), Some(false));
    click(&by_id(&a.ui, "restore")[0]);
    click(&by_id(&a.ui, "create-play")[0]);
    assert!(!st.get_restore_open() && !st.get_create_open());
    a.ctl.set_phase(ID, Phase::Idle);
    assert!(!st.get_locked());
}

fn menu_cambiar_etiqueta_y_eliminar() {
    let a = app("es");
    let st = a.st();
    // ⋮ of the backup with a label: the field holds the label.
    click(&by_id(&a.ui, "dots")[1]);
    assert!(st.get_menu_open());
    assert_eq!(by_id(&a.ui, "backup-menu").len(), 1);
    click(
        &by_label(&a.ui, "Cambiar etiqueta")
            .into_iter()
            .last()
            .unwrap(),
    );
    assert!(st.get_rename_open() && !st.get_menu_open());
    // The text starts selected: what is typed replaces it.
    type_text(&a.ui, "Mundo nuevo\n");
    assert!(!st.get_rename_open());
    assert_eq!(
        a.rec.take(),
        [format!("backup-label {ID} backup-3 Some(\"Mundo nuevo\")")]
    );
    a.b.updated(ID, Ok(entry("backup-3", true, Some("Mundo nuevo"))));
    assert_eq!(a.item(1).title, "Mundo nuevo");
    assert_eq!(a.rec.take(), [format!("backups {ID}")]);

    // Empty = remove the label (an automatic backup without a label starts empty).
    click(&by_id(&a.ui, "dots")[0]);
    click(
        &by_label(&a.ui, "Cambiar etiqueta")
            .into_iter()
            .last()
            .unwrap(),
    );
    let field = &by_id(&a.ui, "field")[0];
    assert_eq!(field.accessible_value().unwrap(), "");
    key(&a.ui, "\n".into());
    settle();
    assert_eq!(a.rec.take(), [format!("backup-label {ID} backup-4 None")]);

    // Escape closes the menu.
    click(&by_id(&a.ui, "dots")[0]);
    key(&a.ui, Key::Escape.into());
    settle();
    assert!(!st.get_menu_open());

    // Delete asks for confirmation; cancel does not delete.
    click(&by_id(&a.ui, "dots")[3]);
    click(&by_label(&a.ui, "Eliminar").into_iter().last().unwrap());
    assert!(st.get_delete_open());
    let asks = format!("Se borra «Base terminada · {}» del disco.", a.item(3).date);
    assert!(!by_label(&a.ui, &asks).is_empty());
    click(&by_label(&a.ui, "Cancelar").into_iter().last().unwrap());
    assert!(!st.get_delete_open());
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "dots")[3]);
    click(&by_label(&a.ui, "Eliminar").into_iter().last().unwrap());
    click(&by_label(&a.ui, "Eliminar").into_iter().last().unwrap());
    assert_eq!(a.rec.take(), [format!("backup-delete {ID} backup-1")]);
    a.b.deleted(ID, Ok(()));
    assert_eq!(a.rec.take(), [format!("backups {ID}")]);
    a.b.deleted(ID, Err(failure("No se pudo borrar")));
    assert_eq!(a.ui.get_toast_message(), "No se pudo borrar");
}

fn ajustes_automaticos() {
    let a = app("es");
    let st = a.st();
    // The switch saves right away and already shows as off.
    click(&by_id(&a.ui, "auto-switch")[0]);
    assert!(!st.get_auto());
    assert_eq!(
        a.rec.take(),
        [format!(
            "backup-settings {ID} auto=false h=Some(24) max=Some(5)"
        )]
    );
    // When off, the options do not respond.
    let menu = a.ui.global::<SelectMenu>();
    let interval = || by_id(&a.ui, "interval").remove(0);
    assert_eq!(interval().accessible_enabled(), Some(false));
    click(&interval());
    assert!(!menu.get_open());
    assert!(a.rec.take().is_empty());
    // If it fails, a notice is shown and it goes back to what was saved, the switch too.
    a.b.settings_saved(ID, Err(failure("Sin permiso")));
    settle();
    assert!(st.get_auto());
    assert_eq!(
        by_id(&a.ui, "auto-switch")[0].accessible_checked(),
        Some(true)
    );
    assert_eq!(a.ui.get_toast_message(), "Sin permiso");

    // Frequency: every 12 h.
    click(&interval());
    assert!(menu.get_open());
    let option = by_id(&a.ui, "select-option")
        .into_iter()
        .find(|e| e.accessible_label().is_some_and(|l| l == "Cada 12 h"))
        .expect("Cada 12 h");
    click(&option);
    assert!(!menu.get_open());
    assert_eq!(st.get_interval(), 12);
    assert_eq!(
        a.rec.take(),
        [format!(
            "backup-settings {ID} auto=true h=Some(12) max=Some(5)"
        )]
    );
    // Saved: the detail is read again to keep `Instance.backups` up to date.
    a.b.settings_saved(
        ID,
        Ok(BackupSettings {
            auto: true,
            interval_hours: Some(12),
            max_count: Some(5),
            extra: Default::default(),
        }),
    );
    assert_eq!(a.rec.take(), [format!("load-instance {ID}")]);

    // How many are kept: with the keyboard, it saves once after 450 ms.
    let slider = &by_id(&a.ui, "keep")[0];
    slider.invoke_accessible_increment_action();
    slider.invoke_accessible_increment_action();
    i_slint_backend_testing::testing_backend::mock_elapsed_time(200);
    assert_eq!(st.get_keep(), 7);
    assert_eq!(slider.accessible_value().unwrap(), "7");
    assert!(a.rec.take().is_empty());
    // An old read of the detail arrives: it does not overwrite the pending change.
    a.detail
        .loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    assert_eq!(st.get_keep(), 7);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(300);
    assert_eq!(
        a.rec.take(),
        [format!(
            "backup-settings {ID} auto=true h=Some(12) max=Some(7)"
        )]
    );

    // A frequency specific to the instance goes last, and is the chosen one.
    let mut d = fixtures::detail::sample_detail(ID).unwrap();
    d.instance.backups.interval_hours = Some(48);
    a.detail.loaded(ID, Ok(d));
    settle();
    // The slider that was moved to 7 goes back with the number.
    assert_eq!(st.get_keep(), 5);
    assert_eq!(by_id(&a.ui, "keep")[0].accessible_value().unwrap(), "5");
    click(&interval());
    assert_eq!(menu.get_value(), "48");
    let options = a.labels("select-option");
    assert_eq!(options.len(), 6);
    assert_eq!(options[5], "Cada 48 h");
}

fn en_ingles() {
    let a = app("en");
    assert_eq!(a.item(0).title, "Automatic backup");
    assert_eq!(a.item(0).date, "Oct 11, 2026 15:30");
    assert_eq!(a.st().get_total(), "4.3 GB");
    assert!(!by_label(&a.ui, "Unpin").is_empty());
}

/// In the smallest window, with both notices, the settings of the copies are taller than the page:
/// they scroll, and nothing changes by scrolling over them.
fn los_ajustes_se_desplazan_en_la_ventana_minima() {
    let a = app("es");
    a.ctl.show_crash(CrashNotice {
        game_id: 2,
        instance_id: "create-aeronautica".into(),
        code: Some(1),
        crash_report: None,
        signal: None,
    });
    a.ctl.update_checked(Some(fixtures::sample_update()), false);
    // 960 × 600 logical.
    let sf = a.ui.window().scale_factor();
    a.ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(768.0 / sf, 480.0 / sf),
    });
    settle();
    let top = |id: &str| by_id(&a.ui, id)[0].absolute_position();
    let bottom = |id: &str| top(id).y + by_id(&a.ui, id)[0].size().height;
    let notices = top("crash-banner").y;
    assert!(
        bottom("auto") > notices,
        "the settings fit: this proves nothing"
    );
    let position = LogicalPosition::new(top("auto").x + 20.0, top("auto").y + 20.0);
    let w = a.ui.window();
    w.dispatch_event(WindowEvent::PointerMoved { position });
    w.dispatch_event(WindowEvent::PointerScrolled {
        position,
        delta_x: 0.0,
        delta_y: -400.0,
    });
    settle();
    assert!(bottom("txt-note") < notices);
    assert_eq!((a.st().get_interval(), a.st().get_keep()), (24, 5));
}

/// A click on a backup does nothing: restoring starts at its button and always asks. The pin of a
/// backup that is not pinned shows with the pointer on the row or the keyboard on it.
fn la_fila_no_restaura_y_el_pin_aparece() {
    let a = app("es");
    let st = a.st();
    let nothing = || !st.get_restore_open() && !st.get_menu_open() && !st.get_delete_open();
    for id in ["backup", "txt-backup-line"] {
        click(&by_id(&a.ui, id)[0]);
        assert!(nothing());
    }
    // Its texts take the clicks for their tooltip; the margin leaves them to the row.
    let row = by_id(&a.ui, "backup")[0].absolute_position();
    let position = LogicalPosition::new(row.x + 6.0, row.y + 34.0);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        a.ui.window().dispatch_event(event);
    }
    settle();
    assert!(nothing(), "a click on the margin of the row");
    assert_eq!(a.rec.take(), [""; 0]);

    let point = |x: f32, y: f32| {
        a.ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        settle();
    };
    let ground = a.ui.global::<Palette>().get_surface1();
    let ground = [ground.red(), ground.green(), ground.blue()];
    // Something is painted in the visible 40 × 40 of that pin.
    let shows = |i: usize| {
        let p = by_id(&a.ui, "pin")[i].absolute_position();
        let (x, y) = (p.x as u32 + 4, p.y as u32 + 4);
        let buf = a.ui.window().take_snapshot().unwrap();
        (0..40 * 40).any(|k| {
            let px = buf.as_slice()[((y + k / 40) * buf.width() + x + k % 40) as usize];
            [px.r, px.g, px.b] != ground
        })
    };
    let (line, tabs) = (
        by_id(&a.ui, "txt-backup-line")[0].absolute_position(),
        by_id(&a.ui, "tab")[0].absolute_position(),
    );
    point(tabs.x, tabs.y - 8.0);
    assert_eq!((shows(0), shows(1)), (false, true), "at rest");
    point(line.x + 4.0, line.y + 4.0);
    assert_eq!((shows(0), shows(1)), (true, true), "pointer on the row");
    point(tabs.x, tabs.y - 8.0);
    assert!(!shows(0), "after the pointer left");
    teclado::tab_hasta(&a.ui, 40, |f| f.id == "pin").expect("Tab llega al pin");
    assert_eq!((shows(0), shows(1)), (true, true), "keyboard on it");
}

/// The last copy is where the list ends: its menu has no room below, and it is still whole.
fn the_menu_of_the_last_copy_is_inside_the_window() {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let mut list = Vec::new();
    for i in 0..12 {
        let mut e = fixtures::backups::sample_backups()[0].clone();
        e.id = format!("many-{i}");
        list.push(e);
    }
    a.b.listed(ID, Ok(list));
    settle();
    wheel(&a.ui, &by_id(&a.ui, "backup")[2], -5000.0);
    let last = by_id(&a.ui, "dots").pop().unwrap();
    assert_in_window(&a.ui, &last, "the button of the last copy");
    click(&last);
    assert_eq!(a.st().get_menu_item().id, a.item(11).id);
    let menu = by_id(&a.ui, "backup-menu").remove(0);
    assert_in_window(&a.ui, &menu, "the menu of the last copy");
    click(
        &menu
            .query_descendants()
            .match_accessible_label("Eliminar")
            .find_first()
            .unwrap(),
    );
    assert!(a.st().get_delete_open());
}

/// Seven backups in a window of 1280 × 720.
fn seven_backups() -> App {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let list = (0..7).map(|i| BackupEntry {
        id: format!("b{i}"),
        ..entry("backup-1", false, Some("Base"))
    });
    a.b.listed(ID, Ok(list.collect()));
    settle();
    a.rec.take();
    a
}

/// The second click of a double click on «Restaurar» lands on «Restaurar todo»: it does not
/// answer a dialog that nobody has read. A later click does.
fn a_double_click_does_not_restore_a_backup() {
    let a = seven_backups();
    let rows: Vec<_> = by_id(&a.ui, "restore").iter().map(edges).collect();
    click(&by_id(&a.ui, "restore")[0]);
    let go = edges(&by_id(&a.ui, "filled-play")[0]);
    click(&by_id(&a.ui, "cancel")[0]);
    assert!(!a.st().get_restore_open());
    let point = rows
        .iter()
        .find_map(|r| shared_point(*r, go))
        .unwrap_or_else(|| panic!("no «Restaurar» under {go:?}: {rows:?}"));
    double_click_at(&a.ui, point);
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the second click restored it: {asked:?}");
    assert!(a.st().get_restore_open(), "the dialog is still there");
    click_at(&a.ui, point);
    settle();
    assert_eq!(a.rec.take().len(), 1, "a later click does restore it");
}

/// The same with «Eliminar» in the menu of a backup and the question it opens.
fn a_double_click_does_not_delete_a_backup() {
    let a = seven_backups();
    let last = |label: &str| {
        let mut all = by_label(&a.ui, label);
        all.retain(|e| e.accessible_role() == Some(AccessibleRole::Button));
        all.pop().unwrap()
    };
    let point = (0..3)
        .find_map(|i| {
            click(&by_id(&a.ui, "dots")[i]);
            let entry = last("Eliminar");
            let from = edges(&entry);
            click(&entry);
            assert!(a.st().get_delete_open());
            let confirm = edges(&last("Eliminar"));
            click(&last("Cancelar"));
            assert!(!a.st().get_delete_open());
            shared_point(from, confirm).map(|p| (i, p))
        })
        .expect("a menu whose «Eliminar» is under the button of the question");
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "dots")[point.0]);
    double_click_at(&a.ui, point.1);
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the second click deleted it: {asked:?}");
    assert!(a.st().get_delete_open(), "the question is still there");
    click_at(&a.ui, point.1);
    settle();
    assert_eq!(a.rec.take().len(), 1, "a later click does delete it");
}

/// Presses Enter and holds it: the press and three repeats.
fn hold_enter(ui: &MainWindow) {
    let text: slint::SharedString = Key::Return.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    settle();
    for _ in 0..3 {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() });
    }
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    settle();
}

/// The Enter that opened «Crear copia», still held, does not accept it. Another Enter does.
fn a_held_enter_does_not_create_the_backup() {
    let a = app("es");
    teclado::tab_hasta(&a.ui, 40, |f| f.id == "create-play").expect("Tab reaches it");
    a.rec.take();
    hold_enter(&a.ui);
    assert!(a.st().get_create_open());
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the held Enter made it: {asked:?}");
    teclado::enter(&a.ui);
    assert_eq!(a.rec.take().len(), 1, "a new Enter makes it");
}

/// The Enter that chose «Cambiar etiqueta» in the menu, still held, does not save the old name.
fn a_held_enter_does_not_close_the_rename_dialog() {
    let a = app("es");
    click(&by_id(&a.ui, "dots")[1]);
    teclado::tab(&a.ui);
    let f = teclado::focused(&a.ui).unwrap();
    assert_eq!(f.etiqueta, "Cambiar etiqueta");
    a.rec.take();
    hold_enter(&a.ui);
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the held Enter saved it: {asked:?}");
    assert!(a.st().get_rename_open());
}

/// «Restaurar copia» with the keyboard: Tab, the arrows and Enter choose «Solo los mundos».
fn restore_only_worlds_with_keyboard() {
    let a = app("es");
    click(&by_id(&a.ui, "restore")[1]);
    assert!(a.st().get_restore_open() && !a.st().get_restore_worlds());
    teclado::tab_hasta(&a.ui, 10, |f| f.id == "mode").expect("Tab reaches the two options");
    teclado::abajo(&a.ui, &[]);
    teclado::enter(&a.ui);
    assert_eq!(teclado::focused(&a.ui).unwrap().etiqueta, "Solo los mundos");
    assert!(a.st().get_restore_worlds());
    assert!(
        a.st().get_restore_open(),
        "Enter chooses, it does not restore"
    );
}

/// A double click on ⋮ of the last copy in view does not choose an entry of the menu that opens
/// over the button.
fn a_double_click_on_the_dots_of_the_last_copy_chooses_nothing() {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let list = (0..12).map(|i| BackupEntry {
        id: format!("b{i}"),
        ..entry("backup-1", false, Some("Base"))
    });
    a.b.listed(ID, Ok(list.collect()));
    settle();
    wheel(&a.ui, &by_id(&a.ui, "backup")[2], -5000.0);
    let e = edges(&by_id(&a.ui, "dots").pop().unwrap());
    double_click_at(&a.ui, ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0));
    let st = a.st();
    assert!(!st.get_rename_open(), "the second click renames it");
    assert!(!st.get_delete_open(), "the second click asks to delete it");
}

/// The same with the menu used quickly: 350 ms from ⋮ to «Eliminar», and a double click there. The
/// second click does not end with the time that ⋮ started.
fn a_double_click_soon_after_the_dots_does_not_delete_a_backup() {
    let a = seven_backups();
    let last = |label: &str| {
        let mut all = by_label(&a.ui, label);
        all.retain(|e| e.accessible_role() == Some(AccessibleRole::Button));
        all.pop().unwrap()
    };
    let (i, point) = (0..3)
        .find_map(|i| {
            click(&by_id(&a.ui, "dots")[i]);
            let entry = last("Eliminar");
            let from = edges(&entry);
            click(&entry);
            let confirm = edges(&last("Eliminar"));
            click(&last("Cancelar"));
            shared_point(from, confirm).map(|p| (i, p))
        })
        .expect("a menu whose «Eliminar» is under the button of the question");
    settle();
    a.rec.take();
    let e = edges(&by_id(&a.ui, "dots")[i]);
    click_at(&a.ui, ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(350);
    double_click_at(&a.ui, point);
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the second click deleted it: {asked:?}");
    assert!(a.st().get_delete_open(), "the question is still there");
}

/// ⋮ takes a click at once when its menu or a dialog of it has been used and closed: that is not the
/// second click of a double click.
fn the_dots_open_again_soon_after_their_menu_closes() {
    let a = app("es");
    let press = |e: &ElementHandle| {
        let e = edges(e);
        click_at(&a.ui, ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0));
        i_slint_backend_testing::testing_backend::mock_elapsed_time(20);
    };
    let label = |text: &str| by_label(&a.ui, text).pop().unwrap();
    let again = |how: &str| {
        assert!(!a.st().get_menu_open(), "{how}");
        press(&by_id(&a.ui, "dots")[0]);
        assert!(a.st().get_menu_open(), "{how}: ⋮ does nothing");
    };
    again("first");
    let text: slint::SharedString = Key::Escape.into();
    a.ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    a.ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    i_slint_backend_testing::testing_backend::mock_elapsed_time(20);
    again("after Escape");
    click_at(&a.ui, (20.0, 700.0));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(20);
    again("after a click outside");
    press(&label("Cambiar etiqueta"));
    assert!(a.st().get_rename_open());
    press(&by_id(&a.ui, "filled").pop().unwrap());
    assert!(!a.st().get_rename_open());
    again("after saving the label");
    press(&label("Cambiar etiqueta"));
    click_at(&a.ui, (20.0, 700.0));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(20);
    assert!(!a.st().get_rename_open());
    again("after leaving the label with a click outside");
}

/// With the menu of a backup open, the wheel does not move the list behind: the menu would end up
/// beside another backup, and «Eliminar» there is still for the first one.
fn the_wheel_does_not_leave_the_menu_beside_another_backup() {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let list = (0..12).map(|i| BackupEntry {
        id: format!("b{i}"),
        ..entry("backup-1", false, Some("Base"))
    });
    a.b.listed(ID, Ok(list.collect()));
    settle();
    let top = || by_id(&a.ui, "backup")[0].absolute_position().y;
    let at = top();
    wheel(&a.ui, &by_id(&a.ui, "backup")[2], -300.0);
    assert!(top() < at, "with nothing open the wheel moves it");
    wheel(&a.ui, &by_id(&a.ui, "backup")[2], 5000.0);
    assert_eq!(top(), at);
    click(&by_id(&a.ui, "dots")[0]);
    assert!(a.st().get_menu_open());
    wheel(&a.ui, &by_id(&a.ui, "backup")[2], -300.0);
    assert!(
        !a.st().get_menu_open() || top() == at,
        "the menu is still open and its backup went from {at} to {}",
        top()
    );
}

/// Several backups can be called the same, without a label or with the one Shard gives to those it
/// makes before restoring: the question to delete one says its date, as the one to restore it does.
fn deleting_a_backup_says_which_one() {
    for label in [None, Some("Antes de restaurar")] {
        deleting_one_of_two_with_the_same_title(label);
    }
}

fn deleting_one_of_two_with_the_same_title(label: Option<&str>) {
    let a = app("es");
    let entries: Vec<BackupEntry> = ["backup-4", "backup-1"]
        .into_iter()
        .map(|id| {
            let mut e = entry(id, false, label);
            e.automatic = label.is_none();
            e
        })
        .collect();
    a.b.listed(ID, Ok(entries));
    settle();
    let (first, second) = (a.item(0), a.item(1));
    assert_eq!(first.title, second.title, "their titles say nothing");
    assert_ne!(first.date, second.date);
    let mut silent = Vec::new();
    for (i, backup) in [first, second].iter().enumerate() {
        click(&by_id(&a.ui, "dots")[i]);
        click(&by_label(&a.ui, "Eliminar").into_iter().last().unwrap());
        // The text of the question, not the row behind it.
        let says = by_id(&a.ui, "confirm-delete-backup")[0]
            .query_descendants()
            .match_predicate(|e| {
                e.accessible_label()
                    .is_some_and(|l| l.starts_with("Se borra "))
            })
            .find_first()
            .and_then(|e| e.accessible_label())
            .expect("the text of the question");
        if !says.contains(backup.date.as_str()) {
            silent.push(format!("{}: {says}", backup.date));
        }
        key(&a.ui, Key::Escape.into());
        settle();
        assert!(!a.st().get_delete_open());
    }
    assert!(silent.is_empty(), "which one is deleted? {silent:#?}");
}

#[test]
fn pestana_copias() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    lista_resumen_y_ajustes();
    fijar_y_desfijar();
    fijar_y_etiquetar_con_respuestas_cruzadas();
    a_change_to_a_backup_that_is_gone_reads_the_list_again();
    crear_con_etiqueta_fijada_y_progreso();
    restaurar_avisa_solo_sin_copia_previa();
    restaurar_solo_mundos_con_copia_previa();
    menu_cambiar_etiqueta_y_eliminar();
    ajustes_automaticos();
    en_ingles();
    los_ajustes_se_desplazan_en_la_ventana_minima();
    la_fila_no_restaura_y_el_pin_aparece();
    restore_only_worlds_with_keyboard();
    the_menu_of_the_last_copy_is_inside_the_window();
    a_double_click_does_not_restore_a_backup();
    a_double_click_does_not_delete_a_backup();
    a_double_click_soon_after_the_dots_does_not_delete_a_backup();
    a_double_click_on_the_dots_of_the_last_copy_chooses_nothing();
    the_dots_open_again_soon_after_their_menu_closes();
    a_held_enter_does_not_create_the_backup();
    a_held_enter_does_not_close_the_rename_dialog();
    the_wheel_does_not_leave_the_menu_beside_another_backup();
    deleting_a_backup_says_which_one();
}
