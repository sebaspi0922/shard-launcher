//! Content tab of the instance detail (content_tab.dart and the content part of
//! instance_data.dart): list of mods, resource packs and shaders with filter by type and
//! text, Modrinth/CurseForge icons, updates (one or all), identifying unknown files,
//! enable/disable and remove.
//!
//! `InstContent` runs on the UI thread and copies the state to `InstContentState`. The work
//! with the core is done by a [`ContentActions`] ([`CoreContent`] in the app,
//! `fixtures::Recorder` in the tests) which delivers the results with [`post`].

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use lcore::instance::{Instance, LoaderKind};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::backend::Backend;
use crate::controller::{Controller, fill, sync};
use crate::errors::Failure;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::{ContentRow, InstContentState, InstanceTab, LoadState, MainWindow, PillItem, i18n};

/// Unambiguous identifier of a file (`type/file`), the one that `set_content_enabled`,
/// `remove_content` and `update_content` accept.
pub fn key(kind: &str, file: &str) -> String {
    format!("{kind}/{file}")
}

/// An installed file (the bridge's `InstalledContentView`, what the tab uses).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: String,
    /// Name without `.disabled`.
    pub file: String,
    pub enabled: bool,
    /// `modrinth`, `curseforge`, `horizon` o `unknown`.
    pub source: String,
    pub project_name: Option<String>,
    pub version_number: Option<String>,
    pub size: u64,
    pub is_dir: bool,
}

impl Item {
    pub fn from_core(c: &lcore::content::InstalledContent) -> Self {
        Self {
            kind: c.kind.as_str().into(),
            file: c.file.clone(),
            enabled: c.enabled,
            source: c.source.clone(),
            project_name: c.project_name.clone(),
            version_number: c.version_number.clone(),
            size: c.size,
            is_dir: c.is_dir,
        }
    }

    pub fn key(&self) -> String {
        key(&self.kind, &self.file)
    }

    /// What is shown as the title: the project or, if it is not known, the file.
    pub fn name(&self) -> &str {
        self.project_name.as_deref().unwrap_or(&self.file)
    }
}

/// New version of a file (`ContentUpdateView`).
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub kind: String,
    pub file: String,
    pub project_name: Option<String>,
    pub latest: String,
}

impl Update {
    pub fn key(&self) -> String {
        key(&self.kind, &self.file)
    }
}

/// Filter by type (`_Filter`), in the order of the pills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Mod,
    ResourcePack,
    Shader,
}

impl Filter {
    pub const ALL: [Filter; 4] = [
        Filter::All,
        Filter::Mod,
        Filter::ResourcePack,
        Filter::Shader,
    ];

    /// What its pill is called in the UI.
    pub fn value(self) -> &'static str {
        self.kind().unwrap_or("all")
    }

    pub fn from_value(v: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|f| f.value() == v)
            .unwrap_or_default()
    }

    /// Type it lets through (`None` = all).
    pub fn kind(self) -> Option<&'static str> {
        match self {
            Filter::All => None,
            Filter::Mod => Some("mod"),
            Filter::ResourcePack => Some("resourcepack"),
            Filter::Shader => Some("shader"),
        }
    }

    /// What is searched with «Añadir» ("Add") (`_add`): with «Todo» ("All"), mods.
    pub fn add_kind(self) -> &'static str {
        self.kind().unwrap_or("mod")
    }
}

/// What the tab lists: everything except datapacks (they go in Worlds).
pub fn listed(items: &[Item]) -> impl Iterator<Item = &Item> {
    items.iter().filter(|c| c.kind != "datapack")
}

/// How many there are of each filter, in the order of [`Filter::ALL`].
pub fn counts(items: &[Item]) -> [i32; 4] {
    Filter::ALL.map(|f| {
        listed(items)
            .filter(|c| f.kind().is_none_or(|k| c.kind == k))
            .count() as i32
    })
}

/// `_matches`: the filter's type and text in "project file", case-insensitive.
pub fn matches(c: &Item, filter: Filter, query: &str) -> bool {
    if c.kind == "datapack" || filter.kind().is_some_and(|k| c.kind != k) {
        return false;
    }
    let q = query.trim().to_lowercase();
    q.is_empty()
        || format!("{} {}", c.project_name.as_deref().unwrap_or(""), c.file)
            .to_lowercase()
            .contains(&q)
}

/// Its origin is unknown and «Identificar» ("Identify") can look for it on Modrinth and
/// CurseForge: a Horizon `.hmod` or `.hshader` is not there, and the core skips folders.
fn identifiable(c: &Item) -> bool {
    c.source == "unknown"
        && !c.is_dir
        && !c.file.ends_with(".hmod")
        && !c.file.ends_with(".hshader")
}

/// Files that «Identificar» would try to recognize.
pub fn unknown(items: &[Item]) -> usize {
    listed(items).filter(|c| identifiable(c)).count()
}

/// The core asks for new versions of this one: neither CurseForge, nor an unknown origin, nor
/// folders (`updates_for`).
fn checked(c: &Item) -> bool {
    matches!(c.source.as_str(), "modrinth" | "horizon") && !c.is_dir
}

/// What the status line says when there is nothing to update (ARB key); `None` = there is, or
/// the list has not arrived. CurseForge files are not checked, so with one of them it names where
/// it looked; and with none that is checked, it does not give a result.
fn status_key(updates: usize, loading: bool, failed: bool, items: &[Item]) -> Option<&'static str> {
    if updates > 0 {
        return None;
    }
    Some(if loading {
        "contentCheckingUpdates"
    } else if failed {
        "contentUpdatesFailed"
    } else if listed(items).next().is_none() {
        return None;
    } else if !listed(items).any(checked) {
        "contentNotChecked"
    } else if listed(items).any(|c| c.source == "curseforge") {
        "contentNoUpdatesModrinth"
    } else {
        "contentNoUpdates"
    })
}

/// Where most files of the instance come from: a row only says its source when it is another.
/// From every file, not from what the filter leaves, so that filtering does not change a row.
pub fn usual_source(items: &[Item]) -> &'static str {
    // `max_by_key` keeps the last one on a tie: Modrinth first, then CurseForge.
    ["horizon", "curseforge", "modrinth"]
        .into_iter()
        .max_by_key(|s| listed(items).filter(|c| c.source == *s).count())
        .unwrap_or("modrinth")
}

