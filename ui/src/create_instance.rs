//! «Nueva instancia» ("New instance") dialog (create_instance_dialog.dart): name, Minecraft
//! version (with or without snapshots, with search), loader and loader version. On create,
//! it reloads the list, notifies and opens the new instance.
//!
//! The version and loader selector ([`Picker`]) is shared with «Cambiar versión» ("Change
//! version") (`change_version.rs`). Its logic is pure and tested here; the [`CreateInstance`]
//! controller only copies it to `CreateInstanceState`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use tokio::task::{AbortHandle, JoinHandle};

use crate::accounts::fill;
use crate::backend::Backend;
use crate::controller::{Controller, sync};
use crate::core_notice;
use crate::errors::Failure;
use crate::instances::{edition_label, loader_label};
use crate::{
    CreateInstanceState, EditionInfo, EngineRow, MainWindow, PickerData, SelectOption, VersionRow,
    i18n,
};
use lcore::instance::{Edition, LoaderKind};
use lcore::notice::Notice;

/// Loaders that can be chosen when creating or changing version (`kCreatableLoaders`).
pub const LOADERS: [&str; 5] = ["vanilla", "fabric", "quilt", "forge", "neoforge"];

/// Horizon (Rust client): only when creating, and the "loader" version is the build. It
/// brings its own Minecraft version, so the list is not used.
pub const HORIZON: &str = "horizon";

/// Minecraft Bedrock: instead of the Java version list there is an engine selector, and
/// the "loader version" is the build (`None` = the one the engine has).
pub const BEDROCK: &str = "bedrock";

/// Which edition a loader belongs to: Bedrock and Horizon are their own and everything
/// else is Java.
pub fn edition_of(loader: &str) -> &'static str {
    LoaderKind::parse(loader)
        .map_or(Edition::Java, |k| k.edition())
        .as_str()
}

/// A Bedrock engine as the selector shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Engine {
    pub id: String,
    pub name: String,
    /// Funciona en este sistema.
    pub available: bool,
    pub installed: bool,
    pub version: Option<String>,
    pub install: EngineInstall,
    pub chooses_version: bool,
    /// Fixed notice of the engine (via Android).
    pub warning: Option<String>,
    /// The detected version is not from the tested series; the text appears in the UI's
    /// language.
    pub version_warning: Option<Notice>,
}

/// What the button of a missing engine does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineInstall {
    /// «Instalar» ("Install"): Shard downloads it and checks it.
    Verified,
    /// «Instalar»: abre la ficha de la Microsoft Store.
    Store(String),
    /// «Cómo instalar» ("How to install"): opens the engine's page.
    Page(String),
}

impl Engine {
    /// The Android route (mcpelauncher): the last resort, not the default engine.
    pub fn is_android(&self) -> bool {
        lcore::bedrock::EngineId::parse(&self.id).is_some_and(|id| id.android())
    }
}

/// The engine Bedrock opens with if nobody chooses another: the first one that works on
/// this system and is not the Android route. If that one is not installed and the Android
/// route is, the Android one.
pub fn default_engine(list: &[Engine]) -> Option<&Engine> {
    let main = list.iter().find(|e| e.available && !e.is_android());
    match main {
        Some(m) if m.installed => Some(m),
        _ => list
            .iter()
            .find(|e| e.available && e.installed && e.is_android())
            .or(main)
            .or_else(|| list.iter().find(|e| e.available)),
    }
}

impl From<lcore::bedrock::EngineStatus> for Engine {
    fn from(e: lcore::bedrock::EngineStatus) -> Self {
        use lcore::bedrock::InstallHint;
        Self {
            id: e.id.as_str().into(),
            name: e.name.into(),
            available: e.available,
            // The dialog creates instances of the normal Minecraft: with only Preview from the
            // Store, that one is still to be installed.
            installed: e
                .detected
                .as_ref()
                .is_some_and(|d| d.version.is_some() || d.preview_version.is_none()),
            version: e.detected.and_then(|d| d.version),
            install: match e.install {
                InstallHint::Verified { .. } => EngineInstall::Verified,
                InstallHint::Store { uri } => EngineInstall::Store(uri),
                InstallHint::Page { url } => EngineInstall::Page(url),
            },
            chooses_version: e.chooses_version,
            warning: e.warning.map(str::to_owned),
            version_warning: e.version_warning_notice,
        }
    }
}

/// Name of an edition to display («Java», «Bedrock», «Horizon»).
pub fn edition_name(lang: &str, edition: &str) -> String {
    edition_label(lang, Edition::parse(edition).unwrap_or(Edition::Java))
}

/// A Minecraft version (`VersionView`): id and type (`release`, `snapshot`...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub id: String,
    pub kind: String,
}

impl Version {
    pub fn new(id: &str, kind: &str) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
        }
    }
}

/// From the core's manifest, what the dialog offers: releases and, if requested,
/// snapshots (the bridge's `list_versions`).
pub fn from_manifest(entries: Vec<lcore::meta::ManifestEntry>, snapshots: bool) -> Vec<Version> {
    entries
        .into_iter()
        .filter(|v| v.kind == "release" || (snapshots && v.kind == "snapshot"))
        .map(|v| Version {
            id: v.id,
            kind: v.kind,
        })
        .collect()
}

/// Latest release in the list (the «Última» ("Latest") label).
pub fn latest_release(list: &[Version]) -> Option<&str> {
    list.iter()
        .find(|v| v.kind == "release")
        .map(|v| v.id.as_str())
}

/// Version chosen on load: the latest release or, if there is none, the first.
pub fn default_version(list: &[Version]) -> Option<&str> {
    latest_release(list).or(list.first().map(|v| v.id.as_str()))
}

/// Versions whose id contains the search (case-insensitive, trimmed at the edges).
pub fn filter<'a>(list: &'a [Version], query: &str) -> Vec<&'a Version> {
    let q = query.trim().to_lowercase();
    list.iter()
        .filter(|v| q.is_empty() || v.id.to_lowercase().contains(&q))
        .collect()
}

/// Nombre propuesto: «Minecraft 1.21.5» o «Fabric 1.21.5».
pub fn suggested_name(lang: &str, loader: &str, mc: &str) -> String {
    match loader {
        "vanilla" => format!("Minecraft {mc}"),
        HORIZON => "Horizon".into(),
        BEDROCK => "Bedrock".into(),
        _ => format!("{} {mc}", loader_label(lang, loader)),
    }
}

/// «1.21.4 · Fabric» (`versionLine`).
pub fn version_line(lang: &str, mc: &str, loader: &str) -> String {
    format!("{mc} · {}", loader_label(lang, loader))
}

/// Something being loaded, already loaded or failed.
#[derive(Clone, Debug, PartialEq)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(Failure),
}

/// What the selector needs to request from the core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Versions {
        snapshots: bool,
    },
    LoaderVersions {
        loader: String,
        mc: String,
    },
    /// Motores de Bedrock.
    Engines,
}

/// Version and loader selector (`VersionPicker`, `LoaderOption`, `LoaderVersionBox`)
/// with the lists that already arrived (like Flutter's `FutureProvider.family`, they are
/// not requested again).
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub snapshots: bool,
    pub query: String,
    pub mc: Option<String>,
    pub loader: String,
    /// `None` = the most recent.
    pub loader_version: Option<String>,
    /// What it opened with (Minecraft, loader and its version): coming back to it is no change.
    opened: (Option<String>, String, Option<String>),
    versions: HashMap<bool, Load<Vec<Version>>>,
    loader_versions: HashMap<(String, String), Load<Vec<String>>>,
    /// Motor de Bedrock elegido.
    pub engine: Option<String>,
    engines: Option<Load<Vec<Engine>>>,
    /// Engine being installed (it cannot be pressed again).
    pub installing: Option<String>,
    /// Requests the engines even if the loader is not Bedrock (the Bedrock card needs to know
    /// how it would open before it is chosen).
    pub want_engines: bool,
}

impl Picker {
    pub fn new(mc: Option<String>, loader: &str, loader_version: Option<String>) -> Self {
        Self {
            snapshots: false,
            query: String::new(),
            opened: (mc.clone(), loader.to_owned(), loader_version.clone()),
            mc,
            loader: loader.to_owned(),
            loader_version,
            versions: HashMap::new(),
            loader_versions: HashMap::new(),
            engine: None,
            engines: None,
            installing: None,
            want_engines: false,
        }
    }

    /// Bedrock engines, if they have arrived.
    pub fn engines(&self) -> Option<&[Engine]> {
        match &self.engines {
            Some(Load::Ready(l)) => Some(l),
            _ => None,
        }
    }

