//! Content by edition: Explore searches in the destination's edition (or that of the chip,
//! which is remembered), the Bedrock instance has its Content tab (packs and worlds of the
//! engine) and the Horizon one lists its `.hmod` files and does not offer the JVM in
//! Settings. It leaves screenshots in `target/ediciones-capturas/` (or `EDICIONES_CAPTURAS`),
//! in Spanish and English.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::teclado;
use comun::{NoActions, by_id, click_y_settle as click, settle};

use std::path::{Path, PathBuf};
use std::rc::Rc;

use lcore::events::Event;
use lcore::instance::{Edition, GameVersion, LoaderKind};
use shard_ui::bedrock_content::{BedrockContent, Imported, Listing};
use shard_ui::content::{
    self, Content, ContentActions, Filters, InstallRequest, Version, VersionsQuery,
};
use shard_ui::controller::Controller;
use shard_ui::curseforge::Keys;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_content::{InstContent, Item};
use shard_ui::inst_settings::InstSettings;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::{Record, meta_line};
use shard_ui::prefs::UiPrefs;
use shard_ui::{
    BedrockContentState, ContentState, InstContentState, InstanceTab, LoadState, MainWindow, Route,
};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model};

/// Like the real app: Explore offers Bedrock and Horizon.
struct ConEdiciones(Recorder);

impl ContentActions for ConEdiciones {
    fn search(&self, f: &Filters, offset: u32, generation: u64) {
        self.0.search(f, offset, generation)
    }
    fn versions(&self, q: &VersionsQuery, seq: u64) {
        self.0.versions(q, seq)
    }
    fn install(&self, r: &InstallRequest) {
        ContentActions::install(&self.0, r)
    }
    fn load_installed(&self, id: &str) {
        self.0.load_installed(id)
    }
    fn load_worlds(&self, id: &str) {
        self.0.load_worlds(id)
    }
    fn load_releases(&self) {
        self.0.load_releases()
    }
    fn load_icon(&self, url: &str, scale: f32) {
        self.0.load_icon(url, scale)
    }
    fn pick_modpack(&self, label: &str) {
        self.0.pick_modpack(label)
    }
    fn install_modpack(&self, source: &str, sha1: Option<&str>, name: Option<&str>, a: u64) {
        self.0.install_modpack(source, sha1, name, a)
    }
    fn editions(&self) -> bool {
        true
    }
    fn open_page(&self, url: &str) {
        self.0.open_page(url)
    }
}

const BEDROCK: &str = "isla-bedrock";
const HORIZON: &str = "survival-amigos";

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

/// The sample ones, with `survival-amigos` on Horizon and one more Bedrock instance.
fn instancias() -> Vec<Record> {
    let mut list = fixtures::sample_instances();
    let h = list.iter_mut().find(|r| r.id == HORIZON).unwrap();
    let game = GameVersion {
        mc: "26.3".into(),
        loader: LoaderKind::Horizon,
        loader_version: Some("nightly-2026-12-13-9f42064".into()),
        extra: Default::default(),
    };
    h.loader = "horizon".into();
    h.edition = "horizon".into();
    h.mc = game.mc.clone();
    h.meta = meta_line(&game);
    let game = GameVersion {
        mc: "latest".into(),
        loader: LoaderKind::Bedrock,
        loader_version: Some("bedrock_on_linux".into()),
        extra: Default::default(),
    };
    list.push(Record {
        id: BEDROCK.into(),
        name: "Isla Bedrock".into(),
        mc: game.mc.clone(),
        loader: "bedrock".into(),
        edition: "bedrock".into(),
        meta: meta_line(&game),
        created_at: fixtures::NOW - 30 * 86_400,
        last_played: Some(fixtures::NOW - 5 * 86_400),
        playtime_seconds: 3 * 3600,
    });
    list
}

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    content: Rc<Content>,
    keys: Rc<Keys>,
    detail: Rc<InstanceDetail>,
    inst: Rc<InstContent>,
    bedrock: Rc<BedrockContent>,
    _settings: Rc<InstSettings>,
    rec: Recorder,
}

impl App {
    fn st(&self) -> ContentState<'_> {
        self.ui.global::<ContentState>()
    }

    /// Answers the search in progress with the sample projects of its edition.
    fn contestar(&self) {
        let s = self.content.search_state();
        self.content.page(
            s.generation(),
            Ok(fixtures::search_page(&s.filters, 0, content::PAGE)),
        );
        settle();
    }

    fn busquedas(&self) -> Vec<String> {
        self.rec
            .take()
            .into_iter()
            .filter(|x| x.starts_with("search "))
            .collect()
    }
}

fn montar(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(instancias());
    let keys = Keys::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(ConEdiciones(rec.clone())));
    {
        let c = content.clone();
        ctl.on_refresh(move |_| c.refresh());
        let c = content.clone();
        keys.on_change(move |has| c.key_state(has));
    }
    keys.state(true);
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let inst = InstContent::new(&ui, &detail, Box::new(rec.clone()));
    let bedrock = BedrockContent::new(&ui, &detail, Box::new(rec.clone()));
    let settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    ui.show().unwrap();
    settle();
    rec.take();
    App {
        ui,
        ctl,
        content,
        keys,
        detail,
        inst,
        bedrock,
        _settings: settings,
        rec,
    }
}

fn ir_a_contenido(a: &App) {
    a.ui.set_route(Route::Content);
    a.ui.invoke_route_changed(Route::Content);
    settle();
}

