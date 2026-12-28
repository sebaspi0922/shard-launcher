//! Servers: a Bedrock instance cannot enter a server by address (`Core::launch` ignores it),
//! so the dialog does not propose it and a card that has it does not offer Join.
//! A single `#[test]` (Slint's test backend starts once per process).

mod comun;
use comun::settle;

use std::rc::Rc;

use shard_ui::accounts::Accounts;
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::home::Server;
use shard_ui::servers::Servers;
use shard_ui::{HomeState, MainWindow, Route, ServersState};
use slint::{ComponentHandle, Model};

#[test]
fn servers_do_not_offer_bedrock_to_join() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    // The last one played is Bedrock: Home shows it.
    let list = comun::mixta();
    let mut bedrock = list
        .iter()
        .find(|r| r.edition == "bedrock")
        .expect("a Bedrock instance")
        .clone();
    bedrock.last_played = Some(fixtures::NOW - 60);
    let id = bedrock.id.clone();
    let mut list: Vec<_> = list.into_iter().filter(|r| r.id != id).collect();
    list.insert(0, bedrock);
    ctl.set_instances(list);
    assert_eq!(ctl.home_instance_id().as_deref(), Some(id.as_str()));
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    let servers: Rc<Servers> = Servers::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    ctl.set_servers(vec![Server {
        id: "s1".into(),
        name: "Friends".into(),
        address: "mc.amigos.example".into(),
        instance_id: Some(id.clone()),
        account_id: None,
    }]);
    ui.set_route(Route::Servers);
    ui.show().unwrap();
    servers.refresh();
    settle();
    rec.take();

    let st = ui.global::<ServersState>();
    let mut wrong = vec![];

    // Add server: what the dialog proposes.
    servers.open_dialog(None);
    settle();
    if st.get_dialog_instance() == id.as_str() {
        wrong.push(format!("the dialog proposes the Bedrock instance «{id}»"));
    }
    assert_ne!(
        st.get_dialog_instance(),
        "",
        "one that can enter is proposed"
    );
    if st
        .get_dialog_instance_options()
        .iter()
        .any(|o| o.value == id.as_str())
    {
        wrong.push(format!("the dialog lists the Bedrock instance «{id}»"));
    }
    st.invoke_dialog_close();
    settle();

    // A server that already has it: Join would open Bedrock and drop the address.
    let card = st.get_items().row_data(0).unwrap();
    if card.can_join {
        wrong.push(format!("the card offers «{}»", card.join_tooltip));
    }
    let home = ui.global::<HomeState>().get_servers().row_data(0).unwrap();
    if home.can_join {
        wrong.push("Home offers to join".into());
    }
    // And both say why.
    for tooltip in [card.join_tooltip, home.tooltip] {
        if !tooltip.contains("is Bedrock") {
            wrong.push(format!("the reason is «{tooltip}»"));
        }
    }
    st.invoke_join("s1".into());
    settle();
    let done = rec.take();
    if !done.is_empty() {
        wrong.push(format!("Join did {done:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
