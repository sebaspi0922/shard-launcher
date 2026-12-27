//! The saved servers that never answer do not hold back the status of the others: each card shows
//! its own as soon as that server replies.
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and real time.

mod comun;
use comun::*;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Instant;

use lcore::servers::NewServer;
use lcore::{Core, Options};
use shard_ui::accounts::Accounts;
use shard_ui::accounts_backend::CoreAccounts;
use shard_ui::backend::{self, Backend};
use shard_ui::controller::Controller;
use shard_ui::servers::{CoreServers, Servers};
use shard_ui::{MainWindow, Route, ServersState};
use slint::{ComponentHandle, Model};

/// A Minecraft server that answers the status at once.
fn answering() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let _ = s.read(&mut [0; 512]);
            let json = br#"{"version":{"name":"1.21","protocol":767},"players":{"online":1,"max":20},"description":"up"}"#;
            let n = json.len() as u8;
            // Packet: length, id 0, length of the text, text (all the lengths fit in one byte).
            let mut packet = vec![n + 2, 0, n];
            packet.extend_from_slice(json);
            let _ = s.write_all(&packet);
        }
    });
    address
}

/// Known and online, by address.
fn card(ui: &MainWindow, address: &str) -> Option<(bool, bool)> {
    let items = ui.global::<ServersState>().get_items();
    items
        .iter()
        .find(|c| c.address == address)
        .map(|c| (c.known, c.online))
}

#[test]
fn silent_servers_do_not_hold_back_the_status_of_the_others() {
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
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    // Old servers, first in the list: the connection opens and nobody ever answers.
    let silent: Vec<_> = (0..10)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let mut saved: Vec<String> = silent
        .iter()
        .map(|l| l.local_addr().unwrap().to_string())
        .collect();
    let mute = saved[0].clone();
    let up = answering();
    saved.push(up.clone());
    for address in &saved {
        rt.block_on(core.add_server(NewServer {
            address: address.clone(),
            ..Default::default()
        }))
        .unwrap();
    }

    let backend = Backend::new(core, rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "en", Box::new(|| 0), Box::new(NoActions));
    backend::install(ctl.clone());
    let acc = Accounts::new(
        &ui,
        ctl.clone(),
        Box::new(CoreAccounts::new(backend.clone(), "en")),
        Box::new(|| 0),
    );
    let servers = Servers::new(
        &ui,
        ctl.clone(),
        acc,
        Box::new(CoreServers {
            backend: backend.clone(),
            lang: "en".into(),
        }),
    );
    ctl.on_refresh(move |_| servers.refresh());
    let started = Instant::now();
    backend.load();
    ui.set_route(Route::Servers);
    ui.show().unwrap();

    let (w, a) = (ui.as_weak(), up.clone());
    wait("the status of the server that answers", move || {
        card(&w.unwrap(), &a).is_some_and(|(known, _)| known)
    });
    let took = started.elapsed();
    assert_eq!(card(&ui, &up), Some((true, true)));
    assert_eq!(
        card(&ui, &mute),
        Some((false, false)),
        "the status of the server that answers at once came with the timeout of a silent one, after {took:?}"
    );

    // The silent ones end as not responding.
    let w = ui.as_weak();
    wait("the timeout of the silent ones", move || {
        saved
            .iter()
            .all(|a| card(&w.unwrap(), a) == Some((true, *a == up)))
    });
}