fn etiquetas(ui: &MainWindow, id: &str) -> Vec<String> {
    by_id(ui, id)
        .iter()
        .filter_map(|e| e.accessible_label().map(|l| l.to_string()))
        .collect()
}

fn version(id: &str, numero: &str, url: &str) -> Version {
    Version {
        id: id.into(),
        version_number: numero.into(),
        mc_versions: vec![],
        loaders: vec![],
        release: "release".into(),
        date_published: "2026-11-02T00:00:00Z".into(),
        file_name: None,
        file_url: Some(url.into()),
        file_sha1: None,
        file_size: 2_400_000,
    }
}

fn hmod(file: &str, name: &str, enabled: bool, source: &str) -> Item {
    Item {
        kind: "mod".into(),
        file: file.into(),
        enabled,
        source: source.into(),
        project_name: (source == "horizon").then(|| name.into()),
        version_number: (source == "horizon").then(|| "1.0.0".into()),
        size: 180 * 1024,
        is_dir: false,
    }
}

/// Explore without a destination: the chips choose the edition, each with its source and its
/// types, and the chosen one is remembered. Bedrock without a key says where to put it and
/// does not search.
fn explorar_por_chips(a: &App, out: &Path, lang: &str) {
    ir_a_contenido(a);
    assert_eq!(a.busquedas(), ["search modrinth mod «» 0 g1"]);
    a.contestar();
    let chips = etiquetas(&a.ui, "edition-pill");
    assert_eq!(chips.len(), 3, "Java, Bedrock y Horizon: {chips:?}");

    // Bedrock: CurseForge, add-ons, no version or loader, and it remembers it. It starts at its
    // first kind, whatever was picked in Java.
    click(&by_id(&a.ui, "kind-pill")[2]);
    assert_eq!(a.st().get_kind(), "shader");
    a.busquedas();
    click(&by_id(&a.ui, "edition-pill")[1]);
    assert_eq!(
        by_id(&a.ui, "kind-pill")[0].accessible_checked(),
        Some(true)
    );
    assert_eq!(a.st().get_edition(), "bedrock");
    assert_eq!(a.ctl.content_edition(), "bedrock");
    let b = a.busquedas();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(
        b[0].starts_with("search bedrock curseforge addon «» 0 "),
        "{b:?}"
    );
    a.contestar();
    assert_eq!(by_id(&a.ui, "card").len(), 2, "los dos add-ons de ejemplo");
    assert_eq!(
        by_id(&a.ui, "filter").len(),
        1,
        "sin versión ni loader: solo el orden"
    );
    assert!(
        by_id(&a.ui, "import").is_empty(),
        "Bedrock no tiene modpacks"
    );
    assert!(by_id(&a.ui, "source").is_empty(), "una sola fuente");
    snap(&a.ui, &out.join(format!("explorar-bedrock-{lang}.png")));
    let texturas = by_id(&a.ui, "kind-pill");
    assert_eq!(texturas.len(), 3, "add-ons, texturas y mundos");
    click(&texturas[1]);
    let b = a.busquedas();
    assert!(
        b[0].starts_with("search bedrock curseforge texture «» 0 "),
        "{b:?}"
    );
    a.contestar();

    // Without a CurseForge key: the empty state that says where to put it, without searching.
    a.keys.state(false);
    settle();
    assert_eq!(by_id(&a.ui, "needs-key").len(), 1);
    assert!(a.busquedas().is_empty(), "sin clave no se busca");
    snap(
        &a.ui,
        &out.join(format!("explorar-bedrock-sin-clave-{lang}.png")),
    );
    a.keys.state(true);
    settle();
    let b = a.busquedas();
    assert!(
        b[0].starts_with("search bedrock curseforge texture"),
        "{b:?}"
    );
    a.contestar();

    // Horizon: su registro, mods, shaders, paquetes de recursos y datapacks.
    click(&by_id(&a.ui, "edition-pill")[2]);
    let b = a.busquedas();
    assert!(
        b[0].starts_with("search horizon horizon mod «» 0 "),
        "{b:?}"
    );
    a.contestar();
    assert_eq!(by_id(&a.ui, "kind-pill").len(), 4);
    assert_eq!(a.ctl.content_edition(), "horizon");
    snap(&a.ui, &out.join(format!("explorar-horizon-{lang}.png")));

    // Keyboard: the chips are one Tab stop; the arrow keys change chip, more than once.
    teclado::comprobar_acciones(&a.ui, "Explorar Horizon", false);
    let paradas = teclado::recorrer_con_tab(&a.ui, 60);
    let horizon = a
        .st()
        .get_edition_items()
        .row_data(2)
        .unwrap()
        .label
        .to_string();
    assert!(paradas.contains(&horizon), "{paradas:?}");
    while teclado::focused(&a.ui).map(|f| f.nombre()).as_deref() != Some(horizon.as_str()) {
        teclado::tab(&a.ui);
    }
    teclado::izquierda(&a.ui, &[]);
    teclado::settle();
    assert_eq!(a.st().get_edition(), "bedrock");
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.id).as_deref(),
        Some("edition-pill"),
        "the pill the arrow reaches keeps the focus"
    );
    a.contestar();
    a.rec.take();
}

