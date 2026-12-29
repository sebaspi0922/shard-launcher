//! Fase 5 against the real core (`lcore` in a temporary folder, no network): real clicks on
//! Ajustes, Doctor and the first launch, the work in tokio and the results coming back
//! through `invoke_from_event_loop`. It checks what is left in `settings.json`, `ui.json` and
//! the instances.
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and
//! real time so the event loop runs.

mod comun;
use comun::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use i_slint_backend_testing::ElementHandle;
use lcore::{Core, Options};
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use shard_ui::doctor::{CoreDoctor, Doctor};
use shard_ui::first_run::{CoreFirstRun, FirstRun};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::settings::Settings;
use shard_ui::settings_backend::CoreSettings;
use shard_ui::{DoctorState, FirstRunState, LoadState, MainWindow, Route, SettingsState};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model};

/// Like `comun::wait`, but with a 20 s limit.
fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    comun::wait_hasta(what, 20, cond);
}

/// Lets the loop run for `ms` (save timers).
fn pause(ms: u64) {
    let start = Instant::now();
    wait("pausa", move || {
        start.elapsed() >= Duration::from_millis(ms)
    });
}

/// The Doctor changes the open instance: its page is read again, or the header, «Cambiar versión»
/// and Settings keep what there was before the fix.
fn the_open_page_is_read_again_after_a_fix(
    ui: &MainWindow,
    ctl: &std::rc::Rc<Controller>,
    backend: &Backend,
    doctor: &Doctor,
) {
    let (id, bad) = ("survival-amigos", "-XX:+UseFancyThing");
    let args = |i: &lcore::instance::Instance| i.java.jvm_args.clone().unwrap_or_default();
    let changed = backend
        .core
        .update_instance(id, |i| i.java.jvm_args = Some(vec![bad.into()]));
    backend.rt.block_on(changed).unwrap();
    let game = backend.core.instance_game_dir(id).unwrap();
    std::fs::write(
        game.join("logs/latest.log"),
        "Unrecognized VM option 'UseFancyThing'\nError: Could not create the Java Virtual Machine.",
    )
    .unwrap();
    let detail = InstanceDetail::new(ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    detail.open(id, None);
    let d = detail.clone();
    wait("the page", move || {
        d.detail().is_some_and(|d| args(&d.instance) == [bad])
    });
    doctor.open(id);
    let w = ui.as_weak();
    wait("the diagnosis", move || {
        w.unwrap().global::<DoctorState>().get_state() == LoadState::Ready
    });
    click(&by_id(ui, "apply-fix")[0]);
    let d = detail.clone();
    wait("the page without the argument", move || {
        d.detail().is_some_and(|d| args(&d.instance).is_empty())
    });
    let w = ui.as_weak();
    wait("the new analysis", move || {
        w.unwrap().global::<DoctorState>().get_state() == LoadState::Ready
    });
    click(&by_label(ui, "Cerrar"));
    detail.close();
}

#[test]
fn fase5_con_el_nucleo_real() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(data.clone()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    rt.block_on(shard_ui::fixtures::seed(&core)).unwrap();
    let backend = Backend::new(core.clone(), rt.handle().clone());

    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
    ui.set_animate_background(false);
    shard_ui::backend::install(ctl.clone());
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(CoreSettings::new(backend.clone(), "es")),
        16384,
        &data.display().to_string(),
        "0.1.0",
    );
    let doctor = Doctor::new(
        &ui,
        ctl.clone(),
        Box::new(CoreDoctor {
            backend: backend.clone(),
            lang: "es".into(),
        }),
    );
    let first_run = FirstRun::new(
        &ui,
        ctl.clone(),
        Box::new(CoreFirstRun {
            backend: backend.clone(),
            lang: "es".into(),
        }),
        None,
    );
    ui.show().unwrap();
    backend.load();
    let w = ui.as_weak();
    wait("instancias", move || {
        w.unwrap().global::<shard_ui::InstancesState>().get_total() == 5
    });

    // --- Ajustes: what is touched reaches settings.json and ui.json. ----------
    ui.set_route(Route::Settings);
    ui.invoke_route_changed(Route::Settings);
    let w = ui.as_weak();
    wait("ajustes", move || {
        w.unwrap().global::<SettingsState>().get_state() == LoadState::Ready
    });
    let w = ui.as_weak();
    wait("java", move || {
        w.unwrap().global::<SettingsState>().get_java_state() != LoadState::Loading
    });
    click(&by_label(&ui, "Salir"));
    click(&by_id(&ui, "switch")[0]);
    pick_language(&ui, "English");
    let c = core.clone();
    let h = rt.handle().clone();
    wait("settings.json", move || {
        let s = h.block_on(c.settings());
        s.language.as_deref() == Some("en")
            && s.close_behavior == lcore::settings::CloseBehavior::Quit
            && s.allow_multiple_games
    });
    assert_eq!(ctl.lang(), "en");
    // JVM arguments: they are saved after the wait.
    settings.scroll_to(900.0);
    pause(100);
    click(&by_id(&ui, "field")[0]);
    for ch in " -Xss4M".chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
    let c = core.clone();
    let h = rt.handle().clone();
    wait("jvm", move || {
        h.block_on(c.settings())
            .default_jvm_args
            .iter()
            .any(|a| a == "-Xss4M")
    });
    // Estilo: ui.json.
    settings.scroll_to(300.0);
    pause(100);
    click(&by_label(&ui, "Aurora"));
    let ui_json = data.join("ui.json");
    let path = ui_json.clone();
    wait("ui.json", move || {
        std::fs::read_to_string(&path).is_ok_and(|t| t.contains("\"aurora\""))
    });
    assert_eq!(
        shard_ui::prefs::load(&data, || unreachable!()).style,
        shard_ui::theme::Style::Aurora
    );
    a_look_that_cannot_be_saved_is_said(&ui, &data);
    // The backend started in Spanish. Both the suggestion and the result must follow the
    // language that was just chosen.
    let game = core.instance_game_dir("survival-amigos").unwrap();
    std::fs::create_dir_all(game.join("logs")).unwrap();
    std::fs::write(game.join("logs/latest.log"), "Failed to load options.txt").unwrap();
    std::fs::write(game.join("options.txt"), "datos de prueba").unwrap();
    doctor.open("survival-amigos");
    let w = ui.as_weak();
    wait("diagnóstico", move || {
        w.unwrap().global::<DoctorState>().get_state() == LoadState::Ready
    });
    let st = ui.global::<DoctorState>();
    let proposal = st
        .get_diagnoses()
        .iter()
        .find(|d| d.id == "corrupted_options")
        .unwrap()
        .fix;
    click(&by_id(&ui, "apply-fix")[0]);
    let w = ui.as_weak();
    wait("arreglo", move || {
        let st = w.unwrap();
        let doctor = st.global::<DoctorState>();
        !doctor.get_applying() && doctor.get_state() == LoadState::Ready
    });
    assert!(!game.join("options.txt").exists());
    assert_eq!(
        (proposal.as_str(), ui.get_toast_message().as_str()),
        (
            "Delete options.txt (the game recreates it on startup)",
            "Deleted options.txt. The game will recreate it on startup.",
        )
    );
    click(&by_label(&ui, "Close"));
    the_memory_fix_says_what_it_took_out(&ui, &core, &rt, &doctor);

    // Go back to Spanish for the texts below.
    settings.scroll_to(0.0);
    pause(100);
    pick_language(&ui, "Español");
    let c = core.clone();
    let h = rt.handle().clone();
    wait("es", move || {
        h.block_on(c.settings()).language.as_deref() == Some("es")
    });

    // --- Doctor on an instance that was never played. -------------------------
    // A queued exit must not cancel the wait for the report.
    slint::quit_event_loop().unwrap();
    doctor.open("survival-amigos");
    let w = ui.as_weak();
    wait("informe", move || {
        w.unwrap().global::<DoctorState>().get_state() != LoadState::Loading
    });
    let st = ui.global::<DoctorState>();
    assert_eq!(
        st.get_state(),
        LoadState::Ready,
        "{}",
        st.get_error_detail()
    );
    assert_eq!(st.get_instance_name(), "Survival con amigos");
    click(&by_label(&ui, "Cerrar"));
    assert!(!st.get_open());
    the_open_page_is_read_again_after_a_fix(&ui, &ctl, &backend, &doctor);

    // --- First launch: import a real .minecraft (Linux/macOS:
    // the folder comes from $HOME). -----------------------------------------
    #[cfg(unix)]
    {
        let home = dir.path().join("home");
        let mc = shard_minecraft(&home);
        // SAFETY: a single test thread touches the environment, before requesting anything.
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
        }
        assert_eq!(lcore::import::minecraft::default_source_root(), mc);
        let roxy = lcore::import::roxy::default_source_root();
        assert!(roxy.starts_with(&home), "never the real one: {roxy:?}");
        roxy_with_one_instance(&roxy);
        // Its instance comes in, and then the shared files fail.
        let blocked = data.join("versions/roxy-only");
        std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        std::fs::write(&blocked, b"").unwrap();
        first_run.show(1);
        let w = ui.as_weak();
        wait("orígenes", move || {
            let ui = w.unwrap();
            let fr = ui.global::<FirstRunState>();
            fr.get_sources_state() == LoadState::Ready
                && fr.get_roxy_plan_state() == LoadState::Ready
        });
        let fr = ui.global::<FirstRunState>();
        assert_eq!(
            fr.get_minecraft_path(),
            format!("~/{}", mc.strip_prefix(&home).unwrap().display())
        );
        assert_eq!(fr.get_roxy_count(), 1);
        let check = ElementHandle::find_by_accessible_label(&ui, "Launcher oficial (.minecraft)")
            .find(|e| e.accessible_checked().is_some())
            .expect("casilla");
        click(&check);
        let w = ui.as_weak();
        wait("plan", move || {
            w.unwrap()
                .global::<FirstRunState>()
                .get_minecraft_plan_state()
                != LoadState::Loading
        });
        assert_eq!(
            fr.get_minecraft_plan_state(),
            LoadState::Ready,
            "{}",
            fr.get_minecraft_plan_error()
        );
        click(&by_id(&ui, "filled")[0]);
        let w = ui.as_weak();
        wait("importado", move || {
            w.unwrap().global::<FirstRunState>().get_import_phase() == 2
        });
        assert_ne!(fr.get_import_error(), "");
        assert_eq!((fr.get_roxy_status(), fr.get_minecraft_status()), (3, 2));
        assert_eq!(
            fr.get_import_count(),
            2,
            "the one Roxy brought before it failed counts"
        );
        // Another window changes the style in the meantime: the wizard saves only its own mark.
        let mut other = shard_ui::prefs::load(&data, || unreachable!());
        assert_eq!(other.first_run_done, Some(false));
        other.style = shard_ui::theme::Style::Aurora;
        shard_ui::prefs::save(&data, &other).unwrap();
        // Trying again brings what was missing and forgets none.
        std::fs::remove_file(&blocked).unwrap();
        click(&by_label(&ui, "Reintentar"));
        let w = ui.as_weak();
        wait("reintentado", move || {
            w.unwrap().global::<FirstRunState>().get_import_phase() == 2
        });
        assert_eq!(
            fr.get_import_error(),
            "",
            "{}",
            fr.get_import_error_detail()
        );
        assert_eq!(fr.get_import_count(), 2);
        assert_eq!(fr.get_roxy_status(), 2);
        assert_eq!(fr.get_roxy_count(), 0, "its card is up to date");
        let w = ui.as_weak();
        wait("7 instancias", move || {
            w.unwrap().global::<shard_ui::InstancesState>().get_total() == 7
        });
        // With everything in, the wizard does not come back if the app is closed here. One that
        // was cut before saying so does, and does not offer that `.minecraft` again.
        let saved = shard_ui::prefs::load(&data, || unreachable!());
        assert_eq!(saved.first_run_done, Some(true));
        assert_eq!(saved.style, shard_ui::theme::Style::Aurora);
        let again = FirstRun::new(
            &ui,
            ctl.clone(),
            Box::new(CoreFirstRun {
                backend: backend.clone(),
                lang: "es".into(),
            }),
            None,
        );
        fr.set_minecraft_selected(false);
        again.show(1);
        assert_eq!(fr.get_minecraft_status(), 0, "not known yet");
        let w = ui.as_weak();
        wait("ya está dentro", move || {
            w.unwrap().global::<FirstRunState>().get_minecraft_status() == 2
        });
        // Skip to the end: ui.json ends up with the wizard done.
        click(&by_label(&ui, "Saltar asistente"));
        let path = ui_json.clone();
        wait("first_run_done", move || {
            std::fs::read_to_string(&path).is_ok_and(|t| t.contains("\"first_run_done\": true"))
        });
        assert!(!ui.get_first_run());

        // --- Instancias → Importar: Prism found, ATLauncher chosen by hand. -------
        let data_home = if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            home.join(".local/share")
        };
        let (prism, at) = (
            data_home.join("PrismLauncher"),
            home.join("juegos/ATLauncher"),
        );
        other_launchers_with_instances(&prism, &at);
        let before = (files(&prism), files(&at));
        ui.set_route(Route::Instances);
        ui.invoke_route_changed(Route::Instances);
        pause(100);
        click(&by_id(&ui, "import-others")[0]);
        let w = ui.as_weak();
        wait("Prism", move || {
            let ui = w.unwrap();
            let st = ui.global::<FirstRunState>();
            st.get_sources_state() == LoadState::Ready && st.get_others().row_count() == 1
        });
        click(
            &ElementHandle::find_by_accessible_label(&ui, "Prism Launcher")
                .find(|e| e.accessible_checked().is_some())
                .expect("checkbox"),
        );
        let picked = rt.block_on(shard_ui::other_launchers::identify(&at));
        again.picked(Ok(picked.unwrap()));
        let w = ui.as_weak();
        wait("their plans", move || {
            let ui = w.unwrap();
            let others = ui.global::<FirstRunState>().get_others();
            others.iter().all(|o| o.plan_state == LoadState::Ready)
        });
        let others: Vec<_> = fr.get_others().iter().collect();
        assert_eq!((others[0].count, others[1].count), (1, 2));
        let broken = others[1].rows.iter().find(|r| r.name == "Rota").unwrap();
        assert_eq!(broken.skipped, "Falta mmc-pack.json");
        click(&by_id(&ui, "filled")[0]);
        let w = ui.as_weak();
        wait("imported", move || {
            w.unwrap().global::<FirstRunState>().get_import_phase() == 2
        });
        assert_eq!(
            (fr.get_import_error().as_str(), fr.get_import_count()),
            ("", 3)
        );
        let w = ui.as_weak();
        wait("10 instances", move || {
            w.unwrap().global::<shard_ui::InstancesState>().get_total() == 10
        });
        let jar = |id: &str| core.instance_game_dir(id).unwrap().join("mods/a.jar");
        for id in ["mundo", "mundo-2", "create"] {
            assert!(jar(id).is_file(), "{id}");
        }
        assert_eq!((files(&prism), files(&at)), before, "it is a copy");
        assert_eq!(
            shard_ui::prefs::load(&data, || unreachable!()).first_run_done,
            Some(true)
        );
        fr.set_import_open(false);
    }
    drop(first_run);
    asistente_tras_una_importacion_cortada(&ui, &ctl, &backend, &data);
    a_first_run_that_cannot_be_saved_is_said(&ui, &ctl, &backend);
}

