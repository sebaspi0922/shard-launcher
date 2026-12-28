//! Content tab of a Bedrock instance: the packs (behavior, resources, skins), the worlds
//! and the engine templates that `bedrock_list_content` lists, with their type and in
//! which worlds each pack is active. Items can be removed (without a backup), a file
//! imported, a pack activated or deactivated in a world (per-row menu), and «Añadir»
//! ("Add") opens Explore in Bedrock. If the engine does not allow installing
//! (Blockintosh, mcpelauncher on macOS), it says so and how to do it in the engine.
//!
//! `BedrockContent` runs on the UI thread and copies the state to `BedrockContentState`.
//! The work is done by a [`BedrockActions`] ([`CoreBedrock`] in the app,
//! `fixtures::Recorder` in the tests) which delivers the results with [`post`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use lcore::bedrock::content::{BedrockContent as CoreItem, ContentType, NO_ACCOUNT};

use crate::backend::{Backend, both_cases};
use crate::content::world_labels;
use crate::controller::{Controller, fill, sync};
use crate::errors::Failure;
use crate::inst_content::plural;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::{BedrockContentState, BedrockRow, BedrockWorld, InstanceTab, LoadState, MainWindow};
use crate::{PillItem, i18n};

/// A pack, world or template of the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// `behavior_pack`, `resource_pack`, `skin_pack`, `world` o `world_template`.
    pub kind: String,
    /// Core id (`behavior_packs/<folder>`, `minecraftWorlds/<folder>`...).
    pub file: String,
    pub name: String,
    pub version: Option<String>,
    pub marketplace: bool,
    /// Packs: ids of the worlds where it is active.
    pub worlds: Vec<String>,
    /// Worlds: how many packs it has active.
    pub packs: usize,
}

impl Item {
    pub fn from_core(c: &CoreItem) -> Self {
        Self {
            kind: kind_str(c.kind).into(),
            file: c.file.clone(),
            name: c.name.clone(),
            version: c.version.clone(),
            marketplace: c.marketplace,
            worlds: c.worlds.clone().unwrap_or_default(),
            packs: c.packs.as_ref().map_or(0, Vec::len),
        }
    }

    fn is_world(&self) -> bool {
        self.kind == "world" || self.kind == "world_template"
    }

    /// Activated per world (behavior and resource packs that are not from the Marketplace).
    pub fn activable(&self) -> bool {
        !self.marketplace && matches!(self.kind.as_str(), "behavior_pack" | "resource_pack")
    }

    /// Shard can delete it: packs and templates that are not from the Marketplace. Worlds
    /// are deleted from the game.
    pub fn removable(&self) -> bool {
        !self.marketplace && self.kind != "world"
    }
}

fn kind_str(k: ContentType) -> &'static str {
    match k {
        ContentType::BehaviorPack => "behavior_pack",
        ContentType::ResourcePack => "resource_pack",
        ContentType::SkinPack => "skin_pack",
        ContentType::World => "world",
        ContentType::WorldTemplate => "world_template",
    }
}

fn kind_key(k: &str) -> &'static str {
    match k {
        "behavior_pack" => "bedrockKindBehavior",
        "resource_pack" => "bedrockKindResource",
        "skin_pack" => "bedrockKindSkin",
        "world" => "bedrockKindWorld",
        _ => "bedrockKindTemplate",
    }
}

/// What the list gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Listing {
    Items(Vec<Item>),
    /// The engine keeps the content on its own: it is imported from its app (id and name).
    FromEngine {
        engine: String,
        name: String,
    },
    /// The engine's data folder is missing: the instance was never opened.
    NoDataFolder,
}

/// Filter by type, in the order of the pills.
pub const FILTERS: [&str; 3] = ["all", "packs", "worlds"];

/// Does it pass the filter?
pub fn matches(c: &Item, filter: &str) -> bool {
    match filter {
        "packs" => !c.is_world(),
        "worlds" => c.is_world(),
        _ => true,
    }
}

/// The worlds of the list, each with the name that tells it apart ([`world_labels`]).
fn worlds_told_apart(items: &[Item]) -> Vec<Item> {
    let mut worlds: Vec<Item> = items
        .iter()
        .filter(|c| c.kind == "world")
        .cloned()
        .collect();
    let names: Vec<(String, String)> = worlds
        .iter()
        .map(|w| (w.file.clone(), w.name.clone()))
        .collect();
    for (w, label) in worlds.iter_mut().zip(world_labels(&names)) {
        w.name = label;
    }
    worlds
}