/// With a destination the instance rules: Bedrock installs with its API (and the world
/// chosen in the detail); a file the author does not allow downloading leads to its page.
fn explorar_con_destino_bedrock(a: &App, out: &Path, lang: &str) {
    a.content.open_for(BEDROCK, None, None);
    settle();
    assert!(
        by_id(&a.ui, "edition-pill").is_empty(),
        "con destino no hay chips"
    );
    assert_eq!(a.content.filters().edition, Edition::Bedrock);
    let b = a.busquedas();
    assert!(
        b.is_empty() || b[0].starts_with("search bedrock curseforge"),
        "{b:?}"
    );
    click(&by_id(&a.ui, "kind-pill")[0]);
    a.rec.take();
    a.content.set_filters(a.content.filters(), false);
    a.contestar();
    a.rec.take();

    // «Instalar» on the card: the newest add-on in the Bedrock instance.
    let play = by_id(&a.ui, "card-play");
    click(&play[0]);
    assert_eq!(
        a.rec.take(),
        [format!("install bedrock {BEDROCK} 1001 None None")]
    );
    // The author does not allow downloading it: the detail opens with the notice and its page.
    let req = InstallRequest {
        edition: Edition::Bedrock,
        instance_id: BEDROCK.into(),
        source: "curseforge".into(),
        project: "1001".into(),
        project_title: "Better Furniture".into(),
        version: None,
        replaces: None,
        world: None,
    };
    a.content.install_done(
        &req,
        Err(Failure {
            kind: "invalid_input".into(),
            cause: Some(content::DOWNLOAD_BLOCKED.into()),
            message: "x".into(),
            detail: "invalid_input: x".into(),
        }),
    );
    settle();
    assert!(a.content.sheet_open());
    assert!(!a.st().get_sheet_blocked().is_empty());
    let asked = a.rec.take();
    assert!(
        asked
            .iter()
            .any(|l| l.starts_with("versions bedrock 1001 None None")),
        "los archivos no dependen de la instancia: {asked:?}"
    );
    assert!(asked.contains(&format!("worlds {BEDROCK}")), "{asked:?}");
    a.content.worlds_loaded(
        BEDROCK,
        vec![
            (
                "minecraftWorlds/Xk2pQ0aZ1bc=".into(),
                "Isla con amigos".into(),
            ),
            ("minecraftWorlds/Lm9TtR4wqYs=".into(), "Creativo".into()),
        ],
    );
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(vec![
            version("f3", "Better Furniture 2.5.0", ""),
            version(
                "f2",
                "Better Furniture 2.4.0",
                "https://edge.forgecdn.net/f2.mcaddon",
            ),
        ]),
    );
    settle();
    assert_eq!(
        by_id(&a.ui, "version-page").len(),
        1,
        "el bloqueado abre su página"
    );
    assert_eq!(by_id(&a.ui, "version-play").len(), 1);
    // The world is optional: «En ningún mundo» or one of the instance.
    a.st()
        .invoke_sheet_pick_world("minecraftWorlds/Lm9TtR4wqYs=".into());
    settle();
    snap(
        &a.ui,
        &out.join(format!("explorar-bedrock-ficha-{lang}.png")),
    );
    teclado::comprobar_acciones(&a.ui, "ficha de Bedrock", true);
    click(&by_id(&a.ui, "open-page")[0]);
    assert_eq!(
        a.rec.take(),
        ["open-page https://www.curseforge.com/minecraft-bedrock/x/1001"]
    );
    click(&by_id(&a.ui, "version-play")[0]);
    assert_eq!(
        a.rec.take(),
        [format!(
            "install bedrock {BEDROCK} 1001 Some(\"f2\") Some(\"minecraftWorlds/Lm9TtR4wqYs=\")"
        )]
    );
    a.st().invoke_sheet_close();
    settle();
    // Another detail requests the worlds again (one may have come or gone) and, meanwhile,
    // offers the ones it already knew.
    a.rec.take();
    a.content.open_sheet("1001");
    settle();
    let asked = a.rec.take();
    assert!(asked.contains(&format!("worlds {BEDROCK}")), "{asked:?}");
    assert!(a.st().get_sheet_has_worlds());
    // The list title is that of the detail's edition, even if the page changes edition.
    let archivos = shard_ui::i18n::text(lang, "versionsFiles");
    assert_eq!(a.st().get_sheet_versions_title(), archivos);
    a.content.open_for(HORIZON, None, None);
    settle();
    assert_eq!(a.content.filters().edition, Edition::Horizon);
    assert_eq!(a.st().get_sheet_versions_title(), archivos);
    a.st().invoke_sheet_close();
    settle();
    a.rec.take();

    // Horizon with a destination: the registry, with the instance to see what its build loads.
    a.content.open_for(HORIZON, Some("shader"), None);
    settle();
    let b = a.busquedas();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(
        b[0].starts_with(&format!("search horizon {HORIZON} horizon shader «» 0 ")),
        "{b:?}"
    );
    a.contestar();
    // Another build loads other things: the same search again.
    let mut lista = instancias();
    let h = lista.iter_mut().find(|r| r.id == HORIZON).unwrap();
    h.meta = "26.3 · nightly 2026-12-20".into();
    a.ctl.set_instances(lista);
    settle();
    let b = a.busquedas();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(
        b[0].starts_with(&format!("search horizon {HORIZON} horizon shader «» 0 ")),
        "{b:?}"
    );
    a.ctl.set_instances(instancias());
    settle();
    a.contestar();
    a.rec.take();
    // Without the target, the whole registry and not what that build loads.
    a.st().invoke_target_picked("".into());
    settle();
    assert_eq!(a.content.filters().instance, None);
    let b = a.busquedas();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(
        b[0].starts_with("search horizon horizon shader «» 0 "),
        "{b:?}"
    );
    a.contestar();
    a.rec.take();
}