/// Second line of the row: version, size (if it is not a folder) and the source if it is not
/// the `usual` one. What «Identificar» can solve goes apart, in amber (`ContentRow::unknown`).
pub fn details(lang: &str, c: &Item, usual: &str) -> String {
    let mut parts: Vec<String> = c.version_number.iter().cloned().collect();
    if !c.is_dir {
        parts.push(i18n::format_bytes(lang, c.size));
    }
    if c.source == "unknown" {
        if !identifiable(c) {
            parts.push(i18n::text(lang, "sourceUnknown"));
        }
    } else if c.source != usual {
        parts.push(crate::content::source_name(lang, &c.source));
    }
    parts.join(" · ")
}

/// `latest` as the update button says it: without its build metadata (`+mc1.21.4`) when the
/// installed version has the same. A `-beta` always shows.
pub fn short_version<'a>(current: Option<&str>, latest: &'a str) -> &'a str {
    let build = |v: &str| v.split_once('+').map(|(_, b)| b.to_owned());
    match latest.split_once('+') {
        Some((short, b)) if current.and_then(build).as_deref() == Some(b) => short,
        _ => latest,
    }
}

/// Text of an ARB key with a plural (`{n, plural, =1{…} other{…}}`) for `n`, with the
/// variable substituted. Spanish and English: "one" only for 1.
pub fn plural(lang: &str, key: &str, n: usize) -> String {
    let msg = i18n::text(lang, key);
    let form = match crate::arb::convert(&msg, &[])
        .ok()
        .and_then(|v| v.into_iter().next())
    {
        Some((_, crate::arb::Msg::Plural { one, other })) => {
            if n == 1 {
                one
            } else {
                other
            }
        }
        Some((_, crate::arb::Msg::Simple(s))) => s,
        None => msg,
    };
    form.replace("{n}", &n.to_string())
}

/// Width the icons are decoded at (ProjectIcon's `cacheWidth`: 40 on screen × 2).
pub const ICON_PX: u32 = 80;

/// Project icon of `width`×`width` px, in RGBA. If it is not square it is cropped to the
/// central square (like `BoxFit.cover`, which is how it is painted): the height does not
/// depend on how elongated the image is. `None` if it would exceed
/// [`MAX_DECODED`](crate::media::MAX_DECODED).
pub fn decode_icon(bytes: &[u8], width: u32) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let img = crate::media::decode_rgba(bytes)?;
    let side = img.width().min(img.height());
    let square = image::imageops::crop_imm(
        &img,
        (img.width() - side) / 2,
        (img.height() - side) / 2,
        side,
        side,
    )
    .to_image();
    let img = image::imageops::resize(&square, width, width, image::imageops::FilterType::Triangle);
    Some(SharedPixelBuffer::clone_from_slice(
        img.as_raw(),
        img.width(),
        img.height(),
    ))
}

/// [`decode_icon`] in tokio's blocking thread pool: a large icon does not occupy one of the
/// few async workers, which serve the rest of the requests.
pub async fn decode_icon_blocking(
    bytes: Vec<u8>,
    width: u32,
) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    tokio::task::spawn_blocking(move || decode_icon(&bytes, width))
        .await
        .ok()
        .flatten()
}

/// What the tab requests outside the UI. Each result returns to the controller with the
/// same instance `id`.
pub trait ContentActions {
    /// List → [`InstContent::listed_seq`] with the same `seq`.
    fn list(&self, id: &str, seq: u64);
    /// Iconos (mejor esfuerzo) → [`InstContent::icons_loaded`].
    fn icons(&self, id: &str);
    /// Imagen de un icono → [`InstContent::icon_loaded`].
    fn icon_image(&self, url: &str);
    /// Versiones nuevas → [`InstContent::updates_loaded_seq`] with the same `seq`.
    fn check_updates(&self, id: &str, seq: u64);
    /// → [`InstContent::enabled_set`].
    fn set_enabled(&self, id: &str, key: &str, enabled: bool);
    /// → [`InstContent::removed`].
    fn remove(&self, id: &str, key: &str, name: &str);
    /// → [`InstContent::updated`].
    fn update(&self, id: &str, key: &str, name: &str);
    /// One after another → [`InstContent::updated_all`] or [`InstContent::update_all_failed`].
    fn update_all(&self, id: &str, keys: &[String]);
    /// → [`InstContent::identified`].
    fn identify(&self, id: &str);
    /// «Añadir» ("Add"): the Content screen for the chosen instance and type
    /// (`/content?instance=&kind=`).
    fn browse(&self, id: &str, kind: &str);
    /// «Añadir archivo» ("Add file") (Horizon instances): chooses `.zip`/`.hshader` and copies
    /// them; `kind` = the filter's (`None` = by extension) → [`InstContent::files_added`].
    fn add_files(&self, _id: &str, _kind: Option<&str>, _filter_label: &str) {}
}