    /// The chosen engine, if it is in the list.
    fn chosen_engine(&self) -> Option<&Engine> {
        let id = self.engine.as_deref()?;
        self.engines()?.iter().find(|e| e.id == id)
    }

    pub fn set_engines(&mut self, r: Result<Vec<Engine>, Failure>) {
        self.engines = Some(r.map_or_else(Load::Failed, Load::Ready));
        // If the chosen one no longer works (or there is none), it goes back to the default one.
        if self
            .chosen_engine()
            .is_none_or(|e| !e.available || !e.installed)
        {
            let next = self
                .engines()
                .and_then(default_engine)
                .map(|e| e.id.clone());
            if next != self.engine {
                self.engine = next;
                self.loader_version = None;
            }
        }
    }

    /// Chooses the edition of the first step: it sets the loader (Java = vanilla, unless there
    /// is already a Java one). `false` if it is not an edition.
    pub fn select_edition(&mut self, edition: &str) -> bool {
        let loader = match edition {
            "java" if edition_of(&self.loader) == "java" => return true,
            "java" => "vanilla",
            "bedrock" => BEDROCK,
            "horizon" => HORIZON,
            _ => return false,
        };
        self.select_loader(loader);
        true
    }

    /// The status line of the Bedrock card: how it would open with the engine that would be
    /// chosen automatically ("" if there is nothing to say).
    pub fn bedrock_status(&self, lang: &str) -> String {
        let t = |k: &str| i18n::text(lang, k);
        let list = match &self.engines {
            None | Some(Load::Loading) => return t("editionLoading"),
            Some(Load::Failed(_)) => return String::new(),
            Some(Load::Ready(list)) => list,
        };
        let Some(e) = self.chosen_engine().or_else(|| default_engine(list)) else {
            return t("editionBedrockNone");
        };
        match (&e.install, e.installed, &e.version) {
            (_, true, Some(v)) => t("editionBedrockReady")
                .replace("{engine}", &e.name)
                .replace("{version}", v),
            (_, true, None) => t("editionBedrockReadyNoVersion").replace("{engine}", &e.name),
            (EngineInstall::Verified, false, _) => {
                t("editionBedrockInstall").replace("{engine}", &e.name)
            }
            (EngineInstall::Store(_), false, _) => t("editionBedrockStore"),
            (EngineInstall::Page(_), false, _) => {
                t("editionBedrockHowTo").replace("{engine}", &e.name)
            }
        }
    }

    /// Chooses an engine (only an installed one: the others cannot be opened).
    pub fn select_engine(&mut self, id: &str) {
        let ok = self
            .engines()
            .is_some_and(|l| l.iter().any(|e| e.id == id && e.available && e.installed));
        if ok && self.engine.as_deref() != Some(id) {
            self.engine = Some(id.to_owned());
            self.loader_version = None;
        }
    }

    /// The instance that would be created with `name`.
    pub fn new_instance(&self, name: &str) -> Option<NewInstance> {
        if self.loader == BEDROCK {
            let engine = self.chosen_engine().filter(|e| e.installed)?.id.clone();
            return Some(NewInstance {
                name: name.to_owned(),
                mc: self
                    .loader_version
                    .clone()
                    .unwrap_or_else(|| lcore::bedrock::LATEST.to_owned()),
                loader: BEDROCK.into(),
                loader_version: Some(engine),
            });
        }
        let mc = self
            .mc
            .clone()
            .or_else(|| (self.loader == HORIZON).then(String::new))?;
        Some(NewInstance {
            name: name.to_owned(),
            mc,
            loader: self.loader.clone(),
            loader_version: self.chosen_loader_version(),
        })
    }

    /// Version list of the current view (with or without snapshots).
    pub fn versions(&self) -> Option<&Load<Vec<Version>>> {
        self.versions.get(&self.snapshots)
    }

    /// Did `a` come out before `b`? The lists go from newest to oldest, like the manifest;
    /// `None` if none of those that arrived has both.
    pub fn came_before(&self, a: &str, b: &str) -> Option<bool> {
        self.versions.values().find_map(|load| {
            let Load::Ready(list) = load else { return None };
            let at = |id: &str| list.iter().position(|v| v.id == id);
            Some(at(a)? > at(b)?)
        })
    }

    /// Versions of the chosen loader for the chosen version (`None` = not requested yet, or
    /// not needed: vanilla or no version).
    pub fn loader_versions(&self) -> Option<&Load<Vec<String>>> {
        let mc = self.loader_mc()?;
        if self.loader == "vanilla" {
            return None;
        }
        self.loader_versions.get(&(self.loader.clone(), mc))
    }

    /// Minecraft version with which the loader's are requested. Horizon does not depend on it
    /// (`""`).
    fn loader_mc(&self) -> Option<String> {
        if self.loader == BEDROCK {
            // The builds belong to the engine: only of an installed one that allows choosing.
            self.chosen_engine()
                .filter(|e| e.installed && e.chooses_version)
                .map(|e| e.id.clone())
        } else if self.loader == HORIZON {
            Some(String::new())
        } else {
            self.mc.clone()
        }
    }

    /// There is what is needed to create (Horizon does not use the version list).
    pub fn ready(&self) -> bool {
        match self.loader.as_str() {
            BEDROCK => self.chosen_engine().is_some_and(|e| e.installed),
            HORIZON => true,
            _ => self.mc.is_some() && !self.without_loader_versions(),
        }
    }

    /// The official list arrived and the loader has nothing for that Minecraft: the instance
    /// could never be opened. If it could not be read, that is not known.
    pub fn without_loader_versions(&self) -> bool {
        self.loader != HORIZON
            && self.loader != BEDROCK
            && matches!(self.loader_versions(), Some(Load::Ready(l)) if l.is_empty())
    }

    /// The one already chosen keeps the loader version: a click on it does not go back to the
    /// latest.
    pub fn select_mc(&mut self, id: &str) {
        if self.mc.as_deref() != Some(id) {
            self.mc = Some(id.to_owned());
            self.reset_loader_version();
        }
        self.retry_failed();
    }

    /// Like [`Self::select_mc`], with Enter or a click.
    pub fn select_loader(&mut self, loader: &str) {
        if self.loader != loader {
            self.loader = loader.to_owned();
            self.reset_loader_version();
        }
        self.retry_failed();
    }

    /// A loader version does not carry over to another loader or Minecraft version: it goes back
    /// to the latest or, back on what the dialog opened with, to the one it had there (the arrows
    /// choose each loader they pass by).
    fn reset_loader_version(&mut self) {
        let (mc, loader, version) = &self.opened;
        let back = self.mc == *mc && self.loader == *loader;
        self.loader_version = if back { version.clone() } else { None };
    }

    /// Switches between releases only and with snapshots.
    pub fn set_snapshots(&mut self, snapshots: bool) {
        self.snapshots = snapshots;
        self.retry_failed();
    }

    /// Choosing again after a failure (there is no «Reintentar» ("Retry") button): it forgets
    /// the error of what is shown so that [`Self::requests`] requests it again.
    fn retry_failed(&mut self) {
        if matches!(self.engines, Some(Load::Failed(_))) {
            self.engines = None;
        }
        if matches!(self.versions.get(&self.snapshots), Some(Load::Failed(_))) {
            self.versions.remove(&self.snapshots);
        }
        if let Some(mc) = self.loader_mc() {
            let key = (self.loader.clone(), mc);
            if matches!(self.loader_versions.get(&key), Some(Load::Failed(_))) {
                self.loader_versions.remove(&key);
            }
        }
    }

    pub fn set_versions(&mut self, snapshots: bool, r: Result<Vec<Version>, Failure>) {
        self.versions
            .insert(snapshots, r.map_or_else(Load::Failed, Load::Ready));
    }

    pub fn set_loader_versions(&mut self, loader: &str, mc: &str, r: Result<Vec<String>, Failure>) {
        self.loader_versions.insert(
            (loader.to_owned(), mc.to_owned()),
            r.map_or_else(Load::Failed, Load::Ready),
        );
    }

    /// What is still to be requested for what is shown; it marks it as "loading" so as not to
    /// request it twice.
    pub fn requests(&mut self) -> Vec<Request> {
        let mut out = Vec::new();
        if !self.versions.contains_key(&self.snapshots) {
            self.versions.insert(self.snapshots, Load::Loading);
            out.push(Request::Versions {
                snapshots: self.snapshots,
            });
        }
        if (self.loader == BEDROCK || self.want_engines) && self.engines.is_none() {
            self.engines = Some(Load::Loading);
            out.push(Request::Engines);
        }
        if let Some(mc) = self.loader_mc()
            && self.loader != "vanilla"
            && let Entry::Vacant(e) = self
                .loader_versions
                .entry((self.loader.clone(), mc.clone()))
        {
            e.insert(Load::Loading);
            out.push(Request::LoaderVersions {
                loader: self.loader.clone(),
                mc,
            });
        }
        out
    }

