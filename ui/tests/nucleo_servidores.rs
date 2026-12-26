//! Servers and Contenido against the real core (`lcore` in a temporary folder, no network):
//! real clicks and keyboard on the UI, the work in tokio (`servers::CoreServers`,
//! `content_backend`) and the results coming back through `invoke_from_event_loop`. It
//! checks what is left in `servers.json`.
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and
//! real time so the event loop runs.

mod comun;
use comun::*;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use i_slint_backend_testing::ElementHandle;
use lcore::instance::{LoaderKind, NewInstance};
use lcore::{Core, Options};
use shard_ui::accounts::Accounts;
use shard_ui::accounts_backend::CoreAccounts;
use shard_ui::backend::{self, Backend, CoreActions};
use shard_ui::content::Content;
use shard_ui::content_backend::CoreContent;
use shard_ui::controller::{Actions, Controller};
use shard_ui::launch::Failure;
use shard_ui::servers::{CoreServers, Servers};
use shard_ui::{ContentState, MainWindow, Route, ServersState};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};
use tokio::runtime::Runtime;

fn click_id(ui: &MainWindow, id: &str, i: usize) {
    let list = by_id(ui, id);
    let e = list.get(i).unwrap_or_else(|| panic!("no hay «{id}» #{i}"));
    e.mock_single_click(PointerEventButton::Left);
}

fn names(ui: &MainWindow) -> Vec<String> {
    let items = ui.global::<ServersState>().get_items();
    (0..items.row_count())
        .map(|i| items.row_data(i).unwrap().name.to_string())
        .collect()
}

/// Opens the add dialog, types the address and presses Enter.
fn add(ui: &MainWindow, address: &str) {
    // Without servers only the empty state offers it.
    let button = if by_id(ui, "add").is_empty() {
        "empty-action"
    } else {
        "add"
    };
    click_id(ui, button, 0);
    let w = ui.as_weak();
    wait("diálogo", move || {
        w.unwrap().global::<ServersState>().get_dialog_open()
    });
    // Make sure the field exists and takes focus before typing.
    let w = ui.as_weak();
    wait("campo", move || {
        by_id(&w.unwrap(), "field")
            .first()
            .is_some_and(|f| f.accessible_value().is_some())
    });
    type_line(ui, address);
    let (w, a) = (ui.as_weak(), address.to_owned());
    wait("dirección escrita", move || {
        let ui = w.unwrap();
        let st = ui.global::<ServersState>();
        !st.get_dialog_open() || st.get_dialog_address() == a.as_str()
    });
    let w = ui.as_weak();
    wait("guardado", move || {
        !w.unwrap().global::<ServersState>().get_dialog_open()
    });
}

/// Why `id` did not open, once its launch ends.
fn launch_failure(ctl: &Rc<Controller>, id: &'static str) -> Failure {
    ctl.play(id);
    let c = ctl.clone();
    wait("launch", move || {
        c.model.borrow().launches.state(id).failure.is_some()
    });
    let state = ctl.model.borrow().launches.state(id);
    state.failure.unwrap()
}

/// Bedrock signs in inside its engine: without an account in Shard it still gets as far as the
/// engine. It is one of another system, so that no real Minecraft opens here.
fn bedrock_opens_without_a_shard_account(ui: &MainWindow, backend: &Backend, rt: &Runtime) {
    let core = &backend.core;
    assert!(rt.block_on(core.accounts()).unwrap().accounts.is_empty());
    let engine = if cfg!(target_os = "macos") {
        "bedrock_on_linux"
    } else {
        "blockintosh"
    };
    for (name, game) in [
        ("Roca", game(LoaderKind::Bedrock, "latest", Some(engine))),
        ("Java", game(LoaderKind::Vanilla, "1.21", None)),
    ] {
        let name = name.into();
        rt.block_on(core.create_instance(NewInstance { name, game }))
            .unwrap();
    }
    let actions = Box::new(CoreActions(backend.clone()));
    let ctl = Controller::new(ui, "es", Box::new(|| 0), actions);
    backend::install(ctl.clone());
    let kind = |id| match launch_failure(&ctl, id) {
        Failure::Launch { kind, message, .. } => (kind, message),
        f => panic!("{f:?}"),
    };
    assert_eq!(kind("java").0, "account_not_found");
    let (kind, message) = kind("roca");
    assert_eq!(kind, "invalid_input", "{message}");
    assert!(
        message.contains("does not work on this system"),
        "{message}"
    );
}

