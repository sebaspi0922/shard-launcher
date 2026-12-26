//! Saving in the instance's Settings does not overwrite what someone else changed in
//! `instance.json` with the form open (the Doctor, `shard instance set`, the MCP): only the
//! fields that were edited on the screen are written. If a field was changed in both places,
//! the form's value wins.
//!
//! First an example against a real `lcore` (temporary folder) and then a property with the
//! in-memory `instance.json`. A single `#[test]`: the Slint test backend starts once per
//! process.

mod comun;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use comun::*;
use lcore::instance::Instance;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use shard_ui::backend::Backend;
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_settings::{
    CoreInstSettings, Fields, InstSettings, InstSettingsActions, Values,
};
use shard_ui::instance::InstanceDetail;
use shard_ui::{InstSettingsState, InstanceTab, MainWindow, Route};
use slint::ComponentHandle;
use slint::platform::Key;

const ID: &str = "survival-amigos";

/// Fixed seed and no persistence: the same path on every run.
fn config(casos: u32) -> Config {
    Config {
        cases: casos,
        rng_seed: RngSeed::Fixed(0x1457),
        failure_persistence: None,
        ..Config::default()
    }
}

/// With the form open, someone else changes memory, JVM and width; only the name is saved.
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
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ui.set_animate_background(false);
    shard_ui::backend::install(ctl.clone());
    let detail = InstanceDetail::new(
        &ui,
        ctl.clone(),
        Box::new(shard_ui::instance::CoreInstance(backend.clone())),
    );
    let _settings = InstSettings::new(&ui, &detail, Box::new(CoreInstSettings(backend.clone())));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    backend.load();
    let c = ctl.clone();
    wait("instancias", move || c.instance_item(ID).is_some());

    detail.open(ID, Some(InstanceTab::Settings));
    let w = ui.as_weak();
    wait("formulario", move || {
        w.unwrap().global::<InstSettingsState>().get_ready()
    });
    let st = ui.global::<InstSettingsState>();
    assert!(
        !st.get_custom_memory(),
        "la instancia sembrada usa la memoria global"
    );

    // With the form open, the Doctor sets its own memory and removes a JVM argument, and the
    // CLI changes the width.
    rt.block_on(core.update_instance(ID, |i| {
        i.java.memory_mb = Some(2048);
        i.java.jvm_args = Some(vec!["-Dexterno=1".into()]);
        i.window.width = Some(1111);
    }))
    .unwrap();

    // Only the name is edited.
    click(&by_id(&ui, "name-field").remove(0));
    key(&ui, Key::End.into());
    type_text(&ui, " II");
    click(&by_id(&ui, "save").remove(0));
    let w = ui.as_weak();
    wait("guardado", move || {
        w.unwrap().get_toast_message() == "Cambios guardados"
    });

    let i = rt.block_on(core.get_instance(ID)).unwrap();
    assert_eq!(i.name, "Survival con amigos II");
    assert_eq!(
        i.java.memory_mb,
        Some(2048),
        "el guardado pisa la memoria que cambió el Doctor"
    );
    assert_eq!(
        i.java.jvm_args,
        Some(vec!["-Dexterno=1".to_owned()]),
        "el guardado pisa los argumentos de la JVM"
    );
    assert_eq!(i.window.width, Some(1111), "el guardado pisa el ancho");
    let json = std::fs::read_to_string(dir.path().join("instances").join(ID).join("instance.json"))
        .unwrap();
    assert!(json.contains("\"memory_mb\": 2048"), "{json}");
    // And the form shows what ended up on disk.
    assert!(st.get_custom_memory());
    assert_eq!(st.get_memory_mb(), 2048);
    assert_eq!(st.get_jvm(), "-Dexterno=1");
    assert_eq!(st.get_width(), "1111");
    assert!(!st.get_dirty());
    ui.hide().unwrap();
}

