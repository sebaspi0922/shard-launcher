//! «Nueva instancia» starts by choosing the edition (Java, Bedrock or Horizon) and shows
//! only the options of that edition. It leaves screenshots in `target/ediciones-capturas/`
//! (or `EDICIONES_CAPTURAS`) for review.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::teclado;
use comun::{NoActions, by_id, by_label, click_at, click_y_settle as click, double_click_at};

use std::path::{Path, PathBuf};
use std::rc::Rc;

use shard_ui::controller::Controller;
use shard_ui::create_instance::{
    self, CreateActions, CreateInstance, Engine, EngineInstall, NewInstance,
};
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::{CreateInstanceState, MainWindow, Route, trash};
use slint::{ComponentHandle, Model};

/// Like the real app: it offers Horizon and Bedrock.
struct ComoLaApp(Recorder);

impl CreateActions for ComoLaApp {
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

/// Linux with BedrockOnLinux 4.0.0 when Shard was tested with 3.0.2.
fn con_aviso_de_version() -> Vec<Engine> {
    let mut motores = linux(Some("4.0.0"));
    motores[1].version_warning = Some(lcore::notice::bedrock_version_untested(
        "BedrockOnLinux",
        "3.0.2",
        "4.0.0",
    ));
    motores
}

/// What Linux sees; `bol` = installed version of BedrockOnLinux.
fn linux(bol: Option<&str>) -> Vec<Engine> {
    vec![
        engine("windows_store", "Microsoft Store", false, None),
        engine("bedrock_on_linux", "BedrockOnLinux", true, bol),
        engine("blockintosh", "Blockintosh", false, None),
        engine("mcpelauncher", "mcpelauncher", true, None),
    ]
}

/// What Windows sees with the Store game.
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

/// A system where there is nothing to open Bedrock with.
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
    /// Opens «Nueva instancia» with the version list and the engines already loaded.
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

