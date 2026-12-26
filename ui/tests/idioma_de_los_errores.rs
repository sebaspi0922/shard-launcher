//! After changing the language, the errors of the screens come in the new one: against the real
//! core, with the actions built once at startup as `main` does.

mod comun;
use comun::*;

use std::sync::Arc;

use lcore::{Core, Options};
use shard_ui::backend::{self, Backend};
use shard_ui::content::Content;
use shard_ui::content_backend::CoreContent;
use shard_ui::controller::Controller;
use shard_ui::{ContentState, MainWindow, Route, i18n};
use slint::ComponentHandle;
use slint::platform::PointerEventButton;

#[test]
fn an_error_after_changing_the_language_comes_in_the_new_one() {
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
    let backend = Backend::new(core, rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
    backend::install(ctl.clone());
    let content = Content::new(
        &ui,
        ctl.clone(),
        Box::new(CoreContent {
            backend: backend.clone(),
            lang: ctl.shared_lang(),
        }),
    );
    let c = content.clone();
    ctl.on_refresh(move |_| c.refresh());
    ui.set_route(Route::Content);
    ui.show().unwrap();
    assert_eq!(by_id(&ui, "search").len(), 1);
    let failed = |what: &str, after: u64| {
        let (w, c) = (ui.as_weak(), content.clone());
        wait(what, move || {
            let ui = w.unwrap();
            let st = ui.global::<ContentState>();
            c.search_state().generation() > after
                && st.get_started()
                && !st.get_loading()
                && st.get_has_error()
        });
        ui.global::<ContentState>().get_error_message().to_string()
    };
    assert_eq!(failed("Spanish", 0), i18n::text("es", "errOffline"));
    // What Settings and the first run do when another language is chosen.
    ctl.set_language("en");
    let before = content.search_state().generation();
    by_id(&ui, "retry")[0].mock_single_click(PointerEventButton::Left);
    assert_eq!(failed("English", before), i18n::text("en", "errOffline"));
}