/// The CLI or an agent changes the instance while another tab is open: opening Settings shows what
/// is on disk, so that saving does not remove arguments that were never on the screen.
fn opening_settings_shows_what_is_on_disk() {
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
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    shard_ui::backend::install(ctl.clone());
    let detail = InstanceDetail::new(
        &ui,
        ctl.clone(),
        Box::new(shard_ui::instance::CoreInstance(backend.clone())),
    );
    let _settings = InstSettings::new(&ui, &detail, Box::new(CoreInstSettings(backend.clone())));
    ui.show().unwrap();
    backend.load();
    let c = ctl.clone();
    wait("instancias", move || c.instance_item(ID).is_some());
    detail.open(ID, Some(InstanceTab::Content));
    let d = detail.clone();
    wait("the instance", move || d.detail().is_some());

    rt.block_on(core.update_instance(ID, |i| {
        i.java.memory_mb = Some(5120);
        i.java.jvm_args = Some(vec!["-Dagent=1".into()]);
    }))
    .unwrap();
    detail.select_tab(InstanceTab::Settings);
    let w = ui.as_weak();
    wait("Settings shows what is on disk", move || {
        let ui = w.unwrap();
        let st = ui.global::<InstSettingsState>();
        st.get_ready() && st.get_memory_mb() == 5120 && st.get_jvm() == "-Dagent=1"
    });

    // The same when the page was already open and the person comes back from the terminal.
    rt.block_on(core.update_instance(ID, |i| i.java.memory_mb = Some(6144)))
        .unwrap();
    shard_ui::window::came_back();
    let w = ui.as_weak();
    wait("an open Settings shows what is on disk", move || {
        w.unwrap().global::<InstSettingsState>().get_memory_mb() == 6144
    });
    ui.hide().unwrap();
}

/// In-memory `instance.json`: `save` applies it as `CoreInstSettings` would and the result
/// is delivered afterwards.
#[derive(Clone)]
struct Nucleo {
    disco: Rc<RefCell<Instance>>,
    cola: Rc<RefCell<VecDeque<Instance>>>,
}

impl InstSettingsActions for Nucleo {
    fn load_globals(&self) {}
    fn save(&self, _: &str, values: &Values, fields: Fields) {
        values.apply(&mut self.disco.borrow_mut(), fields);
        self.cola
            .borrow_mut()
            .push_back(self.disco.borrow().clone());
    }
}

/// An instance Settings screen with the form open on `survival-amigos`.
struct App {
    ui: MainWindow,
    settings: Rc<InstSettings>,
    nucleo: Nucleo,
    // They keep the controller and the detail alive.
    _ctl: Rc<Controller>,
    _detail: Rc<InstanceDetail>,
}

fn app() -> App {
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec));
    let base = fixtures::detail::sample_detail(ID).unwrap();
    let nucleo = Nucleo {
        disco: Rc::new(RefCell::new(base.instance.clone())),
        cola: Rc::default(),
    };
    let settings = InstSettings::new(&ui, &detail, Box::new(nucleo.clone()));
    detail.open(ID, Some(InstanceTab::Settings));
    detail.loaded(ID, Ok(base));
    settings.globals_loaded(fixtures::logs::sample_globals());
    App {
        ui,
        settings,
        nucleo,
        _ctl: ctl,
        _detail: detail,
    }
}

/// The fields go by bit: name, memory, JVM, width, height, fullscreen.
impl App {
    /// Edits in the form the fields of `mascara`.
    fn edita(&self, mascara: u8) {
        let st = self.ui.global::<InstSettingsState>();
        if mascara & 1 != 0 {
            st.set_name("Editado".into());
        }
        if mascara & 2 != 0 {
            st.set_memory_mb(1024);
        }
        if mascara & 4 != 0 {
            st.set_jvm("-Xmx1G -Dpropio".into());
        }
        if mascara & 8 != 0 {
            st.set_width("1000".into());
        }
        if mascara & 16 != 0 {
            st.set_height("500".into());
        }
        if mascara & 32 != 0 {
            st.set_fullscreen(true);
        }
        st.invoke_edited();
    }

