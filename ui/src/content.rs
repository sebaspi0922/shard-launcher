//! Explore (content/*.dart): Modrinth search (and CurseForge if there is a saved key) with
//! filters and infinite scroll, project page with its versions, installation into an
//! instance (the target, when entering from one), modpacks with progress and the CurseForge
//! API key.
//!
//! One edition is browsed at a time ([`Filters::edition`]): Java as always, Bedrock on
//! CurseForge (add-ons, textures and worlds) and Horizon in its registry. The target
//! decides, the version and the loader too; without one, the edition chips choose and it is
//! remembered.
//!
//! The pure logic (filters, search by generations, formats) goes at the top and has
//! tests; `Content` runs on the UI thread, copies the state to `ContentState`/`CurseforgeKey`
//! and handles its callbacks. The work with the core is done by a [`ContentActions`]
//! (`content_backend::CoreContent` in the app, a recorder in the tests) which delivers the
//! results with [`post`]. The CurseForge key is held by `curseforge::Keys`; here we only
//! check whether there is one.

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use lcore::instance::Edition;

use crate::controller::{Controller, nombre_de_url, sync};
use crate::create_instance::version_line;
use crate::errors::Failure;
use crate::inst_content::plural;
use crate::instances::Record;
use crate::{
    ContentState, InstanceItem, InstanceTab, LaunchState, MainWindow, ModpackNotice, ModpackPhase,
    Notices, PillItem, ProjectItem, Route, SelectMenu, SelectOption, SheetVersion, art, i18n,
};

// --- Pure logic ---------------------------------------------------------

/// Content types that can be searched in Java (core value).
pub const KINDS: [&str; 5] = ["mod", "resourcepack", "shader", "datapack", "modpack"];
/// Bedrock types: the CurseForge classes that the core offers (`BedrockClass`).
pub const BEDROCK_KINDS: [&str; 3] = ["addon", "texture", "world"];
/// Types in the Horizon registry, in the order of their pills.
pub const HORIZON_KINDS: [&str; 4] = ["mod", "shader", "resourcepack", "datapack"];
/// Cause of a [`Failure`] set by the UI when the author of a CurseForge project does not
/// allow downloading it from other apps: the page offers to open its page.
pub const DOWNLOAD_BLOCKED: &str = "download_blocked";
/// Search orders.
pub const SORTS: [&str; 5] = ["relevance", "downloads", "follows", "newest", "updated"];
/// Loaders that can be filtered by.
pub const FILTER_LOADERS: [&str; 4] = ["fabric", "quilt", "forge", "neoforge"];
/// Results per page.
pub const PAGE: u32 = 20;
/// Warnings of an installed modpack listed in its dialog; the rest are counted.
const WARNINGS_SHOWN: usize = 4;
/// Wait after typing before searching.
pub const DEBOUNCE: Duration = Duration::from_millis(350);
/// The next page is requested when fewer than this many px remain below.
pub const LOAD_MORE_PX: f32 = 600.0;

/// Does the loader filter this type? (only mods and modpacks).
pub fn kind_uses_loader(kind: &str) -> bool {
    kind == "mod" || kind == "modpack"
}

/// Types browsed in an edition; the first is the entry one.
pub fn edition_kinds(edition: Edition) -> &'static [&'static str] {
    match edition {
        Edition::Java => &KINDS,
        Edition::Bedrock => &BEDROCK_KINDS,
        Edition::Horizon => &HORIZON_KINDS,
    }
}

/// Edition of an instance in the list.
pub fn record_edition(r: &Record) -> Edition {
    Edition::parse(&r.edition).unwrap_or(Edition::Java)
}

/// What fits in `r`: its version and loader in Java, the instance itself in Horizon.
fn for_instance(f: &mut Filters, r: &Record) {
    match record_edition(r) {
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

/// Whether it loads mods: in Java, only with one of the loaders that have them.
pub(crate) fn loads_mods(r: &Record) -> bool {
    record_edition(r) != Edition::Java || FILTER_LOADERS.contains(&r.loader.as_str())
}

/// Whether content of `kind` can go into this instance (of the edition of the content).
fn takes(r: &Record, kind: &str) -> bool {
    kind != "mod" || loads_mods(r)
}

/// Version line of an instance: «1.21.4 · Fabric» in Java; in Bedrock and Horizon, the
/// Library's (the engine, the build).
pub fn record_line(lang: &str, r: &Record) -> String {
    match record_edition(r) {
        Edition::Java => version_line(lang, &r.mc, &r.loader),
        _ => r.meta.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    /// Which edition is browsed: it decides the source, the types and the filters that apply.
    pub edition: Edition,
    pub source: String,
    pub kind: String,
    pub text: String,
    pub mc: Option<String>,
    pub loader: Option<String>,
    pub sort: String,
    /// Horizon: the target instance, to offer what its build loads.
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
    /// Loader sent to the core (only if the type uses it).
    pub fn query_loader(&self) -> Option<&str> {
        self.loader
            .as_deref()
            .filter(|_| kind_uses_loader(&self.kind))
    }

    /// Out with what does not apply to its edition. Java searches Modrinth or CurseForge;
    /// Bedrock, CurseForge with no version or loader; Horizon, its registry, with no loader or
    /// version (it is the Horizon game's). A type from another edition goes to the first of
    /// its own.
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

    /// The same text and order in another edition (when its chip is chosen).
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

/// A project from the search or the project page (`ProjectView`).
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub source: String,
    pub id: String,
    pub slug: String,
    /// `None` = a type that is not managed (treated as a mod).
    pub kind: Option<String>,
    pub title: String,
    pub description: String,
    pub author: Option<String>,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub follows: u64,
    pub categories: Vec<String>,
    /// Project page (Bedrock: the CurseForge one, to download it by hand if the author does
    /// not allow doing it from other apps).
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

/// A page of results.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub items: Vec<Project>,
    pub total: u32,
}

/// Version of a project (`ContentVersionView`).
#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub id: String,
    pub version_number: String,
    pub mc_versions: Vec<String>,
    pub loaders: Vec<String>,
    /// `release`, `beta` o `alpha`.
    pub release: String,
    pub date_published: String,
    pub file_name: Option<String>,
    pub file_url: Option<String>,
    /// SHA-1 of the file, if the API provides it.
    pub file_sha1: Option<String>,
    pub file_size: u64,
}

impl Version {
    /// The author does not allow downloading the file from other apps (CurseForge gives its URL
    /// empty). A version with no file at all is not «bloqueada» ("blocked"): there is nothing
    /// the author denied.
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
            file_name: file.as_ref().map(|f| f.filename.clone()),
            file_url: file.as_ref().map(|f| f.url.clone()),
            file_sha1: file.as_ref().and_then(|f| f.sha1.clone()),
            file_size: file.map(|f| f.size).unwrap_or(0),
        }
    }
}

/// What is installed in an instance that is imported here (project and version).
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub project_id: Option<String>,
    /// Only if `content.json` keeps it (what was installed from Shard or identified).
    pub version_id: Option<String>,
    pub version_number: Option<String>,
    pub kind: String,
    /// For datapacks, `<world>/<file>`.
    pub file: String,
}

/// The one of `versions` that is installed: the one with its id; if the id is not known, the
/// one with its version number or, failing that, with its file name.
pub fn installed_version<'a>(versions: &'a [Version], x: &Installed) -> Option<&'a Version> {
    if let Some(id) = &x.version_id {
        return versions.iter().find(|v| v.id == *id);
    }
    let file = x.file.rsplit('/').next();
    versions
        .iter()
        .find(|v| Some(&v.version_number) == x.version_number.as_ref())
        .or_else(|| versions.iter().find(|v| v.file_name.as_deref() == file))
}

/// What is installed of a project, and whether it is what another version would replace: the
/// same kind (a project can have both a mod and a datapack) and, for a datapack, in `world`.
/// Installed as another kind, the page offers nothing (the core does install the mod of a project
/// that only has its datapack in a world); a datapack of another world does not count.
fn installed_project<'a>(
    list: &'a [Installed],
    project: &str,
    kind: &str,
    world: Option<&str>,
) -> Option<(&'a Installed, bool)> {
    let here = |x: &Installed| {
        x.kind == kind && (kind != "datapack" || x.file.split_once('/').map(|(w, _)| w) == world)
    };
    list.iter()
        .filter(|x| x.project_id.as_deref() == Some(project))
        .filter(|x| world.is_none() || x.kind != "datapack" || kind != "datapack" || here(x))
        .map(|x| (x, here(x)))
        .min_by_key(|(_, here)| !here)
}

/// What the main button of the project page installs: the best version, like the core's
/// `pick_best` (a release before a beta, then the newest). With `current` installed, only
/// something newer that does not go down a channel (release > beta > alpha); `None` = up to
/// date.
pub fn offered<'a>(versions: &'a [Version], current: Option<&Version>) -> Option<&'a Version> {
    let rank = |v: &Version| match v.release.as_str() {
        "release" => 2,
        "beta" => 1,
        _ => 0,
    };
    // With the same date (or none), the list goes from newest to oldest.
    let newest = |i: usize| (&versions[i].date_published, Reverse(i));
    let at = current.and_then(|c| versions.iter().position(|v| v.id == c.id));
    (0..versions.len())
        .filter(|&i| {
            at.is_none_or(|at| rank(&versions[i]) >= rank(&versions[at]) && newest(i) > newest(at))
        })
        .max_by_key(|&i| (rank(&versions[i]), newest(i)))
        .map(|i| &versions[i])
}

/// Result of an installation (`InstallOutcomeView` summarized).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outcome {
    /// Installed dependencies that were not there.
    pub new_dependencies: usize,
    /// Required dependencies that could not be installed or are disabled.
    pub skipped: usize,
    /// Bedrock: packs of the project that could not be installed.
    pub skipped_packs: usize,
    /// The version that replaced the installed one.
    pub updated_to: Option<String>,
}