    /// Loader version that is saved (`None` in vanilla or "the most recent").
    pub fn chosen_loader_version(&self) -> Option<String> {
        if self.loader == "vanilla" {
            None
        } else {
            self.loader_version.clone()
        }
    }

    /// What Slint paints.
    pub fn view(&self, lang: &str) -> PickerData {
        let (all, loading, failure): (&[Version], bool, Option<&Failure>) = match self.versions() {
            Some(Load::Ready(l)) => (l, false, None),
            Some(Load::Failed(f)) => (&[], false, Some(f)),
            Some(Load::Loading) | None => (&[], true, None),
        };
        let latest = latest_release(all);
        let rows: Vec<VersionRow> = filter(all, &self.query)
            .into_iter()
            .map(|v| VersionRow {
                id: v.id.as_str().into(),
                kind: v.kind.as_str().into(),
                latest: Some(v.id.as_str()) == latest,
            })
            .collect();
        let selected_listed = rows
            .iter()
            .any(|r| Some(r.id.as_str()) == self.mc.as_deref());
        let latest_label = i18n::text(
            lang,
            if self.loader == BEDROCK {
                "createBedrockLatest"
            } else {
                "createLoaderLatest"
            },
        );
        let mut data = PickerData {
            rows: ModelRc::new(VecModel::from(rows)),
            loading,
            error: failure
                .map(|f| f.message.as_str())
                .unwrap_or_default()
                .into(),
            error_detail: failure
                .map(|f| f.detail.as_str())
                .unwrap_or_default()
                .into(),
            snapshots: self.snapshots,
            selected: self.mc.clone().unwrap_or_default().into(),
            selected_listed,
            loader: self.loader.as_str().into(),
            lv_value: self.loader_version.clone().unwrap_or_default().into(),
            lv_label: self
                .loader_version
                .clone()
                .unwrap_or(latest_label.clone())
                .into(),
            ..Default::default()
        };
        if self.loader == BEDROCK {
            self.bedrock_view(lang, &mut data);
        }
        let only_latest = self.loader == BEDROCK
            && self
                .chosen_engine()
                .is_some_and(|e| e.installed && !e.chooses_version);
        // 0 = no field, 1 = loading, 2 = list, 3 = empty, 4 = error.
        data.lv_state = match self.loader_versions() {
            // An engine that does not allow choosing: only «La que tenga el motor» ("The one the
            // engine has").
            None if only_latest => {
                data.lv_options = ModelRc::new(VecModel::from(vec![SelectOption {
                    value: "".into(),
                    label: latest_label.into(),
                    ..Default::default()
                }]));
                2
            }
            None if self.loader_mc().is_none() || self.loader == "vanilla" => 0,
            None | Some(Load::Loading) => 1,
            Some(_) if self.without_loader_versions() => {
                let mc = self.mc.as_deref().unwrap_or_default();
                let text = i18n::text(lang, "createNoLoaderVersions")
                    .replace("{loader}", &loader_label(lang, &self.loader))
                    .replace("{mc}", mc);
                data.lv_empty = text.into();
                3
            }
            Some(Load::Ready(l)) => {
                let mut opts = vec![SelectOption {
                    value: "".into(),
                    label: latest_label.into(),
                    ..Default::default()
                }];
                // The button shows the option chosen: an instance can have a version that the
                // list no longer offers.
                if let Some(v) = self.loader_version.as_ref().filter(|v| !l.contains(v)) {
                    opts.push(SelectOption {
                        value: v.as_str().into(),
                        label: v.as_str().into(),
                        ..Default::default()
                    });
                }
                opts.extend(l.iter().map(|v| SelectOption {
                    value: v.as_str().into(),
                    label: v.as_str().into(),
                    ..Default::default()
                }));
                data.lv_options = ModelRc::new(VecModel::from(opts));
                2
            }
            Some(Load::Failed(f)) => {
                data.lv_error = f.message.as_str().into();
                data.lv_error_detail = f.detail.as_str().into();
                4
            }
        };
        data
    }

    /// Rows of the engine selector.
    fn bedrock_view(&self, lang: &str, data: &mut PickerData) {
        let t = |k: &str| i18n::text(lang, k);
        data.engine = self.engine.clone().unwrap_or_default().into();
        data.engines_state = match &self.engines {
            None | Some(Load::Loading) => 0,
            Some(Load::Ready(_)) => 1,
            Some(Load::Failed(f)) => {
                data.engines_error = f.message.as_str().into();
                data.engines_error_detail = f.detail.as_str().into();
                2
            }
        };
        let rows: Vec<EngineRow> = self
            .engines()
            .unwrap_or_default()
            .iter()
            .map(|e| {
                let installing = self.installing.as_deref() == Some(e.id.as_str());
                let status = match (e.available, e.installed, &e.version) {
                    _ if installing => t("bedrockInstalling"),
                    (false, _, _) => t("bedrockUnavailable"),
                    (true, true, Some(v)) => t("bedrockInstalled").replace("{version}", v),
                    (true, true, None) => t("bedrockInstalledNoVersion"),
                    (true, false, _) => t("bedrockNotInstalled"),
                };
                let action = match (&e.install, e.available && !e.installed && !installing) {
                    (_, false) => String::new(),
                    (EngineInstall::Page(_), true) => t("bedrockHowTo"),
                    (_, true) => t("bedrockInstall"),
                };
                let warning = if e.is_android() {
                    t("bedrockAndroidWarning")
                } else {
                    e.version_warning
                        .as_ref()
                        .map(|n| core_notice::text(lang, n))
                        .unwrap_or_default()
                };
                EngineRow {
                    id: e.id.as_str().into(),
                    name: e.name.as_str().into(),
                    status: status.into(),
                    available: e.available,
                    selectable: e.available && e.installed,
                    action: action.into(),
                    warning: if e.available {
                        warning.into()
                    } else {
                        "".into()
                    },
                }
            })
            .collect();
        data.engines = ModelRc::new(VecModel::from(rows));
        data.more_engines = self.engine.is_some()
            && self
                .engines()
                .unwrap_or_default()
                .iter()
                .any(|e| e.available && Some(&e.id) != self.engine.as_ref());
        // Windows is the only system where the Android route is not available.
        data.android_blocked = self
            .engines()
            .unwrap_or_default()
            .iter()
            .any(|e| e.is_android() && !e.available);
    }
}

/// Instance requested to be created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewInstance {
    pub name: String,
    pub mc: String,
    pub loader: String,
    pub loader_version: Option<String>,
}

/// What the dialog requests outside the UI.
pub trait CreateActions {
    /// → [`CreateInstance::versions_loaded`], through [`CreateInstance::answer`] with the same
    /// `attempt`.
    fn list_versions(&self, snapshots: bool, attempt: u64);
    /// → [`CreateInstance::loader_versions_loaded`], through [`CreateInstance::answer`] with
    /// the same `attempt`.
    fn loader_versions(&self, loader: &str, mc: &str, attempt: u64);
    /// Creates, reloads the instance list and → [`CreateInstance::created`] with the same
    /// `attempt`.
    fn create(&self, new: &NewInstance, attempt: u64);
    /// The dialog closed: what the creation was still downloading is stopped.
    fn cancel_create(&self) {}
    /// Horizon is offered. Flutter does not have it: the parity scenes leave it out.
    fn horizon(&self) -> bool {
        false
    }
    /// Bedrock is offered (not in the parity scenes either).
    fn bedrock(&self) -> bool {
        false
    }
    /// → [`CreateInstance::engines_loaded`].
    fn bedrock_engines(&self) {}
    /// «Instalar» ("Install") or «Cómo instalar» ("How to install") for a missing engine.
    fn engine_action(&self, _engine: &Engine) {}
}

thread_local! {
    static CREATE: RefCell<Option<Rc<CreateInstance>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the dialog's controller.
pub fn post(f: impl FnOnce(&CreateInstance) + Send + 'static) {
    crate::slot::post_to(&CREATE, move |x| f(x));
}

/// `f` with the dialog's controller, already on the UI thread.
pub fn with(f: impl FnOnce(&CreateInstance)) {
    crate::slot::with_slot(&CREATE, |x| f(x));
}

/// `new` with its rows in the models that `old` shows: another model recreates the rows and the
/// focused one loses the focus.
pub(crate) fn keep_rows(old: PickerData, new: PickerData) -> PickerData {
    fn keep<T: Clone + PartialEq + 'static>(old: ModelRc<T>, new: ModelRc<T>) -> ModelRc<T> {
        if let Some(model) = old.as_any().downcast_ref::<VecModel<T>>() {
            sync(model, new.iter().collect());
            return old;
        }
        new
    }
    PickerData {
        rows: keep(old.rows, new.rows),
        engines: keep(old.engines, new.engines),
        ..new
    }
}

