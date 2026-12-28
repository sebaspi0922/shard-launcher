//! Explore opened for the first time without a connection: once it is back, «Reintentar» also
//! brings the versions of the Minecraft filter. Against the real core in a temporary folder;
//! the connection that comes back is the list of versions arriving in the HTTP cache.

mod comun;
use comun::*;

use std::sync::Arc;

use lcore::{Core, Options};
use shard_ui::backend::{self, Backend};
use shard_ui::content::Content;
use shard_ui::content_backend::CoreContent;
use shard_ui::controller::Controller;
use shard_ui::{ContentState, MainWindow, Route};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};

#[test]
fn retrying_in_explore_brings_the_versions_of_the_filter() {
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
    let ctl = Controller::new(&ui, "en", Box::new(|| 0), Box::new(NoActions));
    backend::install(ctl.clone());
    let content = Content::new(
        &ui,
        ctl.clone(),
        Box::new(CoreContent {
            backend: backend.clone(),
            lang: "en".into(),
        }),
    );
    ctl.on_refresh(move |_| content.refresh());
    ui.set_route(Route::Content);
    ui.show().unwrap();
    assert_eq!(by_id(&ui, "search").len(), 1);
    let versions = |ui: &MainWindow| {
        let l = ui.global::<ContentState>().get_mc_options();
        l.iter().map(|o| o.value.to_string()).collect::<Vec<_>>()
    };
    // The search and the versions fail each on its own, and only the search shows it.
    let (w, start) = (ui.as_weak(), std::time::Instant::now());
    wait("first search", move || {
        w.unwrap().global::<ContentState>().get_has_error() && start.elapsed().as_millis() > 1000
    });
    assert_eq!(versions(&ui), [""], "without a connection there are none");

    // Each file of the cache is named after the SHA-256 of its URL: this is Mojang's list.
    let body = serde_json::json!({
        "latest": {"release": "1.21.4", "snapshot": "1.21.4"},
        "versions": [{"id": "1.21.4", "type": "release", "url": "https://example.com/v.json"}],
    });
    let entry = serde_json::json!({
        "url": "", "etag": null, "last_modified": null, "fetched_at": 0, "body": body.to_string(),
    });
    let cache = dir.path().join("cache/http");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(
        cache.join("9c296fb69d043e1c04fe6e89ac891427.json"),
        entry.to_string(),
    )
    .unwrap();
    let m = rt.block_on(backend.core.version_manifest()).unwrap();
    assert_eq!(m.versions.len(), 1, "now the core has the list");

    by_id(&ui, "retry")[0].mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("versions after retrying", move || {
        versions(&w.unwrap()) == ["", "1.21.4"]
    });
}