#[test]
fn servidores_con_el_nucleo_real() {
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
    let backend = Backend::new(core.clone(), rt.handle().clone());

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
    let servers = Servers::new(
        &ui,
        ctl.clone(),
        acc,
        Box::new(CoreServers {
            backend: backend.clone(),
            lang: "es".into(),
        }),
    );
    let content = Content::new(
        &ui,
        ctl.clone(),
        Box::new(CoreContent {
            backend: backend.clone(),
            lang: "es".into(),
        }),
    );
    {
        let (s, c) = (servers.clone(), content.clone());
        ctl.on_refresh(move |_| {
            s.refresh();
            c.refresh();
        });
    }
    backend.load();
    ui.set_route(Route::Servers);
    ui.show().unwrap();

    // No servers: empty state.
    let w = ui.as_weak();
    wait("lista vacía", move || {
        w.unwrap().global::<ServersState>().get_loaded()
    });
    assert_eq!(by_id(&ui, "empty").len(), 1);

    // Two sign-ups with the keyboard; the name comes from the address.
    add(&ui, "127.0.0.1:1");
    add(&ui, "localhost:2");
    let w = ui.as_weak();
    wait("dos servidores", move || {
        w.unwrap().global::<ServersState>().get_items().row_count() == 2
    });
    let saved = rt.block_on(core.list_servers()).unwrap();
    assert_eq!(
        saved.iter().map(|s| s.address.as_str()).collect::<Vec<_>>(),
        ["127.0.0.1:1", "localhost:2"]
    );
    // A ping with no server on the other end ends in «No responde».
    let w = ui.as_weak();
    wait("estado", move || {
        w.unwrap()
            .global::<ServersState>()
            .get_items()
            .row_data(0)
            .is_some_and(|c| c.known && !c.online)
    });

    // Reordering saves the new order.
    let second = saved[1].id.clone();
    let first = names(&ui)[0].clone();
    ui.global::<ServersState>().invoke_move(second.into(), 0);
    // It already shows as moved, before the core answers.
    assert_eq!(names(&ui)[1], first);
    let c = core.clone();
    let h = rt.handle().clone();
    wait("orden guardado", move || {
        h.block_on(c.list_servers()).unwrap()[0].address == "localhost:2"
    });

    // Edit the name.
    click_id(&ui, "server-more", 0);
    let w = ui.as_weak();
    wait("menú", move || !by_id(&w.unwrap(), "menu-edit").is_empty());
    click_id(&ui, "menu-edit", 0);
    let w = ui.as_weak();
    wait("diálogo de editar", move || {
        w.unwrap().global::<ServersState>().get_dialog_editing()
    });
    ui.global::<ServersState>()
        .set_dialog_name("Pruebas".into());
    click_id(&ui, "filled", by_id(&ui, "filled").len() - 1);
    let w = ui.as_weak();
    wait("editado", move || {
        names(&w.unwrap())[0] == "Pruebas" && !w.unwrap().global::<ServersState>().get_dialog_open()
    });
    assert_eq!(rt.block_on(core.list_servers()).unwrap()[0].name, "Pruebas");

    // Remove with confirmation.
    click_id(&ui, "server-more", 0);
    let w = ui.as_weak();
    wait("menú", move || {
        !by_id(&w.unwrap(), "menu-remove").is_empty()
    });
    click_id(&ui, "menu-remove", 0);
    let w = ui.as_weak();
    wait("confirmación", move || {
        !by_id(&w.unwrap(), "confirm").is_empty()
    });
    let quitar = ElementHandle::find_by_accessible_label(&ui, "Quitar")
        .last()
        .unwrap();
    quitar.mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("quitado", move || {
        w.unwrap().global::<ServersState>().get_items().row_count() == 1
    });
    assert_eq!(rt.block_on(core.list_servers()).unwrap().len(), 1);

    // Contenido: the first search answers (results or, without network, the error with its
    // message).
    ui.set_route(Route::Content);
    let w = ui.as_weak();
    // Without painting, the page is not created until something walks the tree.
    assert_eq!(by_id(&ui, "search").len(), 1);
    wait("búsqueda", move || {
        let ui = w.unwrap();
        let st = ui.global::<ContentState>();
        st.get_started() && !st.get_loading()
    });
    let st = ui.global::<ContentState>();
    assert!(st.get_items().row_count() > 0 || !st.get_error_message().is_empty());
    drop(content);

    bedrock_opens_without_a_shard_account(&ui, &backend, &rt);
    ui.hide().unwrap();
    coming_back_asks_for_the_statuses_again();
    opening_servers_reads_the_list_again(&rt);
    removing_a_server_that_is_gone_takes_its_row(&rt);
    a_server_without_a_name_follows_its_new_address(&rt);
}

/// Servers alone, with a real core on `dir`.
struct Page {
    ui: MainWindow,
    servers: Rc<Servers>,
    core: Core,
    // They keep the page alive.
    _ctl: Rc<Controller>,
}

fn open_core(rt: &Runtime, dir: &Path, offline: bool) -> Core {
    rt.block_on(Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        offline,
        secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
        ..Default::default()
    }))
    .unwrap()
}

fn page(rt: &Runtime, dir: &Path, offline: bool, addresses: &[&str]) -> Page {
    let core = open_core(rt, dir, offline);
    for address in addresses {
        rt.block_on(core.add_server(lcore::servers::NewServer {
            name: (*address).into(),
            address: (*address).into(),
            instance_id: None,
            account_id: None,
        }))
        .unwrap();
    }
    let backend = Backend::new(core.clone(), rt.handle().clone());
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
    let servers = Servers::new(
        &ui,
        ctl.clone(),
        acc,
        Box::new(CoreServers {
            backend,
            lang: "es".into(),
        }),
    );
    let s = servers.clone();
    ctl.on_refresh(move |_| s.refresh());
    ui.show().unwrap();
    servers.shown();
    let p = Page {
        ui,
        servers,
        core,
        _ctl: ctl,
    };
    wait_checked(&p.ui, addresses.len());
    p
}