/// Search with filters and pages (`ContentSearchController`). Each new search raises the
/// generation: the responses of earlier ones are discarded.
#[derive(Debug, Clone, Default)]
pub struct Search {
    pub filters: Filters,
    pub items: Vec<Project>,
    pub total: u32,
    pub loading: bool,
    pub error: Option<Failure>,
    /// There was already a response with these filters.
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

    /// New filters: empties and returns the generation to request (`None` if nothing changed
    /// and there were already results).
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

    /// New filters with the page out of view: what there was goes, and the next visit asks.
    pub fn rest(&mut self, f: Filters) {
        *self = Search {
            filters: f,
            generation: self.generation + 1,
            ..Default::default()
        };
    }

    /// First search when the page opens.
    pub fn ensure_loaded(&mut self) -> Option<u64> {
        (!self.started && !self.loading).then(|| self.reload())
    }

    /// Starts over with the same filters.
    pub fn reload(&mut self) -> u64 {
        self.generation += 1;
        self.loading = true;
        self.error = None;
        self.items.clear();
        self.total = 0;
        self.generation
    }

    /// Next page: (generation, from).
    pub fn load_more(&mut self) -> Option<(u64, u32)> {
        if self.loading || !self.has_more() || self.error.is_some() {
            return None;
        }
        self.loading = true;
        Some((self.generation, self.items.len() as u32))
    }

    /// «Reintentar» ("Retry") in the footer after a page that was not the first failed:
    /// it requests that same page again, without emptying what is already shown. Scrolling does
    /// not retry on its own ([`Self::load_more`] stops on the error).
    pub fn retry_more(&mut self) -> Option<(u64, u32)> {
        if self.error.is_some() && !self.items.is_empty() {
            self.error = None;
        }
        self.load_more()
    }

