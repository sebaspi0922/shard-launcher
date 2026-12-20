//! Contenido por edición: Explorar busca en la edición del destino (o la del chip, que se
//! recuerda), la instancia Bedrock tiene su pestaña Contenido (packs y mundos del motor) y la
//! Horizon lista sus `.hmod` y no ofrece la JVM en Ajustes. Deja capturas en
//! `target/ediciones-capturas/` (o `EDICIONES_CAPTURAS`), en español y en inglés.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por proceso.

mod comun;
use comun::teclado;
use comun::{NoActions, by_id, click_y_settle as click, settle};

use std::path::{Path, PathBuf};
use std::rc::Rc;

use lcore::instance::{Edition, GameVersion, LoaderKind};
use shard_ui::bedrock_content::{BedrockContent, Listing};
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
    BedrockContentState, ContentState, InstContentState, InstanceTab, MainWindow, Route,
};
use slint::{ComponentHandle, Model};

/// Como la app real: Explorar ofrece Bedrock y Horizon.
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

/// Las de ejemplo, con `survival-amigos` en Horizon y una instancia Bedrock más.
fn instancias() -> Vec<Record> {
    let mut list = fixtures::sample_instances();
    let h = list.iter_mut().find(|r| r.id == HORIZON).unwrap();
    let game = GameVersion {
        mc: "26.3".into(),
        loader: LoaderKind::Horizon,
        loader_version: Some("nightly-2026-12-13-9f42064".into()),
    };
    h.loader = "horizon".into();
    h.edition = "horizon".into();
    h.mc = game.mc.clone();
    h.meta = meta_line(&game);
    let game = GameVersion {
        mc: "latest".into(),
        loader: LoaderKind::Bedrock,
        loader_version: Some("bedrock_on_linux".into()),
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

    /// Contesta la búsqueda en curso con los proyectos de ejemplo de su edición.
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

/// Explorar sin destino: los chips eligen la edición, cada una con su fuente y sus tipos, y la
/// elegida se recuerda. Bedrock sin clave dice dónde ponerla y no busca.
fn explorar_por_chips(a: &App, out: &Path, lang: &str) {
    ir_a_contenido(a);
    assert_eq!(a.busquedas(), ["search modrinth mod «» 0 g1"]);
    a.contestar();
    let chips = etiquetas(&a.ui, "edition-pill");
    assert_eq!(chips.len(), 3, "Java, Bedrock y Horizon: {chips:?}");

    // Bedrock: CurseForge, add-ons, sin versión ni loader, y lo recuerda.
    click(&by_id(&a.ui, "edition-pill")[1]);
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

    // Sin clave de CurseForge: el estado vacío que dice dónde ponerla, sin buscar.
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

    // Teclado: los chips son una parada de Tab; las flechas cambian de chip e Intro elige.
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
    teclado::enter(&a.ui);
    teclado::settle();
    assert_eq!(a.st().get_edition(), "bedrock");
    a.contestar();
    a.rec.take();
}

/// Con destino manda la instancia: Bedrock instala con su API (y el mundo elegido en la
/// ficha); un archivo que el autor no deja bajar lleva a su página.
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

    // «Instalar» de la tarjeta: el add-on más nuevo en la instancia Bedrock.
    let play = by_id(&a.ui, "card-play");
    click(&play[0]);
    assert_eq!(
        a.rec.take(),
        [format!("install bedrock {BEDROCK} 1001 None None")]
    );
    // El autor no deja bajarlo: se abre la ficha con el aviso y su página.
    let req = InstallRequest {
        edition: Edition::Bedrock,
        instance_id: BEDROCK.into(),
        source: "curseforge".into(),
        project: "1001".into(),
        project_title: "Better Furniture".into(),
        version: None,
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
    // El mundo es opcional: «En ningún mundo» o uno de la instancia.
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
    // Otra ficha vuelve a pedir los mundos (pudo entrar o salir alguno) y, mientras tanto,
    // ofrece los que ya conocía.
    a.rec.take();
    a.content.open_sheet("1001");
    settle();
    let asked = a.rec.take();
    assert!(asked.contains(&format!("worlds {BEDROCK}")), "{asked:?}");
    assert!(a.st().get_sheet_has_worlds());
    // El título de la lista es el de la edición de la ficha, aunque la página cambie de edición.
    let archivos = shard_ui::i18n::text(lang, "versionsFiles");
    assert_eq!(a.st().get_sheet_versions_title(), archivos);
    a.content.open_for(HORIZON, None, None);
    settle();
    assert_eq!(a.content.filters().edition, Edition::Horizon);
    assert_eq!(a.st().get_sheet_versions_title(), archivos);
    a.st().invoke_sheet_close();
    settle();
    a.rec.take();

    // Horizon con destino: el registro, con la instancia para ver lo que carga su build.
    a.content.open_for(HORIZON, Some("shader"), None);
    settle();
    let b = a.busquedas();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(
        b[0].starts_with(&format!("search horizon {HORIZON} horizon shader «» 0 ")),
        "{b:?}"
    );
    a.contestar();
    a.rec.take();
}

/// «Instalar» de una tarjeta que el autor no deja bajar: el aviso va a la ficha de ESE proyecto.
/// Si no hay ficha que lo diga (el proyecto ya no está en la lista, o hay otra abierta, que no
/// se pisa), sale el mensaje del fallo en un aviso.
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

    // Otra ficha abierta: ni se reemplaza ni recibe el aviso de otro proyecto.
    a.content.open_sheet("1002");
    settle();
    let antes = titulo(a);
    assert!(!antes.is_empty(), "la ficha de 1002 está abierta");
    let (req, f) = bloqueada("1001");
    a.content.install_done(&req, Err(f));
    settle();
    assert_eq!(titulo(a), antes, "la ficha de otro proyecto sigue igual");
    assert!(a.st().get_sheet_blocked().is_empty());
    assert_eq!(a.ui.get_toast_message(), "no se baja 1001");
    a.st().invoke_sheet_close();
    settle();

    // Un proyecto que ya no está en la lista: no hay ficha que abrir, pero el fallo no es mudo.
    let (req, f) = bloqueada("9999");
    a.content.install_done(&req, Err(f));
    settle();
    assert!(!a.content.sheet_open());
    assert_eq!(a.ui.get_toast_message(), "no se baja 9999");
    a.rec.take();
}

/// La pestaña Contenido de una instancia Bedrock: packs y mundos, el menú de mundos, quitar
/// con confirmación (sin copia) e importar; y el motor que no deja instalar.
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
    snap(&a.ui, &out.join(format!("contenido-bedrock-{lang}.png")));
    teclado::comprobar_acciones(&a.ui, "Contenido de Bedrock", false);

    // Menú de mundos: activa el pack en «Creativo».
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
    // Intro sobre la segunda entrada («Creativo»), con las flechas del menú.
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

    // Quitar pide confirmación y dice que no queda copia.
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

    // Una plantilla no está activa en ningún mundo: el aviso no los menciona.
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

    // Importar y «Añadir» (Explorar en Bedrock con la instancia de destino).
    click(&by_id(&a.ui, "bedrock-import")[0]);
    assert_eq!(a.rec.take()[0], format!("bedrock-import {BEDROCK}"));
    a.bedrock.import_cancelled();
    click(&by_id(&a.ui, "bedrock-add-play")[0]);
    assert_eq!(a.ui.get_route(), Route::Content);
    assert_eq!(
        a.content.target().map(|t| t.instance_id).as_deref(),
        Some(BEDROCK)
    );
    assert_eq!(a.content.filters().edition, Edition::Bedrock);
    a.rec.take();

    // Blockintosh: lo dice y cómo hacerlo en el motor, sin una lista vacía muda.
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

    // Una instancia que nunca se abrió: el motor aún no tiene carpeta de datos. Se dice qué
    // hacer en vez de un error genérico.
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
}