/// State of the open dialog.
struct Session {
    picker: Picker,
    /// First step (the edition cards); `false` = the edition's form.
    picking: bool,
    name: String,
    /// The user touched the name: it is no longer suggested.
    name_edited: bool,
    /// «Crear» ("Create") was pressed (the empty-name error is shown from then on).
    touched: bool,
    busy: bool,
    error: Option<Failure>,
}

pub struct CreateInstance {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn CreateActions>,
    session: RefCell<Option<Session>>,
    /// Changes on open and on close: a result from another attempt does not touch the dialog.
    attempt: Cell<u64>,
    /// The cards of the first step. Always the same model: a new one recreates them and the
    /// focused one loses the focus.
    editions: Rc<VecModel<EditionInfo>>,
    /// Engine being installed: it goes on with the dialog closed.
    installing: RefCell<Option<String>>,
}

impl CreateInstance {
    /// Creates the controller and registers it for [`post`]. It is opened by
    /// [`CreateInstance::open`] (see [`dialog_hooks`]).
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        actions: Box<dyn CreateActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            session: RefCell::default(),
            attempt: Cell::new(0),
            editions: Rc::default(),
            installing: RefCell::default(),
        });
        CREATE.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<CreateInstanceState>();
        st.set_editions(ModelRc::from(me.editions.clone()));
        on!(me, st, on_cancel, |c| c.close());
        on!(me, st, on_create, |c| c.create());
        on!(me, st, on_name_edited, |c, t| c.update(|s| {
            s.name = t.to_string();
            s.name_edited = true;
        }));
        on!(me, st, on_search_edited, |c, t| c
            .update(|s| s.picker.query = t.to_string()));
        on!(me, st, on_snapshots, |c, v| c.update(|s| {
            s.picker.set_snapshots(v);
            s.picker.mc = None;
            // The one that is chosen next can be another.
            s.picker.loader_version = None;
        }));
        on!(me, st, on_select_version, |c, id| c
            .update(|s| s.picker.select_mc(&id)));
        on!(me, st, on_select_loader, |c, l| c
            .update(|s| s.picker.select_loader(&l)));
        on!(me, st, on_select_edition, |c, e| c.select_edition(&e));
        on!(me, st, on_back, |c| c.update(|s| s.picking = true));
        on!(me, st, on_select_engine, |c, id| c
            .update(|s| s.picker.select_engine(&id)));
        on!(me, st, on_engine_action, |c, id| c.engine_action(&id));
        on!(me, st, on_select_loader_version, |c, v| c
            .update(
                |s| s.picker.loader_version = (!v.is_empty()).then(|| v.to_string())
            ));
        me
    }

    fn lang(&self) -> String {
        self.shell.lang()
    }

    pub fn is_open(&self) -> bool {
        self.session.borrow().is_some()
    }

    /// What would be created if «Crear» ("Create") is pressed now (tests).
    pub fn pending(&self) -> Option<NewInstance> {
        let s = self.session.borrow();
        let s = s.as_ref()?;
        s.picker.new_instance(s.name.trim())
    }

    /// There are editions besides Java: the dialog starts by choosing one.
    fn has_editions(&self) -> bool {
        self.actions.horizon() || self.actions.bedrock()
    }

    /// Opens the dialog clean (vanilla, no name) and requests the versions. With other
    /// editions, it starts by choosing one; the Bedrock engines are requested right away, for
    /// the card.
    pub fn open(&self) {
        self.attempt.set(self.attempt.get() + 1);
        let mut picker = Picker::new(None, "vanilla", None);
        picker.want_engines = self.actions.bedrock();
        picker.installing = self.installing.borrow().clone();
        *self.session.borrow_mut() = Some(Session {
            picker,
            picking: self.has_editions(),
            name: String::new(),
            name_edited: false,
            touched: false,
            busy: false,
            error: None,
        });
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<CreateInstanceState>();
            st.set_search("".into());
            st.set_name("".into());
            st.set_open(true);
        }
        self.update(|_| {});
    }

    pub fn close(&self) {
        self.attempt.set(self.attempt.get() + 1);
        self.actions.cancel_create();
        *self.session.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<CreateInstanceState>().set_open(false);
        }
    }

    /// Changes the state, chooses the default version if missing, suggests the name, requests
    /// what is missing and copies it to the UI.
    fn update(&self, f: impl FnOnce(&mut Session)) {
        let lang = self.lang();
        let requests = {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            let before = (s.picker.mc.clone(), s.picker.loader.clone());
            f(s);
            // Choose the latest release on load (Flutter, after the frame).
            if s.picker.mc.is_none()
                && let Some(Load::Ready(list)) = s.picker.versions()
                && let Some(id) = default_version(list).map(str::to_owned)
            {
                s.picker.mc = Some(id);
            }
            if !s.name_edited
                && (s.picker.mc.clone(), s.picker.loader.clone()) != before
                && let Some(mc) = match s.picker.loader.as_str() {
                    // Their name does not have the version, which may not have arrived.
                    HORIZON | BEDROCK => Some(""),
                    _ => s.picker.mc.as_deref(),
                }
            {
                s.name = suggested_name(&lang, &s.picker.loader, mc);
            }
            s.picker.requests()
        };
        for r in requests {
            match r {
                Request::Versions { snapshots } => {
                    self.actions.list_versions(snapshots, self.attempt.get())
                }
                Request::LoaderVersions { loader, mc } => {
                    self.actions
                        .loader_versions(&loader, &mc, self.attempt.get())
                }
                Request::Engines => self.actions.bedrock_engines(),
            }
        }
        self.refresh();
    }

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let guard = self.session.borrow();
        let Some(s) = guard.as_ref() else { return };
        let lang = self.lang();
        let st = ui.global::<CreateInstanceState>();
        st.set_picker(keep_rows(st.get_picker(), s.picker.view(&lang)));
        st.set_name_suggested(!s.name_edited);
        if st.get_name().as_str() != s.name {
            st.set_name(s.name.as_str().into());
        }
        let name_error = if s.touched && s.name.trim().is_empty() {
            i18n::text(&lang, "createNameRequired").into()
        } else {
            SharedString::new()
        };
        st.set_name_error(name_error);
        st.set_busy(s.busy);
        st.set_can_create(!s.busy && !s.picking && s.picker.ready());
        st.set_horizon(self.actions.horizon());
        st.set_bedrock(self.actions.bedrock());
        st.set_picking(s.picking);
        let edition = edition_of(&s.picker.loader);
        st.set_edition(edition.into());
        st.set_edition_name(edition_name(&lang, edition).into());
        sync(&self.editions, self.edition_infos(&lang, s));
        st.set_error(
            s.error
                .as_ref()
                .map(|f| f.message.as_str())
                .unwrap_or_default()
                .into(),
        );
        st.set_error_detail(
            s.error
                .as_ref()
                .map(|f| f.detail.as_str())
                .unwrap_or_default()
                .into(),
        );
    }

    /// The first step's cards: Java always, and the others if the app offers them.
    fn edition_infos(&self, lang: &str, s: &Session) -> Vec<EditionInfo> {
        let t = |k: &str| i18n::text(lang, k);
        let card = |id: &str, art: &str, line: &str, status: String| EditionInfo {
            id: id.into(),
            name: edition_name(lang, id).into(),
            line: t(line).into(),
            status: status.into(),
            art: art.into(),
        };
        let mut list = vec![card(
            "java",
            "edicion-java",
            "editionJavaLine",
            String::new(),
        )];
        if self.actions.bedrock() {
            let status = s.picker.bedrock_status(lang);
            list.push(card(
                "bedrock",
                "edicion-bedrock",
                "editionBedrockLine",
                status,
            ));
        }
        if self.actions.horizon() {
            let status = t("editionHorizonNeeds");
            list.push(card(
                "horizon",
                "edicion-horizon1",
                "editionHorizonLine",
                status,
            ));
        }
        list
    }

    /// «Crear» ("Create"): validates and requests creation.
    fn create(&self) {
        let new = {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            s.touched = true;
            match s.picker.new_instance(s.name.trim()) {
                Some(new) if !new.name.is_empty() && !s.busy && !s.picking && s.picker.ready() => {
                    s.busy = true;
                    s.error = None;
                    Some(new)
                }
                _ => None,
            }
        };
        if let Some(new) = new {
            self.actions.create(&new, self.attempt.get());
        }
        self.refresh();
    }

    /// The attempt that the requests made now carry; it changes on open and on close.
    pub fn attempt(&self) -> u64 {
        self.attempt.get()
    }

    /// Runs the answer to a request made in `attempt` only if the dialog is still in that
    /// attempt: an answer that arrives after closing or reopening is dropped, so a late error
    /// does not cover the versions of the new dialog.
    pub fn answer(&self, attempt: u64, f: impl FnOnce(&Self)) {
        if attempt == self.attempt.get() {
            f(self);
        }
    }

    pub fn versions_loaded(&self, snapshots: bool, r: Result<Vec<Version>, Failure>) {
        self.update(|s| s.picker.set_versions(snapshots, r));
    }

    pub fn loader_versions_loaded(&self, loader: &str, mc: &str, r: Result<Vec<String>, Failure>) {
        self.update(|s| s.picker.set_loader_versions(loader, mc, r));
    }

    pub fn engines_loaded(&self, r: Result<Vec<Engine>, Failure>) {
        self.update(|s| s.picker.set_engines(r));
    }

    /// The «Instalar» ("Install") of an engine finished: if it failed, the error stays in the
    /// dialog, or goes in a notice if it was closed.
    pub fn engine_installed(&self, r: Result<(), Failure>) {
        self.installing.take();
        if let Err(f) = &r
            && !self.is_open()
        {
            self.shell.toast(&f.message, true);
        }
        self.update(|s| {
            s.picker.installing = None;
            if let Err(f) = r {
                s.error = Some(f);
            }
        });
    }

    fn select_edition(&self, edition: &str) {
        // With an engine missing, they are looked at again: the person may have just installed
        // it from the page its button opened. Meanwhile, the list that was there stays.
        let again = edition == BEDROCK
            && self
                .session
                .borrow()
                .as_ref()
                .and_then(|s| s.picker.engines())
                .is_some_and(|l| l.iter().any(|e| e.available && !e.installed));
        self.update(|s| {
            if s.picker.select_edition(edition) {
                s.picking = false;
            }
        });
        if again {
            self.actions.bedrock_engines();
        }
    }

    /// Button of a missing engine.
    fn engine_action(&self, id: &str) {
        let engine = self.session.borrow().as_ref().and_then(|s| {
            s.picker
                .engines()
                .and_then(|l| l.iter().find(|e| e.id == id).cloned())
        });
        if let Some(e) = engine {
            if e.install == EngineInstall::Verified {
                if self.installing.borrow().is_some() {
                    return;
                }
                *self.installing.borrow_mut() = Some(e.id.clone());
                self.update(|s| {
                    s.picker.installing = Some(e.id.clone());
                    s.error = None;
                });
            }
            self.actions.engine_action(&e);
        }
    }

    /// Resultado de [`CreateActions::create`]: `(id, nombre)` de la nueva.
    pub fn created(&self, attempt: u64, r: Result<(String, String), Failure>) {
        // Dialog closed or reopened: the list was already reloaded, nothing else.
        if attempt != self.attempt.get() || !self.is_open() {
            return;
        }
        match r {
            Ok((id, name)) => {
                self.close();
                self.shell
                    .toast(&fill(&i18n::text(&self.lang(), "createDone"), &name), false);
                self.shell.open_instance(&id, None);
            }
            Err(f) => self.update(|s| {
                s.busy = false;
                s.error = Some(f);
            }),
        }
    }
}

