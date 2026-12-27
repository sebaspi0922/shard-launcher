//! macOS: Cmd+Q, «Quit» in the Dock and logging out reach the app as `terminate:`, which ends the
//! process without going back to the event loop. They have to close Shard like its own button:
//! with what was just changed on disk, with what was being written finished (a backup), and asking
//! first while a modpack installs, also if the app was hidden.
//!
//! And clicking the Dock icon, or opening Shard again, brings back the window kept in the
//! background.
//!
//! Each case is a process of its own with the real backend and a data folder of its own. It needs
//! the main thread, so it has no harness.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod comun;

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::path::Path;
    use std::process::Command;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use lcore::settings::CloseBehavior;
    use lcore::{Core, Options};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, sel};
    use shard_ui::backend::{self, Backend};
    use shard_ui::controller::Controller;
    use shard_ui::fixtures;
    use shard_ui::settings::Settings;
    use shard_ui::settings_backend::CoreSettings;
    use shard_ui::window::Shell;
    use shard_ui::{ContentState, LoadState, MainWindow, SettingsState};
    use slint::ComponentHandle;
    use slint::winit_030::WinitWindowAccessor;

    use super::comun::{NoActions, wait};

    const CASE: &str = "SHARD_TEST_QUIT_CASE";
    const DIR: &str = "SHARD_TEST_QUIT_DIR";
    const ASKED: &str = "asked";
    const WRITTEN: &str = "written";
    const REOPEN: &str = "reopen";

    pub fn main() {
        if let (Ok(case), Some(dir)) = (std::env::var(CASE), std::env::var_os(DIR)) {
            if case == REOPEN {
                return reopen();
            }
            return session(&case, Path::new(&dir));
        }
        // cargo-nextest asks for the names of the tests first.
        let has = |flag: &str| std::env::args().any(|a| a == flag);
        if has("--list") {
            if !has("--ignored") {
                println!("salir_en_mac: test");
            }
            return;
        }
        for case in ["saves", "installing"] {
            let dir = tempfile::tempdir().unwrap();
            let status = Command::new(std::env::current_exe().unwrap())
                .env(CASE, case)
                .env(DIR, dir.path())
                .status()
                .unwrap();
            if case == "installing" {
                let asked = std::fs::read_to_string(dir.path().join(ASKED)).ok();
                assert_eq!(
                    asked.as_deref(),
                    Some("2"),
                    "times the question was in sight"
                );
            }
            assert!(status.success(), "{case}: {status}");
            let rt = tokio::runtime::Runtime::new().unwrap();
            let memory = rt.block_on(async { open(dir.path()).await.settings().await });
            assert_eq!(memory.default_memory_mb, 8192, "{case}: lost on closing");
            let written = dir.path().join(WRITTEN);
            assert!(written.exists(), "{case}: a write was cut");
        }
        the_dock_brings_the_window_back();
        println!("salir_en_mac ok");
    }

    fn the_dock_brings_the_window_back() {
        let dir = tempfile::tempdir().unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .env(CASE, REOPEN)
            .env(DIR, dir.path())
            .status()
            .unwrap();
        assert!(status.success(), "{REOPEN}: {status}");
    }

    /// The Dock icon, Finder, Launchpad and Spotlight tell an app that is already open the same
    /// way: AppKit asks its delegate.
    fn reopen() {
        let ui = MainWindow::new().unwrap();
        ui.set_animate_background(false);
        let shell = Shell::new(&ui, CloseBehavior::Tray, None);
        ui.show().unwrap();
        let w = ui.as_weak();
        wait("window", move || window_out(&w.unwrap()));
        shell.to_background();
        let w = ui.as_weak();
        wait("in the background", move || !window_out(&w.unwrap()));
        let app = nsapp();
        // SAFETY: on the main thread, and with the types these messages have in AppKit.
        unsafe {
            let delegate: Retained<AnyObject> = msg_send![&app, delegate];
            let reopen = sel!(applicationShouldHandleReopen:hasVisibleWindows:);
            let answers: bool = msg_send![&delegate, respondsToSelector: reopen];
            assert!(answers, "nobody answers when the app is opened again");
            let _: bool = msg_send![
                &delegate,
                applicationShouldHandleReopen: &*app,
                hasVisibleWindows: false,
            ];
        }
        let w = ui.as_weak();
        wait("window back", move || window_out(&w.unwrap()));
    }

    async fn open(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_owned()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        })
        .await
        .unwrap()
    }

    fn nsapp() -> Retained<AnyObject> {
        // SAFETY: it is only called on the main thread.
        unsafe { msg_send![class!(NSApplication), sharedApplication] }
    }

    fn hidden() -> bool {
        // SAFETY: as in `nsapp`.
        unsafe { msg_send![&nsapp(), isHidden] }
    }

    fn hide() {
        // SAFETY: as in `nsapp`, and `hide:` takes any sender.
        unsafe { msg_send![&nsapp(), hide: None::<&AnyObject>] }
    }

    fn window_out(ui: &MainWindow) -> bool {
        ui.window().with_winit_window(|w| w.is_visible()) == Some(Some(true))
    }

    /// Asks AppKit to quit from its own loop, outside any Slint callback, as the menu does.
    fn terminate() {
        // SAFETY: `NSApplication` answers `terminate:`, and this is the main thread.
        unsafe {
            let _: () = msg_send![
                &nsapp(),
                performSelector: sel!(terminate:),
                withObject: None::<&AnyObject>,
                afterDelay: 0.0f64,
            ];
        }
    }

    fn session(case: &str, dir: &Path) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let core = rt.block_on(open(dir));
        let backend = Backend::new(core, rt.handle().clone());
        let ui = MainWindow::new().unwrap();
        ui.set_animate_background(false);
        let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
        backend::install(ctl.clone());
        let shell = Shell::new(&ui, CloseBehavior::Quit, Some(backend.clone()));
        let actions = Box::new(CoreSettings::new(backend.clone(), "es"));
        let page = Settings::new(&ui, ctl.clone(), actions, 16384, "", "0.1.0");
        page.open();
        let w = ui.as_weak();
        wait("settings", move || {
            w.unwrap().global::<SettingsState>().get_state() == LoadState::Ready
        });

        ui.global::<SettingsState>().invoke_memory_changed(8192);
        let state = ui.global::<ContentState>();
        if case == "installing" {
            state.set_modpack_running("Pack".into());
            ui.show().unwrap();
            // Once the window is out: asked together with `show`, `hide:` does not hide the app.
            let w = ui.as_weak();
            wait("window", move || window_out(&w.unwrap()));
            hide();
            wait("hidden", hidden);
        }
        // As a backup does: it runs in the blocking pool and nobody waits for it.
        let written = dir.join(WRITTEN);
        let (started, writing) = std::sync::mpsc::channel();
        rt.spawn_blocking(move || {
            started.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(5));
            std::fs::write(written, "").unwrap();
        });
        writing.recv().unwrap();
        // As in `main`.
        let running = Rc::new(RefCell::new(Some(rt)));
        let weak = Rc::downgrade(&running);
        shell.on_end(move || drop(weak.upgrade().map(|rt| rt.take())));
        // From another thread: closing may leave the main one waiting.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(30));
            eprintln!("it did not close");
            std::process::exit(3);
        });
        terminate();
        let (w, asked) = (ui.as_weak(), dir.join(ASKED));
        let still_open = slint::Timer::default();
        if case == "installing" {
            // The app is hidden and asked to quit twice: Slint only shows a window the first time.
            let (mut times, mut quitting) = (0, true);
            still_open.start(
                slint::TimerMode::Repeated,
                Duration::from_millis(50),
                move || {
                    let ui = w.unwrap();
                    if !quitting {
                        if hidden() {
                            quitting = true;
                            terminate();
                        }
                        return;
                    }
                    if !ui.get_close_dialog_open() || hidden() || !window_out(&ui) {
                        return;
                    }
                    times += 1;
                    std::fs::write(&asked, times.to_string()).unwrap();
                    ui.set_close_dialog_open(false);
                    if times == 1 {
                        quitting = false;
                        hide();
                    } else {
                        // The install ended: now it closes.
                        ui.global::<ContentState>().set_modpack_running("".into());
                        terminate();
                    }
                },
            );
        }
        slint::run_event_loop_until_quit().unwrap();
        std::process::exit(4);
    }
}