/// A window opened while another process is importing does not show its pending wizard. If that
/// import was cut (a killed process holds the lock until its last copy ends), the wizard comes
/// back; if it finished, or the person already left Home or opened something in it, it does not.
fn asistente_tras_una_importacion_cortada(
    ui: &MainWindow,
    ctl: &std::rc::Rc<Controller>,
    backend: &Backend,
    data: &std::path::Path,
) {
    use shard_ui::first_run::needs_first_run;
    let mark = |done| {
        let mut p = shard_ui::prefs::load(data, || unreachable!());
        p.first_run_done = Some(done);
        shard_ui::prefs::save_first_run(data, &p).unwrap();
        p
    };
    let dialog = ui.global::<shard_ui::CreateInstanceState>();
    for (finished, route, creating, launching, comes_back) in [
        (true, Route::Home, false, false, false),
        (false, Route::Instances, false, false, false),
        (false, Route::Home, true, false, false),
        (false, Route::Home, false, true, false),
        (false, Route::Home, false, false, true),
    ] {
        ui.set_first_run(false);
        ui.set_route(Route::Home);
        let prefs = mark(false);
        let lock = std::fs::File::create(data.join(".import.lock")).unwrap();
        lock.lock().unwrap();
        let shown = needs_first_run(&prefs, backend.core.import_running(), true, true);
        assert!(!shown);
        let window = FirstRun::new(
            ui,
            ctl.clone(),
            Box::new(CoreFirstRun {
                backend: backend.clone(),
                lang: "es".into(),
            }),
            None,
        );
        window.start(shown, &prefs);
        pause(1200);
        assert!(!ui.get_first_run(), "still importing");
        ui.set_route(route);
        dialog.set_open(creating);
        ui.set_activity(shard_ui::Activity {
            present: launching,
            ..Default::default()
        });
        if finished {
            mark(true);
        }
        drop(lock);
        if comes_back {
            let w = ui.as_weak();
            wait("the wizard", move || w.unwrap().get_first_run());
        } else {
            pause(2000);
            assert!(!ui.get_first_run(), "finished: {finished}");
        }
        dialog.set_open(false);
    }
}

