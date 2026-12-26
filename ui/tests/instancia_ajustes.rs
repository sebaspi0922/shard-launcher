//! Instance Settings tab (phase 3): real clicks and keyboard. First with the actions
//! recorded (`fixtures::Recorder`): what is requested from the core and how the UI ends up;
//! then against a real `lcore` in a temporary folder: `instance.json` changes, and the list
//! and the header too.
//!
//! A single `#[test]` (the Slint test backend starts once per process), with threads and
//! real time so that the event loop runs.

mod comun;
use comun::*;

use std::sync::Arc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
use lcore::{Core, Options};
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_settings::{CoreInstSettings, Fields, Globals, InstSettings};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::{InstSettingsState, InstanceState, InstanceTab, MainWindow, Route};
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};

fn one(ui: &MainWindow, id: &str) -> ElementHandle {
    by_id(ui, id)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no está «{id}»"))
}

fn key(ui: &MainWindow, k: Key, n: usize) {
    let t: slint::SharedString = k.into();
    for _ in 0..n {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t.clone() });
    }
}

fn type_text(ui: &MainWindow, text: &str) {
    for ch in text.chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

/// Click in the field, at the end, erases `erase` characters and types `text`.
fn edit(ui: &MainWindow, id: &str, erase: usize, text: &str) {
    click(&one(ui, id));
    // To the end with the arrow: on macOS Slint gives `End` no use in a text field.
    key(ui, Key::RightArrow, 80);
    key(ui, Key::Backspace, erase);
    type_text(ui, text);
}

fn label(ui: &MainWindow, id: &str) -> String {
    one(ui, id)
        .accessible_label()
        .unwrap_or_default()
        .to_string()
}

/// The settings of one instance, with its own memory and arguments.
fn open_settings(jvm: &str) -> (MainWindow, std::rc::Rc<InstSettings>, Recorder) {
    let ui = MainWindow::new().unwrap();
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1100.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ui.set_animate_background(false);
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    let id = "survival-amigos";
    detail.open(id, Some(InstanceTab::Settings));
    let mut sample = fixtures::detail::sample_detail(id).unwrap();
    sample.instance.java.jvm_args = Some(jvm.split(' ').map(str::to_owned).collect());
    detail.loaded(id, Ok(sample));
    settings.globals_loaded(fixtures::logs::sample_globals());
    rec.take();
    (ui, settings, rec)
}

/// With an empty name, «Guardar» is off or says why it does not save.
fn save_with_empty_name_answers() {
    let (ui, _settings, rec) = open_settings("-XX:+UseG1GC");
    let st = ui.global::<InstSettingsState>();
    edit(&ui, "name-field", 40, "");
    click(&one(&ui, "own-memory"));
    assert!(st.get_name().is_empty() && st.get_dirty());
    let on = one(&ui, "save").accessible_enabled() != Some(false);
    click(&one(&ui, "save"));
    assert!(rec.take().is_empty(), "it is not saved");
    let says_why = !st.get_error().is_empty()
        || !ui.get_toast_message().is_empty()
        || !all_by_label(&ui, "Ponle un nombre.").is_empty();
    assert!(
        !on || says_why,
        "«Guardar» is on, does nothing and says nothing"
    );
    ui.hide().unwrap();
}

/// With arguments longer than the field, what is typed at the end is seen.
fn long_jvm_arguments_follow_the_cursor() {
    let args: Vec<String> = (0..40)
        .map(|i| format!("-XX:SampleOption{i}=100"))
        .collect();
    let (ui, _settings, _rec) = open_settings(&args.join(" "));
    let st = ui.global::<InstSettingsState>();
    let field = || {
        let (p, s) = {
            let e = one(&ui, "jvm-field");
            (e.absolute_position(), e.size())
        };
        let shot = ui.window().take_snapshot().unwrap();
        let mut pixels = Vec::new();
        for y in p.y as u32 + 4..(p.y + s.height) as u32 - 4 {
            for x in p.x as u32 + 4..(p.x + s.width) as u32 - 4 {
                let px = shot.as_slice()[(y * shot.width() + x) as usize];
                pixels.push([px.r, px.g, px.b]);
            }
        }
        pixels
    };
    click(&one(&ui, "jvm-field"));
    // To the end with the arrows: on macOS Slint gives `End` no use in a text field.
    key(&ui, Key::DownArrow, 60);
    key(&ui, Key::RightArrow, 120);
    let before = field();
    type_text(&ui, " -Dtyped=WWWWWWWW");
    assert!(
        st.get_jvm().ends_with("=100 -Dtyped=WWWWWWWW"),
        "typed at the end"
    );
    assert!(before != field(), "what is typed at the end is not seen");
    ui.hide().unwrap();
}

#[test]
fn ajustes_de_la_instancia() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    // The first window stays open: closing the last one asks to leave the loop.
    let _first = con_acciones_apuntadas();
    save_with_empty_name_answers();
    long_jvm_arguments_follow_the_cursor();
    the_memory_box_says_what_the_instance_has();
    con_el_nucleo_real();
}

