//! «Nueva instancia» empieza por elegir la edición (Java, Bedrock u Horizon) y muestra solo
//! las opciones de esa edición. Deja capturas en `target/ediciones-capturas/` (o
//! `EDICIONES_CAPTURAS`) para revisarlas.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por proceso.

mod comun;
use comun::teclado;
use comun::{NoActions, by_id, by_label, click_y_settle as click};

use std::path::{Path, PathBuf};
use std::rc::Rc;

use shard_ui::controller::Controller;
use shard_ui::create_instance::{
    self, CreateActions, CreateInstance, Engine, EngineInstall, NewInstance,
};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::{CreateInstanceState, MainWindow, Route, trash};
use slint::{ComponentHandle, Model};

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
    let dir = std::env::var_os("EDICIONES_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/ediciones-capturas")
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

/// Linux con BedrockOnLinux 4.0.0 cuando Shard se probó con la 3.0.2.
fn con_aviso_de_version() -> Vec<Engine> {
    let mut motores = linux(Some("4.0.0"));
    motores[1].version_warning = Some(lcore::notice::bedrock_version_untested(
        "BedrockOnLinux",
        "3.0.2",
        "4.0.0",
    ));
    motores
}

/// Lo que ve Linux; `bol` = versión instalada de BedrockOnLinux.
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

/// Un sistema donde no hay con qué abrir Bedrock.
fn sin_motor() -> Vec<Engine> {
    vec![
        engine("windows_store", "Microsoft Store", false, None),
        engine("bedrock_on_linux", "BedrockOnLinux", false, None),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", false, None),
    ]
}

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    create: Rc<CreateInstance>,
    rec: Recorder,
}

impl App {
    /// Abre «Nueva instancia» con la lista de versiones y los motores ya cargados.
    fn abrir(&self, motores: Vec<Engine>) {
        self.rec.take();
        self.ctl.new_instance();
        create_instance::with(|d| {
            d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
        });
        create_instance::with(|d| d.engines_loaded(Ok(motores)));
    }

    fn st(&self) -> shard_ui::CreateInstanceState<'_> {
        self.ui.global::<CreateInstanceState>()
    }

    /// Los textos de las tarjetas: `(edición, nombre, línea, estado)`.
    fn tarjetas(&self) -> Vec<(String, String, String, String)> {
        self.st()
            .get_editions()
            .iter()
            .map(|e| {
                (
                    e.id.to_string(),
                    e.name.to_string(),
                    e.line.to_string(),
                    e.status.to_string(),
                )
            })
            .collect()
    }
}

fn montar(lang: &str) -> App {
    montar_con(lang, |rec| Box::new(ComoLaApp(rec)))
}

fn montar_con(lang: &str, actions: impl FnOnce(Recorder) -> Box<dyn CreateActions>) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    let rec = Recorder::default();
    let create = CreateInstance::new(&ui, ctl.clone(), actions(rec.clone()));
    let trash_ctl = trash::Trash::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    create_instance::dialog_hooks(&ctl, &create, &trash_ctl);
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    ctl.set_instances(fixtures::sample_instances());
    App {
        ui,
        ctl,
        create,
        rec,
    }
}