    /// What someone else (Doctor, CLI, MCP) writes to disk with the form open, in the fields of
    /// `mascara`.
    fn externo(&self, mascara: u8) {
        let mut i = self.nucleo.disco.borrow_mut();
        if mascara & 1 != 0 {
            i.name = "Externo".into();
        }
        if mascara & 2 != 0 {
            i.java.memory_mb = Some(3000);
        }
        if mascara & 4 != 0 {
            i.java.jvm_args = Some(vec!["-Dexterno".into()]);
        }
        if mascara & 8 != 0 {
            i.window.width = Some(1111);
        }
        if mascara & 16 != 0 {
            i.window.height = Some(222);
        }
        if mascara & 32 != 0 {
            i.window.fullscreen = true;
        }
    }

    fn guarda_y_entrega(&self) {
        self.ui.global::<InstSettingsState>().invoke_save();
        loop {
            let Some(i) = self.nucleo.cola.borrow_mut().pop_front() else {
                break;
            };
            self.settings.saved(ID, Ok(i));
        }
    }
}

/// Each field is the edited value if it was edited and the external one if not (and the
/// original if nobody touched it).
fn comprobar(editados: u8, externos: u8) -> Result<(), TestCaseError> {
    let a = app();
    let original = a.nucleo.disco.borrow().clone();
    a.edita(editados);
    a.externo(externos);
    a.guarda_y_entrega();
    let disco = a.nucleo.disco.borrow().clone();
    // Each field: what remained, and the edited, the external and the original.
    let esperado = |bit: u8, editado: String, externo: String, orig: String| {
        if editados & bit != 0 {
            editado
        } else if externos & bit != 0 {
            externo
        } else {
            orig
        }
    };
    let t = |x: &dyn std::fmt::Debug| format!("{x:?}");
    let o = &original;
    let casos = [
        (
            "nombre",
            t(&disco.name),
            esperado(1, t(&"Editado"), t(&"Externo"), t(&o.name)),
        ),
        (
            "memoria",
            t(&disco.java.memory_mb),
            esperado(2, t(&Some(1024)), t(&Some(3000)), t(&o.java.memory_mb)),
        ),
        (
            "jvm",
            t(&disco.java.jvm_args),
            esperado(
                4,
                t(&Some(vec!["-Xmx1G", "-Dpropio"])),
                t(&Some(vec!["-Dexterno"])),
                t(&o.java.jvm_args),
            ),
        ),
        (
            "ancho",
            t(&disco.window.width),
            esperado(8, t(&Some(1000)), t(&Some(1111)), t(&o.window.width)),
        ),
        (
            "alto",
            t(&disco.window.height),
            esperado(16, t(&Some(500)), t(&Some(222)), t(&o.window.height)),
        ),
        (
            "pantalla completa",
            t(&disco.window.fullscreen),
            esperado(32, t(&true), t(&true), t(&o.window.fullscreen)),
        ),
    ];
    for (campo, obtenido, esperado) in casos {
        prop_assert_eq!(
            obtenido,
            esperado,
            "{} (editados {:06b}, externos {:06b})",
            campo,
            editados,
            externos
        );
    }
    // The form ends up showing what is on disk.
    let f = a.settings.form().unwrap();
    prop_assert_eq!(f, shard_ui::inst_settings::Form::load(&disco, 4096));
    prop_assert!(!a.settings.is_dirty());
    Ok(())
}

#[test]
fn ajustes_instancia_externos() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    con_el_nucleo_real();
    let mut runner = TestRunner::new(config(64));
    runner
        .run(&(0u8..64, 0u8..64), |(editados, externos)| {
            comprobar(editados, externos)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    opening_settings_shows_what_is_on_disk();
}