/// The slider ends at the memory of the computer, but the box says the value that is saved and
/// that the game gets.
fn the_memory_box_says_what_the_instance_has() {
    let ui = MainWindow::new().unwrap();
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1100.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ui.set_animate_background(false);
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    // The memory of the instance, that of the computer and what the box says.
    let seen = [(512, 16384), (4096, 3800), (24576, 16384)].map(|(own, total_mb)| {
        detail.open("survival-amigos", Some(InstanceTab::Settings));
        settings.globals_loaded(Globals {
            total_mb,
            ..fixtures::logs::sample_globals()
        });
        let mut d = fixtures::detail::sample_detail("survival-amigos").unwrap();
        d.instance.java.memory_mb = Some(own);
        detail.loaded("survival-amigos", Ok(d));
        settle();
        assert_eq!(
            ui.global::<InstSettingsState>().get_memory_mb(),
            own as i32,
            "the form has the real value"
        );
        // The box is the only text to the right of the slider and at its height.
        let slider = one(&ui, "slider");
        let (at, size) = (slider.absolute_position(), slider.size());
        ElementQuery::from_root(&ui)
            .match_accessible_role(AccessibleRole::Text)
            .find_all()
            .into_iter()
            .find(|e| {
                let p = e.absolute_position();
                p.x >= at.x + size.width && p.y >= at.y && p.y < at.y + size.height
            })
            .and_then(|e| e.accessible_label())
            .expect("the box of the slider")
            .to_string()
    });
    assert_eq!(seen, ["0,5 GB", "4 GB", "24 GB"]);
}

