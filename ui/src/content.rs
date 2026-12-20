//! Contenido (content/*.dart): buscador de Modrinth (y de CurseForge si hay
//! clave guardada) con filtros y scroll infinito, ficha del proyecto con sus
//! versiones, instalación en una instancia (con destino fijo al entrar desde
//! una instancia), modpacks con progreso y la clave de API de CurseForge.
//!
//! Se explora una edición a la vez ([`Filters::edition`]): Java como siempre,
//! Bedrock en CurseForge (add-ons, texturas y mundos) y Horizon en su registro.
//! El destino manda; sin él, los chips de edición eligen y se recuerda.
//!
//! La lógica pura (filtros, búsqueda por generaciones, formatos) va arriba y
//! tiene tests; `Content` corre en el hilo de la UI, copia el estado a
//! `ContentState`/`CurseforgeKey` y atiende sus callbacks. El trabajo con el
//! núcleo lo hace un [`ContentActions`] (`content_backend::CoreContent` en la
//! app, un registro en los tests) que entrega los resultados con [`post`].
//! La clave de CurseForge la lleva `curseforge::Keys`; aquí solo se mira si
//! hay una.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use lcore::instance::Edition;

use crate::controller::{Controller, sync};
use crate::create_instance::version_line;
use crate::errors::Failure;
use crate::instances::Record;
use crate::{
    ContentState, InstanceItem, InstanceTab, LaunchState, MainWindow, ModpackPhase, PillItem,
    ProjectItem, Route, SelectOption, SheetVersion, art, i18n,
};

// --- Lógica pura ---------------------------------------------------------

/// Tipos de contenido que se pueden buscar en Java (valor del núcleo).
pub const KINDS: [&str; 5] = ["mod", "resourcepack", "shader", "datapack", "modpack"];
/// Tipos de Bedrock: las clases de CurseForge que ofrece el núcleo (`BedrockClass`).
pub const BEDROCK_KINDS: [&str; 3] = ["addon", "texture", "world"];
/// Tipos del registro de Horizon, en el orden de sus píldoras.
pub const HORIZON_KINDS: [&str; 4] = ["mod", "shader", "resourcepack", "datapack"];
/// Causa de un [`Failure`] que pone la UI cuando el autor de un proyecto de CurseForge no deja
/// bajarlo desde otras apps: la ficha ofrece abrir su página.
pub const DOWNLOAD_BLOCKED: &str = "download_blocked";
/// Órdenes de búsqueda.
pub const SORTS: [&str; 5] = ["relevance", "downloads", "follows", "newest", "updated"];
/// Loaders por los que se puede filtrar.
pub const FILTER_LOADERS: [&str; 4] = ["fabric", "quilt", "forge", "neoforge"];
/// Resultados por página.
pub const PAGE: u32 = 20;
/// Espera tras teclear antes de buscar.
pub const DEBOUNCE: Duration = Duration::from_millis(350);
/// Se pide la página siguiente cuando quedan menos de estos px por debajo.
pub const LOAD_MORE_PX: f32 = 600.0;

/// ¿El loader filtra este tipo? (solo mods y modpacks).
pub fn kind_uses_loader(kind: &str) -> bool {
    kind == "mod" || kind == "modpack"
}

/// Tipos que se exploran en una edición; el primero es el de entrada.
pub fn edition_kinds(edition: Edition) -> &'static [&'static str] {
    match edition {
        Edition::Java => &KINDS,
        Edition::Bedrock => &BEDROCK_KINDS,
        Edition::Horizon => &HORIZON_KINDS,
    }
}

/// Edición de una instancia de la lista.
pub fn record_edition(r: &Record) -> Edition {
    Edition::parse(&r.edition).unwrap_or(Edition::Java)
}

/// Línea de versión de una instancia: «1.21.4 · Fabric» en Java; en Bedrock y Horizon, la de
/// la Biblioteca (el motor, la build).
pub fn record_line(lang: &str, r: &Record) -> String {
    match record_edition(r) {
        Edition::Java => version_line(lang, &r.mc, &r.loader),
        _ => r.meta.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    /// Qué edición se explora: decide la fuente, los tipos y los filtros que aplican.
    pub edition: Edition,
    pub source: String,
    pub kind: String,
    pub text: String,
    pub mc: Option<String>,
    pub loader: Option<String>,
    pub sort: String,
    /// Horizon: la instancia de destino, para ofrecer lo que carga su build.
    pub instance: Option<String>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            edition: Edition::Java,
            source: "modrinth".into(),
            kind: "mod".into(),
            text: String::new(),
            mc: None,
            loader: None,
            sort: "relevance".into(),
            instance: None,
        }
    }
}

impl Filters {
    /// Loader que se manda al núcleo (solo si el tipo lo usa).
    pub fn query_loader(&self) -> Option<&str> {
        self.loader
            .as_deref()
            .filter(|_| kind_uses_loader(&self.kind))
    }

    /// Fuera lo que no aplica a su edición. Java busca en Modrinth o CurseForge; Bedrock, en
    /// CurseForge sin versión ni loader; Horizon, en su registro, sin loader ni versión (es la
    /// del juego de Horizon). Un tipo de otra edición pasa al primero de la suya.
    pub fn normalized(mut self) -> Self {
        let kinds = edition_kinds(self.edition);
        if !kinds.contains(&self.kind.as_str()) {
            self.kind = kinds[0].into();
        }
        let source = match self.edition {
            Edition::Java if self.source == "curseforge" => "curseforge",
            Edition::Java => "modrinth",
            Edition::Bedrock => "curseforge",
            Edition::Horizon => "horizon",
        };
        self.source = source.into();
        if self.edition != Edition::Java {
            self.mc = None;
            self.loader = None;
        }
        if self.edition != Edition::Horizon {
            self.instance = None;
        }
        self
    }

    /// Los mismos texto y orden en otra edición (al elegir su chip).
    pub fn in_edition(&self, edition: Edition) -> Self {
        Filters {
            edition,
            text: self.text.clone(),
            sort: self.sort.clone(),
            ..Default::default()
        }
        .normalized()
    }
}

/// Un proyecto de la búsqueda o de la ficha (`ProjectView`).
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub source: String,
    pub id: String,
    pub slug: String,
    /// `None` = un tipo que no se gestiona (se trata como mod).
    pub kind: Option<String>,
    pub title: String,
    pub description: String,
    pub author: Option<String>,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub follows: u64,
    pub categories: Vec<String>,
    /// Página del proyecto (Bedrock: la de CurseForge, para bajarlo a mano si el autor no deja
    /// hacerlo desde otras apps).
    pub page_url: Option<String>,
}

impl Project {
    pub fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or("mod")
    }
}

impl From<lcore::content::ProjectHit> for Project {
    fn from(p: lcore::content::ProjectHit) -> Self {
        Self {
            source: p.source.as_str().into(),
            id: p.id,
            slug: p.slug,
            kind: p.kind.map(|k| k.as_str().into()),
            title: p.title,
            description: p.description,
            author: p.author,
            icon_url: p.icon_url,
            downloads: p.downloads,
            follows: p.follows,
            categories: p.categories,
            page_url: None,
        }
    }
}

/// Una página de resultados.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub items: Vec<Project>,
    pub total: u32,
}

/// Versión de un proyecto (`ContentVersionView`).
#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub id: String,
    pub version_number: String,
    pub mc_versions: Vec<String>,
    pub loaders: Vec<String>,
    /// `release`, `beta` o `alpha`.
    pub release: String,
    pub date_published: String,
    pub file_url: Option<String>,
    /// SHA-1 del archivo, si la API lo da.
    pub file_sha1: Option<String>,
    pub file_size: u64,
}

impl Version {
    /// El autor no deja bajar el archivo desde otras apps (CurseForge da su URL vacía). Una
    /// versión sin ningún archivo no es «bloqueada»: no hay nada que el autor haya negado.
    pub fn blocked(&self) -> bool {
        self.file_url.as_deref() == Some("")
    }
}

impl From<lcore::content::ContentVersion> for Version {
    fn from(v: lcore::content::ContentVersion) -> Self {
        let file = v.primary_file().cloned();
        Self {
            release: match v.release {
                lcore::content::ReleaseType::Release => "release",
                lcore::content::ReleaseType::Beta => "beta",
                lcore::content::ReleaseType::Alpha => "alpha",
            }
            .into(),
            id: v.id,
            version_number: v.version_number,
            mc_versions: v.mc_versions,
            loaders: v.loaders,
            date_published: v.date_published,
            file_url: file.as_ref().map(|f| f.url.clone()),
            file_sha1: file.as_ref().and_then(|f| f.sha1.clone()),
            file_size: file.map(|f| f.size).unwrap_or(0),
        }
    }
}

/// Lo instalado en una instancia que importa aquí (proyecto y versión).
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub project_id: Option<String>,
    pub version_number: Option<String>,
    pub file: String,
}

/// Resultado de una instalación (`InstallOutcomeView` resumido).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outcome {
    /// Dependencias instaladas que no estaban.
    pub new_dependencies: usize,
    pub skipped: usize,
}

/// Búsqueda con filtros y páginas (`ContentSearchController`). Cada búsqueda
/// nueva sube la generación: las respuestas de las anteriores se descartan.
#[derive(Debug, Clone, Default)]
pub struct Search {
    pub filters: Filters,
    pub items: Vec<Project>,
    pub total: u32,
    pub loading: bool,
    pub error: Option<Failure>,
    /// Ya hubo una respuesta con estos filtros.
    pub started: bool,
    generation: u64,
}

impl Search {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn has_more(&self) -> bool {
        (self.items.len() as u32) < self.total
    }

    /// Filtros nuevos: vacía y devuelve la generación a pedir (`None` si no
    /// cambió nada y ya había resultados).
    pub fn set_filters(&mut self, f: Filters) -> Option<u64> {
        if f == self.filters && self.started {
            return None;
        }
        *self = Search {
            filters: f,
            generation: self.generation,
            ..Default::default()
        };
        Some(self.reload())
    }

    /// Primera búsqueda al abrir la página.
    pub fn ensure_loaded(&mut self) -> Option<u64> {
        (!self.started && !self.loading).then(|| self.reload())
    }

    /// Vuelve a empezar con los mismos filtros.
    pub fn reload(&mut self) -> u64 {
        self.generation += 1;
        self.loading = true;
        self.error = None;
        self.items.clear();
        self.total = 0;
        self.generation
    }

    /// Página siguiente: (generación, desde).
    pub fn load_more(&mut self) -> Option<(u64, u32)> {
        if self.loading || !self.has_more() || self.error.is_some() {
            return None;
        }
        self.loading = true;
        Some((self.generation, self.items.len() as u32))
    }

    /// «Reintentar» del pie tras fallar una página que no era la primera:
    /// vuelve a pedir esa misma página, sin vaciar lo que ya se ve. Desplazarse
    /// no reintenta solo ([`Self::load_more`] se detiene con el error).
    pub fn retry_more(&mut self) -> Option<(u64, u32)> {
        if self.error.is_some() && !self.items.is_empty() {
            self.error = None;
        }
        self.load_more()
    }

