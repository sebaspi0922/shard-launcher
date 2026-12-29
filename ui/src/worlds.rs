//! Worlds tab (worlds_tab.dart and `WorldsController` of instance_data.dart): list of the
//! instance's worlds, the chosen one with its mode, difficulty, hardcore and cheats, rename,
//! delete, open the folder and its datapacks (enable, remove and add `.zip`).
//!
//! `Worlds` runs on the UI thread: it copies the state to `WorldsState` and handles its
//! callbacks. The work with the core is done by a [`WorldActions`] ([`CoreWorlds`] in the
//! app, `fixtures::Recorder` in the tests) that delivers the results with [`post`].

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lcore::meta::is_version;
use lcore::world::{DatapackInfo, Difficulty, GameMode, WorldInfo, WorldPatch};
use lcore::world_viewer::{ViewerTexts, WorldViewError};
use slint::{ComponentHandle, Image, ModelRc, SharedPixelBuffer, VecModel};

use crate::backend::Backend;
use crate::controller::{fill, sync};
use crate::core_notice;
use crate::errors::Failure;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::instances::Phase;
use crate::{DatapackItem, InstanceTab, MainWindow, WorldItem, WorldsState, i18n};

/// Modes in the order of the segments.
pub const MODES: [GameMode; 4] = [
    GameMode::Survival,
    GameMode::Creative,
    GameMode::Adventure,
    GameMode::Spectator,
];
/// Difficulties in the order of the segments.
pub const DIFFICULTIES: [Difficulty; 4] = [
    Difficulty::Peaceful,
    Difficulty::Easy,
    Difficulty::Normal,
    Difficulty::Hard,
];

/// Texts of the page that shows a world in 3D (`core/src/world_viewer/page`).
pub const VIEWER_TEXTS: [&str; 19] = [
    "worldViewerMap",
    "worldViewerView",
    "worldViewerPlayer",
    "worldViewerSpawn",
    "worldViewerSpin",
    "worldViewerNight",
    "worldViewerNorth",
    "worldViewerHere",
    "worldViewerHereBelow",
    "worldViewerCanvas",
    "worldViewerLoading",
    "worldViewerInNether",
    "worldViewerInEnd",
    "worldViewerInOther",
    "worldViewerNothing",
    "worldViewerNoWebgl",
    "worldViewerLost",
    "worldViewerContextLost",
    "worldViewerFailed",
];

/// Why a world could not be shown in 3D.
pub enum ViewerFailure {
    World(WorldViewError),
    Browser,
}

impl ViewerFailure {
    pub fn message(&self, lang: &str) -> String {
        match self {
            Self::World(WorldViewError::NoChunks) => i18n::text(lang, "worldViewerNoChunks"),
            Self::World(WorldViewError::TooOld) => i18n::text(lang, "worldViewerTooOld"),
            Self::World(WorldViewError::Other(e)) => Failure::new(lang, e).message,
            Self::Browser => i18n::text(lang, "worldViewerNoBrowser"),
        }
    }
}

/// Index of the segment of a mode (-1 = unknown: none chosen).
pub fn mode_index(m: Option<GameMode>) -> i32 {
    m.and_then(|m| MODES.iter().position(|x| *x == m))
        .map_or(-1, |i| i as i32)
}

/// Index of the segment of a difficulty (-1 = unknown).
pub fn difficulty_index(d: Option<Difficulty>) -> i32 {
    d.and_then(|d| DIFFICULTIES.iter().position(|x| *x == d))
        .map_or(-1, |i| i as i32)
}

/// Seconds from the last game (`lastPlayedMs`) to `now`; -1 = never.
pub fn last_ago(now: i64, last_played_ms: Option<i64>) -> i32 {
    last_played_ms.map_or(-1, |ms| {
        (now - ms.div_euclid(1000)).clamp(0, i32::MAX as i64) as i32
    })
}

/// Version a world was saved with, if it is not the one the instance runs.
pub fn other_version(world: Option<&str>, instance: Option<&str>) -> String {
    world
        .filter(|v| !instance.is_some_and(|id| is_version(id, v)))
        .unwrap_or_default()
        .to_owned()
}

