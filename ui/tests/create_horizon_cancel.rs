//! «Nueva instancia» of Horizon against the real core: «Cancelar» while the build is being
//! fetched. GitHub is a local server that answers only when the test says so, and the build it
//! announces is already in the data folder, so nothing has to be signed.
#![cfg(unix)]

mod comun;
use comun::*;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use i_slint_backend_testing::ElementHandle;
use lcore::{Core, Options};
use shard_ui::backend::{self, Backend};
use shard_ui::controller::Controller;
use shard_ui::create_instance::{CoreCreate, CreateActions, CreateInstance, Engine, NewInstance};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::trash::Trash;
use shard_ui::{CreateInstanceState, MainWindow, Route};
use slint::ComponentHandle;
use slint::platform::PointerEventButton;

const VERSION: &str = "nightly-2026-12-04-abc1234";

/// The real actions, without asking Mojang for the list of Minecraft versions.
struct NoCatalogue(CoreCreate);

impl CreateActions for NoCatalogue {
    fn list_versions(&self, _: bool, _: u64) {}
    fn loader_versions(&self, loader: &str, mc: &str, attempt: u64) {
        self.0.loader_versions(loader, mc, attempt);
    }
    fn create(&self, new: &NewInstance, attempt: u64) {
        self.0.create(new, attempt);
    }
    fn cancel_create(&self) {
        self.0.cancel_create();
    }
    fn horizon(&self) -> bool {
        self.0.horizon()
    }
    fn bedrock(&self) -> bool {
        false
    }
    fn bedrock_engines(&self) {}
    fn engine_action(&self, _: &Engine) {}
}

/// The list of releases, held until `go`; `asked` tells that the request arrived.
fn github(asked: mpsc::Sender<()>, go: mpsc::Receiver<()>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let url = format!("{base}/releases");
    std::thread::spawn(move || {
        let assets: Vec<_> = [
            "horizon-linux-x86_64.tar.gz",
            "horizon-macos-arm64.zip",
            "horizon-macos-x64.zip",
            "SHA256SUMS",
            "SHA256SUMS.sig",
            "SHA256SUMS.v2.sig",
        ]
        .iter()
        .map(|n| format!(r#"{{"name":"{n}","browser_download_url":"{base}/dl/{n}","size":0}}"#))
        .collect();
        let body = format!(
            r#"[{{"tag_name":"nightly","name":"Nightly 2026-12-04 · abc1234","published_at":"2026-12-04T00:00:00Z","assets":[{}]}}]"#,
            assets.join(",")
        );
        for mut s in l.incoming().flatten() {
            let (mut req, mut buf) = (Vec::new(), [0u8; 1024]);
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let _ = asked.send(());
            let _ = go.recv();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

/// A build folder whose programs answer `--launch-api` as the real ones.
fn fake_build(dir: &Path) {
    let replies = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/horizon");
    for (program, reply) in [
        ("horizon-client", "client-launch-api.json"),
        ("horizon-prepare", "prepare-launch-api.json"),
    ] {
        let reply = std::fs::read_to_string(replies.join(reply)).unwrap();
        let path = dir.join(program);
        std::fs::write(&path, format!("#!/bin/sh\ncat <<'EOF'\n{reply}\nEOF\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn click_label(ui: &MainWindow, label: &str) {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay «{label}»"))
        .mock_single_click(PointerEventButton::Left);
}

#[test]
fn cancel_stops_the_creation() {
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
    let (asked_tx, asked) = mpsc::channel();
    let (go, go_rx) = mpsc::channel();
    let url = github(asked_tx, go_rx);
    let core = rt.block_on(async {
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        })
        .await
        .unwrap();
        core.update_settings(|s| s.horizon_releases_url = Some(url))
            .await
            .unwrap();
        let build = tempfile::tempdir().unwrap();
        fake_build(build.path());
        core.import_horizon_build(build.path(), Some(VERSION.into()), false)
            .await
            .unwrap();
        core
    });

    let b = Backend::new(core.clone(), rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    backend::install(ctl.clone());
    ctl.set_instances(vec![]);
    let rec = Recorder::default();
    let _detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let create = CreateInstance::new(&ui, ctl.clone(), Box::new(NoCatalogue(CoreCreate::new(b))));
    let trash = Trash::new(&ui, ctl.clone(), Box::new(rec), Box::new(|| fixtures::NOW));
    shard_ui::create_instance::dialog_hooks(&ctl, &create, &trash);
    ui.set_route(Route::Instances);
    ui.show().unwrap();

    // New instance, Horizon, «La más reciente», and «Crear».
    let press_create = || {
        ctl.new_instance();
        create.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)));
        click_label(&ui, "Horizon");
        let w = ui.as_weak();
        wait_hasta("se puede crear", 20, move || {
            w.unwrap().global::<CreateInstanceState>().get_can_create()
        });
        click_label(&ui, "Crear");
    };
    let cancel = || {
        click_label(&ui, "Cancelar");
        assert!(!ui.global::<CreateInstanceState>().get_open());
    };
    let created = {
        let (core, rt) = (core.clone(), rt.handle().clone());
        move || !rt.block_on(core.list_instances()).unwrap().is_empty()
    };

    // It takes long: «Cancelar». Then the answer arrives, and there is time for what goes on.
    press_create();
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(ui.global::<CreateInstanceState>().get_busy());
    cancel();
    go.send(()).unwrap();
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        assert!(!created(), "«Cancelar» did not stop the creation");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Already created when «Cancelar» arrives: it stays, and the list shows it.
    go.send(()).unwrap();
    press_create();
    let until = Instant::now() + Duration::from_secs(20);
    while !created() {
        assert!(Instant::now() < until, "it was not created");
        std::thread::sleep(Duration::from_millis(1));
    }
    cancel();
    wait_hasta("it is in the list", 20, move || {
        ctl.model.borrow().all.len() == 1
    });
}
