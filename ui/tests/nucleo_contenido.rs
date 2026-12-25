//! Contenido tab against the real core (`lcore` in a temporary folder, no network): real
//! clicks on the UI, the work in tokio (`CoreContent`) and the results coming back through
//! `invoke_from_event_loop`. It checks what is left on disk (`mods/`).
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and
//! real time so the event loop runs.

mod comun;
use comun::*;

use std::sync::Arc;

use i_slint_backend_testing::ElementHandle;
use lcore::{Core, Options};
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use shard_ui::fixtures;
use shard_ui::inst_content::{CoreContent, InstContent};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::{InstContentState, InstanceTab, LoadState, MainWindow};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};

fn names(ui: &MainWindow) -> Vec<String> {
    ui.global::<InstContentState>()
        .get_rows()
        .iter()
        .map(|r| r.name.to_string())
        .collect()
}

#[test]
fn contenido_con_el_nucleo_real() {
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
    rt.block_on(fixtures::seed(&core)).unwrap();
    let id = "survival-amigos";
    let game = core.instance_game_dir(id).unwrap();
    let mods = game.join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("alfa.jar"), b"alfa").unwrap();
    std::fs::write(mods.join("beta.jar.disabled"), b"beta").unwrap();
    std::fs::create_dir_all(game.join("resourcepacks")).unwrap();
    std::fs::write(game.join("resourcepacks/pack.zip"), b"pack").unwrap();
    let backend = Backend::new(core.clone(), rt.handle().clone());

    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let _content = InstContent::new(&ui, &detail, Box::new(CoreContent(backend.clone())));
    ui.show().unwrap();
    detail.open(id, Some(InstanceTab::Content));

    // List read from disk; without network there are no new versions or icons.
    let w = ui.as_weak();
    wait("lista", move || {
        w.unwrap().global::<InstContentState>().get_load() == LoadState::Ready
    });
    let w = ui.as_weak();
    wait("actualizaciones", move || {
        !w.unwrap()
            .global::<InstContentState>()
            .get_updates_loading()
    });
    assert_eq!(names(&ui), ["alfa.jar", "beta.jar", "pack.zip"]);
    let st = ui.global::<InstContentState>();
    let counts: Vec<i32> = st.get_filters().iter().map(|p| p.count).collect();
    assert_eq!(counts, [3, 2, 1, 0]);
    assert_eq!(st.get_unknown_count(), 3);
    assert!(!st.get_rows().row_data(1).unwrap().enabled);

    // Desactivar alfa.jar: en disco pasa a alfa.jar.disabled.
    by_id(&ui, "content-switch")[0].mock_single_click(PointerEventButton::Left);
    let m = mods.clone();
    wait("alfa desactivado en disco", move || {
        m.join("alfa.jar.disabled").exists() && !m.join("alfa.jar").exists()
    });
    assert!(
        !ui.global::<InstContentState>()
            .get_rows()
            .row_data(0)
            .unwrap()
            .enabled
    );

    // Remove beta with the confirmation: the file disappears and the list is read again.
    by_id(&ui, "content-remove")[1].mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("diálogo", move || {
        !by_id(&w.unwrap(), "confirm-remove").is_empty()
    });
    let accept = ElementHandle::find_by_accessible_label(&ui, "Quitar")
        .last()
        .unwrap();
    accept.mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("beta quitado", move || {
        names(&w.unwrap()) == ["alfa.jar", "pack.zip"]
    });
    assert!(!mods.join("beta.jar.disabled").exists());
    assert_eq!(ui.get_toast_message(), "«beta.jar» quitado");

    // Identify without network: core error with its text, nothing changes.
    by_id(&ui, "identify-play")[0].mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("aviso de identificar", move || {
        let ui = w.unwrap();
        ui.get_toast_error() && !ui.global::<InstContentState>().get_identifying()
    });
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "errOffline")
    );
    assert!(mods.join("alfa.jar.disabled").exists());

    a_repeated_disabled_mod_is_not_invalid_input(&ui, &mods, &detail);
    drop(rt);
}

/// A mod with an old disabled copy next to it cannot be turned off: the notice says something
/// about that, because the person typed nothing.
fn a_repeated_disabled_mod_is_not_invalid_input(
    ui: &MainWindow,
    mods: &std::path::Path,
    detail: &InstanceDetail,
) {
    std::fs::write(mods.join("gamma.jar"), b"new").unwrap();
    std::fs::write(mods.join("gamma.jar.disabled"), b"old").unwrap();
    detail.select_tab(InstanceTab::Settings);
    detail.select_tab(InstanceTab::Content);
    ui.set_toast_message("".into());
    let w = ui.as_weak();
    wait("gamma on the list", move || {
        w.unwrap()
            .global::<InstContentState>()
            .get_rows()
            .iter()
            .any(|r| r.name == "gamma.jar" && r.enabled)
    });
    let row = ui
        .global::<InstContentState>()
        .get_rows()
        .iter()
        .position(|r| r.name == "gamma.jar" && r.enabled)
        .unwrap();
    by_id(ui, "content-switch")[row].mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("the notice", move || {
        !w.unwrap().get_toast_message().is_empty()
    });
    assert!(ui.get_toast_error());
    assert!(mods.join("gamma.jar").exists());
    assert_ne!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "errInvalidInput")
    );
}