/// Horizon: los `.hmod` con su interruptor (escribe `horizon-mods.txt` vía el núcleo) y Ajustes
/// sin memoria ni JVM.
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
    snap(&a.ui, &out.join(format!("contenido-horizon-{lang}.png")));
    a.rec.take();
    ist.invoke_set_enabled("mod/zoom.hmod".into(), true);
    assert_eq!(
        a.rec.take(),
        [format!("content-enable {HORIZON} mod/zoom.hmod true")]
    );
    // «Añadir» abre Explorar en Horizon.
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

    // Ajustes: General y Ventana; ni memoria ni argumentos de la JVM.
    a.detail.open(HORIZON, Some(InstanceTab::Settings));
    let mut d = fixtures::detail::sample_detail(HORIZON).unwrap();
    d.instance.game = GameVersion {
        mc: "26.3".into(),
        loader: LoaderKind::Horizon,
        loader_version: Some("nightly-2026-12-13-9f42064".into()),
    };
    a.detail.loaded(HORIZON, Ok(d));
    settle();
    assert_eq!(by_id(&a.ui, "section").len(), 2);
    assert!(by_id(&a.ui, "jvm-field").is_empty());
    assert!(by_id(&a.ui, "memory-global").is_empty() && by_id(&a.ui, "memory").is_empty());
    snap(&a.ui, &out.join(format!("ajustes-horizon-{lang}.png")));
    a.rec.take();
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
        contenido_horizon(&a, &out, lang);
        descarga_bloqueada_sin_su_ficha(&a);
        a.ui.hide().unwrap();
    }

    // Al abrir, sin destino, se explora la edición que se eligió la última vez.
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
}