/// The wizard and Home go on as if all was saved, and the next start asks again from the beginning,
/// in the other language. Settings says it for the same change.
fn a_first_run_that_cannot_be_saved_is_said(
    ui: &MainWindow,
    ctl: &std::rc::Rc<Controller>,
    backend: &Backend,
) {
    let wizard = FirstRun::new(
        ui,
        ctl.clone(),
        Box::new(CoreFirstRun {
            backend: backend.clone(),
            lang: "es".into(),
        }),
        None,
    );
    wizard.show(0);
    pause(100);
    // Folders where the files go: writing them fails, like on a full disk.
    let data = backend.core.paths().root();
    let settings = data.join("settings.json");
    std::fs::rename(&settings, data.join("settings.bak")).unwrap();
    std::fs::create_dir(&settings).unwrap();
    std::fs::create_dir(data.join(".ui.json.tmp")).unwrap();
    for what in ["language", "end"] {
        ui.set_toast_message("".into());
        match what {
            "language" => pick_language(ui, "English"),
            _ => click(&by_label(ui, "Skip setup")),
        }
        let w = ui.as_weak();
        wait(&format!("the notice: {what} not saved"), move || {
            let ui = w.unwrap();
            ui.get_toast_error()
                && ui.get_toast_message()
                    == shard_ui::i18n::text("en", "settingsSaveFailed").as_str()
        });
    }
}