/// Chosen world: that of `folder` or, if it is no longer there, the first one.
pub fn selected_index(list: &[WorldInfo], folder: Option<&str>) -> usize {
    folder
        .and_then(|f| list.iter().position(|w| w.folder == f))
        .unwrap_or(0)
}

/// What the controller requests outside the UI. All answer with [`post`].
pub trait WorldActions {
    /// → [`Worlds::listed_seq`] with the same `seq`.
    fn list(&self, instance: &str, seq: u64);
    /// → [`Worlds::changed`].
    fn rename(&self, instance: &str, folder: &str, name: &str);
    /// → [`Worlds::changed`].
    fn update(&self, instance: &str, folder: &str, patch: WorldPatch);
    /// → [`Worlds::deleted`].
    fn delete(&self, instance: &str, folder: &str, name: &str);
    /// → [`Worlds::datapacks_listed`].
    fn list_datapacks(&self, instance: &str, world: &str);
    /// → [`Worlds::datapack_done`].
    fn set_datapack(&self, instance: &str, world: &str, name: &str, enabled: bool);
    /// → [`Worlds::datapack_done`].
    fn remove_datapack(&self, instance: &str, world: &str, name: &str);
    /// Picks `.zip` files with the file selector and copies them to the world →
    /// [`Worlds::datapack_done`] (nothing if canceled).
    fn add_datapacks(&self, instance: &str, world: &str);
    fn open_folder(&self, path: &Path);
    /// Opens the world in the browser → [`Worlds::viewer_opened`].
    fn view_3d(&self, instance: &str, folder: &str, texts: ViewerTexts);
}