thread_local! {
    static CONTENT: RefCell<Option<Rc<InstContent>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the tab's controller.
pub fn post(f: impl FnOnce(&InstContent) + Send + 'static) {
    crate::slot::post_to(&CONTENT, move |x| f(x));
}

/// `f` with the controller, already on the UI thread (if it exists).
pub fn with(f: impl FnOnce(&InstContent)) {
    crate::slot::with_slot(&CONTENT, |x| f(x));
}

/// Estado de la lista.
#[derive(Clone, Debug, PartialEq)]
enum Load {
    Loading,
    Ready,
    Failed(Failure),
}

pub struct InstContent {
    ui: slint::Weak<MainWindow>,
    ctl: Rc<Controller>,
    actions: Box<dyn ContentActions>,
    /// Instance whose Content tab is shown (`None` = another tab).
    id: RefCell<Option<String>>,
    items: RefCell<Vec<Item>>,
    load: RefCell<Load>,
    /// Icon URL by `key`.
    icons: RefCell<HashMap<String, String>>,
    /// Image by URL (`None` = requested: the type's icon). One that failed is not here, so that
    /// it is asked for again with the next list of icons.
    images: RefCell<HashMap<String, Option<Image>>>,
    /// URLs of the ones that failed: the `loaded` stamp does not wait for their new try.
    failed_images: RefCell<HashSet<String>>,
    /// Instance that `images` belong to: when another is shown they are dropped.
    images_of: RefCell<Option<String>>,
    /// The icon list arrived and the `loaded` stamp is missing (see `stamp_loaded`).
    loaded_due: Cell<bool>,
    updates: RefCell<Vec<Update>>,
    /// Instance, Minecraft and loader of the last detail that arrived: `updates` are for them.
    game: RefCell<Option<(String, String, LoaderKind)>>,
    updates_loading: Cell<bool>,
    /// Number of the last check for updates: responses to others are ignored.
    updates_seq: Cell<u64>,
    /// The last check for updates failed.
    updates_failed: Cell<bool>,
    filter: Cell<Filter>,
    query: RefCell<String>,
    /// Number of the last list requested: responses to others are ignored.
    list_seq: Cell<u64>,
    /// The last list requested has not answered yet.
    list_pending: Cell<bool>,
    /// State changes in flight, per (instance, file): the latest thing the user wants. A file
    /// does not have two at once, so the core sees them in the order of the clicks.
    toggles: RefCell<HashMap<(String, String), bool>>,
    /// Files being updated one by one, per (instance, file). Like `updating_all`, it outlives the
    /// tab: only the result ends it.
    updating: RefCell<HashSet<(String, String)>>,
    /// Instances with «Actualizar todo» ("Update all") running.
    updating_all: RefCell<HashSet<String>>,
    /// Instances whose unknown files are being identified. It outlives the tab too.
    identifying: RefCell<HashSet<String>>,
    /// Times the whole view was rebuilt (`refresh`). Only for benches and tests.
    refreshes: Cell<u64>,
    rows: Rc<VecModel<ContentRow>>,
    filters: Rc<VecModel<PillItem>>,
}

impl InstContent {
    pub fn new(
        ui: &MainWindow,
        detail: &InstanceDetail,
        actions: Box<dyn ContentActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            ctl: detail.controller().clone(),
            actions,
            id: RefCell::default(),
            items: RefCell::default(),
            load: RefCell::new(Load::Loading),
            icons: RefCell::default(),
            images: RefCell::default(),
            failed_images: RefCell::default(),
            images_of: RefCell::default(),
            loaded_due: Cell::new(false),
            updates: RefCell::default(),
            game: RefCell::default(),
            updates_loading: Cell::new(false),
            updates_seq: Cell::new(0),
            updates_failed: Cell::new(false),
            filter: Cell::new(Filter::All),
            query: RefCell::default(),
            list_seq: Cell::new(0),
            list_pending: Cell::new(false),
            toggles: RefCell::default(),
            updating: RefCell::default(),
            updating_all: RefCell::default(),
            identifying: RefCell::default(),
            refreshes: Cell::new(0),
            rows: Rc::new(VecModel::default()),
            filters: Rc::new(VecModel::default()),
        });
        CONTENT.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<InstContentState>();
        st.set_rows(ModelRc::from(me.rows.clone()));
        st.set_filters(ModelRc::from(me.filters.clone()));
        on!(me, st, on_select_filter, |c, f| {
            c.filter.set(Filter::from_value(&f));
            c.refresh();
        });
        on!(me, st, on_query, |c, q| {
            *c.query.borrow_mut() = q.to_string();
            c.refresh();
        });
        on!(me, st, on_refresh, |c| c.check_updates());
        on!(me, st, on_add, |c| {
            if let Some(id) = c.id() {
                c.actions.browse(&id, c.filter.get().add_kind());
            }
        });
        on!(me, st, on_add_file, |c| {
            if let Some(id) = c.id() {
                // The dialog offers packs and shaders, never mods: with that filter, as with all.
                let kind = c.filter.get().kind().filter(|k| *k != "mod");
                c.actions
                    .add_files(&id, kind, &i18n::text(&c.lang(), "contentAddFileFilter"));
            }
        });
        on!(me, st, on_update_all, |c| c.update_all());
        on!(me, st, on_identify, |c| c.identify());
        on!(me, st, on_set_enabled, |c, k, v| c.set_enabled(&k, v));
        on!(me, st, on_update, |c, k| c.update(&k));
        on!(me, st, on_remove, |c, k| c.remove(&k));
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            let Some(c) = weak.upgrade() else { return };
            match e {
                // Bedrock has its own tab (`bedrock_content`).
                DetailEvent::Shown {
                    id,
                    tab: InstanceTab::Content,
                } if c.ctl.loader_of(id).as_deref() != Some("bedrock") => c.show(id),
                DetailEvent::Shown { .. } | DetailEvent::Closed => *c.id.borrow_mut() = None,
                DetailEvent::Loaded(d) => c.detail_loaded(&d.instance),
                _ => {}
            }
        });
        me
    }

    /// Instance whose tab is shown.
    pub fn id(&self) -> Option<String> {
        self.id.borrow().clone()
    }

    /// What is in the list (unfiltered).
    pub fn items(&self) -> Vec<Item> {
        self.items.borrow().clone()
    }

    /// Times the whole view has been rebuilt (benches and tests).
    pub fn refresh_count(&self) -> u64 {
        self.refreshes.get()
    }

    /// Pixel bytes of the stored images. It is `pub` only for the integration tests, which do
    /// not see `cfg(test)`.
    #[doc(hidden)]
    pub fn images_bytes(&self) -> usize {
        let px = |m: &Image| m.size().width as usize * m.size().height as usize * 4;
        self.images.borrow().values().flatten().map(px).sum()
    }

    fn lang(&self) -> String {
        self.ctl.lang()
    }

    fn is_current(&self, id: &str) -> bool {
        self.id.borrow().as_deref() == Some(id)
    }

    /// The tab of `id` is shown: like Flutter (new state and data requested again), without a
    /// filter and with the list loading.
    fn show(&self, id: &str) {
        *self.id.borrow_mut() = Some(id.to_owned());
        self.items.borrow_mut().clear();
        *self.load.borrow_mut() = Load::Loading;
        self.icons.borrow_mut().clear();
        if self.images_of.borrow().as_deref() != Some(id) {
            self.images.borrow_mut().clear();
            self.failed_images.borrow_mut().clear();
            *self.images_of.borrow_mut() = Some(id.to_owned());
        }
        self.loaded_due.set(false);
        self.updates.borrow_mut().clear();
        self.updates_failed.set(false);
        self.filter.set(Filter::All);
        self.query.borrow_mut().clear();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<InstContentState>().set_remove_key("".into());
        }
        self.request_list(id);
        self.check_updates();
    }

    /// Requests the list again. Only the last requested response counts: an earlier one,
    /// which may have read the disk before some change, is discarded.
    fn request_list(&self, id: &str) {
        let seq = self.list_seq.get() + 1;
        self.list_seq.set(seq);
        self.list_pending.set(true);
        self.actions.list(id, seq);
    }

    /// Refresh button: new versions and icons.
    fn check_updates(&self) {
        let Some(id) = self.id() else { return };
        let seq = self.updates_seq.get() + 1;
        self.updates_seq.set(seq);
        self.updates_loading.set(true);
        self.actions.check_updates(&id, seq);
        self.actions.icons(&id);
        self.refresh();
    }

    /// With another Minecraft or loader («Cambiar versión», "Change version"), what is new is
    /// not the same: it is looked for again.
    fn detail_loaded(&self, i: &Instance) {
        let now = (i.id.clone(), i.game.mc.clone(), i.game.loader);
        let before = self.game.replace(Some(now.clone()));
        if self.is_current(&i.id) && before.is_some_and(|b| b.0 == now.0 && b != now) {
            self.updates.borrow_mut().clear();
            self.check_updates();
        }
    }

    /// After updating or identifying: everything again (list, versions, icons), without going
    /// back to the loading state.
    fn reload_all(&self, id: &str) {
        self.request_list(id);
        self.check_updates();
    }

    /// An install from Explore into `id` ended.
    pub(crate) fn changed_outside(&self, id: &str) {
        if self.is_current(id) {
            self.reload_all(id);
        }
    }

    fn toast_error(&self, f: &Failure) {
        self.ctl.toast(&f.message, true);
    }

    // --- Resultados -------------------------------------------------------

    /// Response to the last list requested. Only for tests and fixtures (they are other crates
    /// and do not see `#[cfg(test)]`): the core uses [`Self::listed_seq`], with the `seq` of
    /// its request.
    pub fn listed(&self, id: &str, result: Result<Vec<Item>, Failure>) {
        self.listed_seq(id, self.list_seq.get(), result);
    }

    /// Result of [`ContentActions::list`]. If it is not from the last request, it is
    /// discarded: it may carry the disk from before a later change.
    pub fn listed_seq(&self, id: &str, seq: u64, result: Result<Vec<Item>, Failure>) {
        if seq != self.list_seq.get() {
            return;
        }
        self.list_pending.set(false);
        if !self.is_current(id) {
            return;
        }
        crate::stamp!(
            "listed",
            "tab=contenido n={}",
            result.as_ref().map_or(0, Vec::len)
        );
        match result {
            Ok(list) => {
                *self.items.borrow_mut() = list;
                *self.load.borrow_mut() = Load::Ready;
            }
            Err(f) => {
                tracing::warn!(id, error = %f.detail, "no se pudo leer el contenido");
                self.items.borrow_mut().clear();
                *self.load.borrow_mut() = Load::Failed(f);
            }
        }
        self.refresh();
    }

    /// Result of [`ContentActions::icons`]: `(key, url)`. Without network there are no icons
    /// and the type's one is shown.
    pub fn icons_loaded(&self, id: &str, icons: Vec<(String, String)>) {
        if !self.is_current(id) {
            return;
        }
        for (_, url) in &icons {
            if !self.images.borrow().contains_key(url) {
                self.images.borrow_mut().insert(url.clone(), None);
                self.actions.icon_image(url);
            }
        }
        crate::stamp!("icons_list", "tab=contenido n={}", icons.len());
        *self.icons.borrow_mut() = icons.into_iter().collect();
        self.refresh();
        if crate::timing::enabled() {
            self.loaded_due.set(true);
            self.stamp_loaded();
        }
    }

    /// `loaded` stamp: the icon list already arrived and every image has responded once (right
    /// away if there was nothing to request).
    fn stamp_loaded(&self) {
        let failed = self.failed_images.borrow();
        let responded =
            |(url, image): (&String, &Option<Image>)| image.is_some() || failed.contains(url);
        if self.loaded_due.get() && self.images.borrow().iter().all(responded) {
            self.loaded_due.set(false);
            crate::stamp!("loaded", "tab=contenido n={}", self.icons.borrow().len());
        }
    }

    /// Resultado de [`ContentActions::icon_image`].
    pub fn icon_loaded(&self, url: &str, px: Option<SharedPixelBuffer<Rgba8Pixel>>) {
        // Only the ones of this instance: one that arrives late from another does not count.
        if !self.images.borrow().contains_key(url)
            && !self.icons.borrow().values().any(|u| u == url)
        {
            return;
        }
        // The same icon can have two requests on their way (the instance was left and opened
        // again): the one that fails does not take away the image of the other.
        if let Some(image) = px.map(Image::from_rgba8) {
            self.images
                .borrow_mut()
                .insert(url.to_owned(), Some(image.clone()));
            self.paint_icon(url, image);
        } else {
            self.images
                .borrow_mut()
                .retain(|u, image| u != url || image.is_some());
            self.failed_images.borrow_mut().insert(url.to_owned());
        }
        if crate::timing::enabled() {
            self.stamp_loaded();
        }
    }

    /// Puts the image of `url` in the visible rows that use it. An icon only changes that: it
    /// is not necessary to rebuild the whole list for each one (with 150 files, 150 arrive in
    /// a row).
    fn paint_icon(&self, url: &str, image: Image) {
        let icons = self.icons.borrow();
        for i in 0..self.rows.row_count() {
            let Some(mut row) = self.rows.row_data(i) else {
                continue;
            };
            if icons.get(row.key.as_str()).is_some_and(|u| u == url) {
                row.has_icon = true;
                row.icon = image.clone();
                self.rows.set_row_data(i, row);
            }
        }
    }

    /// Response to the last check for updates. Only for tests and fixtures, like
    /// [`Self::listed`].
    pub fn updates_loaded(&self, id: &str, result: Result<Vec<Update>, Failure>) {
        self.updates_loaded_seq(id, self.updates_seq.get(), result);
    }

    /// Result of [`ContentActions::check_updates`] (an error is said in the status line). If it
    /// is not from the last check, it is discarded: it may be about the files from before.
    pub fn updates_loaded_seq(&self, id: &str, seq: u64, result: Result<Vec<Update>, Failure>) {
        if seq != self.updates_seq.get() || !self.is_current(id) {
            return;
        }
        self.updates_loading.set(false);
        self.updates_failed.set(result.is_err());
        *self.updates.borrow_mut() = result.unwrap_or_else(|f| {
            tracing::warn!(id, error = %f.detail, "no se pudieron buscar actualizaciones");
            Vec::new()
        });
        self.refresh();
    }

    /// Result of [`ContentActions::set_enabled`]: if it fails, a notice is shown and the disk
    /// is read again (the core renames and then writes the index: it can fail with the file
    /// already changed); if it succeeds, what was requested stays even if a list read earlier
    /// has overwritten it.
    pub fn enabled_set(&self, id: &str, key: &str, enabled: bool, result: Result<(), Failure>) {
        let slot = (id.to_owned(), key.to_owned());
        let want = self.toggles.borrow_mut().remove(&slot);
        if let Err(f) = result {
            if self.is_current(id) {
                // Until the list arrives, the most likely thing: nothing changed.
                self.patch_enabled(key, !enabled);
                self.request_list(id);
            }
            self.toast_error(&f);
            return;
        }
        // Meanwhile the user changed it again: now that is what is requested.
        if let Some(w) = want.filter(|w| *w != enabled) {
            self.toggles.borrow_mut().insert(slot, w);
            self.actions.set_enabled(id, key, w);
            return;
        }
        if !self.is_current(id) {
            return;
        }
        self.patch_enabled(key, enabled);
        // A list in flight could have read the disk before the change. Horizon: enabling a shader
        // turns off the one that was chosen.
        if self.list_pending.get() || (self.is_horizon(id) && key.starts_with("shader/")) {
            self.request_list(id);
        }
    }

    /// La instancia es Horizon.
    fn is_horizon(&self, id: &str) -> bool {
        self.ctl.loader_of(id).as_deref() == Some("horizon")
    }

    /// Result of [`ContentActions::add_files`]: how many were added.
    pub fn files_added(&self, id: &str, result: Result<usize, Failure>) {
        match result {
            Ok(0) => {}
            Ok(_) => {
                if self.is_current(id) {
                    self.request_list(id);
                }
            }
            Err(f) => {
                self.toast_error(&f);
                if self.is_current(id) {
                    self.request_list(id);
                }
            }
        }
    }

    /// Result of [`ContentActions::remove`]. The disk is read also on error: the core deletes
    /// the file and then writes the index, and it can fail with the file already deleted.
    pub fn removed(&self, id: &str, name: &str, result: Result<(), Failure>) {
        match result {
            Ok(()) => {
                let msg = fill(
                    i18n::text(&self.lang(), "contentRemoved"),
                    &[("name", name)],
                );
                self.ctl.toast(&msg, false);
            }
            Err(f) => self.toast_error(&f),
        }
        if self.is_current(id) {
            self.request_list(id);
        }
    }

    /// Result of [`ContentActions::update`]: new version (`None` = it was already up to date).
    pub fn updated(
        &self,
        id: &str,
        key: &str,
        name: &str,
        result: Result<Option<(String, usize)>, Failure>,
    ) {
        self.updating
            .borrow_mut()
            .remove(&(id.to_owned(), key.to_owned()));
        match result {
            Ok(v) => {
                if let Some((v, missing)) = v {
                    let msg = fill(
                        i18n::text(&self.lang(), "contentUpdated"),
                        &[("name", name), ("version", &v)],
                    );
                    self.toast_updated(msg, false, missing);
                }
                if self.is_current(id) {
                    self.reload_all(id);
                }
            }
            Err(f) => self.toast_error(&f),
        }
        self.refresh();
    }

    /// Notice of an update, with the required dependencies that are missing, disabled or do not fit.
    fn toast_updated(&self, mut msg: String, error: bool, missing: usize) {
        if missing > 0 {
            msg.push_str(". ");
            msg.push_str(&plural(&self.lang(), "contentUpdatedMissing", missing));
        }
        self.ctl.toast(&msg, error || missing > 0);
    }

    /// [`Self::updated_all_because`] without a reason.
    pub fn updated_all(&self, id: &str, ok: usize, failed: usize, missing: usize) {
        self.updated_all_because(id, ok, failed, missing, None);
    }

    /// Result of [`ContentActions::update_all`]: how many were updated, how many failed and why the
    /// first of them did, and how many required dependencies are missing, disabled or do not fit.
    pub fn updated_all_because(
        &self,
        id: &str,
        ok: usize,
        failed: usize,
        missing: usize,
        why: Option<Failure>,
    ) {
        self.updating_all.borrow_mut().remove(id);
        let lang = self.lang();
        let msg = if failed == 0 {
            plural(&lang, "contentUpdatedAll", ok)
        } else {
            let mut msg = crate::content::message(
                &lang,
                "contentUpdatedSome",
                &[("ok", &ok.to_string()), ("failed", &failed.to_string())],
            );
            if let Some(f) = why {
                msg = format!("{msg}. {}", f.message);
            }
            msg
        };
        self.toast_updated(msg, failed > 0, missing);
        if self.is_current(id) {
            self.reload_all(id);
        }
        self.refresh();
    }

    /// Result of [`ContentActions::update_all`] when the backup could not be made, so none of the
    /// files was updated: the notice says why instead of how many.
    pub fn update_all_failed(&self, id: &str, failed: usize, f: &Failure) {
        self.updated_all(id, 0, failed, 0);
        self.toast_error(f);
    }

    /// Result of [`ContentActions::identify`]: `(recognized, unrecognized)`.
    pub fn identified(&self, id: &str, result: Result<(usize, usize), Failure>) {
        self.identifying.borrow_mut().remove(id);
        match result {
            Ok((found, missing)) => {
                let msg = fill(
                    i18n::text(&self.lang(), "contentIdentified"),
                    &[
                        ("found", &found.to_string()),
                        ("missing", &missing.to_string()),
                    ],
                );
                self.ctl.toast(&msg, false);
                if self.is_current(id) {
                    self.reload_all(id);
                }
            }
            Err(f) => self.toast_error(&f),
        }
        self.refresh();
    }

    // --- Acciones ---------------------------------------------------------

    fn name_of(&self, key: &str) -> String {
        self.items
            .borrow()
            .iter()
            .find(|c| c.key() == key)
            .map(|c| c.name().to_owned())
            .unwrap_or_default()
    }

    /// Enables or disables right away and tells the core (setEnabled).
    fn set_enabled(&self, key: &str, enabled: bool) {
        let Some(id) = self.id() else { return };
        self.patch_enabled(key, enabled);
        // If there is already one in flight, it is only noted: it will be requested when it
        // finishes.
        let busy = self
            .toggles
            .borrow_mut()
            .insert((id.clone(), key.to_owned()), enabled)
            .is_some();
        if busy {
            return;
        }
        self.actions.set_enabled(&id, key, enabled);
    }

    fn patch_enabled(&self, key: &str, enabled: bool) {
        if let Some(c) = self.items.borrow_mut().iter_mut().find(|c| c.key() == key) {
            c.enabled = enabled;
        }
        self.refresh();
    }

    fn update(&self, key: &str) {
        let Some(id) = self.id() else { return };
        let slot = (id.clone(), key.to_owned());
        if self.updating_all.borrow().contains(&id) || self.updating.borrow().contains(&slot) {
            return;
        }
        let Some(u) = self
            .updates
            .borrow()
            .iter()
            .find(|u| u.key() == key)
            .cloned()
        else {
            return;
        };
        self.updating.borrow_mut().insert(slot);
        let name = u.project_name.unwrap_or(u.file);
        self.actions.update(&id, key, &name);
        self.refresh();
    }

    /// Files of the list with a new version. The check may be older than the list: a file that
    /// was removed since then does not count.
    fn updatable(&self) -> Vec<String> {
        let items = self.items.borrow();
        self.updates
            .borrow()
            .iter()
            .filter(|u| items.iter().any(|c| c.kind == u.kind && c.file == u.file))
            .map(Update::key)
            .collect()
    }

    fn update_all(&self) {
        let Some(id) = self.id() else { return };
        let mut keys = self.updatable();
        // One already on its way would be downloaded twice, and the second one fails.
        keys.retain(|k| !self.updating.borrow().contains(&(id.clone(), k.clone())));
        if self.updating_all.borrow().contains(&id) || keys.is_empty() {
            return;
        }
        self.updating_all.borrow_mut().insert(id.clone());
        self.actions.update_all(&id, &keys);
        self.refresh();
    }

    fn identify(&self) {
        let Some(id) = self.id() else { return };
        if !self.identifying.borrow_mut().insert(id.clone()) {
            return;
        }
        self.actions.identify(&id);
        self.refresh();
    }

    /// Confirmed in the «Quitar» ("Remove") dialog.
    fn remove(&self, key: &str) {
        let Some(id) = self.id() else { return };
        let name = self.name_of(key);
        self.actions.remove(&id, key, &name);
    }

    /// Goes to the Content screen for this instance and this type, with the target notice
    /// (requested by `CoreContent::browse`).
    pub fn go_browse(&self, id: &str, kind: &str) {
        crate::content::with(|c| c.open_for(id, Some(kind), None));
    }

    // --- Vista ------------------------------------------------------------

    /// Copies the state to `InstContentState`. The rows are updated in place (without
    /// recreating elements or losing the hover).
    fn refresh(&self) {
        self.refreshes.set(self.refreshes.get() + 1);
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<InstContentState>();
        let lang = self.lang();
        let items = self.items.borrow();
        let filter = self.filter.get();
        let query = self.query.borrow();
        let icons = self.icons.borrow();
        let images = self.images.borrow();
        let updates = self.updates.borrow();
        let latest: HashMap<String, &str> = updates
            .iter()
            .map(|u| (u.key(), u.latest.as_str()))
            .collect();
        let id = self.id().unwrap_or_default();
        let updating_all = self.updating_all.borrow().contains(&id);
        let updating = self.updating.borrow();
        let usual = usual_source(&items);
        let rows: Vec<ContentRow> = items
            .iter()
            .filter(|c| matches(c, filter, &query))
            .map(|c| {
                let k = c.key();
                let new = latest.get(&k).copied().unwrap_or("");
                let image = icons.get(&k).and_then(|u| images.get(u).cloned().flatten());
                ContentRow {
                    key: k.as_str().into(),
                    kind: c.kind.as_str().into(),
                    name: c.name().into(),
                    file: c.project_name.as_ref().map_or("", |_| &c.file).into(),
                    details: details(&lang, c, usual).into(),
                    unknown: identifiable(c),
                    enabled: c.enabled,
                    has_icon: image.is_some(),
                    icon: image.unwrap_or_default(),
                    update: new.into(),
                    update_label: short_version(c.version_number.as_deref(), new).into(),
                    updating: updating_all || updating.contains(&(id.clone(), k)),
                }
            })
            .collect();
        let n = self.rows.row_count();
        for (i, r) in rows.iter().enumerate() {
            if i >= n {
                self.rows.push(r.clone());
            } else if self.rows.row_data(i).as_ref() != Some(r) {
                self.rows.set_row_data(i, r.clone());
            }
        }
        for i in (rows.len()..n).rev() {
            self.rows.remove(i);
        }
        let labels = ["filterAll", "kindMods", "kindResourcepacks", "kindShaders"];
        let pills: Vec<PillItem> = Filter::ALL
            .into_iter()
            .zip(labels)
            .zip(counts(&items))
            .map(|((f, label), count)| PillItem {
                value: f.value().into(),
                label: i18n::text(&lang, label).into(),
                count,
            })
            .collect();
        // In place: a new model would drop the pill that has the focus.
        sync(&self.filters, pills);
        st.set_any(listed(&items).next().is_some());
        st.set_filter(filter.value().into());
        st.set_unknown_count(unknown(&items) as i32);
        let updatable = self.updatable();
        st.set_updates_count(updatable.len() as i32);
        st.set_updates_loading(self.updates_loading.get());
        let status = status_key(
            updatable.len(),
            self.updates_loading.get(),
            self.updates_failed.get(),
            &items,
        );
        st.set_status(
            status
                .map_or_else(String::new, |k| i18n::text(&lang, k))
                .into(),
        );
        // Also when each one was asked for on its own: nothing is left for the button to do.
        let all_updating = !updatable.is_empty()
            && updatable
                .iter()
                .all(|k| updating.contains(&(id.clone(), k.clone())));
        st.set_updating_all(updating_all || all_updating);
        st.set_identifying(self.identifying.borrow().contains(&id));
        st.set_horizon(self.id().is_some_and(|id| self.is_horizon(&id)));
        st.set_loads_mods(self.id().is_none_or(|id| {
            let list = self.ctl.model.borrow();
            list.by_id(&id).is_none_or(crate::content::loads_mods)
        }));
        match &*self.load.borrow() {
            Load::Loading => st.set_load(LoadState::Loading),
            Load::Ready => st.set_load(LoadState::Ready),
            Load::Failed(f) => {
                st.set_load(LoadState::Failed);
                st.set_error(f.message.as_str().into());
                st.set_error_detail(f.detail.as_str().into());
            }
        }
    }
}