/// Registers «Nueva instancia» ("New instance") (Instances and Home) and the trash in the
/// main controller.
pub fn dialog_hooks(
    ctl: &Controller,
    create: &Rc<CreateInstance>,
    trash: &Rc<crate::trash::Trash>,
) {
    let (c, t) = (Rc::downgrade(create), Rc::downgrade(trash));
    ctl.set_dialog_hooks(
        move || {
            if let Some(c) = c.upgrade() {
                c.open();
            }
        },
        move || {
            if let Some(t) = t.upgrade() {
                t.open();
            }
        },
    );
}

/// Minecraft versions from the core (the bridge's `list_versions`).
pub(crate) async fn core_versions(
    core: &lcore::Core,
    snapshots: bool,
) -> lcore::Result<Vec<Version>> {
    Ok(from_manifest(
        core.version_manifest().await?.versions,
        snapshots,
    ))
}

/// Versions of a loader from the core (the bridge's `list_loader_versions`). In Horizon,
/// the installed builds («La más reciente» ("The most recent") downloads the latest).
pub(crate) async fn core_loader_versions(
    core: &lcore::Core,
    loader: &str,
    mc: &str,
) -> lcore::Result<Vec<String>> {
    if loader == BEDROCK {
        let engine = lcore::bedrock::EngineId::parse_or_err(mc)?;
        return Ok(core
            .bedrock_versions(engine)
            .await?
            .into_iter()
            .map(|b| b.id)
            .collect());
    }
    if loader == HORIZON {
        return Ok(core
            .horizon_builds()
            .await?
            .into_iter()
            .map(|b| b.tag)
            .collect());
    }
    let kind = lcore::instance::LoaderKind::parse_or_err(loader)?;
    match core.loader_versions(kind, mc).await {
        Ok(l) => Ok(l.into_iter().map(|v| v.version).collect()),
        // The loader has nothing for that Minecraft: the picker says it with its own text.
        Err(lcore::Error::VersionNotFound(_)) => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Reloads the instance list of the main controller (Flutter's `refresh()` after
/// creating, changing version or recovering).
pub(crate) async fn reload_instances(core: &lcore::Core) {
    crate::backend::read_instances(core, false).await;
}

/// [`CreateActions`] against the core, with the download of the Horizon build of the instance
/// being created (aborted on cancel).
pub struct CoreCreate(Backend, Cell<Option<AbortHandle>>);

impl CoreCreate {
    pub fn new(backend: Backend) -> Self {
        Self(backend, Cell::default())
    }
}

impl CreateActions for CoreCreate {
    fn list_versions(&self, snapshots: bool, attempt: u64) {
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let r = core_versions(&core, snapshots).await;
            post(move |c| {
                c.answer(attempt, |c| {
                    c.versions_loaded(snapshots, r.map_err(|e| Failure::new(&c.lang(), &e)))
                })
            });
        });
    }

    fn loader_versions(&self, loader: &str, mc: &str, attempt: u64) {
        let core = self.0.core.clone();
        let (loader, mc) = (loader.to_owned(), mc.to_owned());
        self.0.rt.spawn(async move {
            let r = core_loader_versions(&core, &loader, &mc).await;
            post(move |c| {
                c.answer(attempt, |c| {
                    c.loader_versions_loaded(
                        &loader,
                        &mc,
                        r.map_err(|e| Failure::new(&c.lang(), &e)),
                    )
                })
            });
        });
    }

    fn create(&self, new: &NewInstance, attempt: u64) {
        let core = self.0.core.clone();
        let mut new = new.clone();
        // Only the download can be cancelled: once it ends, the instance is created at once and
        // the list has to show it.
        let download = (new.loader == HORIZON).then(|| {
            let (core, build) = (core.clone(), new.loader_version.clone());
            self.0.rt.spawn(async move {
                let build = build.as_deref().unwrap_or("latest");
                core.install_horizon_build(build, false).await
            })
        });
        self.1.set(download.as_ref().map(JoinHandle::abort_handle));
        self.0.rt.spawn(async move {
            let r = match download {
                None => create_in_core(&core, new).await,
                Some(d) => match d.await {
                    Ok(Ok(build)) => {
                        new.loader_version = Some(build.tag);
                        create_in_core(&core, new).await
                    }
                    Ok(Err(e)) => Err(e),
                    Err(_) => return,
                },
            };
            if r.is_ok() {
                reload_instances(&core).await;
            }
            let r = r.map(|i| (i.id, i.name));
            post(move |c| c.created(attempt, r.map_err(|e| Failure::new(&c.lang(), &e))));
        });
    }

    fn cancel_create(&self) {
        if let Some(d) = self.1.take() {
            d.abort();
        }
    }

    fn horizon(&self) -> bool {
        true
    }

    fn bedrock(&self) -> bool {
        true
    }

    fn bedrock_engines(&self) {
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let list: Vec<Engine> = core
                .bedrock_engines()
                .await
                .into_iter()
                .map(Engine::from)
                .collect();
            post(move |c| c.engines_loaded(Ok(list)));
        });
    }

    fn engine_action(&self, engine: &Engine) {
        let url = match &engine.install {
            EngineInstall::Store(u) | EngineInstall::Page(u) => u.clone(),
            EngineInstall::Verified => {
                let Ok(id) = lcore::bedrock::EngineId::parse_or_err(&engine.id) else {
                    return;
                };
                let core = self.0.core.clone();
                self.0.rt.spawn(async move {
                    let r = core.install_bedrock_engine(id).await.map(|_| ());
                    let list: Vec<Engine> = core
                        .bedrock_engines()
                        .await
                        .into_iter()
                        .map(Engine::from)
                        .collect();
                    post(move |c| {
                        c.engine_installed(r.map_err(|e| install_failure(&c.lang(), &e)));
                        c.engines_loaded(Ok(list));
                    });
                });
                return;
            }
        };
        if let Err(e) = webbrowser::open(&url) {
            tracing::warn!(url, error = %e, "no se pudo abrir el enlace");
        }
    }
}

