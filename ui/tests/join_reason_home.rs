//! Join on Home, with a server whose instance is not the big one: if the game does not open, Home
//! says why. No game is launched: the test delivers the answer of the core.

mod comun;
use comun::{by_id, click, settle};

use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::launch::Failure;
use shard_ui::{HomeState, MainWindow, Route};
use slint::ComponentHandle;

#[test]
fn a_failed_join_on_home_says_why_whatever_its_instance() {
    comun::plataforma();
    const WHY: &str = "Couldn’t find the server. Check that you’re connected to the internet.";
    let mut silent = vec![];
    // The big one, one of the recent rows and one that is not on Home.
    for id in ["survival-amigos", "vanilla-puro", "quilt-pruebas"] {
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
        ui.set_animate_background(false);
        let rec = Recorder::default();
        let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
        ctl.set_instances(fixtures::sample_instances());
        ctl.set_account(Some("Nadia"));
        let mut servers = fixtures::sample_servers();
        servers[1].instance_id = Some(id.into());
        ctl.set_servers(servers);
        ui.set_route(Route::Home);
        ui.show().unwrap();
        settle();
        assert_eq!(ui.global::<HomeState>().get_hero().id, "survival-amigos");
        rec.take();
        click(&by_id(&ui, "server-join")[1]);
        assert_eq!(rec.take(), [format!("join {id} mc.hypixel.net None")]);
        ctl.launch_done(
            id,
            Err(Failure::Launch {
                kind: "network".into(),
                cause: Some("dns".into()),
                message: "dns error".into(),
            }),
        );
        settle();
        let toast = ui.get_toast_shown().then(|| ui.get_toast_message());
        let note = ui.global::<HomeState>().get_hero_failure();
        let said = toast.as_deref().is_some_and(|t| t.ends_with(WHY))
            || (note.present && note.detail == WHY);
        if !said {
            let recent: Vec<_> = by_id(&ui, "recent-line")
                .iter()
                .map(|e| e.accessible_label().unwrap_or_default().to_string())
                .collect();
            silent.push(format!(
                "{id}: toast {toast:?}, note {}, recent {recent:?}",
                note.present
            ));
        }
        ui.hide().unwrap();
    }
    assert!(
        silent.is_empty(),
        "no reason on Home:\n{}",
        silent.join("\n")
    );
}