/// Second line of the row: its type, the version and, for a pack, in which worlds it is active
/// (by name); for a world, how many packs it has. Shard does not touch what comes from the
/// Marketplace, and says so.
pub fn details(lang: &str, c: &Item, worlds: &[Item]) -> String {
    let mut parts = vec![i18n::text(lang, kind_key(&c.kind))];
    parts.extend(c.version.clone());
    if c.kind == "world" {
        parts.push(if c.packs == 0 {
            i18n::text(lang, "bedrockWorldNoPacks")
        } else {
            plural(lang, "bedrockWorldPacks", c.packs)
        });
    } else if c.activable() {
        let names: Vec<&str> = c
            .worlds
            .iter()
            .map(|id| {
                worlds
                    .iter()
                    .find(|w| &w.file == id)
                    .map_or(id.as_str(), |w| w.name.as_str())
            })
            .collect();
        parts.push(if names.is_empty() {
            i18n::text(lang, "bedrockActiveNowhere")
        } else {
            fill(
                i18n::text(lang, "bedrockActiveIn"),
                &[("worlds", &names.join(", "))],
            )
        });
    }
    if c.marketplace {
        parts.push("Marketplace".into());
    }
    parts.join(" · ")
}

/// What was installed on import: the names, and how many failed (what was already there did not).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Imported {
    pub installed: Vec<String>,
    pub failed: usize,
}

/// What the tab requests outside the UI. Each result comes back with the same instance `id`.
pub trait BedrockActions {
    /// → [`BedrockContent::listed`] with the same `seq`.
    fn list(&self, id: &str, seq: u64);
    /// Choose a file and install it → [`BedrockContent::imported`] (nothing if canceled).
    fn import(&self, id: &str, filter_label: &str);
    /// → [`BedrockContent::removed`].
    fn remove(&self, id: &str, file: &str, name: &str);
    /// Activar o desactivar un pack en un mundo → [`BedrockContent::activated`].
    fn set_active(&self, id: &str, file: &str, world: &str, on: bool);
}