    /// The texts of the cards: `(edition, name, line, state)`.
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

/// The focus of the first step stays on its card when the versions and the engines arrive.
fn the_first_card_keeps_the_focus_when_the_answers_arrive() {
    for late in ["versions", "engines"] {
        let a = montar("es");
        a.ctl.new_instance();
        // One for its timer and one for what it changes.
        teclado::settle();
        teclado::settle();
        let focus = || teclado::focused(&a.ui).map(|f| f.nombre());
        assert_eq!(focus().as_deref(), Some("Java"));
        create_instance::with(|d| match late {
            "versions" => d.versions_loaded(false, Ok(fixtures::versions::sample_versions(false))),
            _ => d.engines_loaded(Ok(linux(Some("3.0.2")))),
        });
        teclado::settle();
        assert_eq!(focus().as_deref(), Some("Java"), "after the {late}");
        teclado::tab(&a.ui);
        assert_eq!(focus().as_deref(), Some("Bedrock"), "after the {late}");
        teclado::esc(&a.ui);
        assert!(!a.st().get_open(), "Esc after the {late}");
        a.ui.hide().unwrap();
    }
}

/// The second click of a double click on «Nueva instancia» lands on the scrim and does not close
/// the dialog it just opened; a later one does.
fn a_double_click_on_new_instance_leaves_it_open() {
    let a = montar("es");
    teclado::settle();
    let button = by_label(&a.ui, "Nueva instancia");
    let (p, size) = (button.absolute_position(), button.size());
    double_click_at(&a.ui, (p.x + size.width / 2.0, p.y + size.height / 2.0));
    assert_eq!(
        a.rec.take(),
        ["versions false", "bedrock-engines"],
        "the first click opens the dialog"
    );
    assert!(a.st().get_open(), "the second click closes the dialog");
    click_at(&a.ui, (1200.0, 780.0));
    teclado::settle();
    assert!(!a.st().get_open(), "a later click on the scrim closes it");
    a.ui.hide().unwrap();
}

/// The same without instances, where the button is in the middle of the page. Only its place
/// ignores the second click: one on a card right after opening the dialog chooses it.
fn a_quick_click_on_a_card_from_the_empty_library_chooses_it() {
    let a = montar("es");
    a.ctl.set_instances(vec![]);
    teclado::settle();
    let button = comun::edges(&by_id(&a.ui, "empty-action")[0]);
    let button = ((button[0] + button[2]) / 2.0, (button[1] + button[3]) / 2.0);
    double_click_at(&a.ui, button);
    assert!(a.st().get_open(), "the second click closes the dialog");
    assert!(a.st().get_picking(), "the second click chooses a card");
    a.create.close();
    teclado::settle();

    click_at(&a.ui, button);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(350);
    let java = comun::edges(&tarjeta(&a.ui, "Java"));
    click_at(
        &a.ui,
        ((java[0] + java[2]) / 2.0, (java[1] + java[3]) / 2.0),
    );
    teclado::settle();
    assert!(!a.st().get_picking(), "the click on the card was lost");
    a.ui.hide().unwrap();
}

/// «Atrás» goes back one step also with a double click: the first step is shorter, and the second
/// click is outside it.
fn a_double_click_on_back_leaves_the_dialog_open() {
    let a = montar("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    a.abrir(linux(Some("3.0.2")));
    teclado::settle();
    click(&tarjeta(&a.ui, "Java"));
    teclado::settle();
    assert!(!a.st().get_picking());
    let back = comun::edges(&by_id(&a.ui, "back")[0]);
    double_click_at(
        &a.ui,
        ((back[0] + back[2]) / 2.0, (back[1] + back[3]) / 2.0),
    );
    assert!(a.st().get_open(), "the second click closes the dialog");
    assert!(a.st().get_picking());
    a.ui.hide().unwrap();
}

/// The second click of a double click on a card does not choose what the form has at that point.
fn a_double_click_on_java_keeps_the_latest_version() {
    let a = montar("es");
    a.abrir(linux(Some("3.0.2")));
    teclado::settle();
    let java = tarjeta(&a.ui, "Java");
    let (card, card_size) = (java.absolute_position(), java.size());
    click(&java);
    // The third version, which is not the latest, is painted where the card was.
    let row = by_id(&a.ui, "version").remove(2);
    let (p, size) = (row.absolute_position(), row.size());
    let (x, y) = (p.x + 60.0, p.y + size.height / 2.0);
    assert!(
        (card.x..card.x + card_size.width).contains(&x)
            && (card.y..card.y + card_size.height).contains(&y),
        "({x}, {y}) is not on the card: {card:?} {card_size:?}"
    );
    a.create.close();

    a.abrir(linux(Some("3.0.2")));
    teclado::settle();
    double_click_at(&a.ui, (x, y));
    assert_eq!(a.st().get_edition(), "java");
    assert!(!a.st().get_picking());
    let chosen = || {
        let new = a.create.pending().unwrap();
        (new.mc, new.name)
    };
    assert_eq!(
        chosen(),
        ("1.21.5".into(), "Minecraft 1.21.5".into()),
        "the second click chose another version"
    );
    // A click on purpose does choose.
    click_at(&a.ui, (x, y));
    teclado::settle();
    assert_ne!(chosen().0, "1.21.5");
    a.create.close();

    // Nor does the third of three quick clicks.
    a.abrir(linux(Some("3.0.2")));
    teclado::settle();
    for _ in 0..3 {
        click_at(&a.ui, (x, y));
        i_slint_backend_testing::testing_backend::mock_elapsed_time(300);
    }
    assert_eq!(
        chosen().0,
        "1.21.5",
        "the third click chose another version"
    );
    a.create.close();

    // Also a quick one, when it is far from the click on the card.
    a.abrir(linux(Some("3.0.2")));
    teclado::settle();
    let corner = (card.x + card_size.width - 20.0, card.y + 20.0);
    assert!((corner.0 - x).hypot(corner.1 - y) > 60.0);
    click_at(&a.ui, corner);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(350);
    click_at(&a.ui, (x, y));
    teclado::settle();
    assert_ne!(chosen().0, "1.21.5", "the click on the version was lost");
    // The wheel moves the list of a dialog.
    let first = || by_id(&a.ui, "version")[0].absolute_position().y;
    let at = first();
    comun::wheel(&a.ui, &by_id(&a.ui, "version")[2], -50.0);
    assert!(first() < at, "the versions do not move");
    a.ui.hide().unwrap();
}

/// «Cambiar motor» with the keyboard: Tab reaches the other engine and Enter chooses it.
fn engine_with_keyboard() {
    let a = montar("es");
    let mut engines = linux(Some("3.0.2"));
    engines[3] = engine("mcpelauncher", "mcpelauncher", true, Some("1.0"));
    a.abrir(engines);
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(a.st().get_picker().engine, "bedrock_on_linux");
    teclado::tab_hasta(&a.ui, 20, |f| f.id == "change-engine").expect("Tab reaches the button");
    teclado::enter(&a.ui);
    assert_eq!(by_id(&a.ui, "engine").len(), 2);
    teclado::tab_hasta(&a.ui, 20, |f| {
        f.id == "engine" && f.etiqueta == "mcpelauncher"
    })
    .expect("Tab reaches the other engine");
    teclado::enter(&a.ui);
    assert_eq!(a.st().get_picker().engine, "mcpelauncher");
    let focus = teclado::focused(&a.ui).expect("the engine chosen keeps the focus");
    assert_eq!(focus.etiqueta, "mcpelauncher");
    // With the mouse too, although its row also moves to the top.
    teclado::settle();
    let other = by_id(&a.ui, "engine")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some("BedrockOnLinux"));
    click(&other.expect("the other engine"));
    assert_eq!(a.st().get_picker().engine, "bedrock_on_linux");
    teclado::esc(&a.ui);
    assert!(!a.st().get_open(), "Esc closes the dialog");
    a.ui.hide().unwrap();
}

/// The name is already suggested when the form opens from its card: typing replaces it.
fn typed_name_replaces_the_suggested_one() {
    for (card, suggested) in [
        ("Java", "Minecraft 1.21.5"),
        ("Bedrock", "Bedrock"),
        ("Horizon", "Horizon"),
    ] {
        let a = montar("es");
        a.abrir(linux(Some("3.0.2")));
        click(&tarjeta(&a.ui, card));
        assert_eq!(a.st().get_name(), suggested);
        assert_eq!(teclado::focused(&a.ui).unwrap().nombre(), "Nombre");
        comun::type_text(&a.ui, "Bosque");
        assert_eq!(a.st().get_name(), "Bosque", "{card}");
        a.ui.hide().unwrap();
    }
}

/// The Store or a web page installs the engine outside Shard: choosing Bedrock again looks for
/// it again, without closing the dialog.
fn an_engine_installed_outside_is_found() {
    let a = montar("es");
    let mut missing = windows();
    missing[0].installed = false;
    missing[0].version = None;
    a.abrir(missing);
    click(&tarjeta(&a.ui, "Bedrock"));
    a.rec.take();
    click(&by_label(&a.ui, "Instalar"));
    assert_eq!(a.rec.take(), ["engine-action windows_store"]);
    click(&by_label(&a.ui, "Atrás"));
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(a.rec.take(), ["bedrock-engines"], "it looks again");
    a.create.engines_loaded(Ok(windows()));
    assert!(a.st().get_can_create());
    a.ui.hide().unwrap();
}

fn offline() -> Failure {
    Failure {
        kind: "network".into(),
        cause: None,
        message: "Sin conexión".into(),
        detail: "network: x".into(),
    }
}

/// Bedrock and Horizon have the same name for any Minecraft version: without the version list
/// it is suggested too.
fn the_name_does_not_need_the_version_list() {
    let a = montar("es");
    for edition in ["Horizon", "Bedrock"] {
        a.ctl.new_instance();
        a.create.versions_loaded(false, Err(offline()));
        a.create.engines_loaded(Ok(linux(Some("3.0.2"))));
        click(&tarjeta(&a.ui, edition));
        assert!(a.st().get_can_create(), "{edition}");
        assert_eq!(a.st().get_name(), edition, "suggested name");
        a.create.close();
    }
    a.ui.hide().unwrap();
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

    // First step: three cards and nothing else (no name and no Crear).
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
                "Minecraft escrito en Rust, con sus propios mods.".into(),
                "Pide una cuenta de Microsoft con Minecraft Java".into()
            ),
        ]
    );
    assert!(!st.get_can_create(), "sin edición no se crea");
    assert!(
        by_id(&a.ui, "filled").is_empty(),
        "«Crear» solo está en el formulario"
    );
    // On opening, the focus is already on the first card: arrow keys and Enter work without
    // pressing Tab.
    teclado::settle();
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.nombre()).as_deref(),
        Some("Java"),
        "al abrir, el foco está en la primera tarjeta"
    );
    snap(&a.ui, &out.join("crear-0-ediciones.png"));

    // Keyboard: Tab walks the cards in order (and ends at its first stop), the arrow keys move
    // from one card to another and Enter chooses.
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

    // Back keeps the name that was typed; choosing another edition sets its loader.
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
    // Only the five Java loaders.
    let loaders: Vec<String> = by_id(&a.ui, "loader")
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect();
    assert_eq!(loaders, ["Vanilla", "Fabric", "Quilt", "Forge", "NeoForge"]);
    a.create.close();

    // Bedrock on Linux with BedrockOnLinux: its row, «Cambiar motor» and the builds.
    a.abrir(linux(Some("3.0.2")));
    a.rec.take();
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(
        a.rec.take(),
        [
            "loader-versions bedrock bedrock_on_linux",
            "bedrock-engines"
        ],
        "and the engines again, because mcpelauncher is missing"
    );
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

    // Windows: only the Store; when expanded, it explains why the Android route is not there.
    a.abrir(windows());
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(by_id(&a.ui, "engine").len(), 1);
    click(&by_label(&a.ui, "Cambiar motor"));
    assert_eq!(by_id(&a.ui, "engine").len(), 1, "no hay otros motores");
    snap(&a.ui, &out.join("crear-1-bedrock-windows.png"));
    a.create.close();

    // Windows without the game: «Instalar» opens the Store. The person installs it there, comes
    // back to this same dialog and chooses Bedrock again: the engines are looked at again.
    let mut without_game = windows();
    without_game[0] = engine("windows_store", "Microsoft Store", true, None);
    a.abrir(without_game);
    click(&tarjeta(&a.ui, "Bedrock"));
    a.rec.take();
    click(&by_id(&a.ui, "engine-action")[0]);
    assert_eq!(a.rec.take(), ["engine-action windows_store"]);
    assert!(!st.get_can_create());
    click(&by_label(&a.ui, "Atrás"));
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(a.rec.take(), ["bedrock-engines"]);
    create_instance::with(|d| d.engines_loaded(Ok(windows())));
    assert!(st.get_can_create());
    a.create.close();

    // Linux with BedrockOnLinux: mcpelauncher is installed from its page, and choosing Bedrock
    // again finds it too.
    a.abrir(linux(Some("3.0.2")));
    click(&tarjeta(&a.ui, "Bedrock"));
    click(&by_label(&a.ui, "Cambiar motor"));
    a.rec.take();
    click(&by_id(&a.ui, "engine-action")[0]);
    assert_eq!(a.rec.take(), ["engine-action mcpelauncher"]);
    click(&by_label(&a.ui, "Atrás"));
    click(&tarjeta(&a.ui, "Bedrock"));
    assert_eq!(a.rec.take(), ["bedrock-engines"]);
    a.create.close();

    // Horizon: the build and what it is, without loaders or a version list.
    a.abrir(linux(Some("3.0.2")));
    click(&tarjeta(&a.ui, "Horizon"));
    create_instance::with(|d| {
        d.loader_versions_loaded("horizon", "", Ok(vec!["nightly-2026-11-13-9f42064".into()]))
    });
    assert!(by_id(&a.ui, "loader").is_empty() && by_id(&a.ui, "version").is_empty());
    snap(&a.ui, &out.join("crear-1-horizon.png"));
    a.create.close();

    // Without any engine for this system: the card can be chosen and step 1 says why.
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

    // An engine with a version that Shard did not test: the notice comes out in the interface
    // language.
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

    // In English.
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

    // Without other editions (parity scenes): it opens straight on the Java form.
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
    the_first_card_keeps_the_focus_when_the_answers_arrive();
    a_double_click_on_new_instance_leaves_it_open();
    a_quick_click_on_a_card_from_the_empty_library_chooses_it();
    a_double_click_on_java_keeps_the_latest_version();
    a_double_click_on_back_leaves_the_dialog_open();
    engine_with_keyboard();
    typed_name_replaces_the_suggested_one();
    an_engine_installed_outside_is_found();
    the_name_does_not_need_the_version_list();
}

/// The card of an edition in «Nueva instancia». By label alone it would collide with the
/// edition badge of the Library cards, which comes earlier in the tree.
fn tarjeta(ui: &MainWindow, edicion: &str) -> i_slint_backend_testing::ElementHandle {
    by_id(ui, "edition")
        .into_iter()
        .find(|e| e.accessible_label().as_deref() == Some(edicion))
        .unwrap_or_else(|| panic!("no hay tarjeta «{edicion}»"))
}