/// Waits until the page has `n` servers and all of them have been checked.
fn wait_checked(ui: &MainWindow, n: usize) {
    let w = ui.as_weak();
    wait("servers checked", move || {
        let ui = w.unwrap();
        let st = ui.global::<ServersState>();
        !st.get_pinging()
            && st.get_items().row_count() == n
            && st.get_items().iter().all(|s| s.known)
    });
}

/// Removes a server from another process, as `shard servers remove` does.
fn remove_outside(rt: &Runtime, dir: &Path, address: &str) {
    let other = open_core(rt, dir, true);
    let id = rt
        .block_on(other.list_servers())
        .unwrap()
        .into_iter()
        .find(|s| s.address == address)
        .unwrap()
        .id;
    rt.block_on(other.remove_server(&id)).unwrap();
}

/// Opening Servers shows the saved list, also when every status was already known.
fn opening_servers_reads_the_list_again(rt: &Runtime) {
    let dir = tempfile::tempdir().unwrap();
    let p = page(rt, dir.path(), true, &["127.0.0.1:1", "127.0.0.1:2"]);
    remove_outside(rt, dir.path(), "127.0.0.1:1");
    p.servers.shown();
    let w = p.ui.as_weak();
    wait("only the server that is left", move || {
        names(&w.unwrap()) == ["127.0.0.1:2"]
    });
    p.ui.hide().unwrap();
}

/// Removing a server that another process already removed does not leave its row there.
fn removing_a_server_that_is_gone_takes_its_row(rt: &Runtime) {
    let dir = tempfile::tempdir().unwrap();
    let p = page(rt, dir.path(), true, &["127.0.0.1:1", "127.0.0.1:2"]);
    let gone = rt.block_on(p.core.list_servers()).unwrap()[0].id.clone();
    remove_outside(rt, dir.path(), "127.0.0.1:1");
    p.ui.global::<ServersState>().invoke_remove(gone.into());
    let w = p.ui.as_weak();
    wait("the row goes away", move || {
        names(&w.unwrap()) == ["127.0.0.1:2"]
    });
    p.ui.hide().unwrap();
}

/// A server added without a name is called like its address, as the empty field says («El de la
/// dirección»), also after changing only the address.
fn a_server_without_a_name_follows_its_new_address(rt: &Runtime) {
    let dir = tempfile::tempdir().unwrap();
    let p = page(rt, dir.path(), true, &[]);
    p.ui.set_route(Route::Servers);
    add(&p.ui, "127.0.0.1:1");
    wait_checked(&p.ui, 1);
    let id = rt.block_on(p.core.list_servers()).unwrap()[0].id.clone();
    p.servers.open_dialog(Some(id));
    p.ui.global::<ServersState>()
        .set_dialog_address("127.0.0.1:2".into());
    click_id(&p.ui, "filled", by_id(&p.ui, "filled").len() - 1);
    let w = p.ui.as_weak();
    wait("saved", move || {
        !w.unwrap().global::<ServersState>().get_dialog_open()
    });
    let saved = rt.block_on(p.core.list_servers()).unwrap().remove(0);
    assert_eq!(saved.address, "127.0.0.1:2");
    assert_eq!(
        saved.name, "127.0.0.1:2",
        "it keeps the old address as name"
    );
    p.ui.hide().unwrap();
}

/// Counts how many times the statuses are asked for.
#[derive(Clone, Default)]
struct Asked(Rc<Cell<usize>>);

impl Actions for Asked {
    fn play(&self, _: &str) {}
    fn refresh_servers(&self) {
        self.0.set(self.0.get() + 1);
    }
}

/// With Home or Servers open, a server that answered nothing at login, or one that is off now, is
/// asked again when the person comes back to the window.
fn coming_back_asks_for_the_statuses_again() {
    let ui = MainWindow::new().unwrap();
    ui.set_animate_background(false);
    let asked = Asked::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(asked.clone()));
    backend::install(ctl.clone());
    let back = |route| {
        ui.set_route(route);
        shard_ui::window::came_back();
        // What came back to the UI thread has already run when this does.
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let d = done.clone();
        backend::post(move |_| d.store(true, std::sync::atomic::Ordering::SeqCst));
        wait("back in the window", move || {
            done.load(std::sync::atomic::Ordering::SeqCst)
        });
        asked.0.replace(0)
    };
    assert_eq!(back(Route::Home), 0, "at startup the list is on its way");
    ctl.set_servers(shard_ui::fixtures::sample_servers());
    assert_eq!(back(Route::Home), 1);
    assert_eq!(back(Route::Servers), 1);
    assert_eq!(back(Route::Settings), 0, "nobody sees them");
}