thread_local! {
    static BEDROCK: RefCell<Option<Rc<BedrockContent>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the tab's controller.
pub fn post(f: impl FnOnce(&BedrockContent) + Send + 'static) {
    crate::slot::post_to(&BEDROCK, move |x| f(x));
}

/// `f` with the controller, already on the UI thread (if it exists).
pub fn with(f: impl FnOnce(&BedrockContent)) {
    crate::slot::with_slot(&BEDROCK, |x| f(x));
}

#[derive(Clone, Debug, PartialEq)]
enum Load {
    Loading,
    Ready(Listing),
    Failed(Failure),
}

pub struct BedrockContent {
    ui: slint::Weak<MainWindow>,
    ctl: Rc<Controller>,
    actions: Box<dyn BedrockActions>,
    /// Bedrock instance whose Content tab is shown.
    id: RefCell<Option<String>>,
    load: RefCell<Load>,
    filter: RefCell<String>,
    seq: Cell<u64>,
    importing: Cell<bool>,
    rows: Rc<VecModel<BedrockRow>>,
    filters: Rc<VecModel<PillItem>>,
}

impl BedrockContent {
    pub fn new(
        ui: &MainWindow,
        detail: &InstanceDetail,
        actions: Box<dyn BedrockActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            ctl: detail.controller().clone(),
            actions,
            id: RefCell::default(),
            load: RefCell::new(Load::Loading),
            filter: RefCell::new(FILTERS[0].into()),
            seq: Cell::new(0),
            importing: Cell::new(false),
            rows: Rc::new(VecModel::default()),
            filters: Rc::new(VecModel::default()),
        });
        BEDROCK.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<BedrockContentState>();
        st.set_rows(ModelRc::from(me.rows.clone()));
        st.set_filters(ModelRc::from(me.filters.clone()));
        on!(me, st, on_select_filter, |c, f| {
            *c.filter.borrow_mut() = f.to_string();
            c.refresh();
        });
        on!(me, st, on_import, |c| c.import());
        on!(me, st, on_add, |c| {
            if let Some(id) = c.id() {
                crate::content::with(|x| x.open_for(&id, None, None));
            }
        });
        on!(me, st, on_open_menu, |c, f| c.open_menu(&f));
        on!(me, st, on_set_active, |c, f, w, on| c
            .set_active(&f, &w, on));
        on!(me, st, on_remove, |c, f| c.remove(&f));
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            let Some(c) = weak.upgrade() else { return };
            match e {
                DetailEvent::Shown {
                    id,
                    tab: InstanceTab::Content,
                } if c.ctl.loader_of(id).as_deref() == Some("bedrock") => c.show(id),
                DetailEvent::Shown { .. } | DetailEvent::Closed => *c.id.borrow_mut() = None,
                _ => {}
            }
        });
        me
    }

    /// Instance whose tab is shown.
    pub fn id(&self) -> Option<String> {
        self.id.borrow().clone()
    }

    fn lang(&self) -> String {
        self.ctl.lang()
    }

    fn is_current(&self, id: &str) -> bool {
        self.id.borrow().as_deref() == Some(id)
    }

    fn show(&self, id: &str) {
        *self.id.borrow_mut() = Some(id.to_owned());
        *self.load.borrow_mut() = Load::Loading;
        *self.filter.borrow_mut() = FILTERS[0].into();
        self.importing.set(false);
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<BedrockContentState>();
            st.set_remove_file("".into());
            st.set_menu_file("".into());
        }
        self.request_list(id);
        self.refresh();
    }

    /// A game of `id` ended. If its page is the open one, its folder and its content are read
    /// again, with the rows and the filter as they are meanwhile.
    pub fn game_ended(&self, id: &str) {
        if self.ctl.loader_of(id).as_deref() != Some("bedrock") {
            return;
        }
        crate::instance::with(|d| {
            if d.id().as_deref() == Some(id) {
                d.reload();
            }
        });
        if self.is_current(id) {
            self.request_list(id);
        }
    }

    /// The Store and mcpelauncher open the game on their own and nobody says when it closes: its
    /// folder may be there only now.
    pub fn came_back(&self) {
        let id = self.id.borrow().clone();
        if let Some(id) = id {
            self.request_list(&id);
        }
    }

    fn request_list(&self, id: &str) {
        self.seq.set(self.seq.get() + 1);
        self.actions.list(id, self.seq.get());
    }

    /// An install from Explore into `id` ended.
    pub(crate) fn changed_outside(&self, id: &str) {
        if self.is_current(id) {
            self.request_list(id);
        }
    }

    fn items(&self) -> Vec<Item> {
        match &*self.load.borrow() {
            Load::Ready(Listing::Items(l)) => l.clone(),
            _ => Vec::new(),
        }
    }

    // --- Resultados -------------------------------------------------------

    /// Result of [`BedrockActions::list`]; only the one from the last request counts.
    pub fn listed(&self, id: &str, seq: u64, result: Result<Listing, Failure>) {
        if seq != self.seq.get() || !self.is_current(id) {
            return;
        }
        *self.load.borrow_mut() = match result {
            Ok(l) => Load::Ready(l),
            Err(f) => {
                tracing::warn!(id, error = %f.detail, "no se pudo leer el contenido de Bedrock");
                Load::Failed(f)
            }
        };
        self.refresh();
    }

    /// Like [`Self::listed`], with the last request (tests and scenes).
    pub fn listed_now(&self, id: &str, result: Result<Listing, Failure>) {
        self.listed(id, self.seq.get(), result);
    }

    /// Resultado de [`BedrockActions::import`].
    pub fn imported(&self, id: &str, result: Result<Imported, Failure>) {
        self.importing.set(false);
        let lang = self.lang();
        match result {
            Ok(r) => {
                let msg = match r.installed.as_slice() {
                    _ if r.failed > 0 => plural(&lang, "bedrockImportPartial", r.failed),
                    [] => i18n::text(&lang, "bedrockNothingNew"),
                    [one] => fill(i18n::text(&lang, "bedrockInstalledOne"), &[("name", one)]),
                    many => plural(&lang, "bedrockInstalledMany", many.len()),
                };
                self.ctl.toast(&msg, r.failed > 0);
            }
            Err(f) => self.ctl.toast(&f.message, true),
        }
        if self.is_current(id) {
            self.request_list(id);
        }
        self.refresh();
    }

    /// The file picker was closed without choosing anything.
    pub fn import_cancelled(&self) {
        self.importing.set(false);
        self.refresh();
    }

    /// Resultado de [`BedrockActions::remove`].
    pub fn removed(&self, id: &str, name: &str, result: Result<(), Failure>) {
        match result {
            Ok(()) => {
                let msg = fill(
                    i18n::text(&self.lang(), "contentRemoved"),
                    &[("name", name)],
                );
                self.ctl.toast(&msg, false);
            }
            Err(f) => self.ctl.toast(&f.message, true),
        }
        if self.is_current(id) {
            self.request_list(id);
        }
    }

    /// Resultado de [`BedrockActions::set_active`].
    pub fn activated(&self, id: &str, result: Result<(), Failure>) {
        if let Err(f) = result {
            self.ctl.toast(&f.message, true);
        }
        if self.is_current(id) {
            self.request_list(id);
        }
    }

    // --- Acciones ---------------------------------------------------------

    fn import(&self) {
        let Some(id) = self.id() else { return };
        if self.importing.replace(true) {
            return;
        }
        self.actions
            .import(&id, &i18n::text(&self.lang(), "bedrockFiles"));
        self.refresh();
    }

    fn remove(&self, file: &str) {
        let Some(id) = self.id() else { return };
        let name = self
            .items()
            .into_iter()
            .find(|c| c.file == file)
            .map_or_else(|| file.to_owned(), |c| c.name);
        self.actions.remove(&id, file, &name);
    }

    /// Worlds menu of a pack: each world, with a mark if the pack is active in it.
    fn open_menu(&self, file: &str) {
        let items = self.items();
        let Some(pack) = items.iter().find(|c| c.file == file && c.activable()) else {
            return;
        };
        let worlds: Vec<BedrockWorld> = worlds_told_apart(&items)
            .iter()
            .map(|w| BedrockWorld {
                id: w.file.as_str().into(),
                name: w.name.as_str().into(),
                active: pack.worlds.contains(&w.file),
            })
            .collect();
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<BedrockContentState>();
            st.set_menu_worlds(ModelRc::new(VecModel::from(worlds)));
            st.set_menu_file(file.into());
        }
    }

    fn set_active(&self, file: &str, world: &str, on: bool) {
        let Some(id) = self.id() else { return };
        self.actions.set_active(&id, file, world, on);
    }

    // --- Vista ------------------------------------------------------------

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<BedrockContentState>();
        let lang = self.lang();
        let t = |k: &str| i18n::text(&lang, k);
        let items = self.items();
        let worlds = worlds_told_apart(&items);
        let filter = self.filter.borrow().clone();
        let rows: Vec<BedrockRow> = items
            .iter()
            .filter(|c| matches(c, &filter))
            .map(|c| BedrockRow {
                file: c.file.as_str().into(),
                kind: c.kind.as_str().into(),
                name: c.name.as_str().into(),
                details: details(&lang, c, &worlds).into(),
                removable: c.removable(),
                activable: c.activable() && !worlds.is_empty(),
            })
            .collect();
        sync(&self.rows, rows);
        let labels = [t("filterAll"), t("bedrockFilterPacks"), t("kindWorlds")];
        let pills: Vec<PillItem> = FILTERS
            .iter()
            .zip(labels)
            .map(|(f, label)| PillItem {
                value: (*f).into(),
                label: label.into(),
                count: items.iter().filter(|c| matches(c, f)).count() as i32,
            })
            .collect();
        // In place: a new model would drop the pill that has the focus.
        sync(&self.filters, pills);
        st.set_filter(filter.as_str().into());
        st.set_any(!items.is_empty());
        st.set_importing(self.importing.get());
        let (title, body) = match &*self.load.borrow() {
            Load::Ready(Listing::FromEngine { engine, name }) => (
                fill(t("bedrockFromEngineTitle"), &[("engine", name)]),
                if engine == "blockintosh" {
                    t("bedrockFromEngineProfiles")
                } else {
                    fill(t("bedrockFromEngineApp"), &[("engine", name)])
                },
            ),
            // Without the engine's name: «Abre Microsoft Store» ("Open Microsoft Store") would say
            // something else.
            Load::Ready(Listing::NoDataFolder) => {
                (t("bedrockNoDataFolderTitle"), t("bedrockNoDataFolderBody"))
            }
            _ => (String::new(), String::new()),
        };
        st.set_engine_title(title.into());
        st.set_engine_body(body.into());
        match &*self.load.borrow() {
            Load::Loading => st.set_load(LoadState::Loading),
            Load::Ready(_) => st.set_load(LoadState::Ready),
            Load::Failed(f) => {
                st.set_load(LoadState::Failed);
                st.set_error(f.message.as_str().into());
                st.set_error_detail(f.detail.as_str().into());
            }
        }
    }
}