/// The style is on screen but not in `ui.json`: the app says so, like the rest of Settings.
fn a_look_that_cannot_be_saved_is_said(ui: &MainWindow, data: &std::path::Path) {
    // A folder where the temporary file goes: writing it fails.
    let blocked = data.join(".ui.json.tmp");
    std::fs::create_dir(&blocked).unwrap();
    ui.set_toast_message("".into());
    click(&by_label(ui, "Landscape"));
    let w = ui.as_weak();
    comun::wait_hasta("the notice that the style was not saved", 5, move || {
        let ui = w.unwrap();
        ui.get_toast_error()
            && ui.get_toast_message() == shard_ui::i18n::text("en", "settingsSaveFailed").as_str()
    });
    std::fs::remove_dir(&blocked).unwrap();
    click(&by_label(ui, "Aurora"));
    ui.set_toast_message("".into());
}

/// More memory takes the player's own `-Xmx` out of the JVM arguments: the app says so.
fn the_memory_fix_says_what_it_took_out(
    ui: &MainWindow,
    core: &Core,
    rt: &tokio::runtime::Runtime,
    doctor: &Doctor,
) {
    let id = "create-aeronautica";
    rt.block_on(core.update_instance(id, |i| {
        i.java.memory_mb = Some(2048);
        i.java.jvm_args = Some(vec!["-Xmx1G".into(), "-XX:+UseZGC".into()]);
    }))
    .unwrap();
    let logs = core.instance_game_dir(id).unwrap().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(
        logs.join("latest.log"),
        "java.lang.OutOfMemoryError: Java heap space",
    )
    .unwrap();
    doctor.open(id);
    let w = ui.as_weak();
    wait("memory report", move || {
        w.unwrap().global::<DoctorState>().get_state() == LoadState::Ready
    });
    ui.set_toast_message("".into());
    ui.global::<DoctorState>()
        .invoke_apply("out_of_memory".into());
    let w = ui.as_weak();
    wait("memory fix", move || {
        !w.unwrap().get_toast_message().is_empty()
    });
    assert!(!ui.get_toast_error(), "{}", ui.get_toast_message());
    let args = rt.block_on(core.get_instance(id)).unwrap().java.jvm_args;
    assert_eq!(args, Some(vec!["-XX:+UseZGC".into()]));
    let said = ui.get_toast_message();
    let w = ui.as_weak();
    wait("new report", move || {
        w.unwrap().global::<DoctorState>().get_state() == LoadState::Ready
    });
    assert!(said.contains("-Xmx1G"), "it only says: {said}");

    // The same with «Review fixes», in the list of what was done.
    rt.block_on(core.update_instance(id, |i| i.java.jvm_args = Some(vec!["-Xmx1G".into()])))
        .unwrap();
    let st = ui.global::<DoctorState>();
    st.invoke_auto_fix();
    let w = ui.as_weak();
    wait("plan", move || {
        w.unwrap().global::<DoctorState>().get_auto_stage() == 2
    });
    st.invoke_auto_apply();
    let w = ui.as_weak();
    wait("plan applied", move || {
        let ui = w.unwrap();
        let st = ui.global::<DoctorState>();
        st.get_auto_stage() == 4 && !st.get_applying()
    });
    let done: Vec<_> = st.get_plan().iter().map(|p| p.description).collect();
    assert!(
        done.iter().any(|d| d.contains("-Xmx1G")),
        "it only says: {done:?}"
    );
    click(&by_label(ui, "Close"));
}