    /// Llegó una página. `false` si era de una búsqueda vieja.
    pub fn page(&mut self, generation: u64, result: Result<Page, Failure>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.loading = false;
        self.started = true;
        match result {
            Ok(p) => {
                let mut seen: HashSet<String> = self.items.iter().map(|x| x.id.clone()).collect();
                self.items
                    .extend(p.items.into_iter().filter(|x| seen.insert(x.id.clone())));
                self.total = p.total;
            }
            Err(f) => self.error = Some(f),
        }
        true
    }
}

/// `formatDate` (DateFormat.yMMMd) de una fecha ISO: «7 oct 2026» o
/// «Oct 7, 2026». Solo mira la fecha (como `DateTime.tryParse`, sin pasar a
/// hora local). `None` si no se entiende.
pub fn format_date(lang: &str, iso: &str) -> Option<String> {
    let d = iso.get(..10)?;
    let mut it = d.split('-');
    let (y, m, day): (u32, usize, u32) = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    Some(if lang == "es" {
        format!("{day} {} {y}", i18n::MONTHS_ES[m - 1])
    } else {
        format!("{} {day}, {y}", i18n::MONTHS_EN[m - 1])
    })
}

/// `loaderName` (format.dart).
pub fn loader_name(lang: &str, id: &str) -> String {
    match id {
        "vanilla" => i18n::text(lang, "loaderVanilla"),
        "fabric" => "Fabric".into(),
        "quilt" => "Quilt".into(),
        "forge" => "Forge".into(),
        "neoforge" => "NeoForge".into(),
        "labymod" => "LabyMod".into(),
        other => {
            // Loaders de shaders y otros que da Modrinth («iris», «optifine»).
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// Línea de datos de una versión: «1.21.4  ·  Fabric  ·  7 oct 2026  ·  1,1 MB».
pub fn version_meta(lang: &str, v: &Version) -> String {
    let mc = if v.mc_versions.len() > 3 {
        format!(
            "{} – {}",
            v.mc_versions[0],
            v.mc_versions[v.mc_versions.len() - 1]
        )
    } else {
        v.mc_versions.join(", ")
    };
    let loaders = v
        .loaders
        .iter()
        .map(|l| loader_name(lang, l))
        .collect::<Vec<_>>()
        .join(", ");
    let mut parts = vec![];
    if !mc.is_empty() {
        parts.push(mc);
    }
    if !loaders.is_empty() {
        parts.push(loaders);
    }
    if let Some(d) = format_date(lang, &v.date_published) {
        parts.push(d);
    }
    if v.file_size > 0 {
        parts.push(i18n::format_bytes(lang, v.file_size));
    }
    parts.join("  ·  ")
}

/// Mensaje ICU del ARB con argumentos y, si hay, un plural
/// (`=0`, `=1`, `one`, `other`). Para los pocos textos que arma Rust.
pub fn message(lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    let src = i18n::text(lang, key);
    let mut out = String::new();
    let mut rest = src.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Ok(close) = crate::arb::matching(rest, open) else {
            break;
        };
        let inner = &rest[open + 1..close];
        let name = inner.split(',').next().unwrap_or("").trim();
        let value = args
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| *v)
            .unwrap_or("");
        if let Some(cases) = inner.split_once("plural,").map(|(_, c)| c) {
            let n: i64 = value.parse().unwrap_or(0);
            let pick = plural_case(cases, n);
            let filled = message_inline(pick, args, name, value);
            out.push_str(&filled);
        } else {
            out.push_str(value);
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Texto del caso que toca en `=1{…} other{…}`.
fn plural_case(cases: &str, n: i64) -> &str {
    let mut found: HashMap<&str, &str> = HashMap::new();
    let mut rest = cases;
    while let Some(open) = rest.find('{') {
        let sel = rest[..open].trim();
        let Ok(close) = crate::arb::matching(rest, open) else {
            break;
        };
        found.insert(sel, &rest[open + 1..close]);
        rest = &rest[close + 1..];
    }
    let exact = format!("={n}");
    found
        .get(exact.as_str())
        .or_else(|| if n == 1 { found.get("one") } else { None })
        .or_else(|| found.get("other"))
        .copied()
        .unwrap_or("")
}

fn message_inline(text: &str, args: &[(&str, &str)], var: &str, value: &str) -> String {
    let mut s = text.replace(&format!("{{{var}}}"), value);
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// Texto del aviso tras instalar (`installAndReport`).
pub fn install_toast(lang: &str, project: &str, instance: &str, out: &Outcome) -> (String, bool) {
    if out.skipped > 0 {
        let n = out.skipped.to_string();
        (
            message(lang, "installPartial", &[("name", project), ("count", &n)]),
            true,
        )
    } else if out.new_dependencies > 0 {
        let n = out.new_dependencies.to_string();
        (
            message(
                lang,
                "installedWithDeps",
                &[("name", project), ("instance", instance), ("count", &n)],
            ),
            false,
        )
    } else {
        (
            message(
                lang,
                "installedIn",
                &[("name", project), ("instance", instance)],
            ),
            false,
        )
    }
}

// --- Acciones contra el núcleo -------------------------------------------

/// Versiones que pide la ficha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionsQuery {
    pub edition: Edition,
    pub source: String,
    pub project: String,
    pub mc: Option<String>,
    pub loader: Option<String>,
    /// Horizon: la instancia, para ofrecer lo que carga su build.
    pub instance: Option<String>,
}

/// Una instalación pedida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRequest {
    /// Bedrock instala desde CurseForge con su propia instalación (`bedrock_install_content`).
    pub edition: Edition,
    pub instance_id: String,
    pub source: String,
    pub project: String,
    pub project_title: String,
    /// `None` = la compatible más nueva.
    pub version: Option<String>,
    pub world: Option<String>,
}

/// Modpack instalado.
#[derive(Debug, Clone, PartialEq)]
pub struct ModpackDone {
    pub instance: Record,
    pub files_total: u32,
    pub files_downloaded: u32,
    pub warnings: Vec<lcore::notice::Notice>,
}

/// Imagen decodificada (RGBA).
#[derive(Debug, Clone, PartialEq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Lo que la pantalla pide fuera de la UI. Cada método entrega su resultado
/// llamando a `Content` con [`post`].
pub trait ContentActions {
    /// → [`Content::page`] con la misma generación.
    fn search(&self, filters: &Filters, offset: u32, generation: u64);
    /// → [`Content::versions_loaded`].
    fn versions(&self, query: &VersionsQuery, seq: u64);
    /// → [`Content::install_done`].
    fn install(&self, request: &InstallRequest);
    /// → [`Content::installed_loaded`].
    fn load_installed(&self, instance_id: &str);
    /// Mundos (carpeta, nombre) → [`Content::worlds_loaded`].
    fn load_worlds(&self, instance_id: &str);
    /// Versiones de Minecraft (releases) → [`Content::releases_loaded`].
    fn load_releases(&self);
    /// Icono ya escalado a la escala de ventana `scale` → [`Content::icon_scaled`]
    /// (o, sin escalar, [`Content::icon_loaded`]).
    fn load_icon(&self, url: &str, scale: f32);
    /// Elegir un `.mrpack`/`.zip` → [`Content::modpack_picked`].
    fn pick_modpack(&self, filter_label: &str);
    /// → [`Content::modpack_done`] con el mismo `attempt`. `sha1` es el que la
    /// API da del archivo de una URL: si no coincide, no se instala.
    fn install_modpack(&self, source: &str, sha1: Option<&str>, name: Option<&str>, attempt: u64);
    /// Se ofrecen Bedrock y Horizon: sin destino salen los chips de edición (no en las escenas
    /// de paridad, como «Nueva instancia»).
    fn editions(&self) -> bool {
        false
    }
    /// Abre la página de un proyecto en el navegador.
    fn open_page(&self, _url: &str) {}
}

thread_local! {
    static CONTENT: RefCell<Option<Rc<Content>>> = const { RefCell::new(None) };
}

/// Ejecuta `f` en el hilo de la UI con el controlador de Contenido.
pub fn post(f: impl FnOnce(&Content) + Send + 'static) {
    crate::slot::post_to(&CONTENT, move |x| f(x));
}

/// El shell avisa de un cambio de ruta (el raíl, o `open_for`).
pub(crate) fn route_changed() {
    with(Content::route_changed);
}

/// `f` con el controlador, ya en el hilo de la UI (si existe).
pub fn with(f: impl FnOnce(&Content)) {
    crate::slot::with_slot(&CONTENT, |x| f(x));
}

// --- Controlador (hilo de la UI) -----------------------------------------

/// Destino de la instalación al entrar desde una instancia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub instance_id: String,
    pub world: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Load<T> {
    Loading,
    Ready(T),
    Failed(Failure),
}

/// Ficha abierta.
#[derive(Debug, Clone)]
struct Sheet {
    /// Edición del proyecto (la de la búsqueda de la que salió).
    edition: Edition,
    project: Project,
    instance: Option<String>,
    world: Option<String>,
    query: Option<VersionsQuery>,
    versions: Load<Vec<Version>>,
    /// Versión instalándose (`Some("")` = la última).
    installing: Option<String>,
    /// Instalar falló porque el autor no deja bajarlo desde otras apps.
    blocked: bool,
}

/// Diálogo del modpack.
#[derive(Debug, Clone, Default)]
struct Modpack {
    open: bool,
    /// Fuente fija (desde la ficha): URL del archivo.
    fixed: Option<String>,
    /// SHA-1 que la API da del archivo de `fixed`.
    fixed_sha1: Option<String>,
    title_name: String,
    file: Option<String>,
    busy: bool,
    error: Option<Failure>,
    done: Option<ModpackDone>,
    attempt: u64,
}

/// Iconos que se guardan como mucho; los de la página y la ficha que se ven
/// no se sueltan nunca.
///
/// Memoria en el peor caso: de cada icono se guardan siempre la tarjeta y la
/// ficha ya escaladas, sin importar la fuente. Con el tope lleno son
/// 200 x (64² + 76²) x 4 x escala² bytes: 7,5 MiB a escala 1, 30 MiB a
/// escala 2 y unos 68 MiB a escala 3 (Windows al 300 %). Escalar la ficha solo
/// para el icono de la ficha abierta lo reduciría, pero obliga a releer el
/// icono al abrirla (parpadeo); queda como decisión de producto.
pub const ICONS_CAP: usize = 200;
/// Lado lógico del icono de una tarjeta y del de la ficha.
pub const CARD_ICON: f32 = 64.0;
pub const SHEET_ICON: f32 = 76.0;

/// Icono ya escalado al tamaño en que se pinta (no se guarda el original).
struct Scaled {
    card: Image,
    sheet: Image,
    /// Escala de la ventana con que se hizo.
    scale: f32,
}

/// Icono pedido: aún sin llegar (`loading`), sin imagen (`scaled` vacío) o
/// listo. Si cambia la escala de la ventana se vuelve a leer a su tamaño y
/// mientras tanto se sigue viendo el anterior (también si la relectura falla).
#[derive(Default)]
struct Icon {
    scaled: Option<Scaled>,
    loading: bool,
    /// Última escala de ventana para la que se pidió, para no insistir en
    /// cada refresco si la relectura falló.
    asked: f32,
    /// Último uso, para soltar primero los más viejos.
    used: u64,
}

pub struct Content {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn ContentActions>,
    /// Se ofrecen otras ediciones (chips de edición sin destino).
    editions: bool,
    /// Ya se tomó la edición guardada en `ui.json` (al abrir la página por primera vez).
    edition_restored: Cell<bool>,
    search: RefCell<Search>,
    target: RefCell<Option<Target>>,
    /// `open_for` está cambiando la ruta: ese cambio no quita el destino.
    entering: Cell<bool>,
    /// Lo instalado por instancia (para «Instalado» y «Ya está instalado»).
    installed: RefCell<HashMap<String, Vec<Installed>>>,
    worlds: RefCell<HashMap<String, Vec<(String, String)>>>,
    releases: RefCell<Option<Vec<String>>>,
    releases_asked: Cell<bool>,
    /// `None` = sin saber aún.
    has_key: Cell<Option<bool>>,
    icons: RefCell<HashMap<String, Icon>>,
    icons_tick: Cell<u64>,
    /// Veces que se ha copiado todo el estado a la UI (solo para medir).
    refreshes: Cell<u64>,
    /// Proyectos instalándose desde su tarjeta.
    busy: RefCell<HashSet<String>>,
    sheet: RefCell<Option<Sheet>>,
    sheet_seq: Cell<u64>,
    modpack: RefCell<Modpack>,
    /// Progreso de la etapa `modpack` (hecho, total).
    modpack_progress: Cell<Option<(u64, u64)>>,
    debounce: slint::Timer,
    items: Rc<VecModel<ProjectItem>>,
    versions: Rc<VecModel<SheetVersion>>,
}

/// Icono de instancia (iniciales y degradado) para la UI.
pub fn instance_badge(r: &Record) -> InstanceItem {
    let (from, to) = art::icon_colors(&r.id);
    InstanceItem {
        id: r.id.as_str().into(),
        name: r.name.as_str().into(),
        mc: r.mc.as_str().into(),
        loader: r.loader.as_str().into(),
        edition: r.edition.as_str().into(),
        meta: r.meta.as_str().into(),
        initials: art::initials(&r.name).into(),
        icon_from: from.into(),
        icon_to: to.into(),
        launch: LaunchState::default(),
        ..Default::default()
    }
}

/// Opción de un desplegable con el icono de la instancia.
pub fn instance_option(lang: &str, r: &Record) -> SelectOption {
    let (from, to) = art::icon_colors(&r.id);
    SelectOption {
        value: r.id.as_str().into(),
        label: r.name.as_str().into(),
        subtitle: record_line(lang, r).into(),
        lead_initials: art::initials(&r.name).into(),
        lead_from: from.into(),
        lead_to: to.into(),
        ..Default::default()
    }
}

pub fn plain_option(value: &str, label: &str) -> SelectOption {
    SelectOption {
        value: value.into(),
        label: label.into(),
        ..Default::default()
    }
}

/// La ficha deja elegir un mundo: los datapacks van en uno y los packs de Bedrock se pueden
/// dejar activos en uno.
fn wants_world(edition: Edition, kind: &str) -> bool {
    match edition {
        Edition::Bedrock => kind != "world",
        _ => kind == "datapack",
    }
}

/// Sin mundo no se instala (los datapacks; en Bedrock el mundo es opcional).
fn needs_world(edition: Edition, kind: &str) -> bool {
    edition != Edition::Bedrock && wants_world(edition, kind)
}

fn sort_key(s: &str) -> &'static str {
    match s {
        "downloads" => "sortDownloads",
        "follows" => "sortFollows",
        "newest" => "sortNewest",
        "updated" => "sortUpdated",
        _ => "sortRelevance",
    }
}

fn kind_plural_key(k: &str) -> &'static str {
    match k {
        "addon" => "kindAddons",
        "texture" => "kindTextures",
        "world" => "kindWorlds",
        "resourcepack" => "kindResourcepacks",
        "shader" => "kindShaders",
        "datapack" => "kindDatapacks",
        "modpack" => "kindModpacks",
        _ => "kindMods",
    }
}

fn kind_singular_key(k: &str) -> &'static str {
    match k {
        "addon" => "kindAddon",
        "texture" => "kindTexture",
        "world" => "kindWorld",
        "resourcepack" => "kindResourcepack",
        "shader" => "kindShader",
        "datapack" => "kindDatapack",
        "modpack" => "kindModpack",
        _ => "kindMod",
    }
}