thread_local! {
    static WORLDS: RefCell<Option<Rc<Worlds>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Worlds controller.
pub fn post(f: impl FnOnce(&Worlds) + Send + 'static) {
    crate::slot::post_to(&WORLDS, move |x| f(x));
}

pub struct Worlds {
    ui: slint::Weak<MainWindow>,
    detail: Rc<InstanceDetail>,
    actions: Box<dyn WorldActions>,
    /// Unix seconds of "now" (fixed in the scenes).
    now: Box<dyn Fn() -> i64>,
    /// Instance whose worlds are in `list`.
    instance: RefCell<Option<String>>,
    list: RefCell<Vec<WorldInfo>>,
    /// Folder of the chosen world.
    selected: RefCell<Option<String>>,
    /// Worlds being deleted (instance, folder): it can wait for a backup of the instance.
    deleting: RefCell<HashSet<(String, String)>>,
    running: Cell<bool>,
    /// Number of the last read requested: only its answer is applied.
    list_seq: Cell<u64>,
    /// The last one answered.
    list_seen: Cell<u64>,
    revision: Cell<i32>,
    items: Rc<VecModel<WorldItem>>,
    packs: Rc<VecModel<DatapackItem>>,
    /// icon.png files already read (`None` = could not be done: landscape placeholder), of the
    /// worlds in the list and at most [`ICON_SIDE`]² each.
    icons: RefCell<HashMap<PathBuf, Option<Image>>>,
}

impl Worlds {
    pub fn new(
        ui: &MainWindow,
        detail: &Rc<InstanceDetail>,
        actions: Box<dyn WorldActions>,
        now: Box<dyn Fn() -> i64>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            detail: detail.clone(),
            actions,
            now,
            instance: RefCell::default(),
            list: RefCell::default(),
            selected: RefCell::default(),
            deleting: RefCell::default(),
            running: Cell::new(false),
            list_seq: Cell::new(0),
            list_seen: Cell::new(0),
            revision: Cell::new(0),
            items: Rc::new(VecModel::default()),
            packs: Rc::new(VecModel::default()),
            icons: RefCell::default(),
        });
        WORLDS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<WorldsState>();
        st.set_items(ModelRc::from(me.items.clone()));
        st.set_datapacks(ModelRc::from(me.packs.clone()));
        st.on_name_valid(|n| !n.trim().is_empty());
        on!(me, st, on_select, |w, folder| w.select(&folder));
        on!(me, st, on_rename, |w, name| w.rename(&name));
        on!(me, st, on_set_mode, |w, i| w.patch(WorldPatch {
            game_mode: MODES.get(i as usize).copied(),
            ..Default::default()
        }));
        on!(me, st, on_set_difficulty, |w, i| w.patch(WorldPatch {
            difficulty: DIFFICULTIES.get(i as usize).copied(),
            ..Default::default()
        }));
        on!(me, st, on_set_hardcore, |w, v| w.patch(WorldPatch {
            hardcore: Some(v),
            ..Default::default()
        }));
        on!(me, st, on_set_cheats, |w, v| w.patch(WorldPatch {
            allow_commands: Some(v),
            ..Default::default()
        }));
        on!(me, st, on_set_datapack, |w, name, v| w
            .with_world(|i, f| w.actions.set_datapack(i, f, &name, v)));
        on!(me, st, on_remove_datapack, |w, name| w
            .with_world(|i, f| w.actions.remove_datapack(i, f, &name)));
        on!(me, st, on_add_datapacks, |w| w
            .with_world(|i, f| w.actions.add_datapacks(i, f)));
        on!(me, st, on_delete, |w| w.delete());
        on!(me, st, on_open_folder, |w| w.open_folder());
        on!(me, st, on_view_3d, |w| w.view_3d());
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            if let Some(w) = weak.upgrade() {
                w.on_detail(e);
            }
        });
        // The open game blocks editing; when it closes, the list may have changed
        // (invalidateInstanceData).
        let weak = Rc::downgrade(&me);
        detail.controller().on_refresh(move |m| {
            if let Some(w) = weak.upgrade() {
                let Some(id) = w.instance.borrow().clone() else {
                    return;
                };
                let running = m.phase(&id) == Phase::Running;
                if w.running.replace(running) != running {
                    w.set_running(running);
                    if !running
                        && w.detail.tab() == InstanceTab::Worlds
                        && w.detail.id().as_deref() == Some(id.as_str())
                    {
                        w.request_list(&id);
                    }
                }
            }
        });
        me
    }

    pub fn lang(&self) -> String {
        self.detail.lang()
    }

    fn on_detail(&self, e: &DetailEvent) {
        match *e {
            DetailEvent::Shown { id, tab } => {
                if self.instance.borrow().as_deref() != Some(id) {
                    self.reset(Some(id));
                }
                if tab == InstanceTab::Worlds {
                    self.load();
                }
            }
            DetailEvent::Closed => self.reset(None),
            _ => {}
        }
    }

    /// Forgets the list (another instance or back to Instances).
    fn reset(&self, id: Option<&str>) {
        *self.instance.borrow_mut() = id.map(str::to_owned);
        self.list_seen.set(self.list_seq.get());
        self.list.borrow_mut().clear();
        self.icons.borrow_mut().clear();
        *self.selected.borrow_mut() = None;
        self.items.set_vec(Vec::new());
        self.packs.set_vec(Vec::new());
        let running = id
            .is_some_and(|id| self.detail.controller().model.borrow().phase(id) == Phase::Running);
        self.running.set(running);
        self.set_running(running);
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<WorldsState>();
            st.set_error("".into());
            st.set_error_detail("".into());
            st.set_loading(false);
            st.set_rename_open(false);
            st.set_delete_open(false);
            st.set_remove_pack("".into());
        }
    }

    fn set_running(&self, running: bool) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<WorldsState>().set_running(running);
        }
    }

    /// Requests the list (when the tab is shown).
    pub fn load(&self) {
        let Some(id) = self.instance.borrow().clone() else {
            return;
        };
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<WorldsState>().set_loading(true);
        }
        self.request_list(&id);
    }

    /// Requests the list again. Only the last requested answer counts.
    fn request_list(&self, id: &str) {
        let seq = self.list_seq.get() + 1;
        self.list_seq.set(seq);
        self.actions.list(id, seq);
    }

    /// [`Self::listed_seq`] with the last read requested.
    pub fn listed(&self, instance: &str, result: Result<Vec<WorldInfo>, Failure>) {
        self.listed_seq(instance, self.list_seq.get(), result);
    }

    /// After a change: a read already under way may bring what there was before it, so its answer
    /// does not count and the list is requested again.
    fn discard_read_under_way(&self, id: &str) {
        if self.list_seen != self.list_seq {
            self.request_list(id);
        }
    }

    /// Result of [`WorldActions::list`], with the `seq` of its request: if another read was
    /// already requested, this answer does not count.
    pub fn listed_seq(&self, instance: &str, seq: u64, result: Result<Vec<WorldInfo>, Failure>) {
        if seq != self.list_seq.get() || self.instance.borrow().as_deref() != Some(instance) {
            return;
        }
        self.list_seen.set(seq);
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<WorldsState>();
        st.set_loading(false);
        // The stamp goes at the end: the list is already applied to the model (it is not the
        // painting).
        let n = result.as_ref().map_or(0, Vec::len);
        match result {
            Ok(list) => {
                st.set_error("".into());
                st.set_error_detail("".into());
                *self.list.borrow_mut() = list;
                self.forget_icons();
                self.refresh(true);
            }
            Err(f) => {
                // With data in view they stay; without it, the error.
                if self.list.borrow().is_empty() {
                    st.set_error(f.message.into());
                    st.set_error_detail(f.detail.into());
                } else {
                    self.detail.controller().toast(&f.message, true);
                }
            }
        }
        crate::stamp!("listed", "tab=mundos n={n}");
    }

    /// Copies the list to the UI; `packs` = request the chosen world's datapacks again.
    fn refresh(&self, packs: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<WorldsState>();
        let lang = self.lang();
        let now = (self.now)();
        let list = self.list.borrow();
        let items: Vec<WorldItem> = list.iter().map(|w| self.item(w, &lang, now)).collect();
        let sel = selected_index(&list, self.selected.borrow().as_deref());
        let folder = list.get(sel).map(|w| w.folder.clone());
        drop(list);
        let before = self.selected.replace(folder.clone());
        if before.is_some() && before != folder {
            // The world of the open dialog is gone: it does not pass to the one that is chosen now.
            st.set_rename_open(false);
            st.set_delete_open(false);
            st.set_remove_pack("".into());
        }
        sync(&self.items, items);
        st.set_selected(sel as i32);
        self.bump();
        if packs {
            self.packs.set_vec(Vec::new());
            if let (Some(id), Some(folder)) = (self.instance.borrow().clone(), folder) {
                st.set_datapacks_loading(true);
                self.actions.list_datapacks(&id, &folder);
            }
        }
    }

    /// The panel controls go back to the world's value.
    fn bump(&self) {
        self.revision.set(self.revision.get().wrapping_add(1));
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<WorldsState>().set_revision(self.revision.get());
        }
    }

    fn item(&self, w: &WorldInfo, lang: &str, now: i64) -> WorldItem {
        let ctl = self.detail.controller();
        let instance = self.instance.borrow().clone().unwrap_or_default();
        let mc = ctl.model.borrow().by_id(&instance).map(|r| r.mc.clone());
        let (icon, icon_large) = match self.icon(w.icon.as_deref()) {
            Some(img) => (img.clone(), img),
            None => {
                // BlockLandscape(seed: folder, block: size / 8) inside the border.
                (
                    ctl.landscape(&w.folder, 52.0 / 8.0, 50.0, 50.0),
                    ctl.landscape(&w.folder, 72.0 / 8.0, 70.0, 70.0),
                )
            }
        };
        WorldItem {
            folder: w.folder.as_str().into(),
            name: w.name.as_str().into(),
            mode: mode_index(w.game_mode),
            difficulty: difficulty_index(w.difficulty),
            hardcore: w.hardcore == Some(true),
            cheats: w.cheats == Some(true),
            last_ago: last_ago(now, w.last_played_ms),
            size: i18n::format_bytes(lang, w.size_bytes).into(),
            version: other_version(w.version_name.as_deref(), mc.as_deref()).into(),
            error: w
                .error_notice
                .as_ref()
                .map(|n| core_notice::text(lang, n))
                .or_else(|| w.error.clone())
                .unwrap_or_default()
                .into(),
            icon,
            icon_large,
            deleting: self
                .deleting
                .borrow()
                .contains(&(instance, w.folder.clone())),
        }
    }

    /// icon.png of the world (64 × 64: it is read here, once).
    fn icon(&self, path: Option<&Path>) -> Option<Image> {
        let path = path?;
        self.icons
            .borrow_mut()
            .entry(path.to_owned())
            .or_insert_with(|| load_icon(path))
            .clone()
    }

    /// Releases the icons of worlds that are no longer in the list.
    fn forget_icons(&self) {
        let list = self.list.borrow();
        self.icons
            .borrow_mut()
            .retain(|p, _| list.iter().any(|w| w.icon.as_deref() == Some(p.as_path())));
    }

    /// Bytes of pixels of the stored icons. It is `pub` only for the integration tests, which
    /// do not see `cfg(test)`.
    #[doc(hidden)]
    pub fn icons_bytes(&self) -> usize {
        let px = |m: &Image| m.size().width as usize * m.size().height as usize * 4;
        self.icons.borrow().values().flatten().map(px).sum()
    }

    fn current(&self) -> Option<(String, WorldInfo)> {
        let id = self.instance.borrow().clone()?;
        let folder = self.selected.borrow().clone()?;
        let w = self
            .list
            .borrow()
            .iter()
            .find(|w| w.folder == folder)?
            .clone();
        Some((id, w))
    }

    /// `f(instance, folder)` of the chosen world.
    fn with_world(&self, f: impl FnOnce(&str, &str)) {
        if let Some((id, w)) = self.current() {
            f(&id, &w.folder);
        }
    }

    pub fn select(&self, folder: &str) {
        if self.selected.borrow().as_deref() == Some(folder) {
            return;
        }
        *self.selected.borrow_mut() = Some(folder.to_owned());
        self.refresh(true);
    }

    fn rename(&self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.with_world(|id, folder| self.actions.rename(id, folder, name));
    }

    fn patch(&self, patch: WorldPatch) {
        self.with_world(|id, folder| self.actions.update(id, folder, patch));
    }

    fn delete(&self) {
        let Some((id, w)) = self.current() else {
            return;
        };
        let key = (id.clone(), w.folder.clone());
        if self.deleting.borrow_mut().insert(key) {
            self.actions.delete(&id, &w.folder, &w.name);
            self.refresh(false);
        }
    }

    fn open_folder(&self) {
        if let (Some(d), Some(folder)) = (self.detail.detail(), self.selected.borrow().clone()) {
            self.actions
                .open_folder(&d.game_dir.join("saves").join(folder));
        }
    }

    fn view_3d(&self) {
        let language = self.lang();
        let texts = VIEWER_TEXTS
            .map(|key| (key.to_owned(), i18n::text(&language, key)))
            .into();
        self.with_world(|id, folder| {
            self.set_opening_3d(true);
            let texts = ViewerTexts { language, texts };
            self.actions.view_3d(id, folder, texts);
        });
    }

    fn set_opening_3d(&self, opening: bool) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<WorldsState>().set_opening_3d(opening);
        }
    }

    /// Result of [`WorldActions::view_3d`].
    pub fn viewer_opened(&self, result: Result<(), ViewerFailure>) {
        self.set_opening_3d(false);
        if let Err(f) = result {
            let message = f.message(&self.lang());
            self.detail.controller().toast(&message, true);
        }
    }

    /// Result of renaming or changing a world: the new world or the error (notice and the
    /// controls go back to their value).
    pub fn changed(&self, instance: &str, result: Result<WorldInfo, Failure>) {
        if self.instance.borrow().as_deref() != Some(instance) {
            return;
        }
        match result {
            Ok(w) => {
                if let Some(x) = self
                    .list
                    .borrow_mut()
                    .iter_mut()
                    .find(|x| x.folder == w.folder)
                {
                    *x = w;
                }
                self.refresh(false);
                self.discard_read_under_way(instance);
            }
            Err(f) => {
                self.detail.controller().toast(&f.message, true);
                self.bump();
            }
        }
    }

    /// Resultado de [`WorldActions::delete`].
    pub fn deleted(&self, instance: &str, folder: &str, name: &str, result: Result<(), Failure>) {
        self.deleting
            .borrow_mut()
            .remove(&(instance.to_owned(), folder.to_owned()));
        if self.instance.borrow().as_deref() != Some(instance) {
            // It may have waited for minutes: a failure is also said on another page.
            if let Err(f) = result {
                self.not_deleted_elsewhere(name, &f);
            }
            return;
        }
        match result {
            Ok(()) => {
                self.list.borrow_mut().retain(|w| w.folder != folder);
                self.forget_icons();
                let msg = i18n::text(&self.lang(), "worldDeleted").replace("{name}", name);
                self.detail.controller().toast(&msg, false);
                self.refresh(true);
                self.discard_read_under_way(instance);
            }
            Err(f) => {
                self.detail.controller().toast(&f.message, true);
                self.refresh(false);
                // Its folder may be gone (deleted in the file manager).
                self.load();
            }
        }
    }

    /// The world `name` was not deleted, and its instance is not the one in view.
    fn not_deleted_elsewhere(&self, name: &str, f: &Failure) {
        let lang = self.lang();
        let reason = match f.kind.as_str() {
            // The world went to the trash with its instance.
            "instance_not_found" => return,
            // The usual text says "this instance".
            "instance_running" => i18n::text(&lang, "worldLockedRunning"),
            _ => f.message.clone(),
        };
        let msg = i18n::text(&lang, "worldNotDeleted");
        let msg = fill(msg, &[("reason", &reason), ("name", name)]);
        self.detail.controller().toast(&msg, true);
    }

    /// Resultado de [`WorldActions::list_datapacks`].
    pub fn datapacks_listed(
        &self,
        instance: &str,
        world: &str,
        result: Result<Vec<DatapackInfo>, Failure>,
    ) {
        let current = self.instance.borrow().as_deref() == Some(instance)
            && self.selected.borrow().as_deref() == Some(world);
        if !current {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<WorldsState>().set_datapacks_loading(false);
        match result {
            Ok(list) => {
                let lang = self.lang();
                let items: Vec<DatapackItem> = list
                    .iter()
                    .map(|p| DatapackItem {
                        name: p.name.as_str().into(),
                        is_dir: p.is_dir,
                        enabled: p.enabled,
                        size: i18n::format_bytes(&lang, p.size_bytes).into(),
                    })
                    .collect();
                // Not all of them again: the switch in use would lose the focus.
                sync(&self.packs, items);
                self.bump();
            }
            Err(f) => {
                self.packs.set_vec(Vec::new());
                self.detail.controller().toast(&f.message, true);
            }
        }
    }

    /// Result of enabling, removing or adding datapacks: notice if it failed and the list again
    /// (like `ref.invalidate(datapacksProvider)`).
    pub fn datapack_done(&self, instance: &str, world: &str, result: Result<(), Failure>) {
        if self.instance.borrow().as_deref() != Some(instance) {
            return;
        }
        if let Err(f) = result {
            self.detail.controller().toast(&f.message, true);
        }
        if self.selected.borrow().as_deref() == Some(world) {
            self.actions.list_datapacks(instance, world);
        }
    }
}