/// A Roxy with one instance and the client jar of a version.
#[cfg(unix)]
fn roxy_with_one_instance(root: &std::path::Path) {
    let d = root.join("game/accounts/acc/instances/principal-1700000000");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("instance.json"),
        r#"{"id":"principal-1700000000","name":"Principal","mcVersion":"1.20.1","loaderType":"vanilla","createdAt":1700000000}"#,
    )
    .unwrap();
    std::fs::write(d.join("options.txt"), b"fov:70\n").unwrap();
    let v = root.join("game/versions/roxy-only");
    std::fs::create_dir_all(&v).unwrap();
    std::fs::write(v.join("roxy-only.jar"), b"jar").unwrap();
}

/// A minimal `.minecraft`: one installed vanilla version and one world.
#[cfg(unix)]
fn shard_minecraft(home: &std::path::Path) -> std::path::PathBuf {
    let mc = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/minecraft")
    } else {
        home.join(".minecraft")
    };
    let v = mc.join("versions/1.21.4");
    std::fs::create_dir_all(&v).unwrap();
    std::fs::write(v.join("1.21.4.json"), r#"{"id":"1.21.4","type":"release"}"#).unwrap();
    let w = mc.join("saves/Mundo de prueba");
    std::fs::create_dir_all(&w).unwrap();
    std::fs::write(w.join("level.dat"), b"x").unwrap();
    std::fs::write(mc.join("options.txt"), b"lang:es_es\n").unwrap();
    mc
}