/// The bridge's `create_instance`.
pub async fn create_in_core(
    core: &lcore::Core,
    new: NewInstance,
) -> lcore::Result<lcore::instance::Instance> {
    if new.loader == HORIZON {
        let build = new.loader_version.as_deref().unwrap_or("latest");
        let (instance, _) = core
            .create_horizon_instance(&new.name, build, false)
            .await?;
        return instance
            .ok_or_else(|| lcore::Error::InvalidInput("the instance was not created".into()));
    }
    let game = lcore::instance::GameVersion {
        mc: new.mc,
        loader: lcore::instance::LoaderKind::parse_or_err(&new.loader)?,
        loader_version: new.loader_version,
        extra: Default::default(),
    };
    core.create_instance(lcore::instance::NewInstance {
        name: new.name,
        game,
    })
    .await
}

impl CreateActions for crate::fixtures::Recorder {
    fn list_versions(&self, snapshots: bool, _attempt: u64) {
        self.push(format!("versions {snapshots}"));
    }
    fn loader_versions(&self, loader: &str, mc: &str, _attempt: u64) {
        self.push(format!("loader-versions {loader} {mc}"));
    }
    fn create(&self, new: &NewInstance, attempt: u64) {
        let lv = new.loader_version.as_deref().unwrap_or("-");
        self.push(format!(
            "create {}|{}|{}|{lv} #{attempt}",
            new.name, new.mc, new.loader
        ));
    }
    fn bedrock_engines(&self) {
        self.push("bedrock-engines".into());
    }
    fn engine_action(&self, engine: &Engine) {
        self.push(format!("engine-action {}", engine.id));
    }
}