/// [`BedrockActions`] against the core.
pub struct CoreBedrock(pub Backend);

/// Did it fail because the engine does not have a data folder yet (the instance was never
/// opened)? The core gives it as `invalid_input`, like other errors: it is only asked on
/// failure.
pub async fn data_folder_missing(
    core: &lcore::Core,
    inst: &lcore::instance::Instance,
    e: &lcore::Error,
) -> bool {
    e.kind() == "invalid_input"
        && core
            .bedrock_data_folder_missing(inst)
            .await
            .unwrap_or(false)
}

/// The error of a Bedrock action for the UI; if the data folder is missing, or a world has no
/// account to go to, it says what to do instead of the generic text of `invalid_input`.
pub fn failure(lang: &str, e: &lcore::Error, no_data_folder: bool) -> Failure {
    let mut f = Failure::new(lang, e);
    if no_data_folder {
        f.message = i18n::text(lang, "bedrockNoDataFolder");
    } else if f.detail.contains(NO_ACCOUNT) {
        f.message = i18n::text(lang, "bedrockNoAccount");
    }
    f
}

fn fail(c: &BedrockContent, e: &lcore::Error) -> Failure {
    Failure::new(&c.lang(), e)
}

impl BedrockActions for CoreBedrock {
    fn list(&self, id: &str, seq: u64) {
        let (core, id) = (self.0.core.clone(), id.to_owned());
        self.0.rt.spawn(async move {
            let r = async {
                let inst = core.find_instance(&id).await?;
                let engine = lcore::bedrock::engine_of(&inst.game)?;
                // Blockintosh and mcpelauncher on macOS: it is imported from the engine's app.
                if !engine.installs_content(lcore::bedrock::Os::current()) {
                    return Ok(Listing::FromEngine {
                        engine: engine.as_str().into(),
                        name: engine.name().into(),
                    });
                }
                match core.bedrock_list_content(&inst).await {
                    Ok(list) => Ok(Listing::Items(list.iter().map(Item::from_core).collect())),
                    // A new instance: the engine creates its folder the first time it is opened.
                    Err(e) if data_folder_missing(&core, &inst, &e).await => {
                        Ok(Listing::NoDataFolder)
                    }
                    Err(e) => Err(e),
                }
            }
            .await;
            post(move |c| c.listed(&id, seq, r.map_err(|e: lcore::Error| fail(c, &e))));
        });
    }

