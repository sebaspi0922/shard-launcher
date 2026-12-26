//! Horizon in the UI: «Nueva instancia» with the Horizon option and the Content tab of a
//! Horizon instance. It leaves screenshots in `target/horizon-capturas/` (or
//! `HORIZON_CAPTURAS`) for review.

mod comun;
use comun::{NoActions, by_label};

use std::path::{Path, PathBuf};

use shard_ui::controller::Controller;
use shard_ui::create_instance::{self, CreateActions, NewInstance};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_content::{InstContent, Item};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Record;
use shard_ui::{InstContentState, InstanceTab, MainWindow, Route, trash};
use slint::ComponentHandle;
use slint::platform::PointerEventButton;

/// Like the real app: it offers Horizon.
struct WithHorizon(Recorder);

impl CreateActions for WithHorizon {
    fn list_versions(&self, snapshots: bool, attempt: u64) {
        self.0.list_versions(snapshots, attempt)
    }
    fn loader_versions(&self, loader: &str, mc: &str, attempt: u64) {
        self.0.loader_versions(loader, mc, attempt)
    }
    fn create(&self, new: &NewInstance, attempt: u64) {
        self.0.create(new, attempt)
    }
    fn horizon(&self) -> bool {
        true
    }
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("HORIZON_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/horizon-capturas")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn snap(ui: &MainWindow, path: &Path) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    // Another turn for the deferred landscape (0 ms Timer).
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    let buf = ui.window().take_snapshot().expect("captura");
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(buf.as_bytes())
        .unwrap();
}

fn instances() -> Vec<Record> {
    let mut list = fixtures::sample_instances();
    // `survival-amigos` (the one from the sample detail) becomes Horizon.
    let r = list.iter_mut().find(|r| r.id == "survival-amigos").unwrap();
    r.loader = "horizon".into();
    r.mc = "26.3".into();
    list
}

fn item(kind: &str, file: &str, enabled: bool) -> Item {
    Item {
        kind: kind.into(),
        file: file.into(),
        enabled,
        source: "unknown".into(),
        project_name: None,
        version_number: None,
        size: 300 * 1024,
        is_dir: false,
    }
}

/// «Añadir archivo» only opens packs and shaders. With «Mods» chosen the file still goes where its
/// extension says, as with «Todo»: Horizon does not read `mods/`.
fn add_file_with_the_mods_filter_does_not_add_a_mod() {
    let ui = MainWindow::new().unwrap();
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    ctl.set_instances(instances());
    ui.show().unwrap();
    detail.open("survival-amigos", Some(InstanceTab::Content));
    content.listed("survival-amigos", Ok(vec![]));
    let st = ui.global::<InstContentState>();
    assert!(st.get_horizon());
    rec.take();
    st.invoke_add_file();
    let with_all = rec.take();
    assert_eq!(with_all, ["content-add-files survival-amigos -"]);
    st.invoke_select_filter("mod".into());
    st.invoke_add_file();
    assert_eq!(rec.take(), with_all);
    ui.hide().unwrap();
}

#[test]
fn horizon_en_crear_y_en_contenido() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    let out = out_dir();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    let create =
        create_instance::CreateInstance::new(&ui, ctl.clone(), Box::new(WithHorizon(rec.clone())));
    let trash_ctl = trash::Trash::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    create_instance::dialog_hooks(&ctl, &create, &trash_ctl);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    ctl.set_instances(instances());

    // New instance → Horizon: no version list, with the builds.
    ctl.new_instance();
    create_instance::with(|d| {
        d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
    });
    by_label(&ui, "Horizon").invoke_accessible_default_action();
    assert!(
        rec.take().iter().any(|l| l == "loader-versions horizon "),
        "pide las builds sin versión de MC"
    );
    create_instance::with(|d| {
        d.loader_versions_loaded("horizon", "", Ok(vec!["nightly-2026-11-13-9f42064".into()]))
    });
    snap(&ui, &out.join("1-crear-horizon.png"));
    let pending = create.pending().unwrap();
    assert_eq!(
        (
            pending.name.as_str(),
            pending.loader.as_str(),
            pending.loader_version
        ),
        ("Horizon", "horizon", None)
    );
    by_label(&ui, "Crear").mock_single_click(PointerEventButton::Left);
    assert!(
        rec.take()
            .iter()
            .any(|l| l.starts_with("create Horizon|1.21.5|horizon|-")),
        "«La más reciente» baja la última"
    );
    create.close();

    // Content tab of a Horizon instance: «Añadir archivo» and .hshader shaders.
    detail.open("survival-amigos", Some(InstanceTab::Content));
    detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    content.listed(
        "survival-amigos",
        Ok(vec![
            item("resourcepack", "FreshAnimations_v1.11.2.zip", true),
            item("resourcepack", "LowFire_1.3.0.zip", true),
            item("shader", "lumina-1.1.0.hshader", false),
            item("shader", "lumina-1.1.0-h1113.hshader", true),
        ]),
    );
    content.updates_loaded("survival-amigos", Ok(vec![]));
    assert!(ui.global::<InstContentState>().get_horizon());
    snap(&ui, &out.join("2-contenido-horizon.png"));
    ui.global::<InstContentState>()
        .invoke_select_filter("shader".into());
    snap(&ui, &out.join("3-shaders-horizon.png"));
    rec.take();
    ui.global::<InstContentState>().invoke_add_file();
    assert_eq!(rec.take(), ["content-add-files survival-amigos shader"]);

    // Another instance (Fabric) shows nothing from Horizon.
    ctl.set_instances(fixtures::sample_instances());
    content.listed("survival-amigos", Ok(vec![item("mod", "a.jar", true)]));
    assert!(!ui.global::<InstContentState>().get_horizon());
    ui.hide().unwrap();

    comun::la_partida_se_para(comun::mixta(), "skyblock-tecnico");
    add_file_with_the_mods_filter_does_not_add_a_mod();
}
