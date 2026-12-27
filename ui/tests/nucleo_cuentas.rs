//! Accounts against the real core (`lcore` in a temporary folder, no network and with
//! secrets in memory): real clicks and keyboard on the UI, the work in tokio
//! (`accounts_backend`) and the results coming back through `invoke_from_event_loop`. It
//! checks what is left in `accounts.json`.
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and
//! real time so the event loop runs.

mod comun;
use comun::*;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use i_slint_backend_testing::ElementHandle;
use lcore::{Core, Options};
use shard_ui::accounts::Accounts;
use shard_ui::accounts_backend::{CoreAccounts, CoreSkins};
use shard_ui::backend::{Backend, launch_account};
use shard_ui::controller::Controller;
use shard_ui::curseforge::{Keys, NoKeys};
use shard_ui::fixtures;
use shard_ui::skins::Skins;
use shard_ui::{
    AccountsState, CurseforgeKey, HomeState, LoginPhase, MainWindow, Route, SkinsState,
};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};

fn click_label(ui: &MainWindow, label: &str) {
    by_label(ui, label).mock_single_click(PointerEventButton::Left);
}

/// Opens the offline sign-up from the accounts panel.
fn open_dialog(ui: &MainWindow) {
    ui.global::<AccountsState>().set_panel_open(true);
    let w = ui.as_weak();
    wait("panel", move || {
        w.unwrap().global::<AccountsState>().get_panel_open()
    });
    let label = "Añadir cuenta offline";
    let item = ElementHandle::find_by_accessible_label(ui, label)
        .find(|e| e.accessible_id().as_deref() == Some("action"))
        .unwrap_or_else(|| panic!("no hay «{label}» en el panel"));
    item.mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("diálogo de alta", move || {
        w.unwrap().global::<AccountsState>().get_offline_open()
    });
}

#[test]
fn cuentas_con_el_nucleo_real() {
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
    let clock = Instant::now();
    let acc = Accounts::new(
        &ui,
        ctl.clone(),
        Box::new(CoreAccounts::new(backend.clone(), "es")),
        Box::new(move || clock.elapsed().as_millis() as u64),
    );
    let _skins = Skins::new(
        &ui,
        ctl.clone(),
        acc.clone(),
        Box::new(CoreSkins {
            backend: backend.clone(),
            lang: "es".into(),
        }),
    );
    ui.show().unwrap();

    // No accounts.
    let s = ui.as_weak();
    wait("lista vacía", move || {
        !s.unwrap().global::<AccountsState>().get_loading()
    });
    assert!(!ui.get_account().present);

    // Offline sign-up from the panel, with the keyboard.
    for name in ["Steve_01", "Alex"] {
        open_dialog(&ui);
        type_line(&ui, name);
        let (w, n) = (ui.as_weak(), name.to_owned());
        wait("cuenta añadida", move || {
            w.unwrap().get_toast_message() == format!("Cuenta «{n}» añadida")
        });
    }
    let s = ui.as_weak();
    wait("dos cuentas", move || {
        s.unwrap().global::<AccountsState>().get_items().row_count() == 2
    });
    let file = rt.block_on(core.accounts()).unwrap();
    let names: Vec<_> = file.accounts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Steve_01", "Alex"]);
    let active = file.active_account().unwrap().name.clone();
    assert_eq!(ui.get_account().name, active.as_str());

    // Invalid name: the core is not touched.
    open_dialog(&ui);
    type_line(&ui, "no vale");
    assert!(ui.global::<AccountsState>().get_offline_open());
    click_label(&ui, "Cancelar");
    assert_eq!(rt.block_on(core.accounts()).unwrap().accounts.len(), 2);

    // Switch to the other one from the panel.
    let other = if active == "Alex" { "Steve_01" } else { "Alex" };
    ui.global::<AccountsState>().set_panel_open(true);
    click_label(&ui, other);
    let (w, o) = (ui.as_weak(), other.to_owned());
    wait("cuenta activa", move || {
        w.unwrap().get_account().name == o.as_str()
    });
    assert_eq!(
        rt.block_on(core.accounts())
            .unwrap()
            .active_account()
            .unwrap()
            .name,
        other
    );

    // Skins with an offline account: the empty state for offline.
    ui.set_route(Route::Skins);
    assert!(ui.global::<SkinsState>().get_has_account());
    assert!(!ui.global::<SkinsState>().get_microsoft());

    // Microsoft login: it does not stay asking for the code. From the SISU login the core asks
    // for the code even in no-network mode, so either the error (no network) or the code (with
    // network) is valid; cancel closes it.
    ui.global::<AccountsState>().invoke_add_microsoft();
    let s = ui.as_weak();
    wait("respuesta del login", move || {
        matches!(
            s.unwrap().global::<AccountsState>().get_login_phase(),
            LoginPhase::Failed | LoginPhase::Code
        )
    });
    if ui.global::<AccountsState>().get_login_phase() == LoginPhase::Failed {
        assert!(!ui.global::<AccountsState>().get_login_error().is_empty());
    } else {
        assert!(!ui.global::<AccountsState>().get_user_code().is_empty());
    }
    click_label(&ui, "Cancelar");
    assert!(!ui.global::<AccountsState>().get_login_open());

    // Remove with confirmation.
    ui.global::<AccountsState>().set_panel_open(true);
    let remove = ElementHandle::find_by_accessible_label(&ui, "Quitar")
        .next()
        .unwrap();
    remove.mock_single_click(PointerEventButton::Left);
    let confirm = ElementHandle::find_by_accessible_label(&ui, "Quitar")
        .last()
        .unwrap();
    confirm.mock_single_click(PointerEventButton::Left);
    let s = ui.as_weak();
    wait("una cuenta", move || {
        s.unwrap().global::<AccountsState>().get_items().row_count() == 1
    });
    assert_eq!(rt.block_on(core.accounts()).unwrap().accounts.len(), 1);

    a_repeated_offline_account_is_not_invalid_input(&ui);
    without_a_core_the_key_dialog_does_not_wait_forever(&ui, ctl);
    drop(_skins);
    drop(acc);
    ui.hide().unwrap();
    the_panel_marks_the_account_the_game_opens_with(&rt);
}