/// [`WorldActions`] against the core.
pub struct CoreWorlds(pub Backend);

/// Translates the error on the UI thread (with the language of that moment).
fn fail(w: &Worlds, e: &lcore::Error) -> Failure {
    Failure::new(&w.lang(), e)
}

impl WorldActions for CoreWorlds {
    fn list(&self, instance: &str, seq: u64) {
        let (core, id) = (self.0.core.clone(), instance.to_owned());
        self.0.rt.spawn(async move {
            let r = core.list_worlds(&id).await;
            post(move |w| w.listed_seq(&id, seq, r.map_err(|e| fail(w, &e))));
        });
    }

    fn rename(&self, instance: &str, folder: &str, name: &str) {
        let (core, id, folder, name) = (
            self.0.core.clone(),
            instance.to_owned(),
            folder.to_owned(),
            name.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = core.rename_world(&id, &folder, &name).await;
            post(move |w| w.changed(&id, r.map_err(|e| fail(w, &e))));
        });
    }

    fn update(&self, instance: &str, folder: &str, patch: WorldPatch) {
        let (core, id, folder) = (self.0.core.clone(), instance.to_owned(), folder.to_owned());
        self.0.rt.spawn(async move {
            let r = core.update_world(&id, &folder, patch).await;
            post(move |w| w.changed(&id, r.map_err(|e| fail(w, &e))));
        });
    }

    fn delete(&self, instance: &str, folder: &str, name: &str) {
        let (core, id, folder, name) = (
            self.0.core.clone(),
            instance.to_owned(),
            folder.to_owned(),
            name.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = core.delete_world(&id, &folder).await;
            post(move |w| w.deleted(&id, &folder, &name, r.map_err(|e| fail(w, &e))));
        });
    }

    fn list_datapacks(&self, instance: &str, world: &str) {
        let (core, id, world) = (self.0.core.clone(), instance.to_owned(), world.to_owned());
        self.0.rt.spawn(async move {
            let r = core.list_datapacks(&id, &world).await;
            post(move |w| w.datapacks_listed(&id, &world, r.map_err(|e| fail(w, &e))));
        });
    }

    fn set_datapack(&self, instance: &str, world: &str, name: &str, enabled: bool) {
        let (core, id, world, name) = (
            self.0.core.clone(),
            instance.to_owned(),
            world.to_owned(),
            name.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = core.set_datapack_enabled(&id, &world, &name, enabled).await;
            post(move |w| w.datapack_done(&id, &world, r.map_err(|e| fail(w, &e))));
        });
    }

    fn remove_datapack(&self, instance: &str, world: &str, name: &str) {
        let (core, id, world, name) = (
            self.0.core.clone(),
            instance.to_owned(),
            world.to_owned(),
            name.to_owned(),
        );
        self.0.rt.spawn(async move {
            let r = core.remove_datapack(&id, &world, &name).await;
            post(move |w| w.datapack_done(&id, &world, r.map_err(|e| fail(w, &e))));
        });
    }

    fn add_datapacks(&self, instance: &str, world: &str) {
        let (core, id, world) = (self.0.core.clone(), instance.to_owned(), world.to_owned());
        self.0.rt.spawn(async move {
            let Some(files) = rfd::AsyncFileDialog::new()
                .add_filter("Datapack", &["zip", "ZIP"])
                .pick_files()
                .await
            else {
                return;
            };
            let paths: Vec<PathBuf> = files.iter().map(|f| f.path().to_owned()).collect();
            let r = add_all(&core, &id, &world, &paths).await;
            post(move |w| w.datapack_done(&id, &world, r.map_err(|e| fail(w, &e))));
        });
    }

    fn open_folder(&self, path: &Path) {
        crate::instance::open_path(path);
    }

    fn view_3d(&self, instance: &str, folder: &str, texts: ViewerTexts) {
        let (core, id, folder) = (self.0.core.clone(), instance.to_owned(), folder.to_owned());
        self.0.rt.spawn(async move {
            let result = match core.open_world_viewer(&id, &folder, texts).await {
                Ok(address) => {
                    let opened =
                        tokio::task::spawn_blocking(move || webbrowser::open(address.as_str()));
                    // Its error could name the address, that has the key.
                    match opened.await {
                        Ok(Ok(())) => Ok(()),
                        _ => Err(ViewerFailure::Browser),
                    }
                }
                Err(e) => Err(ViewerFailure::World(e)),
            };
            post(move |w| w.viewer_opened(result));
        });
    }
}