/// «Instalar» on a card the author does not allow downloading: the notice goes to the
/// detail of THAT project. If there is no detail to say it (the project is no longer in the
/// list, or another is open, which is not overwritten) or it would offer another instance, the
/// failure message comes out in a notice.
fn descarga_bloqueada_sin_su_ficha(a: &App) {
    a.content.open_for(BEDROCK, None, None);
    settle();
    a.contestar();
    a.rec.take();
    let bloqueada = |project: &str| {
        let req = InstallRequest {
            edition: Edition::Bedrock,
            instance_id: BEDROCK.into(),
            source: "curseforge".into(),
            project: project.into(),
            project_title: "x".into(),
            version: None,
            replaces: None,
            world: None,
        };
        let f = Failure {
            kind: "invalid_input".into(),
            cause: Some(content::DOWNLOAD_BLOCKED.into()),
            message: format!("no se baja {project}"),
            detail: "invalid_input: x".into(),
        };
        (req, f)
    };
    let titulo = |a: &App| etiquetas(&a.ui, "txt-sheet-title");
    let avisa = |project: &str| {
        let text = a.ui.get_toast_message();
        assert!(text.contains("Isla Bedrock"), "{text}");
        assert!(text.ends_with(&format!("no se baja {project}")), "{text}");
    };

    // Another detail open: it is neither replaced nor does it receive another project's notice.
    a.content.open_sheet("1002");
    settle();
    let antes = titulo(a);
    assert!(!antes.is_empty(), "la ficha de 1002 está abierta");
    let (req, f) = bloqueada("1001");
    a.content.install_done(&req, Err(f));
    settle();
    assert_eq!(titulo(a), antes, "la ficha de otro proyecto sigue igual");
    assert!(a.st().get_sheet_blocked().is_empty());
    avisa("1001");
    a.st().invoke_sheet_close();
    settle();

    // A project that is no longer in the list: there is no detail to open, but the failure is
    // not silent.
    let (req, f) = bloqueada("9999");
    a.content.install_done(&req, Err(f));
    settle();
    assert!(!a.content.sheet_open());
    avisa("9999");

    // The page is on another instance by now: a detail would offer that one, so none opens.
    let mut lista = instancias();
    let mut otra = lista.iter().find(|r| r.id == BEDROCK).unwrap().clone();
    otra.id = "otra-isla".into();
    otra.name = "Otra isla".into();
    lista.push(otra);
    a.ctl.set_instances(lista);
    a.st().invoke_target_picked("otra-isla".into());
    settle();
    let falla = || {
        let (req, f) = bloqueada("1001");
        a.ui.set_toast_message("".into());
        a.content.install_done(&req, Err(f));
        settle();
        avisa("1001");
    };
    falla();
    assert!(!a.content.sheet_open());
    // With its detail open on the other instance, it says it is blocked, and still which one was
    // left without it.
    a.content.open_sheet("1001");
    settle();
    falla();
    assert_eq!(a.st().get_sheet_instance(), "otra-isla");
    assert!(!a.st().get_sheet_blocked().is_empty());
    a.st().invoke_sheet_close();
    // Without a target, after leaving by the rail.
    a.ui.set_route(Route::Settings);
    a.ui.invoke_route_changed(Route::Settings);
    settle();
    falla();
    assert!(!a.content.sheet_open());
    a.ctl.set_instances(instancias());
    settle();
    a.rec.take();
}