/// `shard account use` in a terminal with the app open: when the panel opens, the account it
/// marks is the one the game opens with.
fn the_panel_marks_the_account_the_game_opens_with(rt: &tokio::runtime::Runtime) {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        rt.block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap()
    };
    let core = open();
    let alex = rt.block_on(core.add_offline_account("Alex")).unwrap();
    let steve = rt.block_on(core.add_offline_account("Steve_01")).unwrap();
    rt.block_on(core.set_active_account(&alex.id)).unwrap();
    let backend = Backend::new(core.clone(), rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let now = Rc::new(Cell::new(fixtures::NOW));
    let clock = now.clone();
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(move || clock.get()),
        Box::new(NoActions),
    );
    shard_ui::backend::install(ctl.clone());
    ctl.set_instances(fixtures::sample_instances());
    let _acc = Accounts::new(
        &ui,
        ctl,
        Box::new(CoreAccounts::new(backend, "es")),
        Box::new(|| 0),
    );
    ui.show().unwrap();
    let w = ui.as_weak();
    wait("Alex is the active account", move || {
        w.unwrap().get_account().name == "Alex"
    });

    // Another process changes it.
    rt.block_on(open().set_active_account(&steve.id)).unwrap();
    let launches = rt.block_on(launch_account(&core, None)).unwrap();
    assert_eq!(launches.name, "Steve_01");

    ui.global::<AccountsState>().set_panel_open(true);
    let w = ui.as_weak();
    wait(
        "the panel marks the account the game opens with",
        move || {
            let ui = w.unwrap();
            // Looking for the panel makes it exist: nothing is painted here.
            !by_id(&ui, "panel").is_empty()
                && ui
                    .global::<AccountsState>()
                    .get_items()
                    .iter()
                    .any(|a| a.active && a.name == "Steve_01")
        },
    );

    // With the panel closed, coming back to the window is enough; the hours that went by count too.
    ui.global::<AccountsState>().set_panel_open(false);
    rt.block_on(open().set_active_account(&alex.id)).unwrap();
    now.set(fixtures::NOW + 48 * 3600);
    let before = ui.global::<HomeState>().get_hero().last_ago;
    shard_ui::window::came_back();
    let w = ui.as_weak();
    wait("the window is up to date", move || {
        let ui = w.unwrap();
        ui.get_account().name == "Alex"
            && ui.global::<HomeState>().get_hero().last_ago == before + 48 * 3600
    });
}

/// The data folder could not be opened: there is nowhere to save the key, and the dialog says so.
fn without_a_core_the_key_dialog_does_not_wait_forever(ui: &MainWindow, ctl: Rc<Controller>) {
    let _keys = Keys::new(ui, ctl, Box::new(NoKeys));
    let ck = ui.global::<CurseforgeKey>();
    ck.invoke_open_dialog();
    ck.invoke_save("abc123".into());
    assert!(ck.get_saving());
    let w = ui.as_weak();
    wait("the answer", move || {
        !w.unwrap().global::<CurseforgeKey>().get_saving()
    });
    assert!(ck.get_dialog_open() && ui.get_toast_error());
}

/// Adding the account that is already there: the name is fine, so the error says something else.
fn a_repeated_offline_account_is_not_invalid_input(ui: &MainWindow) {
    let st = ui.global::<AccountsState>();
    let name = st.get_items().row_data(0).unwrap().name;
    open_dialog(ui);
    type_line(ui, &name);
    let w = ui.as_weak();
    wait("the error", move || {
        !w.unwrap()
            .global::<AccountsState>()
            .get_offline_error()
            .is_empty()
    });
    let error = st.get_offline_error();
    click_label(ui, "Cancelar");
    assert_ne!(error, shard_ui::i18n::text("es", "errInvalidInput"));
}