/// Icono ya escalado a los dos tamaños en que se pinta (tarjeta y ficha) y a
/// la escala de ventana `scale`. Se hace fuera del hilo de la UI
/// ([`scale_icon_px`]) y no guarda el original.
pub struct IconPx {
    card: SharedPixelBuffer<Rgba8Pixel>,
    sheet: SharedPixelBuffer<Rgba8Pixel>,
    scale: f32,
}

/// Escala un icono a los tamaños físicos de la tarjeta y la ficha (como Flutter
/// con `cacheWidth` y filtro medio: bilineal desde el original).
pub fn scale_icon_px(src: Rgba, scale: f32) -> Option<IconPx> {
    let (w, h) = (src.width, src.height);
    let img = image::RgbaImage::from_raw(w, h, src.pixels)?;
    // `BoxFit.cover`: recorta al cuadrado central.
    let side = w.min(h);
    let square = if w == h {
        img
    } else {
        image::imageops::crop_imm(&img, (w - side) / 2, (h - side) / 2, side, side).to_image()
    };
    let fit = |logical: f32| {
        let px = (logical * scale).round() as u32;
        if side == px {
            SharedPixelBuffer::clone_from_slice(square.as_raw(), px, px)
        } else {
            SharedPixelBuffer::clone_from_slice(
                image::imageops::resize(&square, px, px, image::imageops::FilterType::Triangle)
                    .as_raw(),
                px,
                px,
            )
        }
    };
    Some(IconPx {
        card: fit(CARD_ICON),
        sheet: fit(SHEET_ICON),
        scale,
    })
}

/// Decodifica una imagen (PNG, JPEG, WebP) a RGBA (`None` si pasaría de
/// [`MAX_DECODED`](crate::media::MAX_DECODED)).
pub fn decode_icon(bytes: &[u8]) -> Option<Rgba> {
    let img = crate::media::decode_rgba(bytes)?;
    Some(Rgba {
        width: img.width(),
        height: img.height(),
        pixels: img.into_raw(),
    })
}

