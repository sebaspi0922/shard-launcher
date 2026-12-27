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
    #[cfg(unix)]
    update_all_says_why_nothing_was_updated();
}

/// A process with `game_dir` in its command line, as the game has: it is killed when dropped.
#[cfg(unix)]
struct Game(std::process::Child);

#[cfg(unix)]
impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Opens a game of `id` that another process launched.
#[cfg(unix)]
fn open_game(core: &Core, id: &str) -> Game {
    use std::io::BufRead;
    let mut child = std::process::Command::new("sh")
        .args(["-c", "echo ready; read _"])
        .arg(core.instance_game_dir(id).unwrap())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "ready");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        core.instance_dir(id).unwrap().join(".last_launch.json"),
        format!(
            r#"{{"started_at":{now},"pid":{},"running":true}}"#,
            child.id()
        ),
    )
    .unwrap();
    Game(child)
}

/// The Horizon registry on this computer, with a new version of the pack `alpha`.
#[cfg(unix)]
fn registry() -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let sha256 = "0".repeat(64);
    let body = format!(
        r#"{{"schema":1,"revoked":[],"projects":[{{"id":"alpha","kind":"resourcepack",
        "name":"Alpha","summary":"x","versions":[{{"version":"2.0.0","game":"26.3",
        "file":{{"name":"alpha-2.zip","url":"{origin}/alpha-2.zip","size":3,
        "sha256":"{sha256}"}}}}]}}]}}"#
    );
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let Ok(mut s) = s else { return };
            let _ = s.read(&mut [0; 4096]);
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("{origin}/index.json")
}

/// «Actualizar todo» with the game open: the notice says to close it, like the button of a
/// single file.
#[cfg(unix)]
fn update_all_says_why_nothing_was_updated() {
    use lcore::instance::LoaderKind;
    let id = "survival-amigos";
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
    rt.block_on(async {
        fixtures::seed(&core).await.unwrap();
        let mut inst = core.find_instance(id).await.unwrap();
        inst.game.mc = "26.3".into();
        inst.game.loader = LoaderKind::Horizon;
        core.save_instance(&inst).await.unwrap();
        let url = registry();
        core.update_settings(|s| s.horizon_mods_index_url = Some(url))
            .await
            .unwrap();
    });
    let packs = core.instance_game_dir(id).unwrap().join("resourcepacks");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(packs.join("alpha-1.zip"), b"one").unwrap();
    std::fs::write(
        core.instance_dir(id).unwrap().join("content.json"),
        r#"{"schema":1,"files":[{"type":"resourcepack","file":"alpha-1.zip","enabled":true,
        "source":"horizon","project_id":"alpha","project_name":"Alpha","version_id":"1.0.0",
        "version_number":"1.0.0","sha1":null,"url":null,"category":null}]}"#,
    )
    .unwrap();
    let _game = open_game(&core, id);
    assert!(rt.block_on(core.is_instance_running(id)));

    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let backend = Backend::new(core.clone(), rt.handle().clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let _content = InstContent::new(&ui, &detail, Box::new(CoreContent(backend)));
    ui.show().unwrap();
    detail.open(id, Some(InstanceTab::Content));
    let w = ui.as_weak();
    wait("the update of alpha", move || {
        w.unwrap().global::<InstContentState>().get_updates_count() == 1
    });
    let notice = |button: &str| {
        by_id(&ui, button)[0].mock_single_click(PointerEventButton::Left);
        let w = ui.as_weak();
        wait("the notice", move || w.unwrap().get_toast_error());
        ui.set_toast_error(false);
        ui.get_toast_message().to_string()
    };
    let close_it = shard_ui::i18n::text("es", "closeGameFirst");
    assert_eq!(notice("content-update-play"), close_it);
    let all = notice("update-all-play");
    assert!(all.contains(&close_it), "{all}");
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