    fn import(&self, id: &str, filter_label: &str) {
        let (core, id, label) = (self.0.core.clone(), id.to_owned(), filter_label.to_owned());
        self.0.rt.spawn(async move {
            let Some(file) = rfd::AsyncFileDialog::new()
                .add_filter(
                    label,
                    &both_cases(&["mcpack", "mcaddon", "mcworld", "mctemplate", "zip"]),
                )
                .pick_file()
                .await
            else {
                post(BedrockContent::import_cancelled);
                return;
            };
            let r = async {
                let inst = core.find_instance(&id).await.map_err(|e| (e, false))?;
                match core.bedrock_import_content(&inst, file.path(), None).await {
                    Ok(r) => Ok(r),
                    Err(e) => {
                        let missing = data_folder_missing(&core, &inst, &e).await;
                        Err((e, missing))
                    }
                }
            }
            .await
            .map(|r| Imported {
                installed: r.installed.into_iter().map(|i| i.name).collect(),
                failed: r.skipped.iter().filter(|s| !s.already).count(),
            });
            post(move |c| {
                let r = r.map_err(|(e, missing)| failure(&c.lang(), &e, missing));
                c.imported(&id, r);
            });
        });
    }

    fn remove(&self, id: &str, file: &str, name: &str) {
        let (core, id, file, name) = (
            self.0.core.clone(),
            id.to_owned(),
            file.to_owned(),
            name.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = async {
                let inst = core.find_instance(&id).await?;
                core.bedrock_remove_content(&inst, &file).await
            }
            .await
            .map(|_| ());
            post(move |c| c.removed(&id, &name, r.map_err(|e| fail(c, &e))));
        });
    }

    fn set_active(&self, id: &str, file: &str, world: &str, on: bool) {
        let (core, id, file, world) = (
            self.0.core.clone(),
            id.to_owned(),
            file.to_owned(),
            world.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = async {
                let inst = core.find_instance(&id).await?;
                core.bedrock_set_content_enabled(&inst, &file, &world, on)
                    .await
            }
            .await
            .map(|_| ());
            post(move |c| c.activated(&id, r.map_err(|e| fail(c, &e))));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, file: &str, name: &str) -> Item {
        Item {
            kind: kind.into(),
            file: file.into(),
            name: name.into(),
            version: None,
            marketplace: false,
            worlds: vec![],
            packs: 0,
        }
    }

    #[test]
    fn detalles_con_los_mundos_por_su_nombre() {
        let mundo = item("world", "minecraftWorlds/abc", "Isla");
        let mut pack = item("behavior_pack", "behavior_packs/muebles_1a2b", "Muebles");
        pack.version = Some("1.2.0".into());
        pack.worlds = vec!["minecraftWorlds/abc".into(), "minecraftWorlds/zzz".into()];
        let worlds = [mundo.clone()];
        assert_eq!(
            details("es", &pack, &worlds),
            "Pack de comportamiento · 1.2.0 · Activo en Isla, minecraftWorlds/zzz"
        );
        pack.worlds.clear();
        assert_eq!(
            details("es", &pack, &worlds),
            "Pack de comportamiento · 1.2.0 · Sin activar en ningún mundo"
        );
        let mut m = mundo;
        assert_eq!(details("es", &m, &worlds), "Mundo · Sin packs activos");
        m.packs = 3;
        assert_eq!(details("en", &m, &worlds), "World · 3 active packs");
        // Skins are not activated per world: only the type and the version.
        let skins = item("skin_pack", "skin_packs/s", "Skins");
        assert_eq!(details("es", &skins, &worlds), "Pack de skins");
        // Nor is what comes from the Marketplace.
        let mut tienda = item("resource_pack", "resource_packs/x", "X");
        tienda.marketplace = true;
        assert_eq!(
            details("es", &tienda, &worlds),
            "Pack de recursos · Marketplace"
        );
    }

    #[test]
    fn sin_carpeta_de_datos_dice_que_se_abra_el_juego() {
        let e = lcore::Error::InvalidInput("Could not find the data folder".into());
        let f = failure("es", &e, true);
        assert_eq!(f.message, i18n::text("es", "bedrockNoDataFolder"));
        assert_eq!(f.kind, "invalid_input");
        assert!(f.detail.contains("data folder"), "{}", f.detail);
        // The folder is there, but nobody has signed in to the game: a world has nowhere to go.
        let e2 = lcore::Error::InvalidInput(format!("Minecraft {NO_ACCOUNT}. Sign in"));
        assert_eq!(
            failure("en", &e2, false).message,
            i18n::text("en", "bedrockNoAccount")
        );
        // Another `invalid_input`: the usual text.
        assert_eq!(
            failure("en", &e, false).message,
            i18n::text("en", "errInvalidInput")
        );
    }

    #[test]
    fn que_se_puede_tocar() {
        let mut p = item("resource_pack", "resource_packs/x", "X");
        assert!(p.activable() && p.removable());
        p.marketplace = true;
        assert!(!p.activable() && !p.removable(), "Marketplace no se toca");
        let w = item("world", "minecraftWorlds/a", "A");
        assert!(
            !w.activable() && !w.removable(),
            "los mundos se borran en el juego"
        );
        let t = item("world_template", "world_templates/t", "T");
        assert!(!t.activable() && t.removable());
        assert!(matches(&t, "worlds") && !matches(&t, "packs") && matches(&t, "all"));
        assert!(matches(&p, "packs"));
    }
}