/// The Content tab of a Bedrock instance: packs and worlds, the worlds menu, remove with
/// confirmation (no copy) and import; and the engine that does not allow installing.
fn contenido_bedrock(a: &App, out: &Path, lang: &str) {
    a.detail.open(BEDROCK, Some(InstanceTab::Content));
    settle();
    let pedido = a.rec.take();
    assert!(
        pedido
            .iter()
            .any(|l| l.starts_with(&format!("bedrock-list {BEDROCK} s"))),
        "{pedido:?}"
    );
    assert!(
        !pedido.iter().any(|l| l.starts_with("content-list")),
        "el Contenido de Java no lista una instancia Bedrock: {pedido:?}"
    );
    a.bedrock.listed_now(
        BEDROCK,
        Ok(Listing::Items(fixtures::sample_bedrock_content())),
    );
    settle();
    let st = a.ui.global::<BedrockContentState>();
    assert_eq!(by_id(&a.ui, "bedrock-row").len(), 6);
    assert_eq!(
        by_id(&a.ui, "bedrock-remove").len(),
        3,
        "dos packs y la plantilla: ni Marketplace ni los mundos"
    );
    assert_eq!(by_id(&a.ui, "bedrock-worlds-menu").len(), 2);
    // The type is a word of the data line, and so is the Marketplace.
    let detalles: Vec<String> = by_id(&a.ui, "txt-bedrock-details")
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect();
    let (primero, tercero) = if lang == "es" {
        (
            "Pack de comportamiento · 2.4.0 · Activo en Isla con amigos",
            "Pack de recursos · Marketplace",
        )
    } else {
        (
            "Behavior pack · 2.4.0 · Active in Isla con amigos",
            "Resource pack · Marketplace",
        )
    };
    assert_eq!(
        (detalles[0].as_str(), detalles[2].as_str()),
        (primero, tercero)
    );
    snap(&a.ui, &out.join(format!("contenido-bedrock-{lang}.png")));
    teclado::comprobar_acciones(&a.ui, "Contenido de Bedrock", false);

    // A list of worlds that does not fit in the row is whole in the tooltip, on several lines
    // and inside the window.
    let mut muchos = fixtures::sample_bedrock_content();
    muchos[0].worlds = (1..=16)
        .map(|i| format!("Mundo de los martes {i}"))
        .collect();
    a.bedrock.listed_now(BEDROCK, Ok(Listing::Items(muchos)));
    settle();
    let datos = &by_id(&a.ui, "txt-bedrock-details")[0];
    let (p, s) = (datos.absolute_position(), datos.size());
    a.ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0),
    });
    settle();
    slint::platform::update_timers_and_animations();
    let globo = &by_id(&a.ui, "tooltip")[0];
    assert!(
        globo
            .accessible_label()
            .unwrap()
            .ends_with("Mundo de los martes 16")
    );
    let (p, s) = (globo.absolute_position(), globo.size());
    assert!(
        p.x >= 8.0 && p.x + s.width <= 1272.0 && s.height > 30.0,
        "el globo va de {} a {} y mide {} de alto",
        p.x,
        p.x + s.width,
        s.height
    );
    snap(
        &a.ui,
        &out.join(format!("contenido-bedrock-globo-{lang}.png")),
    );
    a.ui.window().dispatch_event(WindowEvent::PointerExited);
    settle();

    // A filter that leaves nothing says so, instead of a blank tab.
    let lista = |solo_packs: bool| {
        let mut l = fixtures::sample_bedrock_content();
        l.retain(|c| !solo_packs || c.kind.ends_with("_pack"));
        a.bedrock.listed_now(BEDROCK, Ok(Listing::Items(l)));
    };
    lista(true);
    st.invoke_select_filter("worlds".into());
    settle();
    assert_eq!(by_id(&a.ui, "bedrock-no-matches").len(), 1);
    assert!(by_id(&a.ui, "bedrock-row").is_empty());
    lista(false);
    st.invoke_select_filter("all".into());
    settle();
    assert!(by_id(&a.ui, "bedrock-no-matches").is_empty());

    // Worlds menu: enables the pack in «Creativo».
    click(&by_id(&a.ui, "bedrock-worlds-menu")[0]);
    let mundos: Vec<(String, bool)> = st
        .get_menu_worlds()
        .iter()
        .map(|w| (w.name.to_string(), w.active))
        .collect();
    assert_eq!(
        mundos,
        [("Isla con amigos".into(), true), ("Creativo".into(), false)]
    );
    snap(
        &a.ui,
        &out.join(format!("contenido-bedrock-menu-{lang}.png")),
    );
    teclado::comprobar_acciones(&a.ui, "menú de mundos", true);
    // Enter on the second entry («Creativo»), with the menu's arrow keys.
    teclado::abajo(&a.ui, &[]);
    teclado::abajo(&a.ui, &[]);
    teclado::enter(&a.ui);
    teclado::settle();
    let r = a.rec.take();
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(
        r[0],
        format!(
            "bedrock-active {BEDROCK} behavior_packs/Better Furniture_5f1c2d3e minecraftWorlds/Lm9TtR4wqYs= true"
        )
    );
    st.set_menu_file("".into());
    settle();

    // Remove asks for confirmation and says that no copy remains.
    click(&by_id(&a.ui, "bedrock-remove")[0]);
    assert_eq!(by_id(&a.ui, "bedrock-confirm-remove").len(), 1);
    snap(
        &a.ui,
        &out.join(format!("contenido-bedrock-quitar-{lang}.png")),
    );
    assert!(a.rec.take().is_empty(), "nada sin confirmar");
    st.invoke_remove(st.get_remove_file());
    st.set_remove_file("".into());
    assert_eq!(
        a.rec.take()[0],
        format!(
            "bedrock-remove {BEDROCK} behavior_packs/Better Furniture_5f1c2d3e «Better Furniture»"
        )
    );

    // A template is not active in any world: the notice does not mention them.
    let quitar = by_id(&a.ui, "bedrock-remove");
    click(quitar.last().unwrap());
    assert_eq!(by_id(&a.ui, "bedrock-confirm-remove").len(), 1);
    assert!(!st.get_remove_activable());
    snap(
        &a.ui,
        &out.join(format!("contenido-bedrock-quitar-plantilla-{lang}.png")),
    );
    st.set_remove_file("".into());
    settle();
    a.rec.take();

    // Import and «Añadir» (Explore on Bedrock with the destination instance).
    click(&by_id(&a.ui, "bedrock-import")[0]);
    assert_eq!(a.rec.take()[0], format!("bedrock-import {BEDROCK}"));
    a.bedrock.import_cancelled();
    // An add-on with a pack that could not be installed: the notice does not hide it.
    let mut import = Imported {
        installed: vec!["Furniture BP".into()],
        failed: 0,
    };
    a.bedrock.imported(BEDROCK, Ok(import.clone()));
    assert!(a.ui.get_toast_message().contains("Furniture BP"));
    assert!(!a.ui.get_toast_error());
    import.failed = 1;
    a.bedrock.imported(BEDROCK, Ok(import));
    let partial = if lang == "es" {
        "No se instaló todo: falló 1 elemento del archivo"
    } else {
        "Not everything was installed: 1 item in the file failed"
    };
    assert_eq!(a.ui.get_toast_message(), partial);
    assert!(a.ui.get_toast_error());
    click(&by_id(&a.ui, "bedrock-add-play")[0]);
    assert_eq!(a.ui.get_route(), Route::Content);
    assert_eq!(
        a.content.target().map(|t| t.instance_id).as_deref(),
        Some(BEDROCK)
    );
    assert_eq!(a.content.filters().edition, Edition::Bedrock);
    a.rec.take();

    // Blockintosh: it says so and how to do it in the engine, without a silent empty list.
    a.detail.open(BEDROCK, Some(InstanceTab::Content));
    settle();
    a.bedrock.listed_now(
        BEDROCK,
        Ok(Listing::FromEngine {
            engine: "blockintosh".into(),
            name: "Blockintosh".into(),
        }),
    );
    settle();
    assert_eq!(by_id(&a.ui, "bedrock-from-engine").len(), 1);
    assert!(by_id(&a.ui, "bedrock-import").is_empty());
    snap(
        &a.ui,
        &out.join(format!("contenido-bedrock-motor-{lang}.png")),
    );
    a.rec.take();

    // An instance that was never opened: the engine does not have a data folder yet. It says
    // what to do instead of a generic error.
    a.detail.open(BEDROCK, Some(InstanceTab::Content));
    settle();
    a.bedrock.listed_now(BEDROCK, Ok(Listing::NoDataFolder));
    settle();
    assert!(by_id(&a.ui, "bedrock-error").is_empty());
    assert_eq!(by_id(&a.ui, "bedrock-from-engine").len(), 1);
    let titulo = if lang == "es" {
        "Abre el juego una vez"
    } else {
        "Open the game once"
    };
    assert_eq!(st.get_engine_title(), titulo);
    snap(
        &a.ui,
        &out.join(format!("contenido-bedrock-sin-carpeta-{lang}.png")),
    );
    a.rec.take();

    // An install from Explore that ends with the tab in view: its list is read again.
    let req = InstallRequest {
        edition: Edition::Bedrock,
        instance_id: BEDROCK.into(),
        source: "curseforge".into(),
        project: "1001".into(),
        project_title: "Pack".into(),
        version: None,
        replaces: None,
        world: None,
    };
    a.content.install_done(&req, Ok(Default::default()));
    let asked = a.rec.take();
    let list = format!("bedrock-list {BEDROCK} s");
    assert!(asked.iter().any(|l| l.starts_with(&list)), "{asked:?}");
}