/// [`ContentActions`] against the core.
pub struct CoreContent(pub Backend);

/// Core error translated on the UI thread.
fn fail(c: &InstContent, e: &lcore::Error) -> Failure {
    Failure::new(&c.lang(), e)
}

impl ContentActions for CoreContent {
    fn list(&self, id: &str, seq: u64) {
        let (core, id) = (self.0.core.clone(), id.to_owned());
        self.0.rt.spawn(async move {
            let r = core
                .list_content(&id)
                .await
                .map(|v| v.iter().map(Item::from_core).collect::<Vec<_>>());
            post(move |c| c.listed_seq(&id, seq, r.map_err(|e| fail(c, &e))));
        });
    }

    fn icons(&self, id: &str) {
        let (core, id) = (self.0.core.clone(), id.to_owned());
        self.0.rt.spawn(async move {
            let icons = match core.content_icons(&id).await {
                Ok(v) => v
                    .into_iter()
                    .map(|i| (key(i.kind.as_str(), &i.file), i.icon_url))
                    .collect(),
                Err(e) => {
                    tracing::debug!(error = %e, "sin iconos de contenido");
                    Vec::new()
                }
            };
            post(move |c| c.icons_loaded(&id, icons));
        });
    }

    fn icon_image(&self, url: &str) {
        let (core, url) = (self.0.core.clone(), url.to_owned());
        self.0.rt.spawn(async move {
            let px = match crate::media::cached_image(&core, &url).await {
                Some(b) => decode_icon_blocking(b, ICON_PX).await,
                None => None,
            };
            post(move |c| c.icon_loaded(&url, px));
        });
    }

