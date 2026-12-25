//! Servers with a `servers.json` that cannot be read, against the real core in a temporary
//! folder: the page says so and, once the file is repaired, Refresh reads it.
//!
//! A single `#[test]` (Slint's test backend starts once per process).

mod comun;
use comun::*;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::{Core, Options};
use shard_ui::accounts::Accounts;
use shard_ui::accounts_backend::CoreAccounts;
use shard_ui::backend::{self, Backend};
use shard_ui::controller::Controller;
use shard_ui::servers::{CoreServers, Servers};
use shard_ui::{MainWindow, Route, ServersState};
use slint::{ComponentHandle, Model};

/// Whether `cond` holds within `secs` seconds.
fn holds(secs: u64, cond: impl Fn() -> bool + 'static) -> bool {
    let (ok, start) = (Rc::new(Cell::new(false)), Instant::now());
    let seen = ok.clone();
    wait_hasta("", secs + 5, move || {
        seen.set(cond());
        seen.get() || start.elapsed() > Duration::from_secs(secs)
    });
    ok.get()
}

#[test]
fn a_broken_servers_file_is_told_and_refresh_reads_it_once_repaired() {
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
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    // A server saved by Shard, and a hand edit that leaves out the last brace.
    rt.block_on(core.add_server(lcore::servers::NewServer {
        name: "Casa".into(),
        address: "127.0.0.1:1".into(),
        instance_id: None,
        account_id: None,
    }))
    .unwrap();
    let good = std::fs::read_to_string(core.servers_file()).unwrap();
    std::fs::write(core.servers_file(), good.trim_end().trim_end_matches('}')).unwrap();

    let backend = Backend::new(core, rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
    backend::install(ctl.clone());
    let acc = Accounts::new(
        &ui,
        ctl.clone(),
        Box::new(CoreAccounts::new(backend.clone(), "es")),
        Box::new(|| 0),
    );
    let _servers = Servers::new(
        &ui,
        ctl.clone(),
        acc,
        Box::new(CoreServers {
            backend: backend.clone(),
            lang: "es".into(),
        }),
    );
    let s = _servers.clone();
    ctl.on_refresh(move |_| s.refresh());
    ui.set_route(Route::Servers);
    ui.show().unwrap();
    backend.load();
    // Without painting, the page is not created until something walks the tree.
    assert_eq!(by_id(&ui, "refresh").len(), 1);

    let w = ui.as_weak();
    let told = holds(4, move || {
        let ui = w.unwrap();
        ui.get_toast_error() || !by_id(&ui, "servers-error").is_empty()
    });
    let w = ui.as_weak();
    let query_ends = holds(4, move || {
        !w.unwrap().global::<ServersState>().get_pinging()
    });

    std::fs::write(backend.core.servers_file(), &good).unwrap();
    click(&by_id(&ui, "refresh")[0]);
    let w = ui.as_weak();
    let read_again = holds(4, move || {
        let st = w.unwrap().global::<ServersState>().get_items();
        st.row_count() == 1
    });
    assert_eq!(
        (told, query_ends, read_again),
        (true, true, true),
        "(the person is told, the query ends, Refresh reads the repaired file)"
    );
}