/// The page says to open the game, close it and come back: when that game ends, the folder of the
/// worlds and the content are read again, without the player leaving the tab.
fn el_final_de_la_partida_vuelve_a_leer_bedrock(a: &App) {
    a.detail.open(BEDROCK, Some(InstanceTab::Content));
    settle();
    a.bedrock.listed_now(BEDROCK, Ok(Listing::NoDataFolder));
    a.rec.take();
    let ended = |id: &str| {
        a.ctl.on_event(&Event::GameExited {
            game_id: 7,
            instance_id: id.into(),
            code: Some(0),
            seconds_played: 60,
        });
        a.rec.take()
    };
    let asked = ended(BEDROCK);
    let list = format!("bedrock-list {BEDROCK} ");
    assert!(
        asked.contains(&format!("load-instance {BEDROCK}"))
            && asked.iter().any(|x| x.starts_with(&list)),
        "{asked:?}"
    );
    // Meanwhile the page stays as it was.
    let st = a.ui.global::<BedrockContentState>();
    assert_ne!(st.get_load(), LoadState::Loading);
    a.bedrock.listed_now(
        BEDROCK,
        Ok(Listing::Items(fixtures::sample_bedrock_content())),
    );
    settle();
    assert!(st.get_rows().row_count() > 0);
    // The game of another instance changes nothing here.
    assert!(ended(HORIZON).is_empty());
}

/// A CurseForge key saved with `shard` while the app is open: Explore notices when it opens, and
/// Bedrock can be searched.
fn la_clave_guardada_desde_fuera_llega_a_explorar() {
    let a = montar("es");
    a.keys.state(false);
    ir_a_contenido(&a);
    a.ui.global::<ContentState>()
        .invoke_edition_changed("bedrock".into());
    settle();
    assert!(a.st().get_needs_key());
    a.ui.set_route(Route::Home);
    a.ui.invoke_route_changed(Route::Home);
    settle();
    a.rec.take();
    ir_a_contenido(&a);
    assert!(a.rec.take().contains(&"check-key".to_owned()));
    a.keys.state(true);
    settle();
    assert!(!a.st().get_needs_key());
    assert_eq!(a.busquedas().len(), 1);
    a.ui.hide().unwrap();
}