#[test]
fn crear_por_edicion() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    let out = out_dir();
    let a = montar("es");
    let st = a.st();

    // Primer paso: tres tarjetas y nada más (ni nombre ni Crear).
    a.abrir(linux(Some("3.0.2")));
    assert!(st.get_picking());
    assert_eq!(
        a.rec.take(),
        ["versions false", "bedrock-engines"],
        "pide los motores al abrir, para la tarjeta de Bedrock"
    );
    assert_eq!(
        a.tarjetas(),
        [
            (
                "java".into(),
                "Java".into(),
                "Mods y cualquier versión del juego.".into(),
                "".into()
            ),
            (
                "bedrock".into(),
                "Bedrock".into(),
                "Juega con amigos que están en consola o en el celular.".into(),
                "Se abre con BedrockOnLinux 3.0.2".into()
            ),
            (
                "horizon".into(),
                "Horizon".into(),
                "Minecraft 26.3 escrito en Rust, con sus propios mods.".into(),
                "Pide una cuenta de Microsoft con Minecraft Java".into()
            ),
        ]
    );
    assert!(!st.get_can_create(), "sin edición no se crea");
    assert!(
        by_id(&a.ui, "filled").is_empty(),
        "«Crear» solo está en el formulario"
    );
    // Al abrir, el foco ya está en la primera tarjeta: flechas e Intro sirven sin pulsar Tab.
    teclado::settle();
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.nombre()).as_deref(),
        Some("Java"),
        "al abrir, el foco está en la primera tarjeta"
    );
    snap(&a.ui, &out.join("crear-0-ediciones.png"));

    // Teclado: Tab recorre las tarjetas en orden (y acaba en su primera parada), las
    // flechas pasan de una tarjeta a otra e Intro elige.
    teclado::assert_orden_tab(
        &a.ui,
        &["Bedrock", "Horizon", "Cancelar", "Nueva instancia", "Java"],
    );
    assert_eq!(teclado::focused(&a.ui).unwrap().nombre(), "Bedrock");
    teclado::derecha(&a.ui, &[]);
    teclado::settle();
    assert_eq!(teclado::focused(&a.ui).unwrap().nombre(), "Horizon");
    teclado::izquierda(&a.ui, &[]);
    teclado::settle();
    assert_eq!(teclado::focused(&a.ui).unwrap().nombre(), "Bedrock");
    teclado::enter(&a.ui);
    teclado::settle();
    assert!(!st.get_picking());
    assert_eq!(st.get_edition(), "bedrock");
    assert_eq!(a.create.pending().unwrap().loader, "bedrock");

    // Atrás conserva el nombre que se escribió; elegir otra edición fija su loader.
    st.set_name("Mi mundo".into());
    st.invoke_name_edited("Mi mundo".into());
    click(&by_label(&a.ui, "Atrás"));
    assert!(st.get_picking());
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.nombre()).as_deref(),
        Some("Java"),
        "al volver, el foco queda en la primera tarjeta"
    );
    click(&tarjeta(&a.ui, "Horizon"));
    assert_eq!(st.get_edition(), "horizon");
    assert_eq!(st.get_name(), "Mi mundo");
    assert_eq!(a.create.pending().unwrap().name, "Mi mundo");
    click(&by_label(&a.ui, "Atrás"));
    click(&tarjeta(&a.ui, "Java"));
    assert_eq!(st.get_edition(), "java");
    assert_eq!(a.create.pending().unwrap().loader, "vanilla");
    snap(&a.ui, &out.join("crear-1-java.png"));
    assert!(
        by_id(&a.ui, "version").len() > 1,
        "Java trae la lista de versiones"
    );
    // Solo los cinco loaders de Java.
    let loaders: Vec<String> = by_id(&a.ui, "loader")
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect();
    assert_eq!(loaders, ["Vanilla", "Fabric", "Quilt", "Forge", "NeoForge"]);
    a.create.close();

    // Bedrock en Linux con BedrockOnLinux: su fila, «Cambiar motor» y las builds.
    a.abrir(linux(Some("3.0.2")));
    a.rec.take();
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(a.rec.take(), ["loader-versions bedrock bedrock_on_linux"]);
    create_instance::with(|d| {
        d.loader_versions_loaded("bedrock", "bedrock_on_linux", Ok(vec!["1.21.130.4".into()]))
    });
    assert_eq!(st.get_edition(), "bedrock");
    assert!(
        by_id(&a.ui, "loader").is_empty() && by_id(&a.ui, "version").is_empty(),
        "nada de loaders ni versiones de Java"
    );
    assert_eq!(
        by_id(&a.ui, "engine").len(),
        1,
        "solo el motor que se eligió solo"
    );
    snap(&a.ui, &out.join("crear-1-bedrock.png"));
    click(&by_label(&a.ui, "Cambiar motor"));
    assert_eq!(by_id(&a.ui, "engine").len(), 2, "y el otro de este sistema");
    assert!(by_id(&a.ui, "change-engine").len() == 1);
    snap(&a.ui, &out.join("crear-1-bedrock-cambiar-motor.png"));
    a.create.close();

    // Windows: solo la Store; al desplegar se explica por qué no está la vía Android.
    a.abrir(windows());
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(by_id(&a.ui, "engine").len(), 1);
    click(&by_label(&a.ui, "Cambiar motor"));
    assert_eq!(by_id(&a.ui, "engine").len(), 1, "no hay otros motores");
    snap(&a.ui, &out.join("crear-1-bedrock-windows.png"));
    a.create.close();

    // Horizon: la build y qué es, sin loaders ni lista de versiones.
    a.abrir(linux(Some("3.0.2")));
    click(&tarjeta(&a.ui, "Horizon"));
    create_instance::with(|d| {
        d.loader_versions_loaded("horizon", "", Ok(vec!["nightly-2026-11-13-9f42064".into()]))
    });
    assert!(by_id(&a.ui, "loader").is_empty() && by_id(&a.ui, "version").is_empty());
    snap(&a.ui, &out.join("crear-1-horizon.png"));
    a.create.close();

    // Sin ningún motor para este sistema: la tarjeta se puede elegir y el paso 1 dice por qué.
    a.abrir(sin_motor());
    assert_eq!(
        a.tarjetas()[1].3,
        "No hay forma de abrirlo en este sistema",
        "sin motor"
    );
    snap(&a.ui, &out.join("crear-0-ediciones-sin-motor.png"));
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(st.get_edition(), "bedrock");
    assert!(!st.get_can_create());
    assert_eq!(
        by_id(&a.ui, "engine").len(),
        4,
        "se ven todos, para saber por qué"
    );
    assert!(by_id(&a.ui, "change-engine").is_empty(), "ya se ven todos");
    snap(&a.ui, &out.join("crear-1-bedrock-sin-motor.png"));
    a.create.close();

    // Un motor con una versión que Shard no probó: el aviso sale en el idioma de la interfaz.
    let aviso = |a: &App, esperado: &str| {
        a.abrir(con_aviso_de_version());
        click(&tarjeta(&a.ui, "Bedrock"));
        let filas: Vec<_> = a.st().get_picker().engines.iter().collect();
        let bol = filas.iter().find(|f| f.id == "bedrock_on_linux").unwrap();
        assert_eq!(bol.warning, esperado);
        a.create.close();
    };
    aviso(
        &a,
        "Shard se probó con BedrockOnLinux 3.0.2 y tienes la 4.0.0: si algo no abre, avisa.",
    );

    // En inglés.
    a.ctl.set_language("en");
    a.abrir(linux(None));
    assert_eq!(
        a.tarjetas()[1].3,
        "Shard installs BedrockOnLinux in the next step"
    );
    snap(&a.ui, &out.join("crear-0-ediciones-en.png"));
    click(&tarjeta(&a.ui, "Bedrock"));
    snap(&a.ui, &out.join("crear-1-bedrock-en.png"));
    a.create.close();
    aviso(
        &a,
        "Shard was tested with BedrockOnLinux 3.0.2 and you have 4.0.0: if something does not open, report it.",
    );
    a.ui.hide().unwrap();

    // Sin otras ediciones (escenas de paridad): abre directo en el formulario de Java.
    let j = montar_con("es", |rec| Box::new(rec));
    j.ctl.new_instance();
    create_instance::with(|d| {
        d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false)))
    });
    assert!(!j.st().get_picking());
    assert_eq!(j.st().get_edition(), "java");
    assert_eq!(j.rec.take(), ["versions false"], "sin motores que pedir");
    assert!(by_id(&j.ui, "version").len() > 1);
    assert!(by_id(&j.ui, "edition").is_empty());
    assert!(
        by_id(&j.ui, "back").is_empty(),
        "sin otras ediciones no hay a dónde volver"
    );
    j.ui.hide().unwrap();
}

/// La tarjeta de una edición en «Nueva instancia». Por etiqueta sola chocaría con la insignia de
/// edición de las tarjetas de la Biblioteca, que va antes en el árbol.
fn tarjeta(ui: &MainWindow, edicion: &str) -> i_slint_backend_testing::ElementHandle {
    by_id(ui, "edition")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some(edicion))
        .unwrap_or_else(|| panic!("no hay tarjeta «{edicion}»"))
}
