//! F3 copias
//! Interaction tests of the Copias tab (backups_tab.dart): real clicks and keyboard on the
//! UI; what is requested from the core is recorded (`fixtures::Recorder`) and the test
//! delivers the results to the controller, as `CoreBackups` would. Assertions are on what
//! was requested and on the UI state, not on pixels.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::click_y_settle as click;
use comun::*;

use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use lcore::backup::BackupEntry;
use lcore::instance::BackupSettings;
use shard_ui::backups::{Backups, Step};
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::notices::CrashNotice;
use shard_ui::{BackupsState, InstanceTab, MainWindow, Route};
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

fn by_label(ui: &MainWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label).collect()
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
    assert!(!by_label(&a.ui, "Fijada").is_empty());
    // Instance settings: daily, keep 5.
    assert!(st.get_settings_ready() && st.get_auto());
    assert_eq!((st.get_interval(), st.get_keep()), (24, 5));
    assert_eq!(
        by_id(&a.ui, "interval")
            .iter()
            .filter(|e| e.accessible_checked() == Some(true))
            .count(),
        1
    );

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
    assert!(!by_label(&a.ui, "Se borra «Base terminada» del disco.").is_empty());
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
    click(&by_id(&a.ui, "interval")[0]);
    assert!(a.rec.take().is_empty());
    // If it fails, a notice is shown and it goes back to what was saved.
    a.b.settings_saved(ID, Err(failure("Sin permiso")));
    assert!(st.get_auto());
    assert_eq!(a.ui.get_toast_message(), "Sin permiso");

    // Frequency: every 12 h.
    click(&by_label(&a.ui, "Cada 12 h")[0]);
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

    // A frequency specific to the instance goes last.
    let mut d = fixtures::detail::sample_detail(ID).unwrap();
    d.instance.backups.interval_hours = Some(48);
    a.detail.loaded(ID, Ok(d));
    settle();
    assert_eq!(
        by_id(&a.ui, "interval")
            .iter()
            .filter(|e| e.is_valid() && e.accessible_label().is_some_and(|l| l == "Cada 48 h"))
            .count(),
        1
    );
}

fn en_ingles() {
    let a = app("en");
    assert_eq!(a.item(0).title, "Automatic backup");
    assert_eq!(a.item(0).date, "Oct 11, 2026 15:30");
    assert_eq!(a.st().get_total(), "4.3 GB");
    assert!(!by_label(&a.ui, "Pinned").is_empty());
}

/// The settings of the copies do not scroll: in the smallest window, with both notices, they run
/// under them. A click on a notice, between its text and its buttons, does not reach them.
fn el_aviso_no_deja_pasar_el_clic() {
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
    a.rec.take();
    let strip = by_id(&a.ui, "update-banner")[0].absolute_position();
    let button = by_id(&a.ui, "update-install")[0].absolute_position();
    let position = LogicalPosition::new(button.x - 8.0, strip.y + 8.0);
    let under = by_id(&a.ui, "interval").into_iter().any(|e| {
        let (p, s) = (e.absolute_position(), e.size());
        (p.x..p.x + s.width).contains(&position.x) && (p.y..p.y + s.height).contains(&position.y)
    });
    assert!(
        under,
        "nothing runs under {position:?}: this proves nothing"
    );
    let button = PointerEventButton::Left;
    let w = a.ui.window();
    w.dispatch_event(WindowEvent::PointerMoved { position });
    w.dispatch_event(WindowEvent::PointerPressed { position, button });
    w.dispatch_event(WindowEvent::PointerReleased { position, button });
    settle();
    assert_eq!(a.st().get_interval(), 24);
    assert_eq!(a.rec.take(), [""; 0]);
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
    crear_con_etiqueta_fijada_y_progreso();
    restaurar_avisa_solo_sin_copia_previa();
    restaurar_solo_mundos_con_copia_previa();
    menu_cambiar_etiqueta_y_eliminar();
    ajustes_automaticos();
    en_ingles();
    el_aviso_no_deja_pasar_el_clic();
}