/// Horizon: the `.hmod` files with their switch (writes `horizon-mods.txt` through the core)
/// and Settings without memory or JVM.
fn contenido_horizon(a: &App, out: &Path, lang: &str) {
    a.detail.open(HORIZON, Some(InstanceTab::Content));
    settle();
    a.inst.listed(
        HORIZON,
        Ok(vec![
            hmod("minimap.hmod", "Minimap", true, "horizon"),
            hmod("zoom.hmod", "Zoom", false, "horizon"),
            hmod("mi-mod.hmod", "", true, "unknown"),
        ]),
    );
    a.inst.updates_loaded(HORIZON, Ok(vec![]));
    settle();
    let ist = a.ui.global::<InstContentState>();
    assert!(ist.get_horizon());
    assert_eq!(
        ist.get_unknown_count(),
        0,
        "un .hmod no se identifica en Modrinth"
    );
    assert_eq!(by_id(&a.ui, "content-row").len(), 3);
    // Its registry is the usual source here: only the one added by hand says something, and
    // without asking to identify it.
    let filas: Vec<_> = ist.get_rows().iter().collect();
    let (propia, a_mano) = if lang == "es" {
        ("1.0.0 · 180 KB", "180 KB · Origen desconocido")
    } else {
        ("1.0.0 · 180 KB", "180 KB · Unknown source")
    };
    assert_eq!(filas[0].details, propia);
    assert_eq!(filas[2].details, a_mano);
    assert!(filas.iter().all(|f| !f.unknown));
    snap(&a.ui, &out.join(format!("contenido-horizon-{lang}.png")));
    // In the smallest window (768 × 480 physical, 960 × 600 logical) «Añadir archivo» is an icon,
    // and the toolbar still fits.
    let resize = |w: f32, h: f32| {
        let sf = a.ui.window().scale_factor();
        a.ui.window().dispatch_event(WindowEvent::Resized {
            size: slint::LogicalSize::new(w / sf, h / sf),
        });
        settle();
    };
    let whole = by_id(&a.ui, "content-add-play")[0].size().width;
    resize(768.0, 480.0);
    let width = 768.0 / a.ui.window().scale_factor();
    assert!((width - 960.0).abs() < 0.5, "logical width {width}");
    assert_eq!(by_id(&a.ui, "content-add-file").len(), 1);
    let add = &by_id(&a.ui, "content-add-play")[0];
    let right = add.absolute_position().x + add.size().width;
    assert!(right <= width, "«Añadir» ends at {right}");
    assert!(
        (add.size().width - whole).abs() < 4.0,
        "«Añadir» measures {} and {whole} in a wide window",
        add.size().width
    );
    resize(1280.0, 800.0);
    a.rec.take();
    ist.invoke_set_enabled("mod/zoom.hmod".into(), true);
    assert_eq!(
        a.rec.take(),
        [format!("content-enable {HORIZON} mod/zoom.hmod true")]
    );
    // «Añadir» opens Explore on Horizon.
    ist.invoke_add();
    let r = a.rec.take();
    assert!(
        r.contains(&format!("content-browse {HORIZON} mod")),
        "{r:?}"
    );
    a.content.open_for(HORIZON, Some("mod"), None);
    settle();
    assert_eq!(a.content.filters().edition, Edition::Horizon);
    a.rec.take();

    // Settings: the name and the window; no memory nor JVM arguments.
    a.detail.open(HORIZON, Some(InstanceTab::Settings));
    let mut d = fixtures::detail::sample_detail(HORIZON).unwrap();
    d.instance.game = GameVersion {
        mc: "26.3".into(),
        loader: LoaderKind::Horizon,
        loader_version: Some("nightly-2026-12-13-9f42064".into()),
        extra: Default::default(),
    };
    a.detail.loaded(HORIZON, Ok(d));
    settle();
    assert_eq!(by_id(&a.ui, "section").len(), 2);
    assert!(by_id(&a.ui, "jvm-field").is_empty());
    assert!(by_id(&a.ui, "memory-global").is_empty() && by_id(&a.ui, "memory").is_empty());
    assert!(by_id(&a.ui, "own-memory").is_empty() && by_id(&a.ui, "own-jvm").is_empty());
    snap(&a.ui, &out.join(format!("ajustes-horizon-{lang}.png")));
    a.rec.take();
}

/// With more worlds than fit, the worlds menu of a pack stays in the window and reaches all: the
/// first one as it opens and the last one with the wheel. It opens over its button, and a double
/// click there does not choose a world.
fn the_worlds_menu_with_many_worlds_is_inside_the_window() {
    let a = montar("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    a.detail.open(BEDROCK, Some(InstanceTab::Content));
    settle();
    let mut items = fixtures::sample_bedrock_content();
    let world = items.iter().find(|i| i.kind == "world").unwrap().clone();
    items.retain(|i| i.kind != "world");
    for i in 0..20 {
        let mut w = world.clone();
        w.file = format!("minecraftWorlds/w{i:02}");
        w.name = format!("Mundo {i:02}");
        items.push(w);
    }
    a.bedrock.listed_now(BEDROCK, Ok(Listing::Items(items)));
    settle();
    let st = a.ui.global::<BedrockContentState>();
    let worlds: Vec<_> = st.get_menu_worlds().iter().collect();
    assert!(worlds.is_empty());
    for first in [true, false] {
        a.rec.take();
        click(&by_id(&a.ui, "bedrock-worlds-menu")[0]);
        let menu = by_id(&a.ui, "bedrock-menu").remove(0);
        comun::assert_in_window(&a.ui, &menu, "the worlds menu");
        let worlds: Vec<_> = st.get_menu_worlds().iter().collect();
        assert_eq!(worlds.len(), 20);
        let world = if first {
            &worlds[0]
        } else {
            comun::wheel(&a.ui, &menu, -5000.0);
            &worlds[19]
        };
        let row = menu
            .query_descendants()
            .match_accessible_label(&world.name)
            .find_first()
            .unwrap_or_else(|| panic!("«{}» is not in view", world.name));
        comun::assert_in_window(&a.ui, &row, &world.name);
        click(&row);
        let asked = a.rec.take();
        assert!(
            asked.len() == 1 && asked[0].contains(world.id.as_str()),
            "{asked:?}"
        );
    }
    let e = comun::edges(&by_id(&a.ui, "bedrock-worlds-menu")[0]);
    comun::double_click_at(&a.ui, ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0));
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the second click chooses: {asked:?}");
    assert_ne!(st.get_menu_file(), "", "the menu stays open");
    teclado::esc(&a.ui);
    settle();
    // With the arrows, the entry that takes the focus comes into view.
    click(&by_id(&a.ui, "bedrock-worlds-menu")[0]);
    teclado::tab(&a.ui);
    for _ in 0..19 {
        teclado::abajo(&a.ui, &[]);
    }
    settle();
    let last = teclado::focused(&a.ui).unwrap();
    assert_eq!(last.etiqueta, "Mundo 19");
    let menu = by_id(&a.ui, "bedrock-menu").remove(0);
    let bottom = menu.absolute_position().y + menu.size().height;
    let row = menu
        .query_descendants()
        .match_accessible_label("Mundo 19")
        .find_first()
        .expect("the focused world is in view");
    assert!(row.absolute_position().y + row.size().height <= bottom);
    a.ui.hide().unwrap();
}