    /// A page arrived. `false` if it was from an old search.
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

/// `formatDate` (DateFormat.yMMMd) of an ISO date: «7 oct 2026» or «Oct 7, 2026». It only
/// looks at the date (like `DateTime.tryParse`, without converting to local time). `None`
/// if it is not understood.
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
            // Shader loaders and others that Modrinth gives («iris», «optifine»).
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// Whether the rows say their Minecraft versions and their loaders: not if all of them say
/// the same and it includes what `target` (Minecraft and loader of the instance) uses.
fn meta_shown(versions: &[Version], target: Option<(&str, &str)>) -> (bool, bool) {
    let Some((mc, loader)) = target else {
        return (true, true);
    };
    let differs = |of: fn(&Version) -> &Vec<String>, used: &str| {
        versions
            .iter()
            .any(|v| of(v) != of(&versions[0]) || !of(v).iter().any(|x| x == used))
    };
    (
        differs(|v| &v.mc_versions, mc),
        differs(|v| &v.loaders, loader),
    )
}

/// Data line of a version: «1.21.4  ·  Fabric  ·  7 oct 2026  ·  1,1 MB». `shown`: whether
/// it says the Minecraft versions and the loaders.
pub fn version_meta(lang: &str, v: &Version, shown: (bool, bool)) -> String {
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
    if shown.0 && !mc.is_empty() {
        parts.push(mc);
    }
    if shown.1 && !loaders.is_empty() {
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

/// Name of where a project comes from (`modrinth`, `curseforge` or `horizon`).
pub fn source_name(lang: &str, id: &str) -> String {
    match id {
        "curseforge" => "CurseForge".into(),
        "horizon" => i18n::text(lang, "editionHorizon"),
        _ => "Modrinth".into(),
    }
}

/// Downloads and followers of a project, without the ones that are 0. Followers only from
/// Modrinth: CurseForge gives its thumbs up there and Horizon the stars of the repository.
fn project_counts(lang: &str, p: &Project) -> Vec<String> {
    let follows = if p.source == "modrinth" { p.follows } else { 0 };
    [
        ("contentDownloads", p.downloads),
        ("contentFollows", follows),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(key, n)| {
        let args = [
            ("count", &*n.to_string()),
            ("short", &*crate::home::compact(lang, n)),
        ];
        message(lang, key, &args)
    })
    .collect()
}

/// Data line of the project page: «Mod · Modrinth · 98,4 M descargas · 1,09 M seguidores».
fn project_facts(lang: &str, p: &Project) -> String {
    let mut parts = vec![
        i18n::text(lang, kind_singular_key(p.kind())),
        source_name(lang, &p.source),
    ];
    parts.extend(project_counts(lang, p));
    parts.join(" · ")
}

/// Data line of a card: «98,4 M descargas · 1,09 M seguidores · optimización, utilidad», with
/// two categories at most.
fn card_meta(lang: &str, p: &Project) -> String {
    let mut parts = project_counts(lang, p);
    let categories = &p.categories[..p.categories.len().min(2)];
    if !categories.is_empty() {
        parts.push(categories.join(", "));
    }
    parts.join(" · ")
}

/// ICU message from the ARB with arguments and, if there is one, a plural (`=0`, `=1`,
/// `one`, `other`). For the few texts that Rust builds.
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

/// Text of the applicable case in `=1{…} other{…}`.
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

/// Text of the notice after installing (`installAndReport`).
pub fn install_toast(lang: &str, project: &str, instance: &str, out: &Outcome) -> (String, bool) {
    if out.skipped > 0 || out.skipped_packs > 0 {
        let (key, n) = match out.skipped_packs {
            0 => ("installPartial", out.skipped),
            packs => ("installPartialPacks", packs),
        };
        let n = n.to_string();
        (
            message(
                lang,
                key,
                &[("name", project), ("instance", instance), ("count", &n)],
            ),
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
    } else if let Some(version) = &out.updated_to {
        let args = [
            ("name", project),
            ("version", version.as_str()),
            ("instance", instance),
        ];
        (message(lang, "installUpdated", &args), false)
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

// --- Actions against the core -------------------------------------------

/// Versions requested by the project page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionsQuery {
    pub edition: Edition,
    pub source: String,
    pub project: String,
    pub mc: Option<String>,
    /// `datapack` for a datapack: Modrinth's name for them.
    pub loader: Option<String>,
    /// Horizon: the instance, to offer what its build loads.
    pub instance: Option<String>,
}

/// A requested installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRequest {
    /// Bedrock installs from CurseForge with its own installation (`bedrock_install_content`).
    pub edition: Edition,
    pub instance_id: String,
    pub source: String,
    pub project: String,
    pub project_title: String,
    /// `None` = the newest compatible one.
    pub version: Option<String>,
    /// Installed file (`kind/file`) that `version` replaces.
    pub replaces: Option<String>,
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

/// What the screen requests outside the UI. Each method delivers its result by calling
/// `Content` with [`post`].
pub trait ContentActions {
    /// → [`Content::page`] with the same generation.
    fn search(&self, filters: &Filters, offset: u32, generation: u64);
    /// → [`Content::versions_loaded`].
    fn versions(&self, query: &VersionsQuery, seq: u64);
    /// → [`Content::install_done`].
    fn install(&self, request: &InstallRequest);
    /// → [`Content::installed_loaded`].
    fn load_installed(&self, instance_id: &str);
    /// Mundos (carpeta, nombre) → [`Content::worlds_loaded`].
    fn load_worlds(&self, instance_id: &str);
    /// Versiones de Minecraft (releases) → [`Content::releases_loaded`] or
    /// [`Content::releases_failed`].
    fn load_releases(&self);
    /// Icon already scaled to the window scale `scale` → [`Content::icon_scaled`] (or,
    /// unscaled, [`Content::icon_loaded`]).
    fn load_icon(&self, url: &str, scale: f32);
    /// Elegir un `.mrpack`/`.zip` → [`Content::modpack_picked`].
    fn pick_modpack(&self, filter_label: &str);
    /// → [`Content::modpack_done`] with the same `attempt`. `sha1` is the one the API gives for
    /// the file at a URL: if it does not match, it is not installed.
    fn install_modpack(&self, source: &str, sha1: Option<&str>, name: Option<&str>, attempt: u64);
    /// Bedrock and Horizon are offered: without a target the edition chips appear (not in the
    /// parity scenes, like «Nueva instancia»).
    fn editions(&self) -> bool {
        false
    }
    /// Opens a project's page in the browser.
    fn open_page(&self, _url: &str) {}
}

thread_local! {
    static CONTENT: RefCell<Option<Rc<Content>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Content controller.
pub fn post(f: impl FnOnce(&Content) + Send + 'static) {
    crate::slot::post_to(&CONTENT, move |x| f(x));
}

/// The shell reports a route change (the rail, or `open_for`).
pub(crate) fn route_changed() {
    with(Content::route_changed);
}

/// `f` with the controller, already on the UI thread (if it exists).
pub fn with(f: impl FnOnce(&Content)) {
    crate::slot::with_slot(&CONTENT, |x| f(x));
}

// --- Controlador (hilo de la UI) -----------------------------------------

/// What is said when an install ends.
#[derive(Default)]
struct InstallNotice {
    /// (instance, project).
    install: (String, String),
    text: String,
    error: bool,
}

/// Target of the installation when entering from an instance.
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
    /// Edition of the project (that of the search it came from).
    edition: Edition,
    project: Project,
    instance: Option<String>,
    world: Option<String>,
    query: Option<VersionsQuery>,
    versions: Load<Vec<Version>>,
    /// Version being installed (`Some("")` = the latest).
    installing: Option<String>,
    /// Instance `installing` goes to.
    installing_in: Option<String>,
    /// Installing failed because the author does not allow downloading it from other apps.
    blocked: bool,
}

/// Name to show while a modpack installs: the one typed, the project's or the file's.
fn pack_label(name: &str, title: &str, source: &str) -> String {
    for known in [name.trim(), title] {
        if !known.is_empty() {
            return known.to_owned();
        }
    }
    // `?` and `#` are valid in the name of a file on disk.
    let file = if source.starts_with("http://") || source.starts_with("https://") {
        nombre_de_url(source)
    } else {
        source.rsplit(['/', '\\']).next().unwrap_or(source)
    };
    let stem = file
        .strip_suffix(".mrpack")
        .or_else(|| file.strip_suffix(".zip"))
        .unwrap_or(file);
    if stem.is_empty() { source } else { stem }.to_owned()
}

/// Modpack install: `open` is the dialog, `busy` the work; they are independent.
#[derive(Debug, Clone, Default)]
struct Modpack {
    open: bool,
    /// Fixed source (from the project page): URL of the file.
    fixed: Option<String>,
    /// SHA-1 that the API gives for the file of `fixed`.
    fixed_sha1: Option<String>,
    title_name: String,
    file: Option<String>,
    busy: bool,
    error: Option<Failure>,
    done: Option<ModpackDone>,
    attempt: u64,
    /// Name shown while it installs.
    label: String,
    /// The project page is under the dialog and goes with it the first time it closes.
    over_sheet: bool,
    /// Another one was asked for while this one installs.
    refused: bool,
}

/// Icons kept at most; those of the visible page and project page are never dropped.
///
/// Memory in the worst case: for each icon the card and the project page versions, already
/// scaled, are always kept, whatever the source. With the cap full that is
/// 200 x (56² + 64²) x 4 x scale² bytes: 5.5 MiB at scale 1, 22 MiB at scale 2 and about
/// 50 MiB at scale 3 (Windows at 300 %). Scaling the project page one only for the open
/// page's icon would reduce it, but it forces re-reading the icon when opening it
/// (flicker); it stays as a product decision.
pub const ICONS_CAP: usize = 200;
/// Logical side of a card's icon and of the project page's.
pub const CARD_ICON: f32 = 56.0;
pub const SHEET_ICON: f32 = 64.0;

/// Icon already scaled to the size at which it is painted (the original is not kept).
struct Scaled {
    card: Image,
    sheet: Image,
    /// Window scale it was made with.
    scale: f32,
}

/// Requested icon: not yet arrived (`loading`), without an image (`scaled` empty) or
/// ready. If the window scale changes it is read again at its size and meanwhile the
/// previous one stays visible (also if the re-read fails).
#[derive(Default)]
struct Icon {
    scaled: Option<Scaled>,
    loading: bool,
    /// Last window scale for which it was requested, so as not to insist on every refresh if
    /// the re-read failed.
    asked: f32,
    /// Last use, to drop the oldest first.
    used: u64,
}

pub struct Content {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn ContentActions>,
    /// Other editions are offered (edition chips without a target).
    editions: bool,
    /// The edition saved in `ui.json` was already taken (when the page was opened for the
    /// first time).
    edition_restored: Cell<bool>,
    search: RefCell<Search>,
    target: RefCell<Option<Target>>,
    /// The target as last seen in the list; `None` = it has not been there yet.
    target_seen: RefCell<Option<Record>>,
    /// `open_for` is changing the route: that change does not remove the target.
    entering: Cell<bool>,
    /// What is installed per instance (for «Instalado» and «Ya está instalado»).
    installed: RefCell<HashMap<String, Vec<Installed>>>,
    worlds: RefCell<HashMap<String, Vec<(String, String)>>>,
    releases: RefCell<Option<Vec<String>>>,
    releases_asked: Cell<bool>,
    /// `None` = not known yet.
    has_key: Cell<Option<bool>>,
    icons: RefCell<HashMap<String, Icon>>,
    icons_tick: Cell<u64>,
    /// Times the whole state has been copied to the UI (only for measuring).
    refreshes: Cell<u64>,
    /// (instance, project) being installed.
    busy: RefCell<HashSet<(String, String)>>,
    sheet: RefCell<Option<Sheet>>,
    sheet_seq: Cell<u64>,
    modpack: RefCell<Modpack>,
    /// Progreso de la etapa `modpack` (hecho, total).
    modpack_progress: Cell<Option<(u64, u64)>>,
    debounce: slint::Timer,
    /// The last install notice shown, the time it needs to be read, and those that wait.
    install_notice: RefCell<InstallNotice>,
    reading_timer: slint::Timer,
    waiting_notices: RefCell<Vec<InstallNotice>>,
    notices_timer: slint::Timer,
    items: Rc<VecModel<ProjectItem>>,
    edition_items: Rc<VecModel<PillItem>>,
    versions: Rc<VecModel<SheetVersion>>,
}

/// What the UI needs to paint an instance's icon and name.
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

/// Option of a dropdown for an instance, without its icon (`Controller::instance_icon`).
pub fn instance_option(lang: &str, r: &Record) -> SelectOption {
    SelectOption {
        value: r.id.as_str().into(),
        label: r.name.as_str().into(),
        subtitle: record_line(lang, r).into(),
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

/// What each world (folder, name) is called where one is chosen: its name, and also its folder if
/// another one is called the same (Minecraft lets names repeat).
pub fn world_labels(worlds: &[(String, String)]) -> Vec<String> {
    let mut labels: Vec<String> = worlds.iter().map(|(_, name)| name.clone()).collect();
    let mut with_folder = vec![false; worlds.len()];
    // Again until none repeats: the folder of one can be the name of another.
    loop {
        let repeated: Vec<usize> = (0..worlds.len())
            .filter(|&i| !with_folder[i] && labels.iter().filter(|l| **l == labels[i]).count() > 1)
            .collect();
        if repeated.is_empty() {
            return labels;
        }
        for i in repeated {
            with_folder[i] = true;
            labels[i] = name_and_folder(&worlds[i]);
        }
    }
}

fn name_and_folder((folder, name): &(String, String)) -> String {
    // Bedrock's ids carry the folder of all the worlds.
    let folder = folder.strip_prefix("minecraftWorlds/").unwrap_or(folder);
    // «New World (1)» already says the name: twice, the number would be cut. Minecraft writes the
    // signs that a folder can't have, and the dots, as «_».
    let plain = |s: &str| s.replace(|c: char| !c.is_alphanumeric(), "_");
    if plain(folder).starts_with(&plain(name)) {
        folder.to_owned()
    } else {
        format!("{name} · {folder}")
    }
}

/// The project page lets you choose a world: datapacks go in one and Bedrock packs can be
/// left active in one.
fn wants_world(edition: Edition, kind: &str) -> bool {
    match edition {
        Edition::Bedrock => kind != "world",
        _ => kind == "datapack",
    }
}

/// Without a world it is not installed (datapacks; in Bedrock the world is optional).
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

/// Icon already scaled to the two sizes at which it is painted (card and project page)
/// and to the window scale `scale`. It is done off the UI thread ([`scale_icon_px`]) and
/// does not keep the original.
pub struct IconPx {
    card: SharedPixelBuffer<Rgba8Pixel>,
    sheet: SharedPixelBuffer<Rgba8Pixel>,
    scale: f32,
}

/// Scales an icon to the physical sizes of the card and the project page (like Flutter
/// with `cacheWidth` and medium filter: bilinear from the original).
pub fn scale_icon_px(src: Rgba, scale: f32) -> Option<IconPx> {
    let (w, h) = (src.width, src.height);
    let img = image::RgbaImage::from_raw(w, h, src.pixels)?;
    // `BoxFit.cover`: crops to the central square.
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

/// Decodes an image (PNG, JPEG, WebP) to RGBA (`None` if it would exceed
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
    /// Creates the controller and registers it for [`post`].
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
            target_seen: RefCell::default(),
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
            install_notice: RefCell::default(),
            reading_timer: slint::Timer::default(),
            waiting_notices: RefCell::default(),
            notices_timer: slint::Timer::default(),
            items: Rc::new(VecModel::default()),
            edition_items: Rc::new(VecModel::default()),
            versions: Rc::new(VecModel::default()),
        });
        CONTENT.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<ContentState>();
        st.set_items(ModelRc::from(me.items.clone()));
        st.set_edition_items(ModelRc::from(me.edition_items.clone()));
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
        on!(me, st, on_reset_filters, |c| c
            .set_filters(c.unfiltered(), false));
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
        on!(me, st, on_target_picked, |c, id| c.pick_target(&id));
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
        on!(me, st, on_modpack_background, |c| c.modpack_background());
        let nt = ui.global::<Notices>();
        on!(me, nt, on_modpack_show, |c| c.modpack_show());
        on!(me, nt, on_modpack_open, |c| c.modpack_open_instance());
        on!(me, nt, on_modpack_retry, |c| c.modpack_retry());
        on!(me, nt, on_modpack_dismiss, |c| c.modpack_close());
        me.refresh();
        me
    }

    fn lang(&self) -> String {
        self.shell.lang()
    }

    fn ui(&self) -> Option<MainWindow> {
        self.ui.upgrade()
    }

    // --- Search ---

    /// The page was opened: first search and Minecraft versions. The first time, without a
    /// target, it browses the edition that was chosen last time.
    pub fn shown(&self) {
        self.ask_releases();
        crate::curseforge::recheck();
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
        self.forget_failed_icons();
        self.refresh();
    }

    /// Bedrock is searched on CurseForge: without a key nothing is requested (it shows where to
    /// put it).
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

    /// Changes the filters and searches (with a wait if it is text).
    fn update_filters(&self, change: impl FnOnce(&mut Filters), debounce: bool) {
        let mut f = self.search.borrow().filters.clone();
        change(&mut f);
        self.set_filters(f, debounce);
    }

    pub fn set_filters(&self, f: Filters, debounce: bool) {
        let mut f = self.pinned(f).normalized();
        // Without a CurseForge key, Java only searches Modrinth.
        if f.edition == Edition::Java
            && f.source == "curseforge"
            && self.has_key.get() != Some(true)
        {
            f.source = "modrinth".into();
        }
        let generation = self.search.borrow_mut().set_filters(f);
        let Some(g) = generation else {
            // Nothing to search, but a control may show a pick that was not taken.
            return self.refresh();
        };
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

    /// The filters without the user's version and loader; with a target, its instance's.
    fn unfiltered(&self) -> Filters {
        self.pinned(Filters {
            mc: None,
            loader: None,
            instance: None,
            ..self.filters()
        })
    }

    /// Edition chip (without a target): browses that edition and remembers it.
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

    /// Minecraft versions, unless they arrived or are on their way.
    fn ask_releases(&self) {
        if !self.releases_asked.replace(true) {
            self.actions.load_releases();
        }
    }

    fn retry(&self) {
        self.ask_releases();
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
            self.forget_failed_icons();
            self.request_icons();
            // All the icons were already in memory: there is nothing to wait for.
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

    /// They did not arrive: «Reintentar» ("Retry") or opening the page asks for them again.
    pub fn releases_failed(&self) {
        self.releases_asked.set(false);
    }

    // --- Target (from an instance) ---

    /// The target as the list has it (`None` = no target, or its instance has not arrived).
    fn target_record(&self) -> Option<Record> {
        let id = self.target.borrow().as_ref()?.instance_id.clone();
        self.shell.model.borrow().by_id(&id).cloned()
    }

    /// `f` with what the target decides: edition, version and loader, and only kinds it takes
    /// (a modpack makes an instance of its own).
    fn pinned(&self, mut f: Filters) -> Filters {
        let Some(r) = self.target_record() else {
            return f;
        };
        let edition = record_edition(&r);
        if edition != f.edition {
            f = f.in_edition(edition);
        }
        let mods = loads_mods(&r);
        if f.kind == "modpack" || (f.kind == "mod" && !mods) {
            f.kind = if mods { "mod" } else { "resourcepack" }.into();
        }
        for_instance(&mut f, &r);
        f
    }

    /// Keeps the search in step with the target: it arrived in the list, changed version or is
    /// gone. `true` = the screen is already up to date.
    fn follow_target(&self) -> bool {
        if self.target.borrow().is_none() {
            return false;
        }
        let Some(r) = self.target_record() else {
            // Never seen: the list is still on its way.
            let Some(old) = self.target_seen.take() else {
                return false;
            };
            self.clear_target();
            let args = [("instance", old.name.as_str())];
            let text = message(&self.lang(), "contentTargetGone", &args);
            // Not as something that went well: installing no longer goes there.
            self.shell.toast(&text, true);
            return true;
        };
        let before = self.target_seen.replace(Some(r.clone()));
        let now = self.filters();
        let f = self.pinned(now.clone()).normalized();
        let rebuilt =
            record_edition(&r) == Edition::Horizon && before.is_some_and(|b| b.meta != r.meta);
        // Compared here because `Search::set_filters` starts over a search that has not
        // answered, and this runs with every launch event.
        if f != now {
            self.set_filters(f, false);
        } else if rebuilt {
            // Another Horizon build: the same filters give other results.
            self.retry();
        } else {
            return false;
        }
        true
    }

    /// Keeps an open sheet in step with its instance, the target or not: another version or
    /// loader takes other files, and one that is gone leaves with its versions, its worlds and
    /// what is installed in it. `true` = the screen is already up to date.
    fn follow_sheet(&self) -> bool {
        let gone = {
            let sheet = self.sheet.borrow();
            let Some(s) = sheet.as_ref() else {
                return false;
            };
            // Only a target can be waiting for the list; any other instance was taken from it.
            let gone = s.instance.as_ref().is_some_and(|id| {
                self.shell.model.borrow().by_id(id).is_none()
                    && self.target().is_none_or(|t| t.instance_id != *id)
            });
            if !gone && s.query == self.sheet_query(s) {
                return false;
            }
            gone
        };
        if gone && let Some(s) = self.sheet.borrow_mut().as_mut() {
            s.instance = None;
            s.world = None;
        }
        self.sheet_changed();
        true
    }

    /// Another instance to install into, or `""` to search without one.
    fn pick_target(&self, id: &str) {
        if id.is_empty() {
            return self.clear_target();
        }
        let current = self.target().map(|t| t.instance_id);
        // The menu can be older than the list: one that is gone is not taken.
        if current.as_deref() == Some(id) || self.shell.model.borrow().by_id(id).is_none() {
            return self.refresh();
        }
        // A world belongs to its instance: it does not go along.
        *self.target.borrow_mut() = Some(Target {
            instance_id: id.into(),
            world: None,
        });
        *self.target_seen.borrow_mut() = None;
        self.actions.load_installed(id);
        self.set_filters(self.filters(), false);
    }

    /// Enters Content to add to an instance (`/content?instance=…&kind=…&world=…`). Its
    /// version and loader are the filters; if it is not in the list yet, they arrive with it
    /// ([`Self::follow_target`]).
    pub fn open_for(&self, instance_id: &str, kind: Option<&str>, world: Option<&str>) {
        *self.target.borrow_mut() = Some(Target {
            instance_id: instance_id.into(),
            world: world.map(Into::into),
        });
        *self.target_seen.borrow_mut() = None;
        let known = self.target_record().is_some();
        let mut f = self.pinned(self.filters());
        if let Some(k) = kind.filter(|k| edition_kinds(f.edition).contains(k)) {
            f.kind = k.into();
        }
        self.actions.load_installed(instance_id);
        if kind.is_some() || known {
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

    /// Any other route change (the rail, the detail...) leaves the search without a target,
    /// like `/content` with no parameters.
    fn route_changed(&self) {
        if !self.entering.get() && self.target.borrow().is_some() {
            self.clear_target();
        }
    }

    pub fn target(&self) -> Option<Target> {
        self.target.borrow().clone()
    }

    /// Without a target, and without the version and loader that were its instance's.
    fn clear_target(&self) {
        *self.target.borrow_mut() = None;
        *self.target_seen.borrow_mut() = None;
        let f = self.unfiltered();
        let in_view = self.ui().is_some_and(|ui| ui.get_route() == Route::Content);
        if in_view {
            self.set_filters(f, false);
        } else if f != self.filters() {
            // Nothing is requested for a page nobody sees.
            self.search.borrow_mut().rest(f);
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

    /// «Instalar» ("Install") on a card: with a target it installs the newest compatible one
    /// right away; without one (or a modpack, or a datapack with no world) it opens the project
    /// page.
    fn install_from_card(&self, id: &str) {
        let Some(p) = self.project(id) else { return };
        // The sheet asks for an instance if the target is not in the list yet.
        let t = self.target().filter(|_| self.target_record().is_some());
        let kind = p.kind().to_owned();
        let edition = self.search.borrow().filters.edition;
        match t {
            Some(t) if kind != "modpack" && !(kind == "datapack" && t.world.is_none()) => {
                self.install_started((t.instance_id.clone(), p.id.clone()));
                self.actions.install(&InstallRequest {
                    edition,
                    instance_id: t.instance_id,
                    source: p.source.clone(),
                    project: p.id.clone(),
                    project_title: p.title.clone(),
                    version: None,
                    replaces: None,
                    world: t.world,
                });
                self.refresh();
            }
            _ => self.open_sheet(id),
        }
    }

    /// `install` waits for its result, and what its last try said no longer counts.
    fn install_started(&self, install: (String, String)) {
        self.waiting_notices
            .borrow_mut()
            .retain(|n| n.install != install);
        self.busy.borrow_mut().insert(install);
    }

    /// Resultado de [`ContentActions::install`].
    pub fn install_done(&self, req: &InstallRequest, result: Result<Outcome, Failure>) {
        self.busy
            .borrow_mut()
            .remove(&(req.instance_id.clone(), req.project.clone()));
        // The Content tab of that instance may be in view. Also on error: a change of version puts
        // its dependencies first.
        crate::inst_content::with(|c| c.changed_outside(&req.instance_id));
        crate::bedrock_content::with(|c| c.changed_outside(&req.instance_id));
        let lang = self.lang();
        let ok = result.is_ok();
        let name = self
            .shell
            .model
            .borrow()
            .by_id(&req.instance_id)
            .map(|r| r.name.clone())
            .unwrap_or(req.instance_id.clone());
        // By now the page can be on another instance: the notice says which one was left without it.
        let failed = |f: &Failure| {
            let args = [
                ("name", req.project_title.as_str()),
                ("instance", name.as_str()),
                ("reason", f.message.as_str()),
            ];
            self.toast_install(req, message(&lang, "installFailed", &args), true);
        };
        match result {
            Ok(out) => {
                self.actions.load_installed(&req.instance_id);
                let (text, error) = install_toast(&lang, &req.project_title, &name, &out);
                self.toast_install(req, text, error);
            }
            // The author does not allow downloading it from other apps: the project page says how
            // and opens its page. Only this project's page is touched, and without overwriting
            // another's: if there is no page to say it (the project is no longer in the list, or
            // another is open), it goes to the toast. The same if the page would offer another
            // instance: what was asked for this one would go there.
            Err(f) if f.cause.as_deref() == Some(DOWNLOAD_BLOCKED) => {
                let here = |id: Option<&str>| id == Some(req.instance_id.as_str());
                if self.sheet.borrow().is_none()
                    && here(self.target().as_ref().map(|t| t.instance_id.as_str()))
                {
                    self.open_sheet(&req.project);
                }
                let shown = match self.sheet.borrow_mut().as_mut() {
                    Some(s) if s.project.id == req.project => {
                        s.blocked = true;
                        here(s.instance.as_deref())
                    }
                    _ => false,
                };
                if !shown {
                    failed(&f);
                }
            }
            Err(f) => failed(&f),
        }
        // The sheet waits for its own install: the same project can be going to another instance.
        let close = {
            let mut sheet = self.sheet.borrow_mut();
            match sheet.as_mut() {
                Some(s)
                    if s.project.id == req.project
                        && s.installing.is_some()
                        && s.installing_in.as_deref() == Some(req.instance_id.as_str()) =>
                {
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

    /// Notice of an install that ended. What went wrong is said nowhere else: it is shown at
    /// once, and a good one waits while it is on screen.
    fn toast_install(&self, req: &InstallRequest, text: String, error: bool) {
        let install = (req.instance_id.clone(), req.project.clone());
        // Of the good ones only the last is said, and a new try replaces what the last one said.
        self.waiting_notices
            .borrow_mut()
            .retain(|n| (n.error || error) && n.install != install);
        let another_failed = {
            let shown = self.install_notice.borrow();
            shown.error && shown.install != install
        };
        let notice = InstallNotice {
            install,
            text,
            error,
        };
        if another_failed && !error && self.install_notice_on_screen() {
            self.waiting_notices.borrow_mut().push(notice);
            return self.wait_for_notices();
        }
        let unread = another_failed && self.reading_timer.running();
        let before = self.show_install_notice(notice);
        // A failure covered before it could be read comes back, unless it is being tried again.
        if unread && !self.busy.borrow().contains(&before.install) {
            let mut waiting = self.waiting_notices.borrow_mut();
            let at = waiting.iter().take_while(|n| n.error).count();
            waiting.insert(at, before);
            drop(waiting);
            self.wait_for_notices();
        }
    }

    fn install_notice_on_screen(&self) -> bool {
        self.ui().is_some_and(|ui| {
            ui.get_toast_shown()
                && ui.get_toast_message() == self.install_notice.borrow().text.as_str()
        })
    }

    /// Shows it and returns the one before.
    fn show_install_notice(&self, notice: InstallNotice) -> InstallNotice {
        self.shell.toast(&notice.text, notice.error);
        self.reading_timer
            .start(slint::TimerMode::SingleShot, Duration::from_secs(2), || {});
        self.install_notice.replace(notice)
    }

    fn wait_for_notices(&self) {
        self.notices_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(250),
            || with(|c| c.next_install_notice()),
        );
    }

    /// The first notice that waits, once there is no other on screen (from any part of the app).
    fn next_install_notice(&self) {
        if self.ui().is_some_and(|ui| ui.get_toast_shown()) {
            return;
        }
        let mut waiting = self.waiting_notices.borrow_mut();
        if waiting.is_empty() {
            return self.notices_timer.stop();
        }
        let next = waiting.remove(0);
        drop(waiting);
        self.show_install_notice(next);
    }

    // --- Ficha ---

    pub fn open_sheet(&self, id: &str) {
        let Some(p) = self.project(id) else { return };
        let t = self.target.borrow().clone();
        let edition = self.search.borrow().filters.edition;
        // Without a target, the Home instance (`homeInstanceProvider`) if it is of this edition.
        let instance = t.as_ref().map(|t| t.instance_id.clone()).or_else(|| {
            self.shell.home_instance_id().filter(|id| {
                self.shell
                    .model
                    .borrow()
                    .by_id(id)
                    .is_some_and(|r| record_edition(r) == edition && takes(r, p.kind()))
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
            installing_in: None,
            blocked: false,
        });
        // A response from the previous project page does not belong to this one.
        self.sheet_seq.set(self.sheet_seq.get() + 1);
        self.forget_failed_icons();
        self.sheet_changed();
    }

    /// The versions to ask for with the instance of the sheet as the list has it now.
    fn sheet_query(&self, s: &Sheet) -> Option<VersionsQuery> {
        let kind = s.project.kind();
        let record = s
            .instance
            .as_deref()
            .and_then(|id| self.shell.model.borrow().by_id(id).cloned())
            .filter(|r| takes(r, kind));
        let ask =
            |mc: Option<String>, loader: Option<String>, instance: Option<String>| VersionsQuery {
                edition: s.edition,
                source: s.project.source.clone(),
                project: s.project.id.clone(),
                mc,
                loader,
                instance,
            };
        match s.edition {
            _ if kind == "modpack" => {
                let f = self.filters();
                Some(ask(f.mc, f.loader, None))
            }
            // The files of a Bedrock project do not depend on the instance.
            Edition::Bedrock => Some(ask(None, None, None)),
            // Horizon offers what the instance's build loads.
            Edition::Horizon => record.map(|r| ask(None, None, Some(r.id))),
            // A mod has no version for an instance that does not load mods.
            Edition::Java => record.filter(|r| kind != "mod" || loads_mods(r)).map(|r| {
                let loader = match kind {
                    "datapack" => Some("datapack".into()),
                    _ => kind_uses_loader(kind).then_some(r.loader),
                };
                ask(Some(r.mc), loader, None)
            }),
        }
    }

    /// The project page's instance or world changed: what is installed, the worlds and the
    /// versions that apply.
    fn sheet_changed(&self) {
        let Some((edition, kind, instance, query)) = self.sheet.borrow().as_ref().map(|s| {
            let kind = s.project.kind().to_owned();
            (s.edition, kind, s.instance.clone(), self.sheet_query(s))
        }) else {
            return;
        };
        if let Some(id) = &instance {
            // What is installed and the worlds are always requested again: since the last project
            // page, something could have been installed, imported or removed (or the game opened
            // for the first time, in Bedrock). While they arrive, the list that was there is valid.
            if kind != "modpack" {
                self.actions.load_installed(id);
            }
            if wants_world(edition, &kind) {
                self.actions.load_worlds(id);
            }
        }
        // Only a new query invalidates the one in flight: with the same filters (another
        // identical instance) the response is still valid.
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

    /// Closes the project page and discards the versions response that is in flight.
    fn drop_sheet(&self) {
        *self.sheet.borrow_mut() = None;
        self.sheet_seq.set(self.sheet_seq.get() + 1);
    }

    fn sheet_instance(&self, id: &str) {
        if let Some(s) = self.sheet.borrow_mut().as_mut() {
            // The install that was started goes on, but the page no longer waits for it: `busy`
            // says it if its instance is chosen again.
            if s.instance.as_deref() != Some(id) {
                s.installing = None;
                s.installing_in = None;
            }
            s.instance = Some(id.into());
            s.world = None;
        }
        self.sheet_changed();
    }

    /// World of the project page ("" = none, where it is optional).
    fn sheet_world(&self, world: &str) {
        if let Some(s) = self.sheet.borrow_mut().as_mut() {
            let world = Some(world.to_owned()).filter(|w| !w.is_empty());
            // As with another instance: the page no longer waits for the install it started.
            if s.world != world {
                s.installing = None;
                s.installing_in = None;
            }
            s.world = world;
        }
        self.refresh();
    }

    /// [`installed_project`] for the project of `s`, its instance and its world.
    fn sheet_installed(&self, s: &Sheet) -> Option<(Installed, bool)> {
        let installed = self.installed.borrow();
        let list = installed.get(s.instance.as_deref()?)?;
        installed_project(list, &s.project.id, s.project.kind(), s.world.as_deref())
            .map(|(x, here)| (x.clone(), here))
    }

    /// Something of this project page is being installed: from it, or in its instance from the
    /// card or before the page was closed.
    fn sheet_busy(&self, s: &Sheet) -> bool {
        s.installing.is_some()
            || s.instance.as_ref().is_some_and(|i| {
                let key = (i.clone(), s.project.id.clone());
                self.busy.borrow().contains(&key)
            })
    }

    /// «Instalar» ("Install") of a version (`""` = the latest) or, for a modpack, the modpack
    /// dialog with that version's file.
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
        if self.sheet_busy(&s) || (needs_world(s.edition, &kind) && s.world.is_none()) {
            return;
        }
        // Over something installed, the main button installs the version it names: without one,
        // the core skips what is already there.
        let installed = self.sheet_installed(&s);
        let chosen = match (&installed, &s.versions) {
            (Some((_, false)), _) => return,
            _ if !version.is_empty() => Some(version.to_owned()),
            (None, _) => None,
            (Some((x, _)), Load::Ready(list)) => match offered(list, installed_version(list, x)) {
                Some(v) => Some(v.id.clone()),
                None => return,
            },
            _ => return,
        };
        if let Some(x) = self.sheet.borrow_mut().as_mut() {
            x.installing = Some(version.into());
            x.installing_in = Some(instance.clone());
            x.blocked = false;
        }
        self.install_started((instance.clone(), s.project.id.clone()));
        self.actions.install(&InstallRequest {
            edition: s.edition,
            instance_id: instance,
            source: s.project.source.clone(),
            project: s.project.id.clone(),
            project_title: s.project.title.clone(),
            version: chosen,
            replaces: installed.map(|(x, _)| crate::inst_content::key(&x.kind, &x.file)),
            world: if wants_world(s.edition, &kind) {
                s.world.clone()
            } else {
                None
            },
        });
        self.refresh();
    }

    /// «Abrir página» ("Open page") on the project page (a project that cannot be downloaded
    /// from other apps).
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

    /// Number of the last versions request from the project page.
    pub fn versions_seq(&self) -> u64 {
        self.sheet_seq.get()
    }

    pub fn sheet_open(&self) -> bool {
        self.sheet.borrow().is_some()
    }

    // --- Modpacks ---

    /// Modpack dialog: with `fixed` (the project page's URL) it installs that one; without
    /// it, it lets you choose a file or URL.
    pub fn open_modpack(&self, fixed: Option<String>, name: &str) {
        self.open_modpack_sha1(fixed, None, name);
    }

    /// Like [`Self::open_modpack`], with the SHA-1 that the API gives for the file. They install
    /// one at a time: with one running, its dialog opens and says so.
    pub fn open_modpack_sha1(&self, fixed: Option<String>, fixed_sha1: Option<String>, name: &str) {
        if self.modpack.borrow().busy {
            {
                let mut m = self.modpack.borrow_mut();
                m.open = true;
                m.refused = true;
            }
            self.refresh();
            return;
        }
        let attempt = self.modpack.borrow().attempt + 1;
        *self.modpack.borrow_mut() = Modpack {
            open: true,
            over_sheet: fixed.is_some(),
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
            m.refused = false;
            m.label = pack_label(name, &m.title_name, &source);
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
            if m.attempt != attempt || !m.busy {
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

    /// Closes the dialog or its notice and forgets the result.
    fn modpack_close(&self) {
        {
            let mut m = self.modpack.borrow_mut();
            if m.busy {
                return;
            }
            m.done = None;
            m.error = None;
        }
        self.modpack_background();
    }

    /// Closes the dialog; what is being installed goes on and its notice shows it.
    fn modpack_background(&self) {
        let over_sheet = {
            let mut m = self.modpack.borrow_mut();
            m.open = false;
            std::mem::take(&mut m.over_sheet)
        };
        if over_sheet {
            self.drop_sheet();
        }
        self.refresh();
    }

    /// The dialog again, from its notice.
    fn modpack_show(&self) {
        {
            let mut m = self.modpack.borrow_mut();
            m.open = true;
            m.refused = false;
        }
        self.refresh();
    }

    /// Installs the same one again, without opening the dialog.
    fn modpack_retry(&self) {
        let Some(ui) = self.ui() else { return };
        let st = ui.global::<ContentState>();
        self.modpack_install(&st.get_modpack_url(), &st.get_modpack_name());
    }

    /// An instance was deleted: a notice that offers to open it has nothing left to say.
    pub(crate) fn instance_deleted(&self, id: &str) {
        let shown = {
            let m = self.modpack.borrow();
            !m.open && m.done.as_ref().is_some_and(|d| d.instance.id == id)
        };
        if shown {
            self.modpack_close();
        }
    }

    fn modpack_open_instance(&self) {
        let id = self
            .modpack
            .borrow()
            .done
            .as_ref()
            .map(|d| d.instance.id.clone());
        // Opened again over the page of another project, that page would cover the instance.
        self.drop_sheet();
        self.modpack_close();
        if let Some(id) = id {
            self.shell.open_instance(&id, None);
        }
    }

    /// Progress of the core tasks (stage `modpack`).
    pub fn on_event(&self, e: &lcore::events::Event) {
        if let lcore::events::Event::Progress {
            stage, done, total, ..
        } = e
            && stage == "modpack"
            && self.modpack.borrow().busy
        {
            self.set_modpack_progress(*done, *total);
        }
    }

    /// Sets the progress. Only the modpack changes: in the background this runs with every batch
    /// of events, maybe with a game open.
    pub fn set_modpack_progress(&self, done: u64, total: u64) {
        self.modpack_progress.set(Some((done, total)));
        if let Some(ui) = self.ui() {
            self.refresh_modpack(&ui, &self.lang());
        }
    }

    // --- Clave de CurseForge ---

    /// It became known whether there is a key (`curseforge::Keys::on_change`). If it was
    /// removed with CurseForge selected, the search switches to Modrinth.
    pub fn key_state(&self, has: bool) {
        let before = self.has_key.replace(Some(has));
        let f = self.filters();
        if f.edition == Edition::Bedrock {
            // With the key just set, Bedrock can now search.
            if has && before != Some(true) {
                self.retry();
            }
        } else if !has && f.source == "curseforge" {
            self.set_filters(f, false);
        }
        self.refresh();
    }

    // --- Iconos ---

    /// Requested icons that have not arrived yet (only for the `timing` stamps).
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

    /// URLs of the icons that are shown: those of the page and the project page's.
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

    /// The icons that could not be downloaded are asked for again when a page of results or a
    /// project page arrives or the screen is opened, not on every refresh.
    fn forget_failed_icons(&self) {
        self.icons
            .borrow_mut()
            .retain(|_, i| i.loading || i.scaled.is_some());
    }

    /// Requests the icons that are shown and are missing, or were made at another scale
    /// (while they arrive the previous one stays visible).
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

    /// Icon read and unscaled (`None` = no icon): it scales it here, to the window scale.
    /// [`content_backend`](crate::content_backend) scales it earlier, on its thread, and
    /// delivers [`Content::icon_scaled`].
    pub fn icon_loaded(&self, url: &str, icon: Option<Rgba>) {
        let scale = self.window_scale();
        self.icon_scaled(url, icon.and_then(|src| scale_icon_px(src, scale)));
    }

    /// Result of [`ContentActions::load_icon`] (`None` = no icon).
    ///
    /// It stores the already scaled icon (not the original) and paints only the rows and the
    /// project page that show it, without redoing the rest of the screen.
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
                // The re-read at another scale failed: the one that was there stays visible.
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
        // It arrived made at a scale that is no longer the window's: it is shown like that and
        // requested again at the current one.
        if stale {
            self.request_icons();
        }
    }

    /// Drops the oldest icons that are not shown if they exceed the cap.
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

    /// Puts the icon of `url` in the rows and in the project page that show it.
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
        // If the UI's list is not the search's, it is rebuilt whole.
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

    /// Times [`Content::refresh`] has been called. It is `pub` only for the integration
    /// tests and the bench, which do not see `cfg(test)`.
    #[doc(hidden)]
    pub fn refresh_count(&self) -> u64 {
        self.refreshes.get()
    }

    /// Bytes of pixels held by the icon cache. It is `pub` only for the integration tests and
    /// the bench, which do not see `cfg(test)`.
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

    /// Icon of the card or the project page, at the size it is painted.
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
        let busy = self.target().is_some_and(|t| {
            let key = (t.instance_id, p.id.clone());
            self.busy.borrow().contains(&key)
        });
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
            meta: card_meta(lang, p).into(),
            has_icon: icon.is_some(),
            icon: icon.unwrap_or_default(),
            initials: art::initials(&p.title).into(),
            icon_from: from.into(),
            icon_to: to.into(),
            installed: installed.contains(&p.id),
            busy,
            pack: p.kind() == "modpack",
        }
    }

    /// Copies the state to the UI.
    pub fn refresh(&self) {
        let Some(ui) = self.ui() else { return };
        if self.follow_target() || self.follow_sheet() {
            return;
        }
        self.refreshes.set(self.refreshes.get() + 1);
        let lang = self.lang();
        let t = |k: &str| i18n::text(&lang, k);
        let st = ui.global::<ContentState>();
        let s = self.search.borrow();
        let f = &s.filters;
        let target = self.target.borrow().clone();
        st.set_edition(f.edition.as_str().into());
        st.set_show_editions(self.editions && target.is_none());
        let pills: Vec<PillItem> = Edition::ALL
            .iter()
            .map(|e| PillItem {
                value: e.as_str().into(),
                label: crate::create_instance::edition_name(&lang, e.as_str()).into(),
                count: -1,
            })
            .collect();
        // In place: a new model would drop the pill that has the focus.
        sync(&self.edition_items, pills);
        st.set_needs_key(f.edition == Edition::Bedrock && self.has_key.get() != Some(true));
        st.set_uses_mc(f.edition == Edition::Java);
        st.set_source(f.source.as_str().into());
        st.set_kind(f.kind.as_str().into());
        st.set_mc(f.mc.clone().unwrap_or_default().into());
        st.set_loader(f.loader.clone().unwrap_or_default().into());
        st.set_sort(f.sort.as_str().into());
        st.set_uses_loader(f.edition == Edition::Java && kind_uses_loader(&f.kind));
        let plain = self.unfiltered();
        st.set_has_filters(f.mc != plain.mc || f.query_loader() != plain.query_loader());
        st.set_search_hint(
            message(
                &lang,
                "contentSearchHint",
                &[("kind", &t(kind_plural_key(&f.kind)).to_lowercase())],
            )
            .into(),
        );
        // Version: «Cualquiera» ("Any"), the filter's if it is not in the list, and the releases.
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
            st.set_error_message(e.text(&lang).into());
            st.set_error_detail(e.detail.as_str().into());
        }
        st.set_total(s.total.min(i32::MAX as u32) as i32);
        st.set_has_more(s.has_more());

        // Destino.
        let record = self.target_record();
        st.set_has_target(record.is_some());
        if let Some(r) = &record {
            let world = target.as_ref().and_then(|tg| tg.world.as_deref());
            let option = |x: &Record| {
                let mut o = SelectOption {
                    lead_image: self.shell.instance_icon(&x.id, 20.0),
                    ..instance_option(&lang, x)
                };
                if let Some(w) = world.filter(|_| x.id == r.id) {
                    let w = message(&lang, "contentTargetWorld", &[("world", w)]);
                    o.subtitle = format!("{} · {w}", o.subtitle).into();
                }
                o
            };
            let mut options = vec![plain_option("", &t("contentNoInstance"))];
            // Only the ones that take what is being searched.
            let m = self.shell.model.borrow();
            options.extend(
                m.all
                    .iter()
                    .filter(|x| record_edition(x) == record_edition(r))
                    .filter(|x| takes(x, &f.kind))
                    .map(option),
            );
            drop(m);
            st.set_target_options(ModelRc::from(Rc::new(VecModel::from(options))));
            st.set_target_id(r.id.as_str().into());
            st.set_target_name(r.name.as_str().into());
            st.set_target_mods(loads_mods(r));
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
        // If the window scale changed, the icons are read again at their size.
        self.request_icons();
    }

    fn refresh_sheet(&self, ui: &MainWindow, lang: &str) {
        let st = ui.global::<ContentState>();
        let sheet = self.sheet.borrow();
        // The page can close by itself with one of its menus open.
        if st.get_sheet_open() && sheet.is_none() {
            ui.global::<SelectMenu>().invoke_close();
        }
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
        st.set_sheet_facts(project_facts(lang, p).into());
        st.set_sheet_categories(p.categories.join(" · ").into());
        st.set_sheet_versions_title(
            t(if s.edition == Edition::Bedrock {
                "versionsFiles"
            } else {
                "versionsCompatible"
            })
            .into(),
        );
        st.set_sheet_pack(pack);
        let m = self.shell.model.borrow();
        // One that is not in the list is not chosen: the dropdown would be blank.
        let chosen = s.instance.as_deref().and_then(|id| m.by_id(id));
        let chosen = chosen.filter(|r| takes(r, kind));
        let instance = chosen.map(|r| r.id.clone());
        let mut opts = vec![];
        if instance.is_none() {
            opts.push(plain_option("", &t("chooseInstance")));
        }
        // Only the instances of the project's edition that take it.
        opts.extend(
            m.all
                .iter()
                .filter(|r| record_edition(r) == s.edition && takes(r, kind))
                .map(|r| SelectOption {
                    lead_image: self.shell.instance_icon(&r.id, 20.0),
                    ..instance_option(lang, r)
                }),
        );
        let none_fits = opts.iter().all(|o| o.value.is_empty());
        st.set_sheet_instance_options(ModelRc::from(Rc::new(VecModel::from(opts))));
        st.set_sheet_instance(instance.unwrap_or_default().into());
        let used = chosen.map(|r| (r.mc.clone(), r.loader.clone()));
        let has_instance = used.is_some();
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
                .zip(world_labels(&worlds))
                .map(|((folder, _), label)| plain_option(folder, &label)),
        );
        st.set_sheet_world_options(ModelRc::from(Rc::new(VecModel::from(wopts))));
        st.set_sheet_world(s.world.clone().unwrap_or_default().into());
        let (state, versions) = match &s.versions {
            Load::Loading => (crate::LoadState::Loading, &[][..]),
            Load::Failed(f) => {
                st.set_sheet_error_message(f.text(lang).into());
                st.set_sheet_error_detail(f.detail.as_str().into());
                (crate::LoadState::Failed, &[][..])
            }
            Load::Ready(v) => (crate::LoadState::Ready, &v[..]),
        };
        // Modpacks are not installed into an instance.
        let installed = self.sheet_installed(s).filter(|_| !pack);
        let elsewhere = matches!(installed, Some((_, false)));
        let current = installed
            .as_ref()
            .filter(|(_, here)| *here)
            .and_then(|(x, _)| installed_version(versions, x));
        let offer = offered(versions, current).filter(|_| !elsewhere);
        st.set_sheet_up_to_date(current.is_some() && offer.is_none());
        // Without a button if there is something installed and nothing to change it to (yet). If
        // it is not in the list, it is not known whether the other one is newer.
        let change = if current.is_some() {
            "contentUpdateTo"
        } else {
            "contentChangeTo"
        };
        st.set_sheet_primary(
            match (&installed, offer) {
                (None, _) => t("installLatest"),
                (_, Some(v)) => message(lang, change, &[("version", &v.version_number)]),
                _ => String::new(),
            }
            .into(),
        );
        // Its row says it; the line is for when it is not in the list.
        st.set_sheet_installed(
            installed
                .as_ref()
                .filter(|_| current.is_none() && state != crate::LoadState::Loading)
                .map(|(x, _)| {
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
        let busy = self.sheet_busy(s);
        let can = !busy && (pack || (has_instance && world_ok && !elsewhere));
        st.set_sheet_state(state);
        st.set_sheet_count(if matches!(s.versions, Load::Ready(_)) {
            versions.len() as i32
        } else {
            -1
        });
        st.set_sheet_empty_text(
            match s.edition {
                Edition::Bedrock => t("versionsNoneBedrock"),
                _ if !has_instance && !pack && none_fits => t("noInstanceFits"),
                _ if !has_instance && !pack => t("chooseInstanceFirst"),
                Edition::Horizon => t("versionsNoneHorizon"),
                Edition::Java => t("versionsNoneCompatible"),
            }
            .into(),
        );
        // Bedrock: files that the author does not allow downloading from other apps. The notice
        // appears if an installation was denied or if none is left that can be downloaded.
        let all_blocked = !versions.is_empty() && versions.iter().all(Version::blocked);
        st.set_sheet_can_latest(
            !pack && !busy && has_instance && world_ok && !versions.is_empty() && !all_blocked,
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
        // An install that did not start in this page: which version it is is not known here.
        st.set_sheet_latest_busy(busy && s.installing.as_deref().unwrap_or_default().is_empty());
        let shown = meta_shown(
            versions,
            used.as_ref()
                .filter(|_| !pack)
                .map(|(mc, loader)| (mc.as_str(), loader.as_str())),
        );
        let rows: Vec<SheetVersion> = versions
            .iter()
            .map(|v| SheetVersion {
                id: v.id.as_str().into(),
                number: v.version_number.as_str().into(),
                release: v.release.as_str().into(),
                meta: version_meta(lang, v, shown).into(),
                busy: s.installing.as_deref() == Some(v.id.as_str()),
                enabled: can,
                blocked: s.edition == Edition::Bedrock && v.blocked(),
                installed: current.is_some_and(|c| c.id == v.id),
            })
            .collect();
        sync(&self.versions, rows);
    }

    fn refresh_modpack(&self, ui: &MainWindow, lang: &str) {
        let st = ui.global::<ContentState>();
        let m = self.modpack.borrow();
        st.set_modpack_open(m.open);
        st.set_modpack_running(if m.busy { m.label.as_str() } else { "" }.into());
        st.set_modpack_fixed(m.fixed.is_some());
        let installing = || message(lang, "modpackInstallingTitle", &[("name", &m.label)]);
        st.set_modpack_title(
            if m.busy {
                installing()
            } else if m.fixed.is_some() {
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
        let done_body = |d: &ModpackDone| {
            message(
                lang,
                "modpackDoneBody",
                &[
                    ("done", &d.files_downloaded.to_string()),
                    ("total", &d.files_total.to_string()),
                ],
            )
        };
        let (done, total) = self.modpack_progress.get().unwrap_or((0, 0));
        let progress = if total > 0 {
            (done as f32 / total as f32).min(1.0)
        } else {
            -1.0
        };
        // With every file down, the overrides and placing the instance are left.
        let status = match (done, total) {
            (_, 0) => i18n::text(lang, "modpackPreparing"),
            (done, total) if done < total => message(
                lang,
                "modpackInstalling",
                &[("done", &done.to_string()), ("total", &total.to_string())],
            ),
            _ => i18n::text(lang, "modpackFinishing"),
        };
        st.set_modpack_progress(progress);
        st.set_modpack_status(status.as_str().into());
        let hint = if m.refused {
            "modpackOneAtATime"
        } else {
            "modpackInstallingHint"
        };
        st.set_modpack_hint(i18n::text(lang, hint).into());
        st.set_modpack_has_error(m.error.is_some());
        if let Some(e) = &m.error {
            st.set_modpack_error_message(e.text(lang).into());
            st.set_modpack_error_detail(e.detail.as_str().into());
        }
        if let Some(d) = &m.done {
            st.set_modpack_instance(instance_badge(&d.instance));
            st.set_modpack_instance_line(
                version_line(lang, &d.instance.mc, &d.instance.loader).into(),
            );
            st.set_modpack_done_body(done_body(d).into());
            let mut warnings: Vec<slint::SharedString> = d
                .warnings
                .iter()
                .take(WARNINGS_SHOWN)
                .map(|w| format!("• {}", crate::core_notice::text(lang, w)).into())
                .collect();
            if let more @ 1.. = d.warnings.len().saturating_sub(WARNINGS_SHOWN) {
                warnings.push(format!("• {}", plural(lang, "modpackMoreWarnings", more)).into());
            }
            st.set_modpack_warnings(ModelRc::from(Rc::new(VecModel::from(warnings))));
        }

        // The notice, only with the dialog closed.
        let nt = ui.global::<Notices>();
        let warned = m.done.as_ref().map_or(0, |d| d.warnings.len());
        let (state, title, line) = if m.open {
            (ModpackNotice::None, String::new(), String::new())
        } else if m.busy {
            (ModpackNotice::Installing, installing(), status)
        } else if let Some(d) = &m.done {
            let title = message(lang, "modpackReady", &[("name", &d.instance.name)]);
            let line = match warned {
                0 => done_body(d),
                n => plural(lang, "modpackWarnings", n),
            };
            (ModpackNotice::Ready, title, line)
        } else if let Some(e) = &m.error {
            let title = message(lang, "modpackFailed", &[("name", &m.label)]);
            (ModpackNotice::Failed, title, e.text(lang))
        } else {
            (ModpackNotice::None, String::new(), String::new())
        };
        nt.set_modpack_title(title.into());
        nt.set_modpack_line(line.into());
        nt.set_modpack_progress(progress);
        nt.set_modpack_has_warnings(warned > 0);
        nt.set_modpack(state);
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
    fn a_modpack_shows_its_typed_name_its_title_or_its_file() {
        for (name, title, source, want) in [
            (" Mío ", "Fo", "/tmp/a.mrpack", "Mío"),
            ("  ", "Fo", "/tmp/a.mrpack", "Fo"),
            ("", "", "/tmp/a b.mrpack", "a b"),
            ("", "", "C:\\x\\Pack.zip", "Pack"),
            ("", "", "https://x.net/p.mrpack?t=1", "p"),
            ("", "", "/tmp/¿Qué? #2.zip", "¿Qué? #2"),
            ("", "", "/tmp/.zip", "/tmp/.zip"),
        ] {
            assert_eq!(pack_label(name, title, source), want, "{source}");
        }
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
            file_name: None,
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
        // The filter changes before it arrives: the old response is ignored.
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
        // Next page, without repeating ids.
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
        // Same filters: it does not search again.
        assert_eq!(s.set_filters(s.filters.clone()), None);
    }

    /// The page of filters that are gone is not taken, and the next visit asks for the new ones.
    #[test]
    fn filtros_nuevos_con_la_pagina_fuera_de_la_vista() {
        let mut s = Search::default();
        let old = s.ensure_loaded().unwrap();
        s.rest(Filters {
            kind: "shader".into(),
            ..Default::default()
        });
        assert!(!s.loading && !s.started);
        let page = Page {
            items: vec![p("viejo")],
            total: 1,
        };
        assert!(!s.page(old, Ok(page)));
        assert!(s.items.is_empty());
        assert!(s.ensure_loaded().is_some_and(|g| g > old));
        assert_eq!(s.filters.kind, "shader");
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

    /// Fixed seed and no persistence, so CI is deterministic.
    fn config(cases: u32) -> proptest::test_runner::Config {
        proptest::test_runner::Config {
            cases,
            rng_seed: proptest::test_runner::RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Default::default()
        }
    }

    /// What can happen to the search: the user and the core's responses, which arrive in any
    /// order.
    #[derive(Debug, Clone)]
    enum Op {
        /// Switches to filters n (2 possible).
        Filtros(u8),
        Recargar,
        Abrir,
        Bajar,
        /// «Reintentar» ("Retry") in the footer.
        Pie,
        /// Answers open request n (modulo the open ones).
        Responde(usize, Option<(Vec<u8>, u32)>),
    }

    fn ops() -> impl Strategy<Value = Vec<Op>> {
        let op = prop_oneof![
            (0u8..2).prop_map(Op::Filtros),
            Just(Op::Recargar),
            Just(Op::Abrir),
            Just(Op::Bajar),
            Just(Op::Pie),
            // Few ids so that they repeat (also within a page).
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

        /// Content search, with responses in any order: no repeated ids, only with what belongs
        /// to the current search, no spinner too many or too few, and the footer's «Reintentar»
        /// ("Retry") always requests the page that failed.
        #[test]
        fn la_busqueda_queda_coherente(ops in ops()) {
            let mut s = Search::default();
            // Unanswered requests: (generation, from).
            let mut abiertas: Vec<(u64, u32)> = Vec::new();
            // Ids that the current search answered.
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

    /// What the footer's «Reintentar» ("Retry") button of the list does.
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
        // When normalizing, Horizon keeps its instance and its type; the others carry no instance.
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
            file_name: None,
            file_url: None,
            file_sha1: None,
            file_size: 1_200_000,
        };
        assert_eq!(
            version_meta("es", &v, (true, true)),
            "1.21.4  ·  Fabric  ·  7 oct 2026  ·  1,1 MB"
        );
        assert_eq!(
            version_meta("es", &v, (false, false)),
            "7 oct 2026  ·  1,1 MB"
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
            version_meta("en", &many, (true, true)),
            "1.20 – 1.21  ·  Fabric  ·  Oct 7, 2026"
        );
    }

    fn ver(id: &str, release: &str, date: &str) -> Version {
        Version {
            id: id.into(),
            version_number: format!("n-{id}"),
            mc_versions: vec!["1.21.4".into()],
            loaders: vec!["fabric".into()],
            release: release.into(),
            date_published: date.into(),
            file_name: Some(format!("mod-{id}.jar")),
            file_url: None,
            file_sha1: None,
            file_size: 0,
        }
    }

    fn put(id: Option<&str>, number: Option<&str>, file: &str) -> Installed {
        Installed {
            project_id: Some("p".into()),
            version_id: id.map(Into::into),
            version_number: number.map(Into::into),
            kind: "mod".into(),
            file: file.into(),
        }
    }

    #[test]
    fn version_instalada_por_id_numero_o_archivo() {
        let list = [
            ver("c", "release", "2026-03-01"),
            ver("b", "release", "2026-02-01"),
            ver("a", "release", "2026-01-01"),
        ];
        let which = |x: Installed| installed_version(&list, &x).map(|v| v.id.as_str());
        assert_eq!(which(put(None, Some("n-b"), "otro.jar")), Some("b"));
        assert_eq!(which(put(None, Some("b+mc1.21.4"), "mod-b.jar")), Some("b"));
        assert_eq!(which(put(None, None, "Mi mundo/mod-a.jar")), Some("a"));
        assert_eq!(which(put(None, Some("9"), "x.jar")), None);
        // The id decides: two versions can share the number, and the installed one may no
        // longer be in the list (the instance changed Minecraft version).
        assert_eq!(which(put(Some("a"), Some("n-b"), "mod-b.jar")), Some("a"));
        assert_eq!(which(put(Some("z"), Some("n-b"), "mod-b.jar")), None);
    }

    #[test]
    fn un_datapack_instalado_es_de_su_mundo() {
        let pack = |file: &str| Installed {
            kind: "datapack".into(),
            ..put(None, None, file)
        };
        let mut list = vec![pack("Uno/d.zip"), pack("Dos/d.zip")];
        let file = |list: &[Installed], kind, world| {
            installed_project(list, "p", kind, world).map(|(x, here)| (x.file.clone(), here))
        };
        let uno = |here| Some(("Uno/d.zip".to_owned(), here));
        assert_eq!(
            file(&list, "datapack", Some("Dos")),
            Some(("Dos/d.zip".into(), true))
        );
        assert_eq!(file(&list, "datapack", Some("Tres")), None);
        assert_eq!(file(&list, "datapack", None), uno(false));
        // The mod of the same project never replaces the datapack.
        assert_eq!(file(&list, "mod", None), uno(false));
        list.push(put(None, None, "d.jar"));
        assert_eq!(file(&list, "mod", None), Some(("d.jar".into(), true)));
        assert_eq!(installed_project(&list, "q", "mod", None), None);
    }

    #[test]
    fn lo_que_ofrece_el_boton_principal() {
        let list = [
            ver("beta2", "beta", "2026-04-01"),
            ver("r2", "release", "2026-03-01"),
            ver("beta1", "beta", "2026-02-01"),
            ver("r1", "release", "2026-01-01"),
        ];
        let with = |i: Option<usize>| offered(&list, i.map(|i| &list[i])).map(|v| v.id.as_str());
        assert_eq!(
            with(None),
            Some("r2"),
            "como el núcleo: estable antes que beta"
        );
        assert_eq!(with(Some(3)), Some("r2"));
        assert_eq!(
            with(Some(1)),
            None,
            "la beta más nueva no se ofrece a una estable"
        );
        assert_eq!(with(Some(2)), Some("r2"));
        assert_eq!(with(Some(0)), None, "nunca una más vieja");
        assert_eq!(offered(&[], None), None);
        // Without dates (or with the same one), the list goes from newest to oldest.
        let same = [ver("n", "release", ""), ver("v", "release", "")];
        assert_eq!(offered(&same, None), Some(&same[0]));
        assert_eq!(offered(&same, Some(&same[1])), Some(&same[0]));
        assert_eq!(offered(&same, Some(&same[0])), None);
    }

    #[test]
    fn minecraft_y_loader_solo_si_dicen_algo() {
        let list = [ver("b", "release", ""), ver("a", "release", "")];
        let shown = |l: &[Version], mc, loader| meta_shown(l, Some((mc, loader)));
        assert_eq!(shown(&list, "1.21.4", "fabric"), (false, false));
        assert_eq!(shown(&list, "1.21.4", "quilt"), (false, true));
        assert_eq!(meta_shown(&list, None), (true, true), "sin destino");
        let mut mixed = list.clone();
        mixed[1].mc_versions.push("1.21.5".into());
        assert_eq!(shown(&mixed, "1.21.4", "fabric"), (true, false));
    }

    #[test]
    fn datos_de_una_tarjeta() {
        let p = |source: &str, downloads, follows, categories: &[&str]| Project {
            source: source.into(),
            downloads,
            follows,
            categories: categories.iter().map(|c| (*c).to_owned()).collect(),
            ..crate::fixtures::sample_projects().remove(0)
        };
        let three = ["optimización", "utilidad", "biblioteca"];
        assert_eq!(
            card_meta("es", &p("modrinth", 98_400_000, 1_090_000, &three)),
            "98,4\u{a0}M descargas · 1,09\u{a0}M seguidores · optimización, utilidad"
        );
        // What those two give in the same field are thumbs up and stars.
        for source in ["curseforge", "horizon"] {
            let p = p(source, 2_400_000, 900, &["addon"]);
            assert_eq!(card_meta("en", &p), "2.4M downloads · addon");
            assert!(!project_facts("en", &p).contains("follower"), "{source}");
        }
        assert_eq!(card_meta("es", &p("modrinth", 0, 0, &[])), "");
    }

    #[test]
    fn textos_con_plural() {
        let out = Outcome {
            new_dependencies: 2,
            ..Default::default()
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
            ..Default::default()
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
                skipped: 1,
                ..Default::default()
            },
        );
        assert!(error);
        assert_eq!(
            text,
            "Sodium instalado en Survival, pero 1 mod falta, está desactivado o no es compatible"
        );
        let two = Outcome {
            skipped: 2,
            ..Default::default()
        };
        assert_eq!(
            install_toast("en", "Sodium", "Survival", &two).0,
            "Sodium installed in Survival, but 2 mods are missing, disabled or not compatible"
        );
        let changed = Outcome {
            updated_to: Some("0.6.14".into()),
            ..Default::default()
        };
        assert_eq!(
            install_toast("es", "Sodium", "Survival", &changed),
            ("Sodium actualizado a 0.6.14 en Survival".into(), false)
        );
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