/// The error of installing an engine; a macOS too old for Blockintosh gets its own text instead
/// of the generic one of `invalid_input`.
fn install_failure(lang: &str, e: &lcore::Error) -> Failure {
    let mut f = Failure::new(lang, e);
    if let Some((_, rest)) = f
        .detail
        .split_once(lcore::bedrock::blockintosh::NEEDS_MACOS)
    {
        let version = rest.split(' ').next().unwrap_or_default();
        f.message = fill(&i18n::text(lang, "bedrockNeedsMacos"), version);
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::versions::{sample_loader_versions, sample_versions};
    use slint::Model;

    fn failure() -> Failure {
        Failure {
            kind: "network".into(),
            cause: None,
            message: "sin red".into(),
            detail: "network: x".into(),
        }
    }

    #[test]
    fn ultima_release_y_version_por_defecto() {
        let with_snap = sample_versions(true);
        assert_eq!(with_snap[0].kind, "snapshot");
        assert_eq!(latest_release(&with_snap), Some("1.21.5"));
        assert_eq!(default_version(&with_snap), Some("1.21.5"));
        let only_snap = vec![Version::new("25w14a", "snapshot")];
        assert_eq!(latest_release(&only_snap), None);
        assert_eq!(default_version(&only_snap), Some("25w14a"));
        assert_eq!(default_version(&[]), None);
    }

    #[test]
    fn buscar_por_id_sin_mayusculas() {
        let list = sample_versions(true);
        let ids = |q| {
            filter(&list, q)
                .into_iter()
                .map(|v| v.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(" 1.21. "), ["1.21.5", "1.21.4", "1.21.3", "1.21.1"]);
        assert_eq!(ids("W14"), ["25w14a"]);
        assert_eq!(ids("").len(), list.len());
        assert!(ids("zzz").is_empty());
    }

    #[test]
    fn manifiesto_sin_betas_y_snapshots_si_se_piden() {
        let e = |id: &str, kind: &str| lcore::meta::ManifestEntry {
            id: id.into(),
            kind: kind.into(),
            url: String::new(),
            sha1: None,
            release_time: None,
        };
        let all = || {
            vec![
                e("25w14a", "snapshot"),
                e("1.21.5", "release"),
                e("b1.7.3", "old_beta"),
                e("a1.0", "old_alpha"),
            ]
        };
        assert_eq!(
            from_manifest(all(), false),
            [Version::new("1.21.5", "release")]
        );
        assert_eq!(
            from_manifest(all(), true),
            [
                Version::new("25w14a", "snapshot"),
                Version::new("1.21.5", "release")
            ]
        );
    }

    #[test]
    fn horizon_lista_sus_builds_aunque_no_haya_ninguna() {
        let mut p = Picker::new(Some("1.21.5".into()), HORIZON, None);
        assert_eq!(
            p.requests(),
            [
                Request::Versions { snapshots: false },
                Request::LoaderVersions {
                    loader: HORIZON.into(),
                    mc: "".into()
                }
            ]
        );
        p.mc = None;
        assert!(p.ready(), "Horizon no necesita la lista de versiones");
        p.set_loader_versions(HORIZON, "", Ok(vec![]));
        let v = p.view("es");
        assert_eq!(
            (v.lv_state, v.lv_label.as_str()),
            (2, "La más reciente"),
            "sin builds se baja la última"
        );
        assert_eq!(v.lv_options.row_count(), 1);
        p.set_loader_versions(HORIZON, "", Ok(vec!["nightly-2026-11-13-9f42064".into()]));
        p.loader_version = Some("nightly-2026-11-13-9f42064".into());
        assert_eq!(p.view("es").lv_options.row_count(), 2);
        assert_eq!(
            p.chosen_loader_version().as_deref(),
            Some("nightly-2026-11-13-9f42064")
        );
        assert_eq!(suggested_name("es", HORIZON, "1.21.5"), "Horizon");
    }

    /// The version of an instance is offered, and named, even if the list no longer has it.
    #[test]
    fn la_version_del_loader_que_ya_no_se_ofrece_sigue_en_la_lista() {
        let mut p = Picker::new(Some("1.21.5".into()), "fabric", Some("0.1.0".into()));
        p.set_loader_versions("fabric", "1.21.5", Ok(sample_loader_versions()));
        let options = |p: &Picker| {
            let v = p.view("es");
            assert_eq!(v.lv_state, 2);
            let values: Vec<String> = v.lv_options.iter().map(|o| o.value.to_string()).collect();
            (v.lv_value.to_string(), values)
        };
        let (value, all) = options(&p);
        assert_eq!(value, "0.1.0");
        assert_eq!(
            all,
            ["", "0.1.0", "0.16.14", "0.16.13", "0.16.12", "0.16.10"]
        );
        // One that is in the list is not repeated.
        p.loader_version = Some("0.16.12".into());
        assert_eq!(options(&p).1.len(), 5);
    }

    fn motor(id: &str, available: bool, installed: bool, chooses: bool) -> Engine {
        Engine {
            id: id.into(),
            name: id.into(),
            available,
            installed,
            version: installed.then(|| "3.0.2".into()),
            install: EngineInstall::Page("https://example.invalid".into()),
            chooses_version: chooses,
            warning: None,
            version_warning: None,
        }
    }

    #[test]
    fn bedrock_elige_motor_y_version() {
        let mut p = Picker::new(Some("1.21.5".into()), BEDROCK, None);
        assert_eq!(
            p.requests(),
            [Request::Versions { snapshots: false }, Request::Engines]
        );
        assert!(p.requests().is_empty(), "no pide dos veces");
        assert!(!p.ready(), "sin motores no se crea");
        assert_eq!(p.view("es").engines_state, 0);

        // Only the first installed one of this system is chosen automatically.
        p.set_engines(Ok(vec![
            motor("windows_store", false, false, false),
            motor("mcpelauncher", true, false, false),
            motor("bedrock_on_linux", true, true, true),
        ]));
        assert_eq!(p.engine.as_deref(), Some("bedrock_on_linux"));
        assert!(p.ready());
        assert_eq!(
            p.requests(),
            [Request::LoaderVersions {
                loader: BEDROCK.into(),
                mc: "bedrock_on_linux".into()
            }]
        );
        let v = p.view("es");
        assert_eq!((v.engines_state, v.engines.row_count()), (1, 3));
        let filas: Vec<_> = (0..3).map(|i| v.engines.row_data(i).unwrap()).collect();
        assert_eq!(filas[0].status, "No disponible en este sistema");
        assert!(!filas[0].selectable && filas[0].action.is_empty());
        assert_eq!(filas[1].action, "Cómo instalar");
        assert!(
            filas[1].warning.contains("Realms"),
            "aviso de la vía Android"
        );
        assert_eq!(filas[2].status, "Instalado 3.0.2");

        // One that is not installed cannot be chosen.
        p.select_engine("mcpelauncher");
        assert_eq!(p.engine.as_deref(), Some("bedrock_on_linux"));

        p.set_loader_versions(BEDROCK, "bedrock_on_linux", Ok(vec!["1.21.130.4".into()]));
        let v = p.view("es");
        assert_eq!(
            (v.lv_state, v.lv_label.as_str()),
            (2, "La que tenga el motor")
        );
        assert_eq!(v.lv_options.row_count(), 2);
        let n = p.new_instance("Bedrock").unwrap();
        assert_eq!(
            (
                n.mc.as_str(),
                n.loader.as_str(),
                n.loader_version.as_deref()
            ),
            ("latest", "bedrock", Some("bedrock_on_linux"))
        );
        p.loader_version = Some("1.21.130.4".into());
        assert_eq!(p.new_instance("Bedrock").unwrap().mc, "1.21.130.4");
        assert_eq!(suggested_name("es", BEDROCK, "1.21.5"), "Bedrock");
    }

    /// With only Minecraft Preview from the Store, the instance of the dialog (`latest`) would ask
    /// for the normal Minecraft and never open: the normal one is offered instead.
    #[test]
    fn bedrock_with_only_preview_offers_to_install_the_normal_minecraft() {
        use lcore::bedrock::{
            Detected, EngineId, EngineStatus, InstallHint, LaunchKind, Via, windows_store,
        };
        let status = EngineStatus {
            id: EngineId::WindowsStore,
            name: EngineId::WindowsStore.name(),
            available: true,
            detected: Some(Detected {
                path: windows_store::PREVIEW_FAMILY.into(),
                version: None,
                via: Via::Store,
                preview_version: Some("1.27.2.0".into()),
            }),
            install: InstallHint::Store {
                uri: windows_store::store_uri(false),
            },
            chooses_version: EngineId::WindowsStore.chooses_version(),
            launch: LaunchKind::Handoff,
            warning: None,
            version_warning: None,
            version_warning_notice: None,
            sign_in_needed: None,
        };
        let mut p = Picker::new(None, BEDROCK, None);
        p.set_engines(Ok(vec![status.into()]));
        assert!(p.new_instance("Bedrock").is_none());
        let row = p.view("en").engines.row_data(0).unwrap();
        assert_eq!(
            (row.status.as_str(), row.action.as_str(), row.selectable),
            ("Not installed", "Install", false)
        );
    }

    /// An engine with its way of being installed.
    fn motor_con(
        id: &str,
        available: bool,
        version: Option<&str>,
        install: EngineInstall,
    ) -> Engine {
        Engine {
            id: id.into(),
            name: id.into(),
            available,
            installed: version.is_some(),
            version: version.map(str::to_owned),
            install,
            chooses_version: false,
            warning: None,
            version_warning: None,
        }
    }

    fn pagina() -> EngineInstall {
        EngineInstall::Page("https://example.invalid".into())
    }

    /// What Linux sees: the Store and Blockintosh do not work, BedrockOnLinux and the Android
    /// route do.
    fn linux(bol: Option<&str>, android: Option<&str>) -> Vec<Engine> {
        vec![
            motor_con("windows_store", false, None, pagina()),
            motor_con("bedrock_on_linux", true, bol, EngineInstall::Verified),
            motor_con("blockintosh", false, None, pagina()),
            motor_con("mcpelauncher", true, android, pagina()),
        ]
    }

    #[test]
    fn elegir_edicion_fija_el_loader() {
        let mut p = Picker::new(None, "vanilla", None);
        assert!(!p.select_edition("otra"));
        assert!(p.select_edition("bedrock"));
        assert_eq!(p.loader, BEDROCK);
        assert!(p.select_edition("horizon"));
        assert_eq!(p.loader, HORIZON);
        assert!(p.select_edition("java"));
        assert_eq!(p.loader, "vanilla");
        // There is already a Java loader: choosing Java does not overwrite it.
        p.select_loader("fabric");
        assert!(p.select_edition("java"));
        assert_eq!(p.loader, "fabric");
        assert_eq!(edition_of("neoforge"), "java");
        assert_eq!(edition_of(BEDROCK), "bedrock");
        assert_eq!(edition_of(HORIZON), "horizon");
    }

    #[test]
    fn motor_por_defecto_segun_lo_que_sirve_en_el_sistema() {
        let id = |l: &[Engine]| default_engine(l).map(|e| e.id.clone());
        // Linux with BedrockOnLinux installed: that one, even if the Android route is also there.
        assert_eq!(
            id(&linux(Some("3.0.2"), Some("1.0"))).as_deref(),
            Some("bedrock_on_linux")
        );
        // Without BedrockOnLinux installed or the Android route: it stays with BedrockOnLinux
        // (it gets installed).
        assert_eq!(id(&linux(None, None)).as_deref(), Some("bedrock_on_linux"));
        // Without BedrockOnLinux but with the Android route installed: the Android one.
        assert_eq!(
            id(&linux(None, Some("1.0"))).as_deref(),
            Some("mcpelauncher")
        );
        // Windows: the Store; the Android one is not available.
        let windows = vec![
            motor_con(
                "windows_store",
                true,
                Some("1.21"),
                EngineInstall::Store("x".into()),
            ),
            motor_con("bedrock_on_linux", false, None, pagina()),
            motor_con("blockintosh", false, None, pagina()),
            motor_con("mcpelauncher", false, None, pagina()),
        ];
        assert_eq!(id(&windows).as_deref(), Some("windows_store"));
        // Ninguno sirve.
        let nada: Vec<_> = linux(None, None)
            .into_iter()
            .map(|mut e| {
                e.available = false;
                e
            })
            .collect();
        assert_eq!(id(&nada), None);
        // Only the Android route available, not installed: it is the only one there is.
        let solo_android = vec![motor_con("mcpelauncher", true, None, pagina())];
        assert_eq!(id(&solo_android).as_deref(), Some("mcpelauncher"));
    }

    #[test]
    fn al_cargar_los_motores_se_elige_el_de_por_defecto() {
        let mut p = Picker::new(None, "vanilla", None);
        p.want_engines = true;
        assert_eq!(
            p.requests(),
            [Request::Versions { snapshots: false }, Request::Engines],
            "los motores se piden aunque no sea Bedrock"
        );
        p.set_engines(Ok(linux(None, Some("1.0"))));
        assert_eq!(p.engine.as_deref(), Some("mcpelauncher"));
        // Once one that still works is chosen, reloading the list does not change it.
        p.set_engines(Ok(linux(Some("3.0.2"), Some("1.0"))));
        assert_eq!(p.engine.as_deref(), Some("mcpelauncher"));
        // If the chosen one disappears, the default one returns.
        p.set_engines(Ok(linux(Some("3.0.2"), None)));
        assert_eq!(p.engine.as_deref(), Some("bedrock_on_linux"));
    }

    #[test]
    fn an_old_macos_says_which_one_blockintosh_needs() {
        let needs = lcore::bedrock::blockintosh::NEEDS_MACOS;
        let e = lcore::Error::InvalidInput(format!("{needs}15.0 or later: update macOS"));
        assert_eq!(
            install_failure("en", &e).message,
            "Blockintosh needs macOS 15.0 or later. Update macOS and try again."
        );
        let other = lcore::Error::InvalidInput("Blockintosh.app already exists".into());
        assert_eq!(
            install_failure("en", &other).message,
            i18n::text("en", "errInvalidInput")
        );
    }

    #[test]
    fn estado_de_la_tarjeta_de_bedrock() {
        let estado = |engines: Option<Result<Vec<Engine>, Failure>>| {
            let mut p = Picker::new(None, "vanilla", None);
            p.want_engines = true;
            p.requests();
            if let Some(e) = engines {
                p.set_engines(e);
            }
            p.bedrock_status("es")
        };
        assert_eq!(estado(None), "Buscando…");
        assert_eq!(estado(Some(Err(failure()))), "");
        assert_eq!(
            estado(Some(Ok(linux(Some("3.0.2"), None)))),
            "Se abre con bedrock_on_linux 3.0.2"
        );
        let mut sin_version = linux(Some("3.0.2"), None);
        sin_version[1].version = None;
        assert_eq!(
            estado(Some(Ok(sin_version))),
            "Se abre con bedrock_on_linux"
        );
        assert_eq!(
            estado(Some(Ok(linux(None, None)))),
            "Shard instala bedrock_on_linux en el siguiente paso"
        );
        let store = vec![motor_con(
            "windows_store",
            true,
            None,
            EngineInstall::Store("x".into()),
        )];
        assert_eq!(
            estado(Some(Ok(store))),
            "Necesitas Minecraft de la Microsoft Store"
        );
        let a_mano = vec![motor_con("blockintosh", true, None, pagina())];
        assert_eq!(estado(Some(Ok(a_mano))), "Falta instalar blockintosh");
        let ninguno = vec![motor_con("windows_store", false, None, pagina())];
        assert_eq!(
            estado(Some(Ok(ninguno))),
            "No hay forma de abrirlo en este sistema"
        );
        // In English.
        let mut p = Picker::new(None, "vanilla", None);
        p.want_engines = true;
        p.requests();
        p.set_engines(Ok(linux(None, None)));
        assert_eq!(
            p.bedrock_status("en"),
            "Shard installs bedrock_on_linux in the next step"
        );
    }

    #[test]
    fn bedrock_sin_eleccion_de_version_no_pide_lista() {
        let mut p = Picker::new(None, BEDROCK, None);
        p.requests();
        p.set_engines(Ok(vec![motor("windows_store", true, true, false)]));
        assert!(p.requests().is_empty());
        let v = p.view("es");
        assert_eq!((v.lv_state, v.lv_options.row_count()), (2, 1));
        // A failure when listing is retried when choosing again.
        let mut p = Picker::new(None, BEDROCK, None);
        p.requests();
        p.set_engines(Err(failure()));
        assert_eq!(p.view("es").engines_state, 2);
        p.select_loader(BEDROCK);
        assert_eq!(p.requests(), [Request::Engines]);
    }

    #[test]
    fn nombre_propuesto() {
        assert_eq!(
            suggested_name("es", "vanilla", "1.21.5"),
            "Minecraft 1.21.5"
        );
        assert_eq!(suggested_name("es", "fabric", "1.21.5"), "Fabric 1.21.5");
        assert_eq!(
            suggested_name("en", "neoforge", "1.20.1"),
            "NeoForge 1.20.1"
        );
        assert_eq!(version_line("en", "1.21.4", "vanilla"), "1.21.4 · Vanilla");
    }

    #[test]
    fn pide_cada_lista_una_vez() {
        let mut p = Picker::new(None, "vanilla", None);
        assert_eq!(p.requests(), [Request::Versions { snapshots: false }]);
        assert!(p.requests().is_empty(), "ya se está cargando");
        p.set_versions(false, Ok(sample_versions(false)));
        p.select_mc("1.21.5");
        assert!(
            p.requests().is_empty(),
            "vanilla no tiene versiones de loader"
        );
        p.select_loader("fabric");
        assert_eq!(
            p.requests(),
            [Request::LoaderVersions {
                loader: "fabric".into(),
                mc: "1.21.5".into()
            }]
        );
        p.snapshots = true;
        assert_eq!(p.requests(), [Request::Versions { snapshots: true }]);
        // Going back to what is already loaded requests nothing.
        p.snapshots = false;
        p.select_loader("quilt");
        p.select_loader("fabric");
        assert_eq!(p.requests(), [], "fabric ya está");
    }

    #[test]
    fn elegir_version_o_loader_vuelve_a_la_mas_reciente() {
        let mut p = Picker::new(Some("1.21.4".into()), "fabric", Some("0.16.10".into()));
        assert_eq!(p.chosen_loader_version().as_deref(), Some("0.16.10"));
        p.select_loader("fabric");
        assert_eq!(
            p.chosen_loader_version().as_deref(),
            Some("0.16.10"),
            "choosing the same loader changes nothing"
        );
        p.select_mc("1.21.5");
        assert_eq!(p.chosen_loader_version(), None);
        p.loader_version = Some("0.16.14".into());
        p.select_mc("1.21.5");
        assert_eq!(
            p.chosen_loader_version().as_deref(),
            Some("0.16.14"),
            "nor does choosing the same Minecraft version"
        );
        p.select_loader("vanilla");
        assert_eq!(p.chosen_loader_version(), None);
        p.loader_version = Some("x".into());
        assert_eq!(
            p.chosen_loader_version(),
            None,
            "vanilla nunca guarda versión de loader"
        );
    }

    #[test]
    fn vista_del_campo_de_version_del_loader() {
        let mut p = Picker::new(Some("1.21.5".into()), "vanilla", None);
        assert_eq!(p.view("es").lv_state, 0);
        p.select_loader("fabric");
        assert_eq!(p.view("es").lv_state, 1);
        p.set_loader_versions("fabric", "1.21.5", Ok(sample_loader_versions()));
        let v = p.view("es");
        assert_eq!(
            (v.lv_state, v.lv_label.as_str(), v.lv_value.as_str()),
            (2, "La más reciente", "")
        );
        assert_eq!(v.lv_options.row_count(), 5);
        p.set_loader_versions("fabric", "1.21.5", Ok(vec![]));
        let v = p.view("es");
        assert_eq!(
            (v.lv_state, v.lv_empty.as_str()),
            (3, "No hay versiones de Fabric para 1.21.5.")
        );
        p.set_loader_versions("fabric", "1.21.5", Err(failure()));
        assert_eq!(p.view("es").lv_state, 4);
    }

    /// A loader without a build for that Minecraft says so: it is the loader that is missing, not
    /// the Minecraft version. The lists come from the core's network cache, without a network.
    #[test]
    fn a_loader_without_versions_for_that_minecraft_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let core = rt
            .block_on(lcore::Core::open(lcore::Options {
                data_dir: Some(dir.path().join("data")),
                offline: true,
                secrets: Some(std::sync::Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            }))
            .unwrap();
        let cache = core.paths().http_cache_dir();
        std::fs::create_dir_all(&cache).unwrap();
        // An empty list for Fabric: its server really answers 400 with this body, which is for
        // the core to read. The name is the SHA-256 of the URL.
        std::fs::write(
            cache.join("1514f8a95586efaec77cc0d9b4704afe.json"),
            r#"{"url":"https://meta.fabricmc.net/v2/versions/loader/1.8.9","etag":null,"last_modified":null,"fetched_at":0,"body":"[]"}"#,
        )
        .unwrap();
        // NeoForge's list has every version; none is for 1.16.5.
        std::fs::write(
            cache.join("8ed5814c6345f9057d9057f888d6e327.xml"),
            "<metadata><versioning><versions><version>21.1.77</version></versions></versioning></metadata>",
        )
        .unwrap();
        // The copies are the ones the core reads.
        let ok = rt.block_on(core_loader_versions(&core, "neoforge", "1.21.1"));
        assert_eq!(ok.unwrap(), ["21.1.77"]);

        let shown = [("fabric", "1.8.9"), ("neoforge", "1.16.5")].map(|(loader, mc)| {
            let r = rt.block_on(core_loader_versions(&core, loader, mc));
            let mut p = Picker::new(Some(mc.into()), loader, None);
            p.set_loader_versions(loader, mc, r.map_err(|e| Failure::new("en", &e)));
            let v = p.view("en");
            (v.lv_state, format!("{}{}", v.lv_empty, v.lv_error))
        });
        assert_eq!(
            shown,
            [
                (3, "There are no Fabric versions for 1.8.9.".to_owned()),
                (3, "There are no NeoForge versions for 1.16.5.".to_owned()),
            ]
        );
    }

    #[test]
    fn vista_de_la_lista_marca_la_ultima_y_filtra() {
        let mut p = Picker::new(None, "vanilla", None);
        assert!(p.view("es").loading);
        p.set_versions(false, Ok(sample_versions(false)));
        p.query = "1.21".into();
        let v = p.view("es");
        assert!(!v.loading);
        let rows: Vec<_> = v
            .rows
            .iter()
            .map(|r| (r.id.to_string(), r.latest))
            .collect();
        assert_eq!(rows[0], ("1.21.5".to_string(), true));
        assert_eq!(rows.len(), 5);
        assert!(rows[1..].iter().all(|r| !r.1));
        p.set_versions(false, Err(failure()));
        assert_eq!(p.view("es").error.as_str(), "sin red");
    }
}