/// Copies each `.zip` to the world; continues with the rest if one fails and returns the
/// first error.
pub async fn add_all(
    core: &lcore::Core,
    instance: &str,
    world: &str,
    paths: &[PathBuf],
) -> lcore::Result<()> {
    let mut first = None;
    for p in paths {
        if let Err(e) = core.add_datapack(instance, world, p).await {
            first.get_or_insert(e);
        }
    }
    first.map_or(Ok(()), Err)
}

impl WorldActions for crate::fixtures::Recorder {
    fn list(&self, instance: &str, _: u64) {
        self.push(format!("worlds {instance}"));
    }
    fn rename(&self, instance: &str, folder: &str, name: &str) {
        self.push(format!("rename-world {instance} {folder} {name}"));
    }
    fn update(&self, instance: &str, folder: &str, patch: WorldPatch) {
        self.push(format!("update-world {instance} {folder} {patch:?}"));
    }
    fn delete(&self, instance: &str, folder: &str, name: &str) {
        self.push(format!("delete-world {instance} {folder} {name}"));
    }
    fn list_datapacks(&self, instance: &str, world: &str) {
        self.push(format!("datapacks {instance} {world}"));
    }
    fn set_datapack(&self, instance: &str, world: &str, name: &str, enabled: bool) {
        self.push(format!("set-datapack {instance} {world} {name} {enabled}"));
    }
    fn remove_datapack(&self, instance: &str, world: &str, name: &str) {
        self.push(format!("remove-datapack {instance} {world} {name}"));
    }
    fn add_datapacks(&self, instance: &str, world: &str) {
        self.push(format!("add-datapacks {instance} {world}"));
    }
    fn open_folder(&self, path: &Path) {
        self.push(format!("open-folder {}", path.display()));
    }
    fn view_3d(&self, instance: &str, folder: &str, texts: ViewerTexts) {
        let map = &texts.texts["worldViewerMap"];
        self.push(format!(
            "view-3d {instance} {folder} {} {map}",
            texts.language
        ));
    }
}