/// Prism with two instances of the same name and a broken one, and ATLauncher with one.
#[cfg(unix)]
fn other_launchers_with_instances(prism: &std::path::Path, at: &std::path::Path) {
    let write = |path: std::path::PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(prism.join("prismlauncher.cfg"), "InstanceDir=instances\n");
    for (folder, name) in [("uno", "Mundo"), ("dos", "Mundo"), ("rota", "Rota")] {
        let dir = prism.join("instances").join(folder);
        write(dir.join("instance.cfg"), &format!("name={name}\n"));
        write(dir.join(".minecraft/mods/a.jar"), folder);
        if folder != "rota" {
            write(
                dir.join("mmc-pack.json"),
                r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}],"formatVersion":1}"#,
            );
        }
    }
    let dir = at.join("instances/Create");
    write(
        dir.join("instance.json"),
        r#"{"id":"1.20.1","launcher":{"name":"Create"}}"#,
    );
    write(dir.join("mods/a.jar"), "create");
}

/// Every file under `root` with its content and date.
#[cfg(unix)]
fn files(root: &std::path::Path) -> Vec<(std::path::PathBuf, std::time::SystemTime, Vec<u8>)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            let modified = path.metadata().unwrap().modified().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            out.push((path, modified, bytes));
        }
    }
    out.sort();
    out
}