fn con_acciones_apuntadas() -> MainWindow {
    let ui = MainWindow::new().unwrap();
    // The whole form in view: the element search does not see what the Flickable leaves out.
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1100.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ui.set_animate_background(false);
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    let st = ui.global::<InstSettingsState>();

    detail.open("survival-amigos", Some(InstanceTab::Settings));
    assert_eq!(
        rec.take(),
        ["load-instance survival-amigos", "settings globals"]
    );
    assert!(
        !st.get_ready(),
        "sin la instancia completa no hay formulario"
    );
    detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settings.globals_loaded(fixtures::logs::sample_globals());
    assert!(st.get_ready());
    assert_eq!(st.get_name(), "Survival con amigos");
    assert_eq!((st.get_custom_memory(), st.get_memory_mb()), (true, 6144));
    assert_eq!(st.get_jvm(), "-XX:+UseG1GC -XX:MaxGCPauseMillis=50");
    assert_eq!(
        (st.get_width().as_str(), st.get_height().as_str()),
        ("1600", "900")
    );
    assert!(!st.get_dirty());
    assert!(by_id(&ui, "unsaved").is_empty());

    // Changing the name brings out the bar; «Descartar» removes it.
    edit(&ui, "name-field", 0, " II");
    assert_eq!(st.get_name(), "Survival con amigos II");
    assert!(st.get_dirty());
    click(&one(&ui, "discard"));
    assert_eq!(st.get_name(), "Survival con amigos");
    assert!(!st.get_dirty());

    // If the instance changes on disk while there are edits (the Doctor sets the memory),
    // the form keeps the edits; «Descartar» then shows the disk, not the instance as it was
    // when the form was opened.
    edit(&ui, "name-field", 0, " II");
    let mut cambiada = fixtures::detail::sample_detail("survival-amigos").unwrap();
    cambiada.instance.java.memory_mb = Some(3000);
    detail.loaded("survival-amigos", Ok(cambiada));
    assert_eq!(st.get_name(), "Survival con amigos II");
    assert_eq!(st.get_memory_mb(), 6144);
    click(&one(&ui, "discard"));
    assert_eq!(st.get_name(), "Survival con amigos");
    assert_eq!(st.get_memory_mb(), 3000, "Descartar vuelve al disco");
    assert!(!st.get_dirty());
    detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    assert_eq!(st.get_memory_mb(), 6144);

    // A slider that was moved follows the form too: when discarding, and when the disk changes.
    let slider = || one(&ui, "slider");
    let position = || slider().accessible_value().unwrap().to_string();
    settle();
    slider().invoke_accessible_increment_action();
    settle();
    assert_eq!((st.get_memory_mb(), position().as_str()), (6656, "6656"));
    click(&one(&ui, "discard"));
    settle();
    assert_eq!((st.get_memory_mb(), position().as_str()), (6144, "6144"));
    let mut cambiada = fixtures::detail::sample_detail("survival-amigos").unwrap();
    cambiada.instance.java.memory_mb = Some(8192);
    detail.loaded("survival-amigos", Ok(cambiada));
    settle();
    assert_eq!((st.get_memory_mb(), position().as_str()), (8192, "8192"));
    detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );

    // To the global value and back: the own one was kept, and nothing is left to save.
    assert_eq!(label(&ui, "memory-global"), "Solo para esta instancia");
    assert_eq!(
        label(&ui, "own-memory"),
        "Usar global (4 GB): RAM máxima para el juego"
    );
    click(&one(&ui, "own-memory"));
    assert!(!st.get_custom_memory() && st.get_dirty());
    assert_eq!(
        label(&ui, "own-memory"),
        "Personalizar: RAM máxima para el juego"
    );
    click(&one(&ui, "own-memory"));
    assert_eq!((st.get_custom_memory(), st.get_memory_mb()), (true, 6144));
    assert!(!st.get_dirty());
    click(&one(&ui, "own-jvm"));
    assert!(!st.get_custom_jvm() && st.get_dirty());
    click(&one(&ui, "own-jvm"));
    assert_eq!(
        one(&ui, "jvm-field").accessible_value().unwrap(),
        "-XX:+UseG1GC -XX:MaxGCPauseMillis=50"
    );
    assert!(st.get_custom_jvm() && !st.get_dirty());
    assert!(rec.take().is_empty(), "nothing is written until «Guardar»");

    // Width: digits only, at most 5.
    edit(&ui, "width-field", 4, "1x28a0");
    assert_eq!(st.get_width(), "1280");
    edit(&ui, "height-field", 3, "1234567");
    assert_eq!(st.get_height(), "12345");
    edit(&ui, "height-field", 5, "900");
    // Global memory: the text «Global: 4 GB», without the slider.
    assert_eq!(by_id(&ui, "memory").len(), 1);
    click(&one(&ui, "own-memory"));
    assert!(!st.get_custom_memory());
    assert_eq!(label(&ui, "memory-global"), "Global: 4 GB");
    assert!(by_id(&ui, "memory").is_empty());
    // Global JVM: its arguments are read, not edited, and none has its own text.
    click(&one(&ui, "own-jvm"));
    assert!(!st.get_custom_jvm());
    assert_eq!(label(&ui, "jvm-global"), "Global: -XX:+UseG1GC");
    assert!(by_id(&ui, "jvm-field").is_empty());
    settings.globals_loaded(Globals {
        jvm_args: vec![],
        ..fixtures::logs::sample_globals()
    });
    assert_eq!(label(&ui, "jvm-global"), "Global: sin argumentos");
    settings.globals_loaded(fixtures::logs::sample_globals());
    // Back to own with the empty field: it is filled with the global one.
    st.set_jvm("".into());
    click(&one(&ui, "own-jvm"));
    assert_eq!(st.get_jvm(), "-XX:+UseG1GC");
    // Pantalla completa.
    click(&one(&ui, "fullscreen"));
    assert!(st.get_fullscreen());
    assert!(st.get_dirty());

    // Save: what is requested from the core.
    click(&one(&ui, "save"));
    assert_eq!(
        rec.take(),
        [
            "settings save survival-amigos name=Survival con amigos memory=None jvm=Some([\"-XX:+UseG1GC\"]) window=Some(1280)xSome(900) fullscreen=true"
        ]
    );
    assert!(st.get_saving());
    click(&one(&ui, "save"));
    assert!(rec.take().is_empty(), "no se guarda dos veces a la vez");

    // Error: note with the reason, the form stays the same.
    let err = Failure {
        kind: "io".into(),
        cause: None,
        message: "No se pudo guardar".into(),
        detail: "io: disco lleno".into(),
    };
    settings.saved("survival-amigos", Err(err));
    assert!(!st.get_saving());
    assert_eq!(st.get_error(), "No se pudo guardar");
    assert_eq!(
        one(&ui, "error").accessible_label().unwrap(),
        "No se pudo guardar"
    );
    assert!(st.get_dirty());

    // Saved: the form becomes what was saved, a notice and the detail is re-read.
    click(&one(&ui, "save"));
    rec.take();
    let mut saved = fixtures::detail::sample_detail("survival-amigos")
        .unwrap()
        .instance;
    settings
        .form()
        .unwrap()
        .values()
        .apply(&mut saved, Fields::ALL);
    settings.saved("survival-amigos", Ok(saved));
    assert_eq!(ui.get_toast_message(), "Cambios guardados");
    assert_eq!(rec.take(), ["load-instance survival-amigos"]);
    assert!(!st.get_dirty());
    assert_eq!(st.get_error(), "");

    // What is typed while the save is on its way stays: the form becomes the base only for
    // what was sent, and the new edit keeps the bar.
    edit(&ui, "name-field", 0, " III");
    let nombre = st.get_name();
    click(&one(&ui, "save"));
    rec.take();
    let mut saved = fixtures::detail::sample_detail("survival-amigos")
        .unwrap()
        .instance;
    settings
        .form()
        .unwrap()
        .values()
        .apply(&mut saved, Fields::ALL);
    edit(&ui, "width-field", 4, "1920");
    settings.saved("survival-amigos", Ok(saved));
    assert_eq!(
        st.get_width(),
        "1920",
        "lo tecleado mientras se guardaba se queda"
    );
    assert_eq!(st.get_name(), nombre);
    assert!(st.get_dirty(), "el ancho nuevo no está guardado");
    assert_eq!(rec.take(), ["load-instance survival-amigos"]);

    // Empty name: it is not saved.
    edit(&ui, "name-field", 40, "   ");
    assert!(st.get_dirty());
    click(&one(&ui, "save"));
    assert!(rec.take().is_empty());

    // The tab that is already open, and the running game's pill in the rail, which opens this same
    // instance: nobody left the tab, so what was typed stays.
    click(&one(&ui, "discard"));
    edit(&ui, "name-field", 0, " IV");
    assert_eq!(st.get_name(), "Survival con amigos IV");
    assert!(st.get_dirty());
    // The instance's tab, not the rail's «Ajustes».
    let pestana = by_id(&ui, "tab")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some("Ajustes"))
        .expect("the Settings tab");
    assert_eq!(pestana.accessible_item_selected(), Some(true));
    rec.take();
    click(&pestana);
    assert_eq!(
        (st.get_name().as_str(), st.get_dirty()),
        ("Survival con amigos IV", true),
        "a click on the tab that is already open"
    );
    ui.invoke_activity_clicked("survival-amigos".into());
    assert_eq!(
        (st.get_name().as_str(), st.get_dirty()),
        ("Survival con amigos IV", true),
        "the pill of this instance's running game"
    );
    rec.take();

    // On returning to the tab, what was not saved is lost (new widget).
    ui.global::<InstanceState>()
        .invoke_select_tab(InstanceTab::Logs);
    ui.global::<InstanceState>()
        .invoke_select_tab(InstanceTab::Settings);
    assert_eq!(st.get_name(), "Survival con amigos");
    assert!(!st.get_dirty());
    ui
}