/// Side of an already stored world icon. It is painted at 52 and 72 px with
/// `image-fit: cover`: double keeps a 2x sharp and each icon takes at most 64 KiB, not the
/// 16 MiB that a 2048×2048 `icon.png` can decode to.
pub const ICON_SIDE: u32 = 128;

/// Reads the `icon.png` of a world. A downloaded world brings whatever its author wants: a
/// flat 8192×8192 PNG weighs a few KB and `Image::load_from_path` decoded all of it
/// (256 MiB). Here it goes through [`crate::media::decode_rgba`] (cap of
/// [`MAX_DECODED`](crate::media::MAX_DECODED)), the file cannot exceed
/// [`MAX_BYTES`](crate::media::MAX_BYTES) and what comes out is the central square shrunk to
/// at most [`ICON_SIDE`] (as `cover` paints it).
pub fn load_icon(path: &Path) -> Option<Image> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(crate::media::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > crate::media::MAX_BYTES {
        return None;
    }
    let rgba = crate::media::decode_rgba(&bytes)?;
    let side = rgba.width().min(rgba.height());
    let square = image::imageops::crop_imm(
        &rgba,
        (rgba.width() - side) / 2,
        (rgba.height() - side) / 2,
        side,
        side,
    )
    .to_image();
    let square = if side > ICON_SIDE {
        image::imageops::resize(
            &square,
            ICON_SIDE,
            ICON_SIDE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        square
    };
    Some(Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
        square.as_raw(),
        square.width(),
        square.height(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segmentos_y_desconocidos() {
        assert_eq!(mode_index(Some(GameMode::Survival)), 0);
        assert_eq!(mode_index(Some(GameMode::Spectator)), 3);
        assert_eq!(mode_index(None), -1);
        assert_eq!(difficulty_index(Some(Difficulty::Normal)), 2);
        assert_eq!(difficulty_index(None), -1);
    }

    #[test]
    fn hace_cuanto() {
        assert_eq!(last_ago(10_000, Some(9_000_000)), 1000);
        assert_eq!(last_ago(10_000, None), -1);
        // Reloj atrasado: «ahora», no negativo.
        assert_eq!(last_ago(10, Some(50_000)), 0);
    }

    #[test]
    fn la_version_solo_si_es_otra() {
        assert_eq!(other_version(Some("1.21.1"), Some("1.21.4")), "1.21.1");
        assert_eq!(other_version(Some("1.21.4"), Some("1.21.4")), "");
        assert_eq!(other_version(None, Some("1.21.4")), "");
        // Without the instance there is nothing to compare with: it is said.
        assert_eq!(other_version(Some("1.21.1"), None), "1.21.1");
    }

    /// `level.dat` has the name of the version and the instance its id: in snapshots,
    /// pre-releases and release candidates they are written differently.
    #[test]
    fn a_world_of_the_same_snapshot_is_not_of_another_version() {
        for (name, id) in [
            ("25w14a", "25w14a"),
            ("26.1 Snapshot 3", "26.1-snapshot-3"),
            ("1.21.11 Release Candidate 1", "1.21.11-rc1"),
            ("1.21.11 Pre-Release 3", "1.21.11-pre3"),
        ] {
            assert_eq!(other_version(Some(name), Some(id)), "", "{id}");
        }
        let other = "26.1 Snapshot 3";
        assert_eq!(other_version(Some(other), Some("26.1-snapshot-4")), other);
    }

    #[test]
    fn elegido_o_el_primero() {
        let list = crate::fixtures::worlds::sample_worlds();
        assert_eq!(selected_index(&list, Some("Hardcore 2")), 2);
        assert_eq!(selected_index(&list, Some("borrado")), 0);
        assert_eq!(selected_index(&list, None), 0);
    }
}