    fn check_updates(&self, id: &str, seq: u64) {
        let (core, id) = (self.0.core.clone(), id.to_owned());
        self.0.rt.spawn(async move {
            let r = core.check_content_updates(&id).await.map(|v| {
                v.into_iter()
                    .map(|u| Update {
                        kind: u.kind.as_str().into(),
                        file: u.file,
                        project_name: u.project_name,
                        latest: u.latest.version_number,
                    })
                    .collect::<Vec<_>>()
            });
            post(move |c| c.updates_loaded_seq(&id, seq, r.map_err(|e| fail(c, &e))));
        });
    }

    fn set_enabled(&self, id: &str, key: &str, enabled: bool) {
        let (core, id, key) = (self.0.core.clone(), id.to_owned(), key.to_owned());
        self.0.rt.spawn(async move {
            let r = core
                .set_content_enabled(&id, &key, enabled)
                .await
                .map(|_| ());
            post(move |c| c.enabled_set(&id, &key, enabled, r.map_err(|e| fail(c, &e))));
        });
    }

    fn remove(&self, id: &str, key: &str, name: &str) {
        let (core, id, key, name) = (
            self.0.core.clone(),
            id.to_owned(),
            key.to_owned(),
            name.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = core.remove_content(&id, &key).await.map(|_| ());
            post(move |c| c.removed(&id, &name, r.map_err(|e| fail(c, &e))));
        });
    }

    fn update(&self, id: &str, key: &str, name: &str) {
        let (core, id, key, name) = (
            self.0.core.clone(),
            id.to_owned(),
            key.to_owned(),
            name.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = core
                .update_content(&id, &key)
                .await
                .map(|u| u.map(|u| (u.to_version, u.missing_dependencies)));
            post(move |c| c.updated(&id, &key, &name, r.map_err(|e| fail(c, &e))));
        });
    }

    fn update_all(&self, id: &str, keys: &[String]) {
        let (core, id, keys) = (self.0.core.clone(), id.to_owned(), keys.to_vec());
        self.0.rt.spawn(async move {
            let (mut ok, mut failed, mut missing) = (0, 0, 0);
            let mut why = None;
            let results = match core.update_content_files(&id, &keys).await {
                Ok(results) => results,
                Err(e) => {
                    return post(move |c| c.update_all_failed(&id, keys.len(), &fail(c, &e)));
                }
            };
            for (k, done) in keys.iter().zip(results) {
                match done {
                    Ok(done) => {
                        ok += 1;
                        missing += done.map_or(0, |d| d.missing_dependencies);
                    }
                    Err(e) => {
                        tracing::warn!(file = %k, error = %e, "no se pudo actualizar");
                        failed += 1;
                        why.get_or_insert(e);
                    }
                }
            }
            post(move |c| {
                let why = why.map(|e| fail(c, &e));
                c.updated_all_because(&id, ok, failed, missing, why)
            });
        });
    }

    fn identify(&self, id: &str) {
        let (core, id) = (self.0.core.clone(), id.to_owned());
        self.0.rt.spawn(async move {
            let r = core
                .identify_content(&id)
                .await
                .map(|r| (r.identified.len(), r.unmatched.len()));
            post(move |c| c.identified(&id, r.map_err(|e| fail(c, &e))));
        });
    }

    fn add_files(&self, id: &str, kind: Option<&str>, filter_label: &str) {
        let (core, id, label) = (self.0.core.clone(), id.to_owned(), filter_label.to_owned());
        let kind = kind.and_then(lcore::content::ContentKind::parse);
        self.0.rt.spawn(async move {
            let Some(files) = rfd::AsyncFileDialog::new()
                .add_filter(label, &["zip", "ZIP", "hshader"])
                .pick_files()
                .await
            else {
                return;
            };
            let mut added = 0;
            let mut first = None;
            for f in &files {
                match core.content().add_file(&id, f.path(), kind).await {
                    Ok(_) => added += 1,
                    Err(e) => {
                        first.get_or_insert(e);
                    }
                }
            }
            post(move |c| c.files_added(&id, first.map_or(Ok(added), |e| Err(fail(c, &e)))));
        });
    }

    fn browse(&self, id: &str, kind: &str) {
        let (id, kind) = (id.to_owned(), kind.to_owned());
        post(move |c| c.go_browse(&id, &kind));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, file: &str, name: Option<&str>, source: &str) -> Item {
        Item {
            kind: kind.into(),
            file: file.into(),
            enabled: true,
            source: source.into(),
            project_name: name.map(Into::into),
            version_number: None,
            size: 0,
            is_dir: false,
        }
    }

    #[test]
    fn detalles_de_la_fila() {
        let mut c = item("mod", "sodium.jar", Some("Sodium"), "modrinth");
        c.version_number = Some("0.6.13".into());
        c.size = 1180 * 1024;
        assert_eq!(details("es", &c, "modrinth"), "0.6.13 · 1,2 MB");
        assert_eq!(
            details("es", &c, "curseforge"),
            "0.6.13 · 1,2 MB · Modrinth"
        );
        // Nothing to do about a folder or a `.hmod` of unknown origin: it is one more datum.
        let mut d = item("resourcepack", "pack", None, "unknown");
        d.is_dir = true;
        assert_eq!(details("es", &d, "modrinth"), "Origen desconocido");
        assert_eq!(d.name(), "pack");
        let h = item("mod", "x.hmod", None, "unknown");
        assert_eq!(details("en", &h, "horizon"), "0 B · Unknown source");
        // «Identificar» can try this one: it is said apart, in amber.
        let j = item("mod", "x.jar", None, "unknown");
        assert_eq!(details("es", &j, "modrinth"), "0 B");
        let s = item("shader", "x.hshader", None, "unknown");
        assert_eq!(details("en", &s, "horizon"), "0 B · Unknown source");
        let z = item("shader", "x.zip", None, "unknown");
        assert_eq!(unknown(&[d, h, j, s, z]), 2);
    }

    #[test]
    fn origen_habitual() {
        let of = |sources: &[&str]| {
            let list: Vec<Item> = sources
                .iter()
                .map(|s| item("mod", "x.jar", None, s))
                .collect();
            usual_source(&list)
        };
        assert_eq!(
            of(&["modrinth", "curseforge", "curseforge", "unknown"]),
            "curseforge"
        );
        assert_eq!(of(&["horizon", "unknown", "unknown"]), "horizon");
        assert_eq!(of(&["curseforge", "modrinth"]), "modrinth");
        assert_eq!(of(&["horizon", "curseforge"]), "curseforge");
        assert_eq!(of(&["unknown"]), "modrinth");
        assert_eq!(of(&[]), "modrinth");
        // Datapacks are listed in Mundos.
        let list = [
            item("datapack", "a.zip", None, "modrinth"),
            item("datapack", "b.zip", None, "modrinth"),
            item("mod", "c.jar", None, "curseforge"),
        ];
        assert_eq!(usual_source(&list), "curseforge");
    }

    #[test]
    fn version_corta() {
        for (current, latest, shown) in [
            (Some("0.6.13+mc1.21.4"), "0.6.14+mc1.21.4", "0.6.14"),
            (
                Some("0.6.13+mc1.21.4"),
                "0.6.14+mc1.21.5",
                "0.6.14+mc1.21.5",
            ),
            (Some("0.6.13"), "0.6.14+mc1.21.4", "0.6.14+mc1.21.4"),
            (Some("0.6.13+mc1.21.4"), "0.6.14", "0.6.14"),
            (None, "0.6.14+mc1.21.4", "0.6.14+mc1.21.4"),
            (Some("0.9"), "1.0-beta", "1.0-beta"),
            (Some("0.9-beta"), "1.0-beta", "1.0-beta"),
            (Some("1.0+a+b"), "1.1+a+b", "1.1"),
        ] {
            assert_eq!(short_version(current, latest), shown, "{current:?}");
        }
    }

    #[test]
    fn filtro_por_tipo_y_texto_sin_datapacks() {
        let list = vec![
            item("mod", "sodium-fabric.jar", Some("Sodium"), "modrinth"),
            item("mod", "mi-mod.jar", None, "unknown"),
            item(
                "resourcepack",
                "Fresh.zip",
                Some("Fresh Animations"),
                "modrinth",
            ),
            item("shader", "Compl.zip", Some("Complementary"), "modrinth"),
            item("datapack", "mundo/dp.zip", Some("Terralith"), "modrinth"),
        ];
        assert_eq!(counts(&list), [4, 2, 1, 1]);
        assert_eq!(unknown(&list), 1);
        let names = |f, q| {
            list.iter()
                .filter(|c| matches(c, f, q))
                .map(|c| c.name().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(Filter::All, ""),
            ["Sodium", "mi-mod.jar", "Fresh Animations", "Complementary"]
        );
        assert_eq!(names(Filter::Mod, ""), ["Sodium", "mi-mod.jar"]);
        // Searches the project and the file, case-insensitive and ignoring spaces.
        assert_eq!(names(Filter::All, "  FRESH "), ["Fresh Animations"]);
        assert_eq!(names(Filter::All, "fabric"), ["Sodium"]);
        assert!(names(Filter::Shader, "sodium").is_empty());
        assert!(names(Filter::All, "terralith").is_empty());
    }

    #[test]
    fn anadir_busca_el_tipo_del_filtro() {
        assert_eq!(Filter::All.add_kind(), "mod");
        assert_eq!(Filter::ResourcePack.add_kind(), "resourcepack");
        assert_eq!(Filter::from_value("shader"), Filter::Shader);
        assert_eq!(Filter::from_value("x"), Filter::All);
        assert_eq!(Filter::Shader.value(), "shader");
    }

    #[test]
    fn lo_que_dice_la_linea_de_estado() {
        let modrinth = item("mod", "sodium.jar", Some("Sodium"), "modrinth");
        let curseforge = item("mod", "journeymap.jar", Some("JourneyMap"), "curseforge");
        let datapack = item("datapack", "a.zip", Some("A"), "curseforge");
        let java = [modrinth.clone(), curseforge];
        // There are updates: that is what the line says, even while it checks again.
        assert_eq!(status_key(2, true, false, &java), None);
        assert_eq!(
            status_key(0, true, true, &java),
            Some("contentCheckingUpdates")
        );
        assert_eq!(
            status_key(0, false, true, &java),
            Some("contentUpdatesFailed")
        );
        assert_eq!(
            status_key(0, false, false, &java),
            Some("contentNoUpdatesModrinth")
        );
        // Datapacks are listed in Mundos.
        assert_eq!(
            status_key(0, false, false, &[modrinth, datapack]),
            Some("contentNoUpdates")
        );
        // Nobody was asked about these: there is no result to give.
        let mut folder = item("resourcepack", "pack", Some("Pack"), "modrinth");
        folder.is_dir = true;
        let [_, curseforge] = java;
        let by_hand = item("mod", "zoom.hmod", None, "unknown");
        for c in [folder, curseforge, by_hand.clone()] {
            assert_eq!(
                status_key(0, false, false, std::slice::from_ref(&c)),
                Some("contentNotChecked"),
                "{}",
                c.file
            );
        }
        for source in ["modrinth", "horizon"] {
            let asked = item("mod", "minimap.hmod", Some("Minimap"), source);
            assert_eq!(
                status_key(0, false, false, &[by_hand.clone(), asked]),
                Some("contentNoUpdates")
            );
        }
        // The answer arrived before the list.
        assert_eq!(status_key(0, false, false, &[]), None);
    }

    #[test]
    fn plurales_de_los_avisos() {
        assert_eq!(
            plural("es", "contentUpdatedAll", 1),
            "1 archivo actualizado"
        );
        assert_eq!(
            plural("es", "contentUpdatedAll", 3),
            "3 archivos actualizados"
        );
        assert_eq!(plural("en", "contentUpdatedAll", 2), "2 files updated");
    }
}
