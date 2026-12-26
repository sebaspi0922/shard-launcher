//! A Horizon instance never becomes a Java one from its menu. Its build brings the Minecraft
//! version, so the menu offers the newer build («Actualizar loader») and not «Cambiar versión»,
//! whose list only has Java loaders: it used to open with Vanilla chosen, and picking 26.4.1
//! there turned the instance into Vanilla. Against the real core, with fake builds and a local
//! release list.
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and real time.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod comun;
use comun::*;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use lcore::instance::LoaderKind;
use lcore::{Core, Options};
use shard_ui::backend::{self, Backend};
use shard_ui::change_version::{ChangeVersion, CoreChangeVersion};
use shard_ui::controller::Controller;
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::{ChangeVersionState, InstanceState, MainWindow, Route};
use slint::ComponentHandle;
use slint::platform::PointerEventButton;

const OLD: &str = "nightly-2026-12-13-7ec3f5b";
const NEW: &str = "nightly-2026-12-25-abc1234";

/// A build folder whose two programs answer `--launch-api` for Minecraft `mc`.
fn fake_build(dir: &Path, mc: &str) {
    std::fs::create_dir_all(dir).unwrap();
    for (name, api) in [
        (
            "horizon-client",
            include_str!("../../core/tests/fixtures/horizon/client-launch-api.json"),
        ),
        (
            "horizon-prepare",
            include_str!("../../core/tests/fixtures/horizon/prepare-launch-api.json"),
        ),
    ] {
        let api = api.replace(r#""minecraft": "26.3""#, &format!(r#""minecraft": "{mc}""#));
        let exe = dir.join(name);
        std::fs::write(&exe, format!("#!/bin/sh\ncat <<'EOT'\n{api}\nEOT\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(dir.join("research-lock.json"), "{}").unwrap();
}

/// Serves the release list, whose newest build is [`NEW`]; returns its address.
fn release_server() -> String {
    let assets = [
        "horizon-linux-x86_64.tar.gz",
        "SHA256SUMS",
        "SHA256SUMS.v2.sig",
    ]
    .map(|n| format!(r#"{{"name": "{n}", "browser_download_url": "http://127.0.0.1:1/{n}"}}"#))
    .join(",");
    let body = format!(
        r#"[{{"tag_name": "nightly", "name": "Nightly 2026-12-25 · abc1234",
            "published_at": "2026-12-25T00:00:00Z", "assets": [{assets}]}}]"#
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/releases", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

fn click_label(ui: &MainWindow, label: &str) {
    by_label(ui, label).mock_single_click(PointerEventButton::Left);
}

#[test]
fn horizon_moves_to_the_newest_build_and_stays_horizon() {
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
    let url = release_server();
    let (core, id) = rt.block_on(async {
        let core = Core::open(Options {
            data_dir: Some(dir.path().join("data")),
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        })
        .await
        .unwrap();
        core.update_settings(|s| s.horizon_releases_url = Some(url))
            .await
            .unwrap();
        for (tag, mc) in [(OLD, "26.3"), (NEW, "26.4.1")] {
            let folder = dir.path().join(tag);
            fake_build(&folder, mc);
            core.import_horizon_build(&folder, None, false)
                .await
                .unwrap();
        }
        let (i, _) = core
            .create_horizon_instance("Rust", OLD, false)
            .await
            .unwrap();
        (core, i.unwrap().id)
    });
    let mods = core.instance_game_dir(&id).unwrap().join("horizon-mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("mapa.hmod"), "mod").unwrap();

    let b = Backend::new(core.clone(), rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
    backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(b.clone())));
    let _change = ChangeVersion::new(&ui, detail.clone(), Box::new(CoreChangeVersion(b.clone())));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    b.load();
    let c = ctl.clone();
    wait("la lista", move || !c.model.borrow().all.is_empty());
    detail.open(&id, None);
    let d = detail.clone();
    wait("detalle cargado", move || d.detail().is_some());

    // «Cambiar versión» is not there, and asking for it anyway does not open its dialog.
    let to = "Actualizar loader a nightly 2026-12-25";
    click_label(&ui, "Más opciones");
    let w = ui.as_weak();
    wait("la build nueva en el menú", move || {
        !all_by_label(&w.unwrap(), to).is_empty()
    });
    assert!(all_by_label(&ui, "Cambiar versión").is_empty());
    ui.global::<InstanceState>().invoke_change_version();
    assert!(!ui.global::<ChangeVersionState>().get_open());

    // The newer build, with its Minecraft and a backup first.
    click_label(&ui, to);
    let w = ui.as_weak();
    wait("aviso", move || !w.unwrap().get_toast_message().is_empty());
    assert_eq!(
        ui.get_toast_message(),
        "Loader actualizado a nightly 2026-12-25"
    );
    let game = rt.block_on(core.get_instance(&id)).unwrap().game;
    assert_eq!(
        (
            game.loader,
            game.mc.as_str(),
            game.loader_version.as_deref()
        ),
        (LoaderKind::Horizon, "26.4.1", Some(NEW))
    );
    let labels: Vec<_> = rt
        .block_on(core.list_backups(&id))
        .unwrap()
        .into_iter()
        .map(|b| b.label)
        .collect();
    assert_eq!(
        labels,
        [Some(format!("Antes de cambiar desde 26.3 · Horizon {OLD}"))]
    );
    assert!(mods.join("mapa.hmod").is_file());
    let c = ctl.clone();
    wait("la versión nueva en la lista", move || {
        c.model.borrow().all[0].meta == "26.4.1 · nightly 2026-12-25"
    });

    // On the newest build there is nothing to update to: looking again takes the entry away.
    detail.reload();
    ui.global::<InstanceState>().set_loader_update("x".into());
    let w = ui.as_weak();
    wait("nada más nuevo", move || {
        w.unwrap()
            .global::<InstanceState>()
            .get_loader_update()
            .is_empty()
    });
}