/// Minecraft names the folder of the second «New World» «New World (1)» and keeps the name: where
/// a world is chosen, the two are told apart, and one with a name of its own is only its name.
fn two_worlds_with_one_name_can_be_told_apart() {
    let a = montar("en");
    ir_a_contenido(&a);
    a.contestar();
    let datapacks = comun::all_by_label(&a.ui, "Datapacks");
    click(datapacks.first().expect("the chip of the datapacks"));
    a.contestar();
    click(&by_id(&a.ui, "card-play")[0]);
    let java = "create-aeronautica";
    a.st().invoke_sheet_pick_instance(java.into());
    let offer = |worlds: &[(&str, &str)]| -> Vec<String> {
        a.content.worlds_loaded(
            java,
            worlds
                .iter()
                .map(|(folder, name)| ((*folder).to_owned(), (*name).to_owned()))
                .collect(),
        );
        settle();
        let options = a.st().get_sheet_world_options();
        options
            .iter()
            .filter(|o| !o.value.is_empty())
            .map(|o| o.label.to_string())
            .collect()
    };
    let offered = offer(&[
        ("New World", "New World"),
        ("Base", "Base"),
        ("New World (1)", "New World"),
    ]);
    // The name of the third is the folder of the second.
    let crossed = offer(&[
        ("New World", "New World"),
        ("New World (1)", "New World"),
        ("New World (2)", "New World (1)"),
    ]);
    // Minecraft changes the dots in the folder: the name is not said twice for that, or a long
    // one leaves no room for the number.
    let dots = offer(&[
        ("Mundo de Fernando 1_21_4", "Mundo de Fernando 1.21.4"),
        ("Mundo de Fernando 1_21_4 (1)", "Mundo de Fernando 1.21.4"),
    ]);
    a.st().invoke_sheet_close();
    settle();

    a.detail.open(BEDROCK, Some(InstanceTab::Content));
    let mut items = fixtures::sample_bedrock_content();
    let world = items.iter().find(|i| i.kind == "world").unwrap().clone();
    items.retain(|i| i.kind != "world");
    for (folder, name) in [
        ("aB3x9QZpWkE=", "My World"),
        ("Zk81mPq0rTs=", "My World"),
        ("Lm9TtR4wqYs=", "Skyblock"),
    ] {
        let mut w = world.clone();
        w.file = format!("minecraftWorlds/{folder}");
        w.name = name.into();
        items.push(w);
    }
    let pack = items.iter_mut().find(|i| i.activable()).unwrap();
    pack.worlds = vec!["minecraftWorlds/Zk81mPq0rTs=".into()];
    a.bedrock.listed_now(BEDROCK, Ok(Listing::Items(items)));
    settle();
    let row = by_id(&a.ui, "txt-bedrock-details")[0]
        .accessible_label()
        .unwrap();
    click(&by_id(&a.ui, "bedrock-worlds-menu")[0]);
    let worlds = a.ui.global::<BedrockContentState>().get_menu_worlds();
    let menu: Vec<String> = worlds.iter().map(|w| w.name.to_string()).collect();
    a.ui.hide().unwrap();

    assert_eq!(
        crossed,
        [
            "New World",
            "New World (1)",
            "New World (1) · New World (2)"
        ]
    );
    assert_eq!(
        dots,
        ["Mundo de Fernando 1_21_4", "Mundo de Fernando 1_21_4 (1)"]
    );
    // The pack's row says which one it is active in with the words of the menu.
    assert!(
        row.ends_with(&format!("Active in {}", menu[1])),
        "{row:?} {menu:?}"
    );
    for (shown, own) in [(&offered, "Base"), (&menu, "Skyblock")] {
        assert_eq!(shown.len(), 3, "{offered:?} {menu:?}");
        assert_eq!(shown.iter().filter(|l| *l == own).count(), 1, "{shown:?}");
        let different: std::collections::HashSet<_> = shown.iter().collect();
        assert_eq!(
            different.len(),
            3,
            "two worlds that look the same: Java {offered:?}, Bedrock {menu:?}"
        );
    }
}

#[test]
fn contenido_por_edicion() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    let out = out_dir();
    for lang in ["es", "en"] {
        let a = montar(lang);
        explorar_por_chips(&a, &out, lang);
        explorar_con_destino_bedrock(&a, &out, lang);
        contenido_bedrock(&a, &out, lang);
        el_final_de_la_partida_vuelve_a_leer_bedrock(&a);
        contenido_horizon(&a, &out, lang);
        descarga_bloqueada_sin_su_ficha(&a);
        a.ui.hide().unwrap();
    }

    la_clave_guardada_desde_fuera_llega_a_explorar();

    // On opening, without a destination, the edition chosen last time is explored.
    let a = montar("es");
    a.ctl.set_prefs(UiPrefs {
        content_edition: "horizon".into(),
        ..Default::default()
    });
    ir_a_contenido(&a);
    let b = a.busquedas();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(
        b[0].starts_with("search horizon horizon mod «» 0 "),
        "{b:?}"
    );
    a.ui.hide().unwrap();
    the_worlds_menu_with_many_worlds_is_inside_the_window();
    two_worlds_with_one_name_can_be_told_apart();
}
