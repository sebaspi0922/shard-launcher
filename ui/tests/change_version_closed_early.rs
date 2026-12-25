//! «Cambiar versión» closed while it is still working.

mod comun;

/// «Cancelar» is disabled while the version changes; Esc and a click outside the dialog do not
/// lose the failure of that change either.
#[test]
fn a_failed_version_change_is_told_after_esc_or_a_click_outside() {
    use comun::*;
    use shard_ui::change_version::{ChangeVersion, Current};
    use shard_ui::controller::Controller;
    use shard_ui::errors::Failure;
    use shard_ui::fixtures::{self, Recorder};
    use shard_ui::instance::InstanceDetail;
    use shard_ui::{ChangeVersionState, MainWindow, Route};
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, LogicalPosition};

    plataforma();
    let mut lost = vec![];
    for way in ["Esc", "a click outside"] {
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
        ui.set_animate_background(false);
        let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
        ctl.set_instances(fixtures::sample_instances());
        let rec = Recorder::default();
        let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
        let change = ChangeVersion::new(&ui, detail.clone(), Box::new(rec.clone()));
        ui.set_route(Route::Instances);
        ui.show().unwrap();
        change.open(Current::from_detail(
            &fixtures::detail::sample_detail("survival-amigos").unwrap(),
        ));
        settle();
        click_y_settle(&by_label(&ui, "Vanilla"));
        click_y_settle(&boton_del_dialogo(&ui, "Cambiar versión"));
        let st = ui.global::<ChangeVersionState>();
        assert!(st.get_busy());
        let attempt = change.attempt();

        if way == "Esc" {
            key(&ui, Key::Escape.into());
        } else {
            let position = LogicalPosition::new(100.0, 400.0);
            let button = PointerEventButton::Left;
            ui.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            ui.window()
                .dispatch_event(WindowEvent::PointerReleased { position, button });
        }
        settle();
        // The backup did not fit on the disk.
        change.done(
            attempt,
            Err(Failure {
                kind: "io".into(),
                cause: None,
                message: "Disco lleno".into(),
                detail: "io: x".into(),
            }),
        );
        settle();
        let in_dialog = st.get_open() && st.get_error() == "Disco lleno";
        if !in_dialog && ui.get_toast_message() != "Disco lleno" {
            lost.push(way);
        }
        ui.hide().unwrap();
    }
    assert!(lost.is_empty(), "the failure is not told after {lost:?}");
}
