//! A Join that fails and its «Retry»: it opens the game in the same server or world, with the same
//! account. `Recorder` notes what the UI asks the core for; nothing is launched.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::{by_id, click, settle};

use lcore::instance::LoaderKind;
use lcore::lan::{JoinInstance, JoinPlan};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::friends::{Check, Friends};
use shard_ui::instance::InstanceDetail;
use shard_ui::join::JoinFriend;
use shard_ui::launch::Failure;
use shard_ui::{InstanceState, InstanceTab, JoinState, MainWindow, Route};
use slint::ComponentHandle;

const ID: &str = "survival-amigos";

fn cut_off() -> Failure {
    Failure::Launch {
        kind: "network".into(),
        cause: Some("dns".into()),
        message: "dns error".into(),
    }
}

/// The launch of `ID` fails and its play button, `button`, is pressed again.
fn retry(ui: &MainWindow, ctl: &Controller, rec: &Recorder, button: &str) -> Vec<String> {
    ctl.launch_done(ID, Err(cut_off()));
    settle();
    rec.take();
    press(ui, rec, button, "Retry")
}

/// Presses the play button, which says `label`, and returns the launches asked for.
fn press(ui: &MainWindow, rec: &Recorder, button: &str, label: &str) -> Vec<String> {
    let play = by_id(ui, button).remove(0);
    assert_eq!(play.accessible_label().as_deref(), Some(label));
    click(&play);
    let mut asked = rec.take();
    asked.retain(|a| a.starts_with("play ") || a.starts_with("join "));
    asked
}

#[test]
fn retry_after_a_failed_join_enters_the_same_place() {
    comun::plataforma();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    ctl.set_account(Some("Nadia"));
    let mut servers = fixtures::sample_servers();
    servers[0].account_id = Some("rulo".into());
    ctl.set_servers(servers);
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let friends = Friends::new(&ui, &detail, Box::new(rec.clone()));
    let join = JoinFriend::new(&ui, ctl.clone(), Box::new(rec.clone()));
    ui.show().unwrap();

    // Home: Join of the first server, whose instance is the big one.
    ui.set_route(Route::Home);
    settle();
    rec.take();
    click(&by_id(&ui, "server-join")[0]);
    let first = rec.take();
    assert_eq!(
        first,
        [format!("join {ID} mc.amigos.example Some(\"rulo\")")]
    );
    let server = (first, retry(&ui, &ctl, &rec, "hero-play-btn"));
    ctl.launch_done(ID, Err(cut_off()));

    // «Join a friend»: Shard goes to the page of the instance, and there is its Retry.
    ui.set_route(Route::Servers);
    ui.invoke_route_changed(Route::Servers);
    settle();
    click(&by_id(&ui, "join-friend")[0]);
    let st = ui.global::<JoinState>();
    st.set_code("tierra-roja.cl.e4mc.link".into());
    st.invoke_edited();
    settle();
    click(&by_id(&ui, "join-accept")[0]);
    rec.take();
    join.planned(
        join.attempt(),
        Ok(JoinPlan {
            address: "tierra-roja.cl.e4mc.link".into(),
            mc: "1.21.4".into(),
            loader: LoaderKind::Fabric,
            instance: Some(JoinInstance {
                id: ID.into(),
                name: "Survival con amigos".into(),
            }),
            missing_mods: Vec::new(),
            unnamed_mods: 0,
            account: Some("nadia".into()),
        }),
    );
    settle();
    let first = vec![rec.take().remove(0)];
    assert_eq!(
        first,
        [format!(
            "join {ID} tierra-roja.cl.e4mc.link Some(\"nadia\")"
        )]
    );
    let friend = (first, retry(&ui, &ctl, &rec, "header-play"));

    assert_eq!(
        [server.1, friend.1],
        [server.0, friend.0],
        "Retry repeats the Join that failed"
    );

    // Without the error it is «Play» again, and the Join is forgotten.
    ctl.launch_done(ID, Err(cut_off()));
    ui.global::<InstanceState>().invoke_dismiss_failure();
    settle();
    let plain = [format!("play {ID}")];
    assert_eq!(press(&ui, &rec, "header-play", "Play"), plain);
    assert_eq!(retry(&ui, &ctl, &rec, "header-play"), plain);

    // The button of the Friends tab says «Play» also after a failed Join: it is a plain one.
    ctl.launch_done(ID, Err(cut_off()));
    assert!(ctl.enter(ID, "tierra-roja.cl.e4mc.link", Some("nadia")));
    ctl.launch_done(ID, Err(cut_off()));
    detail.open(ID, Some(InstanceTab::Friends));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    friends.checked(ID, Ok(Check::Enabled));
    settle();
    rec.take();
    assert_eq!(press(&ui, &rec, "friends-action", "Play"), plain);

    // The server was edited because of the failure: Retry enters it as it is now. If it was removed,
    // it is a plain one.
    ctl.launch_done(ID, Err(cut_off()));
    ui.set_route(Route::Home);
    settle();
    let mut servers = ctl.servers().unwrap();
    ctl.join(&servers[0].id);
    servers[0].address = "new.amigos.example".into();
    servers[0].account_id = None;
    ctl.set_servers(servers.clone());
    assert_eq!(
        retry(&ui, &ctl, &rec, "hero-play-btn"),
        [format!("join {ID} new.amigos.example None")]
    );
    servers.remove(0);
    ctl.set_servers(servers);
    assert_eq!(retry(&ui, &ctl, &rec, "hero-play-btn"), plain);
}
