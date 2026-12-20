//! Bedrock en la UI: «Nueva instancia → Bedrock» con cada estado del selector de motor y el
//! detalle de una instancia Bedrock. Deja capturas en `target/bedrock-capturas/` (o
//! `BEDROCK_CAPTURAS`) para revisarlas.

mod comun;
use comun::NoActions;

use std::path::{Path, PathBuf};

use i_slint_backend_testing::ElementHandle;
use shard_ui::controller::Controller;
use shard_ui::create_instance::{self, CreateActions, Engine, EngineInstall, NewInstance};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_settings::InstSettings;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Record;
use shard_ui::{InstSettingsState, InstanceState, InstanceTab, MainWindow, Route, trash};
use slint::ComponentHandle;
use slint::platform::PointerEventButton;

/// Como la app real: ofrece Horizon y Bedrock.
struct ComoLaApp(Recorder);

impl CreateActions for ComoLaApp {
    fn list_versions(&self, snapshots: bool) {
        self.0.list_versions(snapshots)
    }
    fn loader_versions(&self, loader: &str, mc: &str) {
        self.0.loader_versions(loader, mc)
    }
    fn create(&self, new: &NewInstance, attempt: u64) {
        self.0.create(new, attempt)
    }
    fn horizon(&self) -> bool {
        true
    }
    fn bedrock(&self) -> bool {
        true
    }
    fn bedrock_engines(&self) {
        self.0.bedrock_engines()
    }
    fn engine_action(&self, engine: &Engine) {
        self.0.engine_action(engine)
    }
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("BEDROCK_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/bedrock-capturas")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn snap(ui: &MainWindow, path: &Path) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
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

fn by_label(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no está «{label}»"))
}

fn engine(id: &str, name: &str, available: bool, version: Option<&str>) -> Engine {
    Engine {
        id: id.into(),
        name: name.into(),
        available,
        installed: version.is_some(),
        version: version.filter(|v| !v.is_empty()).map(str::to_owned),
        install: match id {
            "windows_store" => EngineInstall::Store("ms-windows-store://pdp/?productid=x".into()),
            "bedrock_on_linux" | "blockintosh" => EngineInstall::Verified,
            _ => EngineInstall::Page("https://example.invalid".into()),
        },
        chooses_version: id == "bedrock_on_linux",
        warning: None,
        version_warning: None,
    }
}

/// Lo que ve Linux con BedrockOnLinux instalado.
fn linux(bol: Option<&str>) -> Vec<Engine> {
    vec![
        engine("windows_store", "Microsoft Store", false, None),
        engine("bedrock_on_linux", "BedrockOnLinux", true, bol),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", true, None),
    ]
}

/// Lo que ve Windows con el juego de la Store.
fn windows() -> Vec<Engine> {
    vec![
        engine(
            "windows_store",
            "Microsoft Store",
            true,
            Some("1.21.13004.0"),
        ),
        engine("bedrock_on_linux", "BedrockOnLinux", false, None),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", false, None),
    ]
}

fn instances() -> Vec<Record> {
    let mut list = fixtures::sample_instances();
    let r = list.iter_mut().find(|r| r.id == "survival-amigos").unwrap();
    r.loader = "bedrock".into();
    r.mc = "BedrockOnLinux".into();
    list
}

fn abrir_bedrock(ui: &MainWindow, ctl: &Controller, rec: &Recorder) {
    rec.take();
    ctl.new_instance();
    create_instance::with(|d| {
        d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
    });
    assert_eq!(
        rec.take(),
        ["versions false", "bedrock-engines"],
        "pide los motores al abrir, para la tarjeta"
    );
    by_label(ui, "Bedrock").invoke_accessible_default_action();
    assert!(
        rec.take().is_empty(),
        "al elegir Bedrock no los pide otra vez"
    );
}

#[test]
fn bedrock_en_crear_y_en_el_detalle() {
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
    let settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    let create =
        create_instance::CreateInstance::new(&ui, ctl.clone(), Box::new(ComoLaApp(rec.clone())));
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

    // 1. Linux sin motores instalados: no se puede crear; «Instalar» y «Cómo instalar».
    abrir_bedrock(&ui, &ctl, &rec);
    snap(&ui, &out.join("0-crear-bedrock-cargando.png"));
    create_instance::with(|d| d.engines_loaded(Ok(linux(None))));
    snap(&ui, &out.join("1-crear-bedrock-sin-motores.png"));
    assert_eq!(
        create.pending(),
        None,
        "sin motor instalado no hay instancia"
    );
    let st = ui.global::<shard_ui::CreateInstanceState>();
    assert!(!st.get_can_create());
    st.invoke_engine_action("mcpelauncher".into());
    assert_eq!(rec.take(), ["engine-action mcpelauncher"]);
    // Un motor que no está no se puede elegir.
    st.invoke_select_engine("mcpelauncher".into());
    assert_eq!(create.pending(), None);
    // «Instalar» BedrockOnLinux: se descarga y comprueba; mientras, no se puede repetir.
    st.invoke_engine_action("bedrock_on_linux".into());
    assert_eq!(rec.take(), ["engine-action bedrock_on_linux"]);
    let fila = |i: usize| {
        use slint::Model;
        st.get_picker().engines.row_data(i).unwrap()
    };
    assert_eq!(fila(1).status, "Instalando y comprobando…");
    assert_eq!(fila(1).action, "");
    snap(&ui, &out.join("1b-crear-bedrock-instalando.png"));
    create_instance::with(|d| {
        d.engine_installed(Ok(()));
        d.engines_loaded(Ok(linux(Some("3.0.2"))));
    });
    assert_eq!(
        create.pending().unwrap().loader_version.as_deref(),
        Some("bedrock_on_linux"),
        "recién instalado, queda elegido"
    );
    create.close();

    // 2. Linux con BedrockOnLinux: se elige solo y pide sus versiones.
    abrir_bedrock(&ui, &ctl, &rec);
    create_instance::with(|d| d.engines_loaded(Ok(linux(Some("3.0.2")))));
    assert_eq!(rec.take(), ["loader-versions bedrock bedrock_on_linux"]);
    create_instance::with(|d| {
        d.loader_versions_loaded(
            "bedrock",
            "bedrock_on_linux",
            Ok(vec!["1.21.130.4".into(), "1.21.124.2".into()]),
        )
    });
    snap(&ui, &out.join("2-crear-bedrock-linux.png"));
    let pending = create.pending().unwrap();
    assert_eq!(
        (
            pending.name.as_str(),
            pending.mc.as_str(),
            pending.loader.as_str(),
            pending.loader_version.as_deref()
        ),
        ("Bedrock", "latest", "bedrock", Some("bedrock_on_linux"))
    );
    st.invoke_select_loader_version("1.21.130.4".into());
    assert_eq!(create.pending().unwrap().mc, "1.21.130.4");
    by_label(&ui, "Crear").mock_single_click(PointerEventButton::Left);
    assert!(
        rec.take()
            .iter()
            .any(|l| l.starts_with("create Bedrock|1.21.130.4|bedrock|bedrock_on_linux")),
        "crea con el motor y la build"
    );
    create.close();

    // 3. Windows: solo la Store, sin elegir versión.
    abrir_bedrock(&ui, &ctl, &rec);
    create_instance::with(|d| d.engines_loaded(Ok(windows())));
    assert!(
        rec.take().is_empty(),
        "la Store no tiene lista de versiones"
    );
    snap(&ui, &out.join("3-crear-bedrock-windows.png"));
    assert_eq!(
        create.pending().unwrap().loader_version.as_deref(),
        Some("windows_store")
    );
    assert!(st.get_can_create());
    create.close();

    // 4. Detalle de una instancia Bedrock: Contenido, Registros y Ajustes, y dónde están los mundos.
    let mut d = fixtures::detail::sample_detail("survival-amigos").unwrap();
    d.instance.game = lcore::instance::GameVersion {
        mc: "latest".into(),
        loader: lcore::instance::LoaderKind::Bedrock,
        loader_version: Some("bedrock_on_linux".into()),
    };
    let worlds = PathBuf::from(
        "/home/ana/.local/share/bedrock-on-linux/profiles/shard-survival-amigos/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
    );
    d.game_dir = worlds.clone();
    d.bedrock_worlds = Some(worlds.clone());
    detail.open("survival-amigos", Some(InstanceTab::Worlds));
    assert_eq!(
        ui.global::<InstanceState>().get_tab(),
        InstanceTab::Settings,
        "Bedrock no tiene Mundos (su Contenido lo prueba contenido_ediciones.rs)"
    );
    detail.loaded("survival-amigos", Ok(d));
    settings.globals_loaded(fixtures::logs::sample_globals());
    assert!(ui.global::<InstSettingsState>().get_ready());
    assert_eq!(
        ui.global::<InstanceState>().get_bedrock_worlds(),
        worlds.display().to_string()
    );
    snap(&ui, &out.join("4-instancia-bedrock.png"));
    rec.take();
    ui.global::<InstanceState>().invoke_open_folder();
    assert_eq!(
        rec.take(),
        [format!("open-folder {}", worlds.display())],
        "abre la carpeta de los mundos"
    );
    ui.hide().unwrap();
}