fn con_el_nucleo_real() {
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
    let backend = Backend::new(core.clone(), rt.handle().clone());

    let ui = MainWindow::new().unwrap();
    // The whole form in view: the element search does not see what the Flickable leaves out.
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1100.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ui.set_animate_background(false);
    shard_ui::backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(backend.clone())));
    let _settings = InstSettings::new(&ui, &detail, Box::new(CoreInstSettings(backend.clone())));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    backend.load();
    let c = ctl.clone();
    wait("instancias", move || {
        c.instance_item("survival-amigos").is_some()
    });

    detail.open("survival-amigos", Some(InstanceTab::Settings));
    let w = ui.as_weak();
    wait("formulario", move || {
        w.unwrap().global::<InstSettingsState>().get_ready()
    });
    let st = ui.global::<InstSettingsState>();
    // The seeded instance uses the global values (4 GB by default).
    assert_eq!(st.get_name(), "Survival con amigos");
    assert!(!st.get_custom_memory());
    let w = ui.as_weak();
    wait("RAM del equipo", move || {
        w.unwrap().global::<InstSettingsState>().get_total_mb() > 0
    });

    edit(&ui, "name-field", 0, " II");
    click(&one(&ui, "own-memory"));
    assert!(st.get_custom_memory());
    edit(&ui, "width-field", 0, "1280");
    edit(&ui, "height-field", 0, "720");
    click(&one(&ui, "save"));
    let w = ui.as_weak();
    wait("guardado", move || {
        w.unwrap().get_toast_message() == "Cambios guardados"
    });
    assert!(!st.get_dirty());

    // En disco.
    let i = rt.block_on(core.get_instance("survival-amigos")).unwrap();
    assert_eq!(i.name, "Survival con amigos II");
    assert_eq!(i.java.memory_mb, Some(4096));
    assert_eq!(i.java.jvm_args, None);
    assert_eq!(
        (i.window.width, i.window.height, i.window.fullscreen),
        (Some(1280), Some(720), false)
    );
    let json = std::fs::read_to_string(dir.path().join("instances/survival-amigos/instance.json"))
        .unwrap();
    assert!(
        json.contains("\"name\": \"Survival con amigos II\""),
        "{json}"
    );
    // The list and the header reload.
    let w = ui.as_weak();
    wait("cabecera", move || {
        w.unwrap().global::<InstanceState>().get_item().name == "Survival con amigos II"
    });
    ui.hide().unwrap();
}