impl Content {
    /// Crea el controlador y lo registra para [`post`].
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        actions: Box<dyn ContentActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            editions: actions.editions(),
            edition_restored: Cell::new(false),
            actions,
            search: RefCell::default(),
            target: RefCell::default(),
            entering: Cell::new(false),
            installed: RefCell::default(),
            worlds: RefCell::default(),
            releases: RefCell::default(),
            releases_asked: Cell::new(false),
            has_key: Cell::new(None),
            icons: RefCell::default(),
            icons_tick: Cell::new(0),
            refreshes: Cell::new(0),
            busy: RefCell::default(),
            sheet: RefCell::default(),
            sheet_seq: Cell::new(0),
            modpack: RefCell::default(),
            modpack_progress: Cell::new(None),
            debounce: slint::Timer::default(),
            items: Rc::new(VecModel::default()),
            versions: Rc::new(VecModel::default()),
        });
        CONTENT.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<ContentState>();
        st.set_items(ModelRc::from(me.items.clone()));
        st.set_sheet_versions(ModelRc::from(me.versions.clone()));
        on!(me, st, on_shown, |c| c.shown());
        on!(me, st, on_edition_changed, |c, v| c.choose_edition(&v));
        on!(me, st, on_open_page, |c| c.open_page());
        on!(me, st, on_source_changed, |c, v| c
            .update_filters(|f| f.source = v.to_string(), false));
        on!(me, st, on_kind_changed, |c, v| c
            .update_filters(|f| f.kind = v.to_string(), false));
        on!(me, st, on_mc_changed, |c, v| c.update_filters(
            |f| f.mc = Some(v.to_string()).filter(|s| !s.is_empty()),
            false
        ));
        on!(me, st, on_loader_changed, |c, v| c.update_filters(
            |f| f.loader = Some(v.to_string()).filter(|s| !s.is_empty()),
            false
        ));
        on!(me, st, on_sort_changed, |c, v| c
            .update_filters(|f| f.sort = v.to_string(), false));
        on!(me, st, on_text_edited, |c, v| c
            .update_filters(|f| f.text = v.to_string(), true));
        on!(me, st, on_retry, |c| c.retry());
        on!(me, st, on_retry_more, |c| c.retry_more());
        on!(me, st, on_scrolled, |c, after| {
            if after < LOAD_MORE_PX {
                c.load_more()
            }
        });
        on!(me, st, on_open, |c, id| c.open_sheet(&id));
        on!(me, st, on_install, |c, id| c.install_from_card(&id));
        on!(me, st, on_import_modpack, |c| c.open_modpack(None, ""));
        on!(me, st, on_back_to_instance, |c| c.back_to_instance());
        on!(me, st, on_clear_target, |c| c.clear_target());
        on!(me, st, on_sheet_close, |c| c.close_sheet());
        on!(me, st, on_sheet_pick_instance, |c, id| c
            .sheet_instance(&id));
        on!(me, st, on_sheet_pick_world, |c, w| c.sheet_world(&w));
        on!(me, st, on_sheet_install, |c, v| c.sheet_install(&v));
        on!(me, st, on_modpack_from, |c, url| c.modpack_from(url));
        on!(me, st, on_modpack_pick, |c| c
            .actions
            .pick_modpack(&i18n::text(&c.lang(), "modpackFiles")));
        on!(me, st, on_modpack_install, |c, url, name| c
            .modpack_install(&url, &name));
        on!(me, st, on_modpack_close, |c| c.modpack_close());
        on!(me, st, on_modpack_open_instance, |c| c
            .modpack_open_instance());
        me.refresh();
        me
    }

    fn lang(&self) -> String {
        self.shell.lang()
    }

    fn ui(&self) -> Option<MainWindow> {
        self.ui.upgrade()
    }

    // --- Búsqueda ---

    /// La página se abrió: primera búsqueda y versiones de Minecraft. La primera vez, sin
    /// destino, explora la edición que se eligió la última vez.
    pub fn shown(&self) {
        if !self.releases_asked.replace(true) {
            self.actions.load_releases();
        }
        if self.editions
            && !self.edition_restored.replace(true)
            && self.target.borrow().is_none()
            && let Some(e) = Edition::parse(&self.shell.content_edition())
            && e != self.search.borrow().filters.edition
        {
            let f = self.filters().in_edition(e);
            self.search.borrow_mut().filters = f;
        }
        if let Some(t) = self.target.borrow().clone()
            && !self.installed.borrow().contains_key(&t.instance_id)
        {
            self.actions.load_installed(&t.instance_id);
        }
        let generation = self.search.borrow_mut().ensure_loaded();
        if let Some(g) = generation {
            self.fetch(g, 0);
        }
        self.refresh();
    }

    /// Bedrock se busca en CurseForge: sin clave no se pide nada (se ve dónde ponerla).
    fn needs_key(&self) -> bool {
        self.search.borrow().filters.edition == Edition::Bedrock && self.has_key.get() != Some(true)
    }

    fn fetch(&self, generation: u64, offset: u32) {
        if self.needs_key() {
            return;
        }
        let f = self.search.borrow().filters.clone();
        crate::stamp!(
            "search_fetch",
            "gen={generation} offset={offset} q={}",
            f.text.chars().count()
        );
        self.actions.search(&f, offset, generation);
    }

    /// Cambia los filtros y busca (con espera si es texto).
    fn update_filters(&self, change: impl FnOnce(&mut Filters), debounce: bool) {
        let mut f = self.search.borrow().filters.clone();
        change(&mut f);
        self.set_filters(f, debounce);
    }

    pub fn set_filters(&self, f: Filters, debounce: bool) {
        let mut f = f.normalized();
        // Sin clave de CurseForge, Java solo busca en Modrinth.
        if f.edition == Edition::Java
            && f.source == "curseforge"
            && self.has_key.get() != Some(true)
        {
            f.source = "modrinth".into();
        }
        let generation = self.search.borrow_mut().set_filters(f);
        let Some(g) = generation else { return };
        crate::stamp!("search_filters", "gen={g} debounce={}", u8::from(debounce));
        if let Some(ui) = self.ui() {
            let st = ui.global::<ContentState>();
            st.set_scroll_serial(st.get_scroll_serial() + 1);
        }
        self.debounce.stop();
        if debounce {
            let weak = self.ui.clone();
            self.debounce
                .start(slint::TimerMode::SingleShot, DEBOUNCE, move || {
                    if weak.upgrade().is_some() {
                        with(|c| {
                            if c.search.borrow().generation() == g {
                                c.fetch(g, 0);
                            }
                        });
                    }
                });
        } else {
            self.fetch(g, 0);
        }
        self.refresh();
    }

    pub fn filters(&self) -> Filters {
        self.search.borrow().filters.clone()
    }

    /// Chip de edición (sin destino): explora esa edición y lo recuerda.
    pub fn choose_edition(&self, edition: &str) {
        let Some(e) = Edition::parse(edition) else {
            return;
        };
        self.edition_restored.set(true);
        self.shell.set_content_edition(e.as_str());
        if e != self.search.borrow().filters.edition {
            self.set_filters(self.filters().in_edition(e), false);
        }
    }

    pub fn search_state(&self) -> Search {
        self.search.borrow().clone()
    }

    fn retry(&self) {
        let g = self.search.borrow_mut().reload();
        self.fetch(g, 0);
        self.refresh();
    }

    fn load_more(&self) {
        let next = self.search.borrow_mut().load_more();
        if let Some((g, offset)) = next {
            self.fetch(g, offset);
            self.refresh();
        }
    }

    fn retry_more(&self) {
        let next = self.search.borrow_mut().retry_more();
        if let Some((g, offset)) = next {
            self.fetch(g, offset);
            self.refresh();
        }
    }

    /// Respuesta de [`ContentActions::search`].
    pub fn page(&self, generation: u64, result: Result<Page, Failure>) {
        crate::stamp!(
            "search_page",
            "gen={generation} vigente={} ok={} n={}",
            u8::from(self.search.borrow().generation() == generation),
            u8::from(result.is_ok()),
            result.as_ref().map_or(0, |p| p.items.len())
        );
        if self.search.borrow_mut().page(generation, result) {
            self.request_icons();
            // Todos los iconos ya estaban en memoria: no hay nada que esperar.
            if crate::timing::enabled() && self.icons_pending() == 0 {
                crate::stamp!("search_icons_done", "cache=1");
            }
            self.refresh();
        }
    }

    pub fn releases_loaded(&self, list: Vec<String>) {
        *self.releases.borrow_mut() = Some(list);
        self.refresh();
    }

    // --- Destino (desde una instancia) ---

    /// Entra a Contenido para añadir a una instancia (`/content?instance=…
    /// &kind=…&world=…`). Ajusta tipo, versión y loader a la instancia (si
    /// ya se conoce).
    pub fn open_for(&self, instance_id: &str, kind: Option<&str>, world: Option<&str>) {
        *self.target.borrow_mut() = Some(Target {
            instance_id: instance_id.into(),
            world: world.map(Into::into),
        });
        let record = self.shell.model.borrow().by_id(instance_id).cloned();
        let mut f = self.filters();
        if let Some(r) = &record {
            // El destino manda: se explora la edición de la instancia.
            let edition = record_edition(r);
            if edition != f.edition {
                f = f.in_edition(edition);
            }
            match edition {
                Edition::Java => {
                    f.mc = Some(r.mc.clone());
                    f.loader = FILTER_LOADERS
                        .contains(&r.loader.as_str())
                        .then(|| r.loader.clone());
                }
                Edition::Horizon => f.instance = Some(r.id.clone()),
                Edition::Bedrock => {}
            }
        }
        if let Some(k) = kind.filter(|k| edition_kinds(f.edition).contains(k)) {
            f.kind = k.into();
        }
        self.actions.load_installed(instance_id);
        if kind.is_some() || record.is_some() {
            self.set_filters(f, false);
        }
        if let Some(ui) = self.ui() {
            self.entering.set(true);
            ui.set_route(Route::Content);
            ui.invoke_route_changed(Route::Content);
            self.entering.set(false);
        }
        self.refresh();
    }

    /// Cualquier otro cambio de ruta (el raíl, el detalle…) deja el buscador
    /// sin destino, como `/content` sin parámetros.
    fn route_changed(&self) {
        if !self.entering.get() && self.target.borrow().is_some() {
            self.clear_target();
        }
    }

    pub fn target(&self) -> Option<Target> {
        self.target.borrow().clone()
    }

    fn clear_target(&self) {
        *self.target.borrow_mut() = None;
        // Horizon buscaba lo que carga la build de la instancia: ahora, todo el registro.
        if self.search.borrow().filters.instance.is_some() {
            self.set_filters(
                Filters {
                    instance: None,
                    ..self.filters()
                },
                false,
            );
        }
        self.refresh();
    }

    fn back_to_instance(&self) {
        let id = self.target.borrow().as_ref().map(|t| t.instance_id.clone());
        if let Some(id) = id {
            self.shell.open_instance(&id, Some(InstanceTab::Content));
        }
    }

    pub fn installed_loaded(&self, instance_id: &str, list: Vec<Installed>) {
        self.installed.borrow_mut().insert(instance_id.into(), list);
        self.refresh();
    }

    pub fn worlds_loaded(&self, instance_id: &str, list: Vec<(String, String)>) {
        self.worlds.borrow_mut().insert(instance_id.into(), list);
        self.refresh();
    }

    fn installed_ids(&self, instance: &str) -> HashSet<String> {
        self.installed
            .borrow()
            .get(instance)
            .into_iter()
            .flatten()
            .filter_map(|x| x.project_id.clone())
            .collect()
    }

    // --- Instalar ---

    fn project(&self, id: &str) -> Option<Project> {
        let s = self.search.borrow();
        s.items.iter().find(|p| p.id == id).cloned()
    }

    /// «Instalar» de una tarjeta: con destino instala ya la compatible más
    /// nueva; sin él (o modpack, o datapack sin mundo) abre la ficha.
    fn install_from_card(&self, id: &str) {
        let Some(p) = self.project(id) else { return };
        let t = self.target.borrow().clone();
        let kind = p.kind().to_owned();
        let edition = self.search.borrow().filters.edition;
        match t {
            Some(t) if kind != "modpack" && !(kind == "datapack" && t.world.is_none()) => {
                self.busy.borrow_mut().insert(p.id.clone());
                self.actions.install(&InstallRequest {
                    edition,
                    instance_id: t.instance_id,
                    source: p.source.clone(),
                    project: p.id.clone(),
                    project_title: p.title.clone(),
                    version: None,
                    world: t.world,
                });
                self.refresh();
            }
            _ => self.open_sheet(id),
        }
    }

    /// Resultado de [`ContentActions::install`].
    pub fn install_done(&self, req: &InstallRequest, result: Result<Outcome, Failure>) {
        self.busy.borrow_mut().remove(&req.project);
        let lang = self.lang();
        let ok = result.is_ok();
        match result {
            Ok(out) => {
                self.actions.load_installed(&req.instance_id);
                let name = self
                    .shell
                    .model
                    .borrow()
                    .by_id(&req.instance_id)
                    .map(|r| r.name.clone())
                    .unwrap_or(req.instance_id.clone());
                let (text, error) = install_toast(&lang, &req.project_title, &name, &out);
                self.shell.toast(&text, error);
            }
            // El autor no deja bajarlo desde otras apps: la ficha dice cómo y abre su página.
            // Solo se toca la ficha de este proyecto, y sin pisar la de otro: si no hay ficha
            // que lo diga (el proyecto ya no está en la lista, o hay otra abierta), va al toast.
            Err(f) if f.cause.as_deref() == Some(DOWNLOAD_BLOCKED) => {
                if self.sheet.borrow().is_none() {
                    self.open_sheet(&req.project);
                }
                let shown = match self.sheet.borrow_mut().as_mut() {
                    Some(s) if s.project.id == req.project => {
                        s.installing = None;
                        s.blocked = true;
                        true
                    }
                    _ => false,
                };
                if !shown {
                    self.shell.toast(&f.message, true);
                }
            }
            Err(f) => self.shell.toast(&f.message, true),
        }
        let close = {
            let mut sheet = self.sheet.borrow_mut();
            match sheet.as_mut() {
                Some(s) if s.project.id == req.project && s.installing.is_some() => {
                    s.installing = None;
                    ok
                }
                _ => false,
            }
        };
        if close {
            self.drop_sheet();
        }
        self.refresh();
    }

    // --- Ficha ---

    pub fn open_sheet(&self, id: &str) {
        let Some(p) = self.project(id) else { return };
        let t = self.target.borrow().clone();
        let edition = self.search.borrow().filters.edition;
        // Sin destino, la instancia de Inicio (`homeInstanceProvider`) si es de esta edición.
        let instance = t.as_ref().map(|t| t.instance_id.clone()).or_else(|| {
            self.shell.home_instance_id().filter(|id| {
                self.shell
                    .model
                    .borrow()
                    .by_id(id)
                    .is_some_and(|r| record_edition(r) == edition)
            })
        });
        *self.sheet.borrow_mut() = Some(Sheet {
            edition,
            project: p,
            instance,
            world: t.and_then(|t| t.world),
            query: None,
            versions: Load::Ready(vec![]),
            installing: None,
            blocked: false,
        });
        // Una respuesta de la ficha anterior no es de esta.
        self.sheet_seq.set(self.sheet_seq.get() + 1);
        self.sheet_changed();
    }

    /// Instancia o mundo de la ficha cambiaron: lo instalado, los mundos y
    /// las versiones que tocan.
    fn sheet_changed(&self) {
        let Some((edition, project, instance)) = self
            .sheet
            .borrow()
            .as_ref()
            .map(|s| (s.edition, s.project.clone(), s.instance.clone()))
        else {
            return;
        };
        let kind = project.kind().to_owned();
        let pack = kind == "modpack";
        let record = instance
            .as_deref()
            .and_then(|id| self.shell.model.borrow().by_id(id).cloned());
        if let Some(id) = &instance {
            if !pack && !self.installed.borrow().contains_key(id) {
                self.actions.load_installed(id);
            }
            // Siempre se vuelven a pedir: desde la última ficha se pudo instalar, importar o
            // quitar un mundo (o abrir el juego por primera vez, en Bedrock). Mientras llegan,
            // vale la lista que había.
            if wants_world(edition, &kind) {
                self.actions.load_worlds(id);
            }
        }
        let f = self.filters();
        let ask =
            |mc: Option<String>, loader: Option<String>, instance: Option<String>| VersionsQuery {
                edition,
                source: project.source.clone(),
                project: project.id.clone(),
                mc,
                loader,
                instance,
            };
        let query = match edition {
            _ if pack => Some(ask(f.mc.clone(), f.loader.clone(), None)),
            // Los archivos de un proyecto de Bedrock no dependen de la instancia.
            Edition::Bedrock => Some(ask(None, None, None)),
            // Horizon ofrece lo que carga la build de la instancia.
            Edition::Horizon => record.as_ref().map(|r| ask(None, None, Some(r.id.clone()))),
            Edition::Java => record.as_ref().map(|r| {
                ask(
                    Some(r.mc.clone()),
                    kind_uses_loader(&kind).then(|| r.loader.clone()),
                    None,
                )
            }),
        };
        // Solo una consulta nueva invalida la que esté en camino: con los
        // mismos filtros (otra instancia igual) la respuesta sigue valiendo.
        let mut ask = None;
        if let Some(s) = self.sheet.borrow_mut().as_mut() {
            if s.query != query || matches!(s.versions, Load::Failed(_)) {
                self.sheet_seq.set(self.sheet_seq.get() + 1);
                s.versions = if query.is_some() {
                    Load::Loading
                } else {
                    Load::Ready(vec![])
                };
                ask = query.clone();
            }
            s.query = query;
        }
        if let Some(q) = ask {
            self.actions.versions(&q, self.sheet_seq.get());
        }
        self.request_icons();
        self.refresh();
    }

    pub fn versions_loaded(&self, seq: u64, result: Result<Vec<Version>, Failure>) {
        if seq != self.sheet_seq.get() {
            return;
        }
        if let Some(s) = self.sheet.borrow_mut().as_mut() {
            s.versions = match result {
                Ok(v) => Load::Ready(v),
                Err(f) => Load::Failed(f),
            };
        }
        self.refresh();
    }

    fn close_sheet(&self) {
        self.drop_sheet();
        self.refresh();
    }

    /// Cierra la ficha y descarta la respuesta de versiones que esté en camino.
    fn drop_sheet(&self) {
        *self.sheet.borrow_mut() = None;
        self.sheet_seq.set(self.sheet_seq.get() + 1);
    }

    fn sheet_instance(&self, id: &str) {
        if let Some(s) = self.sheet.borrow_mut().as_mut() {
            s.instance = Some(id.into());
            s.world = None;
        }
        self.sheet_changed();
    }

    /// Mundo de la ficha ("" = ninguno, donde es opcional).
    fn sheet_world(&self, world: &str) {
        if let Some(s) = self.sheet.borrow_mut().as_mut() {
            s.world = Some(world.to_owned()).filter(|w| !w.is_empty());
        }
        self.refresh();
    }

    /// «Instalar» de una versión (`""` = la última) o, en un modpack, el
    /// diálogo del modpack con el archivo de esa versión.
    fn sheet_install(&self, version: &str) {
        let Some(s) = self.sheet.borrow().clone() else {
            return;
        };
        let kind = s.project.kind().to_owned();
        if kind == "modpack" {
            let file = match &s.versions {
                Load::Ready(list) => list
                    .iter()
                    .find(|v| v.id == version)
                    .map(|v| (v.file_url.clone(), v.file_sha1.clone())),
                _ => None,
            };
            if let Some((Some(url), sha1)) = file {
                self.open_modpack_sha1(Some(url), sha1, &s.project.title);
            }
            return;
        }
        let Some(instance) = s.instance.clone() else {
            return;
        };
        if s.installing.is_some() || (needs_world(s.edition, &kind) && s.world.is_none()) {
            return;
        }
        if let Some(x) = self.sheet.borrow_mut().as_mut() {
            x.installing = Some(version.into());
            x.blocked = false;
        }
        self.actions.install(&InstallRequest {
            edition: s.edition,
            instance_id: instance,
            source: s.project.source.clone(),
            project: s.project.id.clone(),
            project_title: s.project.title.clone(),
            version: Some(version.to_owned()).filter(|v| !v.is_empty()),
            world: if wants_world(s.edition, &kind) {
                s.world.clone()
            } else {
                None
            },
        });
        self.refresh();
    }

    /// «Abrir página» de la ficha (proyecto que no se deja bajar desde otras apps).
    fn open_page(&self) {
        let url = self
            .sheet
            .borrow()
            .as_ref()
            .and_then(|s| s.project.page_url.clone());
        if let Some(url) = url {
            self.actions.open_page(&url);
        }
    }

    /// Número de la última petición de versiones de la ficha.
    pub fn versions_seq(&self) -> u64 {
        self.sheet_seq.get()
    }

    pub fn sheet_open(&self) -> bool {
        self.sheet.borrow().is_some()
    }

    // --- Modpacks ---

    /// Diálogo del modpack: con `fixed` (URL de la ficha) instala esa; sin
    /// ella deja elegir archivo o URL.
    pub fn open_modpack(&self, fixed: Option<String>, name: &str) {
        self.open_modpack_sha1(fixed, None, name);
    }

    /// Como [`Self::open_modpack`], con el SHA-1 que la API da del archivo.
    pub fn open_modpack_sha1(&self, fixed: Option<String>, fixed_sha1: Option<String>, name: &str) {
        let attempt = self.modpack.borrow().attempt + 1;
        *self.modpack.borrow_mut() = Modpack {
            open: true,
            fixed,
            fixed_sha1,
            title_name: name.into(),
            attempt,
            ..Default::default()
        };
        self.modpack_progress.set(None);
        if let Some(ui) = self.ui() {
            let st = ui.global::<ContentState>();
            st.set_modpack_from_url(false);
            st.set_modpack_url("".into());
            st.set_modpack_name(name.into());
        }
        self.refresh();
    }

    fn modpack_from(&self, url: bool) {
        if let Some(ui) = self.ui() {
            ui.global::<ContentState>().set_modpack_from_url(url);
        }
        self.refresh();
    }

    pub fn modpack_picked(&self, path: Option<String>) {
        if let Some(p) = path {
            self.modpack.borrow_mut().file = Some(p);
            self.refresh();
        }
    }

    fn modpack_install(&self, url: &str, name: &str) {
        let (source, sha1) = {
            let m = self.modpack.borrow();
            if m.busy {
                return;
            }
            let from_url = self
                .ui()
                .map(|u| u.global::<ContentState>().get_modpack_from_url())
                .unwrap_or(false);
            match &m.fixed {
                Some(s) => (Some(s.clone()), m.fixed_sha1.clone()),
                None if from_url => (Some(url.trim().to_owned()).filter(|u| !u.is_empty()), None),
                None => (m.file.clone(), None),
            }
        };
        let Some(source) = source else { return };
        let attempt = {
            let mut m = self.modpack.borrow_mut();
            m.busy = true;
            m.error = None;
            m.attempt
        };
        self.modpack_progress.set(None);
        let name = name.trim();
        self.actions.install_modpack(
            &source,
            sha1.as_deref(),
            Some(name).filter(|n| !n.is_empty()),
            attempt,
        );
        self.refresh();
    }

    pub fn modpack_done(&self, attempt: u64, result: Result<ModpackDone, Failure>) {
        {
            let mut m = self.modpack.borrow_mut();
            if m.attempt != attempt || !m.open {
                return;
            }
            m.busy = false;
            match result {
                Ok(d) => m.done = Some(d),
                Err(f) => m.error = Some(f),
            }
        }
        self.refresh();
    }

    fn modpack_close(&self) {
        let fixed = {
            let mut m = self.modpack.borrow_mut();
            if m.busy {
                return;
            }
            m.open = false;
            m.fixed.is_some()
        };
        // Al cerrarse el del modpack se cierra también la ficha.
        if fixed {
            self.drop_sheet();
        }
        self.refresh();
    }

    fn modpack_open_instance(&self) {
        let id = self
            .modpack
            .borrow()
            .done
            .as_ref()
            .map(|d| d.instance.id.clone());
        self.modpack_close();
        if let Some(id) = id {
            self.shell.open_instance(&id, None);
        }
    }

    /// Progreso de las tareas del núcleo (etapa `modpack`).
    pub fn on_event(&self, e: &lcore::events::Event) {
        if let lcore::events::Event::Progress {
            stage, done, total, ..
        } = e
            && stage == "modpack"
            && self.modpack.borrow().busy
        {
            self.modpack_progress.set(Some((*done, *total)));
            self.refresh();
        }
    }

    /// Fija el progreso (escenas; `tasksProvider.debugSet`).
    pub fn set_modpack_progress(&self, done: u64, total: u64) {
        self.modpack_progress.set(Some((done, total)));
        self.refresh();
    }

    // --- Clave de CurseForge ---

    /// Se supo si hay clave (`curseforge::Keys::on_change`). Si se quitó con
    /// CurseForge elegido, la búsqueda pasa a Modrinth.
    pub fn key_state(&self, has: bool) {
        let before = self.has_key.replace(Some(has));
        let f = self.filters();
        if f.edition == Edition::Bedrock {
            // Con la clave recién puesta, Bedrock ya puede buscar.
            if has && before != Some(true) {
                self.retry();
            }
        } else if !has && f.source == "curseforge" {
            self.set_filters(f, false);
        }
        self.refresh();
    }

    // --- Iconos ---

    /// Iconos pedidos que aún no llegaron (solo para los sellos de `timing`).
    fn icons_pending(&self) -> usize {
        self.icons.borrow().values().filter(|i| i.loading).count()
    }

    fn window_scale(&self) -> f32 {
        self.ui().map(|u| u.window().scale_factor()).unwrap_or(1.0)
    }

    fn next_tick(&self) -> u64 {
        let t = self.icons_tick.get() + 1;
        self.icons_tick.set(t);
        t
    }

    /// Urls de los iconos que se ven: los de la página y el de la ficha.
    fn visible_icon_urls(&self) -> Vec<String> {
        let mut urls: Vec<String> = self
            .search
            .borrow()
            .items
            .iter()
            .filter_map(|p| p.icon_url.clone())
            .collect();
        if let Some(s) = self.sheet.borrow().as_ref()
            && let Some(u) = &s.project.icon_url
        {
            urls.push(u.clone());
        }
        urls.retain(|u| !u.is_empty());
        urls
    }

    /// Pide los iconos que se ven y no están, o están hechos a otra escala
    /// (mientras llegan se sigue viendo el anterior).
    fn request_icons(&self) {
        let scale = self.window_scale();
        let tick = self.next_tick();
        let mut ask = vec![];
        {
            let mut icons = self.icons.borrow_mut();
            for url in self.visible_icon_urls() {
                match icons.get_mut(&url) {
                    None => {
                        icons.insert(
                            url.clone(),
                            Icon {
                                loading: true,
                                asked: scale,
                                used: tick,
                                ..Icon::default()
                            },
                        );
                        ask.push(url);
                    }
                    Some(i) => {
                        i.used = tick;
                        if !i.loading
                            && i.asked != scale
                            && i.scaled.as_ref().is_some_and(|s| s.scale != scale)
                        {
                            i.loading = true;
                            i.asked = scale;
                            ask.push(url);
                        }
                    }
                }
            }
        }
        for url in ask {
            self.actions.load_icon(&url, scale);
        }
    }

    /// Icono leído y sin escalar (`None` = sin icono): lo escala aquí, a la
    /// escala de la ventana. [`content_backend`](crate::content_backend) lo
    /// escala antes, en su hilo, y entrega [`Content::icon_scaled`].
    pub fn icon_loaded(&self, url: &str, icon: Option<Rgba>) {
        let scale = self.window_scale();
        self.icon_scaled(url, icon.and_then(|src| scale_icon_px(src, scale)));
    }

    /// Resultado de [`ContentActions::load_icon`] (`None` = sin icono).
    ///
    /// Guarda el icono ya escalado (no el original) y pinta solo las filas y
    /// la ficha que lo muestran, sin rehacer el resto de la pantalla.
    pub fn icon_scaled(&self, url: &str, px: Option<IconPx>) {
        let scaled = px.map(|p| Scaled {
            card: Image::from_rgba8(p.card),
            sheet: Image::from_rgba8(p.sheet),
            scale: p.scale,
        });
        let stale = scaled
            .as_ref()
            .is_some_and(|s| s.scale != self.window_scale());
        let tick = self.next_tick();
        let repaint = {
            let mut icons = self.icons.borrow_mut();
            match (scaled, icons.get_mut(url)) {
                // Falló la relectura a otra escala: se sigue viendo el que había.
                (None, Some(i)) if i.scaled.is_some() => {
                    i.loading = false;
                    i.used = tick;
                    false
                }
                (scaled, prev) => {
                    let (had, asked) = prev.map_or((false, 0.0), |i| (i.scaled.is_some(), i.asked));
                    let repaint = had || scaled.is_some();
                    icons.insert(
                        url.into(),
                        Icon {
                            scaled,
                            loading: false,
                            asked,
                            used: tick,
                        },
                    );
                    repaint
                }
            }
        };
        self.trim_icons();
        if crate::timing::enabled() && self.icons_pending() == 0 {
            crate::stamp!(
                "search_icons_done",
                "cache=0 n={}",
                self.icons.borrow().len()
            );
        }
        if repaint {
            self.paint_icon(url);
        }
        // Llegó hecho a una escala que ya no es la de la ventana: se ve así y se
        // vuelve a pedir a la actual.
        if stale {
            self.request_icons();
        }
    }

    /// Suelta los iconos más viejos que no se ven si pasan del tope.
    fn trim_icons(&self) {
        let mut n = self
            .icons
            .borrow()
            .values()
            .filter(|i| i.scaled.is_some())
            .count();
        if n <= ICONS_CAP {
            return;
        }
        let visible: HashSet<String> = self.visible_icon_urls().into_iter().collect();
        let mut icons = self.icons.borrow_mut();
        let mut old: Vec<(u64, String)> = icons
            .iter()
            .filter(|(u, i)| i.scaled.is_some() && !i.loading && !visible.contains(*u))
            .map(|(u, i)| (i.used, u.clone()))
            .collect();
        old.sort();
        for (_, url) in old {
            if n <= ICONS_CAP {
                break;
            }
            icons.remove(&url);
            n -= 1;
        }
    }

    /// Pone el icono de `url` en las filas y en la ficha que lo muestran.
    fn paint_icon(&self, url: &str) {
        use slint::Model as _;
        let Some(ui) = self.ui() else { return };
        let (card, sheet) = {
            let icons = self.icons.borrow();
            match icons.get(url).and_then(|i| i.scaled.as_ref()) {
                Some(s) => (Some(s.card.clone()), Some(s.sheet.clone())),
                None => (None, None),
            }
        };
        let rows: Vec<(usize, String)> = {
            let s = self.search.borrow();
            s.items
                .iter()
                .enumerate()
                .filter(|(_, p)| p.icon_url.as_deref() == Some(url))
                .map(|(i, p)| (i, p.id.clone()))
                .collect()
        };
        // Si la lista de la UI no es la de la búsqueda, se rehace entera.
        if self.items.row_count() != self.search.borrow().items.len() {
            return self.refresh();
        }
        for (i, id) in &rows {
            let Some(mut row) = self
                .items
                .row_data(*i)
                .filter(|r| r.id.as_str() == id.as_str())
            else {
                return self.refresh();
            };
            row.has_icon = card.is_some();
            row.icon = card.clone().unwrap_or_default();
            self.items.set_row_data(*i, row);
        }
        let st = ui.global::<ContentState>();
        if self
            .sheet
            .borrow()
            .as_ref()
            .is_some_and(|s| s.project.icon_url.as_deref() == Some(url))
        {
            st.set_sheet_has_icon(sheet.is_some());
            st.set_sheet_icon(sheet.unwrap_or_default());
            let mut project = st.get_sheet_project();
            project.has_icon = card.is_some();
            project.icon = card.unwrap_or_default();
            st.set_sheet_project(project);
        }
    }

    /// Veces que se ha llamado a [`Content::refresh`]. Es `pub` solo para los
    /// tests de integración y el bench, que no ven `cfg(test)`.
    #[doc(hidden)]
    pub fn refresh_count(&self) -> u64 {
        self.refreshes.get()
    }

    /// Bytes de píxeles que guarda la caché de iconos. Es `pub` solo para los
    /// tests de integración y el bench, que no ven `cfg(test)`.
    #[doc(hidden)]
    pub fn icons_bytes(&self) -> usize {
        let px = |m: &Image| m.size().width as usize * m.size().height as usize * 4;
        self.icons
            .borrow()
            .values()
            .filter_map(|i| i.scaled.as_ref())
            .map(|s| px(&s.card) + px(&s.sheet))
            .sum()
    }

    /// Icono de la tarjeta o de la ficha, al tamaño en que se pinta.
    fn icon(&self, url: Option<&str>, sheet: bool) -> Option<Image> {
        let icons = self.icons.borrow();
        let s = icons.get(url?)?.scaled.as_ref()?;
        Some(if sheet {
            s.sheet.clone()
        } else {
            s.card.clone()
        })
    }

    fn item(&self, lang: &str, p: &Project, installed: &HashSet<String>) -> ProjectItem {
        let (from, to) = art::icon_colors(&p.id);
        let icon = self.icon(p.icon_url.as_deref(), false);
        ProjectItem {
            id: p.id.as_str().into(),
            title: p.title.as_str().into(),
            author: p
                .author
                .as_deref()
                .map(|a| message(lang, "byAuthor", &[("author", a)]))
                .unwrap_or_default()
                .into(),
            description: p.description.as_str().into(),
            downloads: crate::home::compact(lang, p.downloads).into(),
            follows: crate::home::compact(lang, p.follows).into(),
            cat1: p.categories.first().cloned().unwrap_or_default().into(),
            cat2: p.categories.get(1).cloned().unwrap_or_default().into(),
            has_icon: icon.is_some(),
            icon: icon.unwrap_or_default(),
            initials: art::initials(&p.title).into(),
            icon_from: from.into(),
            icon_to: to.into(),
            installed: installed.contains(&p.id),
            busy: self.busy.borrow().contains(&p.id),
            pack: p.kind() == "modpack",
        }
    }

    /// Copia el estado a la UI.
    pub fn refresh(&self) {
        let Some(ui) = self.ui() else { return };
        self.refreshes.set(self.refreshes.get() + 1);
        let lang = self.lang();
        let t = |k: &str| i18n::text(&lang, k);
        let st = ui.global::<ContentState>();
        let s = self.search.borrow();
        let f = &s.filters;
        let target = self.target.borrow().clone();
        st.set_edition(f.edition.as_str().into());
        st.set_show_editions(self.editions && target.is_none());
        st.set_edition_items(ModelRc::from(Rc::new(VecModel::from(
            Edition::ALL
                .iter()
                .map(|e| PillItem {
                    value: e.as_str().into(),
                    label: crate::create_instance::edition_name(&lang, e.as_str()).into(),
                    icon: "".into(),
                    count: -1,
                })
                .collect::<Vec<_>>(),
        ))));
        st.set_needs_key(f.edition == Edition::Bedrock && self.has_key.get() != Some(true));
        st.set_uses_mc(f.edition == Edition::Java);
        st.set_source(f.source.as_str().into());
        st.set_kind(f.kind.as_str().into());
        st.set_mc(f.mc.clone().unwrap_or_default().into());
        st.set_loader(f.loader.clone().unwrap_or_default().into());
        st.set_sort(f.sort.as_str().into());
        st.set_uses_loader(f.edition == Edition::Java && kind_uses_loader(&f.kind));
        st.set_search_hint(
            message(
                &lang,
                "contentSearchHint",
                &[("kind", &t(kind_plural_key(&f.kind)).to_lowercase())],
            )
            .into(),
        );
        // Versión: «Cualquiera», la del filtro si no está en la lista y las releases.
        let releases = self.releases.borrow().clone().unwrap_or_default();
        let mut mc_opts = vec![plain_option("", &t("filterAny"))];
        if let Some(m) = &f.mc
            && !releases.contains(m)
        {
            mc_opts.push(plain_option(m, m));
        }
        mc_opts.extend(releases.iter().map(|v| plain_option(v, v)));
        st.set_mc_options(ModelRc::from(Rc::new(VecModel::from(mc_opts))));
        let mut lo_opts = vec![plain_option("", &t("filterAny"))];
        lo_opts.extend(
            FILTER_LOADERS
                .iter()
                .map(|l| plain_option(l, &loader_name(&lang, l))),
        );
        st.set_loader_options(ModelRc::from(Rc::new(VecModel::from(lo_opts))));
        let sort_opts: Vec<SelectOption> = SORTS
            .iter()
            .map(|x| plain_option(x, &t(sort_key(x))))
            .collect();
        st.set_sort_options(ModelRc::from(Rc::new(VecModel::from(sort_opts))));

        st.set_started(s.started);
        st.set_loading(s.loading);
        st.set_has_error(s.error.is_some());
        if let Some(e) = &s.error {
            st.set_error_message(e.message.as_str().into());
            st.set_error_detail(e.detail.as_str().into());
        }
        st.set_total(s.total.min(i32::MAX as u32) as i32);
        st.set_has_more(s.has_more());

        // Destino.
        let record = target
            .as_ref()
            .and_then(|t| self.shell.model.borrow().by_id(&t.instance_id).cloned());
        st.set_has_target(record.is_some());
        if let (Some(r), Some(tg)) = (&record, &target) {
            st.set_target(instance_badge(r));
            st.set_target_line(format!("  ·  {}", record_line(&lang, r)).into());
            st.set_target_world(
                tg.world
                    .as_deref()
                    .map(|w| {
                        format!(
                            "  ·  {}",
                            message(&lang, "contentTargetWorld", &[("world", w)])
                        )
                    })
                    .unwrap_or_default()
                    .into(),
            );
        }
        let installed = target
            .as_ref()
            .map(|t| self.installed_ids(&t.instance_id))
            .unwrap_or_default();
        let items: Vec<ProjectItem> = s
            .items
            .iter()
            .map(|p| self.item(&lang, p, &installed))
            .collect();
        drop(s);
        sync(&self.items, items);

        self.refresh_sheet(&ui, &lang);
        self.refresh_modpack(&ui, &lang);
        // Si cambió la escala de la ventana, los iconos se vuelven a leer a su tamaño.
        self.request_icons();
    }

    fn refresh_sheet(&self, ui: &MainWindow, lang: &str) {
        let st = ui.global::<ContentState>();
        let sheet = self.sheet.borrow();
        st.set_sheet_open(sheet.is_some());
        let Some(s) = sheet.as_ref() else {
            sync(&self.versions, vec![]);
            return;
        };
        let t = |k: &str| i18n::text(lang, k);
        let p = &s.project;
        let kind = p.kind();
        let pack = kind == "modpack";
        let icon = self.icon(p.icon_url.as_deref(), true);
        st.set_sheet_project(self.item(lang, p, &HashSet::new()));
        st.set_sheet_has_icon(icon.is_some());
        st.set_sheet_icon(icon.unwrap_or_default());
        st.set_sheet_kind(kind.into());
        st.set_sheet_kind_label(t(kind_singular_key(kind)).into());
        st.set_sheet_versions_title(
            t(if s.edition == Edition::Bedrock {
                "versionsFiles"
            } else {
                "versionsCompatible"
            })
            .into(),
        );
        st.set_sheet_source_label(
            match p.source.as_str() {
                "curseforge" => "CurseForge".into(),
                "horizon" => t("editionHorizon"),
                _ => "Modrinth".into(),
            }
            .into(),
        );
        st.set_sheet_categories(ModelRc::from(Rc::new(VecModel::from(
            p.categories
                .iter()
                .map(|c| slint::SharedString::from(c.as_str()))
                .collect::<Vec<_>>(),
        ))));
        st.set_sheet_pack(pack);
        let m = self.shell.model.borrow();
        let mut opts = vec![];
        if s.instance.is_none() {
            opts.push(plain_option("", &t("chooseInstance")));
        }
        // Solo las instancias de la edición del proyecto.
        opts.extend(
            m.all
                .iter()
                .filter(|r| record_edition(r) == s.edition)
                .map(|r| instance_option(lang, r)),
        );
        st.set_sheet_instance_options(ModelRc::from(Rc::new(VecModel::from(opts))));
        st.set_sheet_instance(s.instance.clone().unwrap_or_default().into());
        let has_instance = s
            .instance
            .as_deref()
            .is_some_and(|id| m.by_id(id).is_some());
        drop(m);
        let worlds = s
            .instance
            .as_deref()
            .and_then(|id| self.worlds.borrow().get(id).cloned())
            .unwrap_or_default();
        st.set_sheet_has_worlds(!worlds.is_empty());
        let optional = !needs_world(s.edition, kind);
        st.set_sheet_wants_world(wants_world(s.edition, kind));
        st.set_sheet_world_optional(optional);
        st.set_sheet_world_label(
            t(if optional {
                "contentActivateIn"
            } else {
                "installInWorld"
            })
            .into(),
        );
        let mut wopts = vec![];
        if optional {
            wopts.push(plain_option("", &t("contentNoWorld")));
        } else if s.world.is_none() {
            wopts.push(plain_option("", &t("chooseWorld")));
        }
        wopts.extend(
            worlds
                .iter()
                .map(|(folder, name)| plain_option(folder, name)),
        );
        st.set_sheet_world_options(ModelRc::from(Rc::new(VecModel::from(wopts))));
        st.set_sheet_world(s.world.clone().unwrap_or_default().into());
        let already = if pack {
            None
        } else {
            s.instance.as_deref().and_then(|id| {
                self.installed.borrow().get(id).and_then(|l| {
                    l.iter()
                        .find(|x| x.project_id.as_deref() == Some(p.id.as_str()))
                        .cloned()
                })
            })
        };
        st.set_sheet_installed(
            already
                .map(|x| {
                    message(
                        lang,
                        "contentAlreadyInstalled",
                        &[("version", x.version_number.as_deref().unwrap_or(&x.file))],
                    )
                })
                .unwrap_or_default()
                .into(),
        );
        let world_ok = !needs_world(s.edition, kind) || s.world.is_some();
        let can = |installing: &Option<String>| {
            installing.is_none() && (pack || (has_instance && world_ok))
        };
        let (state, versions) = match &s.versions {
            Load::Loading => (crate::LoadState::Loading, vec![]),
            Load::Failed(f) => {
                st.set_sheet_error_message(f.message.as_str().into());
                st.set_sheet_error_detail(f.detail.as_str().into());
                (crate::LoadState::Failed, vec![])
            }
            Load::Ready(v) => (crate::LoadState::Ready, v.clone()),
        };
        st.set_sheet_state(state);
        st.set_sheet_count(if matches!(s.versions, Load::Ready(_)) {
            versions.len() as i32
        } else {
            -1
        });
        st.set_sheet_empty_text(
            match s.edition {
                Edition::Bedrock => t("versionsNoneBedrock"),
                _ if !has_instance && !pack => t("chooseInstanceFirst"),
                Edition::Horizon => t("versionsNoneHorizon"),
                Edition::Java => t("versionsNoneCompatible"),
            }
            .into(),
        );
        // Bedrock: archivos que el autor no deja bajar desde otras apps. El aviso sale si se
        // negó una instalación o si no queda ninguno que se pueda bajar.
        let all_blocked = !versions.is_empty() && versions.iter().all(Version::blocked);
        st.set_sheet_can_latest(
            !pack
                && s.installing.is_none()
                && has_instance
                && world_ok
                && !versions.is_empty()
                && !all_blocked,
        );
        let blocked = s.edition == Edition::Bedrock && (s.blocked || all_blocked);
        st.set_sheet_blocked(
            if blocked {
                message(lang, "contentBlocked", &[("name", &p.title)])
            } else {
                String::new()
            }
            .into(),
        );
        st.set_sheet_has_page(p.page_url.is_some());
        st.set_sheet_latest_busy(s.installing.as_deref() == Some(""));
        let rows: Vec<SheetVersion> = versions
            .iter()
            .map(|v| SheetVersion {
                id: v.id.as_str().into(),
                number: v.version_number.as_str().into(),
                release: v.release.as_str().into(),
                meta: version_meta(lang, v).into(),
                busy: s.installing.as_deref() == Some(v.id.as_str()),
                enabled: can(&s.installing),
                blocked: s.edition == Edition::Bedrock && v.blocked(),
            })
            .collect();
        sync(&self.versions, rows);
    }

    fn refresh_modpack(&self, ui: &MainWindow, lang: &str) {
        let st = ui.global::<ContentState>();
        let m = self.modpack.borrow();
        st.set_modpack_open(m.open);
        if !m.open {
            return;
        }
        st.set_modpack_fixed(m.fixed.is_some());
        st.set_modpack_title(
            if m.fixed.is_some() {
                message(lang, "modpackInstallTitle", &[("name", &m.title_name)])
            } else {
                i18n::text(lang, "modpackImportTitle")
            }
            .into(),
        );
        st.set_modpack_file(m.file.clone().unwrap_or_default().into());
        st.set_modpack_phase(if m.done.is_some() {
            ModpackPhase::Done
        } else if m.busy {
            ModpackPhase::Installing
        } else {
            ModpackPhase::Form
        });
        let (done, total) = self.modpack_progress.get().unwrap_or((0, 0));
        st.set_modpack_done_count(done.min(i32::MAX as u64) as i32);
        st.set_modpack_total(total.min(i32::MAX as u64) as i32);
        st.set_modpack_progress(if total > 0 {
            (done as f32 / total as f32).min(1.0)
        } else {
            -1.0
        });
        st.set_modpack_has_error(m.error.is_some());
        if let Some(e) = &m.error {
            st.set_modpack_error_message(e.message.as_str().into());
            st.set_modpack_error_detail(e.detail.as_str().into());
        }
        if let Some(d) = &m.done {
            st.set_modpack_instance(instance_badge(&d.instance));
            st.set_modpack_instance_line(
                version_line(lang, &d.instance.mc, &d.instance.loader).into(),
            );
            st.set_modpack_done_body(
                message(
                    lang,
                    "modpackDoneBody",
                    &[
                        ("done", &d.files_downloaded.to_string()),
                        ("total", &d.files_total.to_string()),
                    ],
                )
                .into(),
            );
            let warnings: Vec<slint::SharedString> = d
                .warnings
                .iter()
                .take(4)
                .map(|w| format!("• {}", crate::core_notice::text(lang, w)).into())
                .collect();
            st.set_modpack_warnings(ModelRc::from(Rc::new(VecModel::from(warnings))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn p(id: &str) -> Project {
        Project {
            source: "modrinth".into(),
            id: id.into(),
            slug: id.into(),
            kind: Some("mod".into()),
            title: id.into(),
            description: String::new(),
            author: None,
            icon_url: None,
            downloads: 0,
            follows: 0,
            categories: vec![],
            page_url: None,
        }
    }

    fn rec(loader: &str) -> Record {
        Record {
            id: "a".into(),
            name: "A".into(),
            mc: "1.21.4".into(),
            loader: loader.into(),
            edition: "java".into(),
            meta: String::new(),
            created_at: 0,
            last_played: None,
            playtime_seconds: 0,
        }
    }

    #[test]
    fn destino_de_contenido_dice_horizon() {
        assert_eq!(
            instance_option("es", &rec("horizon")).subtitle.as_str(),
            "1.21.4 · Horizon"
        );
        assert_eq!(
            instance_option("en", &rec("fabric")).subtitle.as_str(),
            "1.21.4 · Fabric"
        );
        assert_eq!(
            instance_option("en", &rec("vanilla")).subtitle.as_str(),
            "1.21.4 · Vanilla"
        );
        assert_eq!(
            instance_option("es", &rec("raro")).subtitle.as_str(),
            version_line("es", "1.21.4", "raro")
        );
    }

    #[test]
    fn solo_la_url_vacia_es_un_archivo_bloqueado() {
        let v = |file_url: Option<&str>| Version {
            id: "f".into(),
            version_number: "1".into(),
            mc_versions: vec![],
            loaders: vec![],
            release: "release".into(),
            date_published: String::new(),
            file_url: file_url.map(Into::into),
            file_sha1: None,
            file_size: 0,
        };
        assert!(v(Some("")).blocked());
        assert!(!v(Some("https://edge.forgecdn.net/f.mcaddon")).blocked());
        assert!(!v(None).blocked(), "sin archivo no es bloqueado");
    }

    fn fail() -> Failure {
        Failure {
            kind: "network".into(),
            cause: None,
            message: "sin red".into(),
            detail: "network: x".into(),
        }
    }

    #[test]
    fn busqueda_por_generaciones_y_paginas() {
        let mut s = Search::default();
        let g1 = s.ensure_loaded().unwrap();
        assert!(s.loading);
        assert_eq!(s.ensure_loaded(), None, "no repite si ya está cargando");
        // Cambia el filtro antes de que llegue: la respuesta vieja se ignora.
        let g2 = s
            .set_filters(Filters {
                kind: "shader".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(!s.page(
            g1,
            Ok(Page {
                items: vec![p("viejo")],
                total: 1
            })
        ));
        assert!(s.items.is_empty());
        assert!(s.page(
            g2,
            Ok(Page {
                items: vec![p("a"), p("b")],
                total: 3
            })
        ));
        assert!(s.has_more());
        // Siguiente página, sin repetir ids.
        let (g, offset) = s.load_more().unwrap();
        assert_eq!((g, offset), (g2, 2));
        assert_eq!(s.load_more(), None, "una a la vez");
        s.page(
            g,
            Ok(Page {
                items: vec![p("b"), p("c")],
                total: 3,
            }),
        );
        assert_eq!(
            s.items.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert!(!s.has_more());
        assert_eq!(s.load_more(), None);
        // Mismos filtros: no busca otra vez.
        assert_eq!(s.set_filters(s.filters.clone()), None);
    }

    #[test]
    fn error_y_reintento() {
        let mut s = Search::default();
        let g = s.ensure_loaded().unwrap();
        s.page(g, Err(fail()));
        assert!(s.started && !s.loading && s.error.is_some());
        assert_eq!(s.load_more(), None, "con error no pide más");
        let g2 = s.reload();
        assert!(g2 > g && s.error.is_none() && s.loading);
    }

    /// Semilla fija y sin persistencia, para que CI sea determinista.
    fn config(cases: u32) -> proptest::test_runner::Config {
        proptest::test_runner::Config {
            cases,
            rng_seed: proptest::test_runner::RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Default::default()
        }
    }

    /// Lo que puede pasar con la búsqueda: el usuario y las respuestas del
    /// núcleo, que llegan en cualquier orden.
    #[derive(Debug, Clone)]
    enum Op {
        /// Cambia a los filtros n (2 posibles).
        Filtros(u8),
        Recargar,
        Abrir,
        Bajar,
        /// «Reintentar» del pie.
        Pie,
        /// Contesta la petición abierta n (módulo las abiertas).
        Responde(usize, Option<(Vec<u8>, u32)>),
    }

    fn ops() -> impl Strategy<Value = Vec<Op>> {
        let op = prop_oneof![
            (0u8..2).prop_map(Op::Filtros),
            Just(Op::Recargar),
            Just(Op::Abrir),
            Just(Op::Bajar),
            Just(Op::Pie),
            // Pocos ids para que se repitan (también dentro de una página).
            (
                any::<usize>(),
                prop::option::weighted(0.75, (prop::collection::vec(0u8..6, 0..5), 0u32..9))
            )
                .prop_map(|(i, r)| Op::Responde(i, r)),
        ];
        prop::collection::vec(op, 1..40)
    }

    proptest! {
        #![proptest_config(config(256))]

        /// Búsqueda de Contenido, con respuestas en cualquier orden: sin ids
        /// repetidos, solo con lo de la búsqueda vigente, sin ruedita de más ni
        /// de menos, y «Reintentar» del pie siempre pide la página que falló.
        #[test]
        fn la_busqueda_queda_coherente(ops in ops()) {
            let mut s = Search::default();
            // Peticiones sin contestar: (generación, desde).
            let mut abiertas: Vec<(u64, u32)> = Vec::new();
            // Ids que contestó la búsqueda vigente.
            let mut vigentes: HashSet<String> = HashSet::new();
            for op in ops {
                let antes = s.generation();
                match op {
                    Op::Filtros(n) => {
                        let f = Filters { text: n.to_string(), ..Default::default() };
                        abiertas.extend(s.set_filters(f).map(|g| (g, 0)));
                    }
                    Op::Recargar => abiertas.push((s.reload(), 0)),
                    Op::Abrir => abiertas.extend(s.ensure_loaded().map(|g| (g, 0))),
                    Op::Bajar => abiertas.extend(s.load_more()),
                    Op::Pie => abiertas.extend(pie(&mut s)),
                    Op::Responde(i, r) => {
                        if abiertas.is_empty() {
                            continue;
                        }
                        let (g, _) = abiertas.remove(i % abiertas.len());
                        let result = match r {
                            Some((ids, total)) => Ok(Page { items: ids.iter().map(|i| p(&format!("p{i}"))).collect(), total }),
                            None => Err(fail()),
                        };
                        if g == s.generation()
                            && let Ok(page) = &result
                        {
                            vigentes.extend(page.items.iter().map(|x| x.id.clone()));
                        }
                        prop_assert_eq!(s.page(g, result.clone()), g == s.generation());
                    }
                }
                if s.generation() != antes {
                    vigentes.clear();
                }
                let ids: Vec<&String> = s.items.iter().map(|x| &x.id).collect();
                let unicos: HashSet<&&String> = ids.iter().collect();
                prop_assert_eq!(unicos.len(), ids.len(), "ids repetidos: {:?}", ids);
                prop_assert!(s.items.iter().all(|x| vigentes.contains(&x.id)), "item de otra búsqueda: {:?}", ids);
                let en_vuelo = abiertas.iter().any(|(g, _)| *g == s.generation());
                prop_assert_eq!(s.loading, en_vuelo, "ruedita {} con {} peticiones vigentes", s.loading, en_vuelo);
                if s.error.is_some() && !s.items.is_empty() && s.has_more() {
                    let mut c = s.clone();
                    let pedida = pie(&mut c);
                    prop_assert_eq!(pedida, Some((s.generation(), s.items.len() as u32)), "el pie no pide la página que falló");
                    prop_assert!(c.loading && c.error.is_none());
                }
            }
        }
    }

    /// Lo que hace el botón «Reintentar» del pie de la lista.
    fn pie(s: &mut Search) -> Option<(u64, u32)> {
        s.retry_more()
    }

    #[test]
    fn loader_solo_en_mods_y_modpacks() {
        let f = Filters {
            loader: Some("fabric".into()),
            ..Default::default()
        };
        assert_eq!(f.query_loader(), Some("fabric"));
        let f = Filters {
            kind: "shader".into(),
            ..f
        };
        assert_eq!(f.query_loader(), None);
        assert!(kind_uses_loader("modpack"));
    }

    #[test]
    fn cada_edicion_con_su_fuente_y_sus_filtros() {
        let java = Filters {
            kind: "modpack".into(),
            mc: Some("1.21.4".into()),
            loader: Some("fabric".into()),
            text: "casa".into(),
            sort: "downloads".into(),
            ..Default::default()
        };
        let b = java.in_edition(Edition::Bedrock);
        assert_eq!(
            (b.source.as_str(), b.kind.as_str(), &b.mc, &b.loader),
            ("curseforge", "addon", &None, &None)
        );
        assert_eq!((b.text.as_str(), b.sort.as_str()), ("casa", "downloads"));
        let h = Filters {
            kind: "shader".into(),
            instance: Some("h".into()),
            ..b.clone()
        }
        .in_edition(Edition::Horizon);
        assert_eq!((h.source.as_str(), h.kind.as_str()), ("horizon", "mod"));
        // Al normalizar, Horizon conserva su instancia y su tipo; las demás no llevan instancia.
        let h = Filters {
            edition: Edition::Horizon,
            kind: "shader".into(),
            mc: Some("26.3".into()),
            instance: Some("h".into()),
            ..Default::default()
        }
        .normalized();
        assert_eq!(
            (h.kind.as_str(), &h.mc, h.instance.as_deref()),
            ("shader", &None, Some("h"))
        );
        let j = Filters {
            source: "horizon".into(),
            kind: "addon".into(),
            instance: Some("h".into()),
            ..Default::default()
        }
        .normalized();
        assert_eq!(
            (j.source.as_str(), j.kind.as_str(), j.instance),
            ("modrinth", "mod", None)
        );
        assert!(wants_world(Edition::Bedrock, "addon") && !needs_world(Edition::Bedrock, "addon"));
        assert!(!wants_world(Edition::Bedrock, "world"));
        assert!(needs_world(Edition::Horizon, "datapack") && !wants_world(Edition::Java, "mod"));
    }

    #[test]
    fn fechas_como_intl() {
        assert_eq!(
            format_date("es", "2026-10-07T00:00:00.000").as_deref(),
            Some("7 oct 2026")
        );
        assert_eq!(
            format_date("es", "2026-09-15T00:00:00Z").as_deref(),
            Some("15 sept 2026")
        );
        assert_eq!(
            format_date("en", "2026-08-31").as_deref(),
            Some("Aug 31, 2026")
        );
        assert_eq!(format_date("es", "mañana"), None);
    }

    #[test]
    fn linea_de_una_version() {
        let v = Version {
            id: "x".into(),
            version_number: "0.6.14".into(),
            mc_versions: vec!["1.21.4".into()],
            loaders: vec!["fabric".into()],
            release: "release".into(),
            date_published: "2026-10-07T00:00:00.000".into(),
            file_url: None,
            file_sha1: None,
            file_size: 1_200_000,
        };
        assert_eq!(
            version_meta("es", &v),
            "1.21.4  ·  Fabric  ·  7 oct 2026  ·  1,1 MB"
        );
        let many = Version {
            mc_versions: vec![
                "1.20".into(),
                "1.20.1".into(),
                "1.20.2".into(),
                "1.21".into(),
            ],
            file_size: 0,
            ..v
        };
        assert_eq!(
            version_meta("en", &many),
            "1.20 – 1.21  ·  Fabric  ·  Oct 7, 2026"
        );
    }

    #[test]
    fn textos_con_plural() {
        let out = Outcome {
            new_dependencies: 2,
            skipped: 0,
        };
        assert_eq!(
            install_toast("es", "Sodium", "Survival", &out),
            (
                "Sodium instalado en Survival con 2 dependencias".into(),
                false
            )
        );
        let one = Outcome {
            new_dependencies: 1,
            skipped: 0,
        };
        assert_eq!(
            install_toast("en", "Sodium", "Survival", &one).0,
            "Sodium installed in Survival with 1 dependency"
        );
        assert_eq!(
            install_toast("es", "Sodium", "Survival", &Outcome::default()).0,
            "Sodium instalado en Survival"
        );
        let (text, error) = install_toast(
            "es",
            "Sodium",
            "Survival",
            &Outcome {
                new_dependencies: 0,
                skipped: 1,
            },
        );
        assert!(error);
        assert_eq!(text, "Sodium instalado, pero se omitieron 1 dependencia");
        assert_eq!(
            message("es", "contentResults", &[("count", "6")]),
            "6 resultados"
        );
        assert_eq!(
            message("es", "contentResults", &[("count", "1")]),
            "1 resultado"
        );
        assert_eq!(
            message("es", "serversCount", &[("count", "4"), ("online", "3")]),
            "4 servidores · 3 en línea"
        );
    }
}
