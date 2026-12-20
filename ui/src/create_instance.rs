//! Diálogo «Nueva instancia» (create_instance_dialog.dart): nombre, versión
//! de Minecraft (con o sin snapshots, con buscador), loader y versión del
//! loader. Al crear, recarga la lista, avisa y abre la instancia nueva.
//!
//! El selector de versión y loader ([`Picker`]) lo comparte con «Cambiar
//! versión» (`change_version.rs`). Su lógica es pura y está probada aquí; el
//! controlador [`CreateInstance`] solo la copia a `CreateInstanceState`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::accounts::fill;
use crate::backend::Backend;
use crate::controller::Controller;
use crate::core_notice;
use crate::errors::Failure;
use crate::instances::{edition_label, loader_label};
use crate::{
    CreateInstanceState, EditionInfo, EngineRow, MainWindow, PickerData, SelectOption, VersionRow,
    i18n,
};
use lcore::instance::{Edition, LoaderKind};
use lcore::notice::Notice;

/// Loaders que se pueden elegir al crear o cambiar de versión
/// (`kCreatableLoaders`).
pub const LOADERS: [&str; 5] = ["vanilla", "fabric", "quilt", "forge", "neoforge"];

/// Horizon (cliente en Rust): solo al crear, y la versión del «loader» es la
/// build. Trae su propia versión de Minecraft, así que la lista no se usa.
pub const HORIZON: &str = "horizon";

/// Minecraft Bedrock: en lugar de la lista de versiones de Java hay un selector de motor,
/// y la «versión del loader» es la build (`None` = la que tenga el motor).
pub const BEDROCK: &str = "bedrock";

/// A qué edición pertenece un loader: Bedrock y Horizon son la suya y todo lo demás es Java.
pub fn edition_of(loader: &str) -> &'static str {
    LoaderKind::parse(loader)
        .map_or(Edition::Java, |k| k.edition())
        .as_str()
}

/// Un motor de Bedrock tal como lo muestra el selector.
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
    /// Aviso fijo del motor (vía Android).
    pub warning: Option<String>,
    /// La versión detectada no es de la serie probada; el texto sale en el
    /// idioma de la UI.
    pub version_warning: Option<Notice>,
}

/// Qué hace el botón de un motor que no está.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineInstall {
    /// «Instalar»: Shard lo descarga y lo comprueba.
    Verified,
    /// «Instalar»: abre la ficha de la Microsoft Store.
    Store(String),
    /// «Cómo instalar»: abre la página del motor.
    Page(String),
}

impl Engine {
    /// La vía de Android (mcpelauncher): el último recurso, no el motor por defecto.
    pub fn is_android(&self) -> bool {
        lcore::bedrock::EngineId::parse(&self.id).is_some_and(|id| id.android())
    }
}

/// El motor con el que se abre Bedrock si nadie elige otro: el primero que sirve en este
/// sistema y no es la vía Android. Si ese no está instalado y la vía Android sí, la Android.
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
            installed: e.detected.is_some(),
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

/// Nombre de una edición para mostrar («Java», «Bedrock», «Horizon»).
pub fn edition_name(lang: &str, edition: &str) -> String {
    edition_label(lang, Edition::parse(edition).unwrap_or(Edition::Java))
}

/// Una versión de Minecraft (`VersionView`): id y tipo (`release`, `snapshot`…).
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

/// Del manifiesto del núcleo, lo que ofrece el diálogo: releases y, si se
/// piden, snapshots (`list_versions` del bridge).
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

/// Última release de la lista (la etiqueta «Última»).
pub fn latest_release(list: &[Version]) -> Option<&str> {
    list.iter()
        .find(|v| v.kind == "release")
        .map(|v| v.id.as_str())
}

/// Versión que se elige al cargar: la última release o, si no hay, la primera.
pub fn default_version(list: &[Version]) -> Option<&str> {
    latest_release(list).or(list.first().map(|v| v.id.as_str()))
}

/// Versiones cuyo id contiene la búsqueda (sin mayúsculas ni espacios en los
/// bordes).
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

/// Algo que se está cargando, ya cargado o que falló.
#[derive(Clone, Debug, PartialEq)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(Failure),
}

/// Lo que el selector necesita pedir al núcleo.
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

/// Selector de versión y loader (`VersionPicker`, `LoaderOption`,
/// `LoaderVersionField`) con las listas que ya llegaron (como los
/// `FutureProvider.family` de Flutter, no se vuelven a pedir).
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub snapshots: bool,
    pub query: String,
    pub mc: Option<String>,
    pub loader: String,
    /// `None` = la más reciente.
    pub loader_version: Option<String>,
    versions: HashMap<bool, Load<Vec<Version>>>,
    loader_versions: HashMap<(String, String), Load<Vec<String>>>,
    /// Motor de Bedrock elegido.
    pub engine: Option<String>,
    engines: Option<Load<Vec<Engine>>>,
    /// Motor que se está instalando (no se puede pulsar otra vez).
    pub installing: Option<String>,
    /// Pide los motores aunque el loader no sea Bedrock (la tarjeta de Bedrock
    /// necesita saber cómo se abriría antes de elegirlo).
    pub want_engines: bool,
}

impl Picker {
    pub fn new(mc: Option<String>, loader: &str, loader_version: Option<String>) -> Self {
        Self {
            snapshots: false,
            query: String::new(),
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

    /// Motores de Bedrock, si ya llegaron.
    pub fn engines(&self) -> Option<&[Engine]> {
        match &self.engines {
            Some(Load::Ready(l)) => Some(l),
            _ => None,
        }
    }

    /// El motor elegido, si está en la lista.
    fn chosen_engine(&self) -> Option<&Engine> {
        let id = self.engine.as_deref()?;
        self.engines()?.iter().find(|e| e.id == id)
    }

    pub fn set_engines(&mut self, r: Result<Vec<Engine>, Failure>) {
        self.engines = Some(r.map_or_else(Load::Failed, Load::Ready));
        // Si el elegido ya no sirve (o no hay ninguno), se vuelve al de por defecto.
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

    /// Elige la edición del primer paso: fija el loader (Java = vanilla, salvo que ya
    /// haya uno de Java). `false` si no es una edición.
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

    /// La línea de estado de la tarjeta de Bedrock: cómo se abriría con el motor que
    /// se elegiría solo ("" si no hay nada que decir).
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

    /// Elige un motor (solo uno instalado: los demás no se pueden abrir).
    pub fn select_engine(&mut self, id: &str) {
        let ok = self
            .engines()
            .is_some_and(|l| l.iter().any(|e| e.id == id && e.available && e.installed));
        if ok && self.engine.as_deref() != Some(id) {
            self.engine = Some(id.to_owned());
            self.loader_version = None;
        }
    }

    /// La instancia que se crearía con `name`.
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

    /// Lista de versiones de la vista actual (con o sin snapshots).
    pub fn versions(&self) -> Option<&Load<Vec<Version>>> {
        self.versions.get(&self.snapshots)
    }

    /// Versiones del loader elegido para la versión elegida (`None` = aún no
    /// pedidas, o no hacen falta: vanilla o sin versión).
    pub fn loader_versions(&self) -> Option<&Load<Vec<String>>> {
        let mc = self.loader_mc()?;
        if self.loader == "vanilla" {
            return None;
        }
        self.loader_versions.get(&(self.loader.clone(), mc))
    }

    /// Versión de Minecraft con la que se piden las del loader. Horizon no
    /// depende de ella (`""`).
    fn loader_mc(&self) -> Option<String> {
        if self.loader == BEDROCK {
            // Las builds son del motor: solo de uno instalado que deja elegir.
            self.chosen_engine()
                .filter(|e| e.installed && e.chooses_version)
                .map(|e| e.id.clone())
        } else if self.loader == HORIZON {
            Some(String::new())
        } else {
            self.mc.clone()
        }
    }

    /// Hay lo necesario para crear (Horizon no usa la lista de versiones).
    pub fn ready(&self) -> bool {
        match self.loader.as_str() {
            BEDROCK => self.chosen_engine().is_some_and(|e| e.installed),
            HORIZON => true,
            _ => self.mc.is_some(),
        }
    }

    pub fn select_mc(&mut self, id: &str) {
        self.mc = Some(id.to_owned());
        self.loader_version = None;
        self.retry_failed();
    }

    pub fn select_loader(&mut self, loader: &str) {
        self.loader = loader.to_owned();
        self.loader_version = None;
        self.retry_failed();
    }

    /// Cambia entre solo releases y con snapshots.
    pub fn set_snapshots(&mut self, snapshots: bool) {
        self.snapshots = snapshots;
        self.retry_failed();
    }

    /// Volver a elegir tras un fallo (no hay botón «Reintentar»): olvida el
    /// error de lo que se ve para que [`Self::requests`] lo pida otra vez.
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

    /// Lo que falta pedir para lo que se ve; lo marca como «cargando» para no
    /// pedirlo dos veces.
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

    /// Versión del loader que se guarda (`None` en vanilla o «la más reciente»).
    pub fn chosen_loader_version(&self) -> Option<String> {
        if self.loader == "vanilla" {
            None
        } else {
            self.loader_version.clone()
        }
    }

    /// Lo que pinta Slint.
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
        // 0 = sin campo, 1 = cargando, 2 = lista, 3 = vacía, 4 = error.
        data.lv_state = match self.loader_versions() {
            // Un motor que no deja elegir: solo «La que tenga el motor».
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
            Some(Load::Ready(l))
                if l.is_empty() && self.loader != HORIZON && self.loader != BEDROCK =>
            {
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

    /// Filas del selector de motor.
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
        // Windows es el único sistema donde la vía Android no está disponible.
        data.android_blocked = self
            .engines()
            .unwrap_or_default()
            .iter()
            .any(|e| e.is_android() && !e.available);
    }
}

/// Instancia que se pide crear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewInstance {
    pub name: String,
    pub mc: String,
    pub loader: String,
    pub loader_version: Option<String>,
}

/// Lo que el diálogo pide fuera de la UI.
pub trait CreateActions {
    /// → [`CreateInstance::versions_loaded`].
    fn list_versions(&self, snapshots: bool);
    /// → [`CreateInstance::loader_versions_loaded`].
    fn loader_versions(&self, loader: &str, mc: &str);
    /// Crea, recarga la lista de instancias y → [`CreateInstance::created`]
    /// con el mismo `attempt`.
    fn create(&self, new: &NewInstance, attempt: u64);
    /// Se ofrece Horizon. Flutter no lo tiene: las escenas de paridad lo
    /// dejan fuera.
    fn horizon(&self) -> bool {
        false
    }
    /// Se ofrece Bedrock (tampoco en las escenas de paridad).
    fn bedrock(&self) -> bool {
        false
    }
    /// → [`CreateInstance::engines_loaded`].
    fn bedrock_engines(&self) {}
    /// «Instalar» o «Cómo instalar» de un motor que no está.
    fn engine_action(&self, _engine: &Engine) {}
}

thread_local! {
    static CREATE: RefCell<Option<Rc<CreateInstance>>> = const { RefCell::new(None) };
}

/// Ejecuta `f` en el hilo de la UI con el controlador del diálogo.
pub fn post(f: impl FnOnce(&CreateInstance) + Send + 'static) {
    crate::slot::post_to(&CREATE, move |x| f(x));
}

/// `f` con el controlador del diálogo, ya en el hilo de la UI.
pub fn with(f: impl FnOnce(&CreateInstance)) {
    crate::slot::with_slot(&CREATE, |x| f(x));
}

/// Estado del diálogo abierto.
struct Session {
    picker: Picker,
    /// Primer paso (las tarjetas de edición); `false` = el formulario de la edición.
    picking: bool,
    name: String,
    /// El usuario tocó el nombre: ya no se propone.
    name_edited: bool,
    /// Se pulsó «Crear» (el error de nombre vacío se ve desde entonces).
    touched: bool,
    busy: bool,
    error: Option<Failure>,
}

pub struct CreateInstance {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn CreateActions>,
    session: RefCell<Option<Session>>,
    /// Cambia al abrir y al cerrar: un resultado de otro intento no toca el
    /// diálogo.
    attempt: Cell<u64>,
}

impl CreateInstance {
    /// Crea el controlador y lo registra para [`post`]. Lo abre
    /// [`CreateInstance::open`] (ver [`dialog_hooks`]).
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
        });
        CREATE.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<CreateInstanceState>();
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
        }));
        on!(me, st, on_select_version, |c, id| c
            .update(|s| s.picker.select_mc(&id)));
        on!(me, st, on_select_loader, |c, l| c
            .update(|s| s.picker.select_loader(&l)));
        on!(me, st, on_select_edition, |c, e| c.update(|s| {
            if s.picker.select_edition(&e) {
                s.picking = false;
            }
        }));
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

    /// Lo que se va a crear si se pulsa «Crear» ahora (tests).
    pub fn pending(&self) -> Option<NewInstance> {
        let s = self.session.borrow();
        let s = s.as_ref()?;
        s.picker.new_instance(s.name.trim())
    }

    /// Hay otras ediciones además de Java: el diálogo empieza por elegirla.
    fn has_editions(&self) -> bool {
        self.actions.horizon() || self.actions.bedrock()
    }

    /// Abre el diálogo limpio (vanilla, sin nombre) y pide las versiones. Con otras
    /// ediciones, empieza por elegir una; los motores de Bedrock se piden ya, para la tarjeta.
    pub fn open(&self) {
        self.attempt.set(self.attempt.get() + 1);
        let mut picker = Picker::new(None, "vanilla", None);
        picker.want_engines = self.actions.bedrock();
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
        *self.session.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<CreateInstanceState>().set_open(false);
        }
    }

    /// Cambia el estado, elige la versión por defecto si falta, propone el
    /// nombre, pide lo que falte y lo copia a la UI.
    fn update(&self, f: impl FnOnce(&mut Session)) {
        let lang = self.lang();
        let requests = {
            let mut guard = self.session.borrow_mut();
            let Some(s) = guard.as_mut() else { return };
            let before = (s.picker.mc.clone(), s.picker.loader.clone());
            f(s);
            // Elegir la última release al cargar (Flutter, tras el frame).
            if s.picker.mc.is_none()
                && let Some(Load::Ready(list)) = s.picker.versions()
                && let Some(id) = default_version(list).map(str::to_owned)
            {
                s.picker.mc = Some(id);
            }
            if !s.name_edited
                && (s.picker.mc.clone(), s.picker.loader.clone()) != before
                && let Some(mc) = &s.picker.mc
            {
                s.name = suggested_name(&lang, &s.picker.loader, mc);
            }
            s.picker.requests()
        };
        for r in requests {
            match r {
                Request::Versions { snapshots } => self.actions.list_versions(snapshots),
                Request::LoaderVersions { loader, mc } => {
                    self.actions.loader_versions(&loader, &mc)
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
        st.set_picker(s.picker.view(&lang));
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
        st.set_editions(ModelRc::new(VecModel::from(self.edition_infos(&lang, s))));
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

    /// Las tarjetas del primer paso: Java siempre, y las otras si la app las ofrece.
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

    /// «Crear»: valida y pide crear.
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

    pub fn versions_loaded(&self, snapshots: bool, r: Result<Vec<Version>, Failure>) {
        self.update(|s| s.picker.set_versions(snapshots, r));
    }

    pub fn loader_versions_loaded(&self, loader: &str, mc: &str, r: Result<Vec<String>, Failure>) {
        self.update(|s| s.picker.set_loader_versions(loader, mc, r));
    }

    pub fn engines_loaded(&self, r: Result<Vec<Engine>, Failure>) {
        self.update(|s| s.picker.set_engines(r));
    }

    /// Terminó «Instalar» de un motor: si falló, el error queda en el diálogo.
    pub fn engine_installed(&self, r: Result<(), Failure>) {
        self.update(|s| {
            s.picker.installing = None;
            if let Err(f) = r {
                s.error = Some(f);
            }
        });
    }

    /// Botón de un motor que no está.
    fn engine_action(&self, id: &str) {
        let engine = self.session.borrow().as_ref().and_then(|s| {
            s.picker
                .engines()
                .and_then(|l| l.iter().find(|e| e.id == id).cloned())
        });
        if let Some(e) = engine {
            if e.install == EngineInstall::Verified {
                self.update(|s| s.picker.installing = Some(e.id.clone()));
            }
            self.actions.engine_action(&e);
        }
    }

    /// Resultado de [`CreateActions::create`]: `(id, nombre)` de la nueva.
    pub fn created(&self, attempt: u64, r: Result<(String, String), Failure>) {
        // Diálogo cerrado o reabierto: la lista ya se recargó, nada más.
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

/// Registra «Nueva instancia» (Instancias e Inicio) y la papelera en el
/// controlador principal.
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

/// Versiones de Minecraft del núcleo (`list_versions` del bridge).
pub(crate) async fn core_versions(
    core: &lcore::Core,
    snapshots: bool,
) -> lcore::Result<Vec<Version>> {
    Ok(from_manifest(
        core.version_manifest().await?.versions,
        snapshots,
    ))
}

/// Versiones de un loader del núcleo (`list_loader_versions` del bridge). En
/// Horizon, las builds instaladas («La más reciente» baja la última).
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
    Ok(core
        .loader_versions(kind, mc)
        .await?
        .into_iter()
        .map(|v| v.version)
        .collect())
}

/// Recarga la lista de instancias del controlador principal (el `refresh()`
/// de Flutter tras crear, cambiar de versión o recuperar).
pub(crate) async fn reload_instances(core: &lcore::Core) {
    crate::backend::read_instances(core, false).await;
}

/// [`CreateActions`] contra el núcleo.
pub struct CoreCreate(pub Backend);

impl CreateActions for CoreCreate {
    fn list_versions(&self, snapshots: bool) {
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let r = core_versions(&core, snapshots).await;
            post(move |c| c.versions_loaded(snapshots, r.map_err(|e| Failure::new(&c.lang(), &e))));
        });
    }

    fn loader_versions(&self, loader: &str, mc: &str) {
        let core = self.0.core.clone();
        let (loader, mc) = (loader.to_owned(), mc.to_owned());
        self.0.rt.spawn(async move {
            let r = core_loader_versions(&core, &loader, &mc).await;
            post(move |c| {
                c.loader_versions_loaded(&loader, &mc, r.map_err(|e| Failure::new(&c.lang(), &e)))
            });
        });
    }

    fn create(&self, new: &NewInstance, attempt: u64) {
        let core = self.0.core.clone();
        let new = new.clone();
        self.0.rt.spawn(async move {
            let r = create_in_core(&core, new).await;
            if r.is_ok() {
                reload_instances(&core).await;
            }
            let r = r.map(|i| (i.id, i.name));
            post(move |c| c.created(attempt, r.map_err(|e| Failure::new(&c.lang(), &e))));
        });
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
                        c.engine_installed(r.map_err(|e| Failure::new(&c.lang(), &e)));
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

/// `create_instance` del bridge.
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
    fn list_versions(&self, snapshots: bool) {
        self.push(format!("versions {snapshots}"));
    }
    fn loader_versions(&self, loader: &str, mc: &str) {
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

        // Se elige solo el primero instalado de este sistema.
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

        // Uno que no está instalado no se puede elegir.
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

    /// Un motor con su forma de instalarse.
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

    /// Lo que ve Linux: la Store y Blockintosh no sirven, BedrockOnLinux y la vía Android sí.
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
        // Ya hay un loader de Java: elegir Java no lo pisa.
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
        // Linux con BedrockOnLinux instalado: ese, aunque la vía Android también esté.
        assert_eq!(
            id(&linux(Some("3.0.2"), Some("1.0"))).as_deref(),
            Some("bedrock_on_linux")
        );
        // Sin BedrockOnLinux instalado ni la vía Android: se queda con BedrockOnLinux (se instala).
        assert_eq!(id(&linux(None, None)).as_deref(), Some("bedrock_on_linux"));
        // Sin BedrockOnLinux pero con la vía Android instalada: la Android.
        assert_eq!(
            id(&linux(None, Some("1.0"))).as_deref(),
            Some("mcpelauncher")
        );
        // Windows: la Store; la Android no está disponible.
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
        // Solo la vía Android disponible, sin instalar: es la única que hay.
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
        // Una vez elegido uno que sigue sirviendo, recargar la lista no lo cambia.
        p.set_engines(Ok(linux(Some("3.0.2"), Some("1.0"))));
        assert_eq!(p.engine.as_deref(), Some("mcpelauncher"));
        // Si el elegido deja de estar, vuelve el de por defecto.
        p.set_engines(Ok(linux(Some("3.0.2"), None)));
        assert_eq!(p.engine.as_deref(), Some("bedrock_on_linux"));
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
        // En inglés.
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
        // Un fallo al listar se reintenta al volver a elegir.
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
        // Volver a lo ya cargado no pide nada.
        p.snapshots = false;
        p.select_loader("quilt");
        p.select_loader("fabric");
        assert_eq!(p.requests(), [], "fabric ya está");
    }

    #[test]
    fn elegir_version_o_loader_vuelve_a_la_mas_reciente() {
        let mut p = Picker::new(Some("1.21.4".into()), "fabric", Some("0.16.10".into()));
        assert_eq!(p.chosen_loader_version().as_deref(), Some("0.16.10"));
        p.select_mc("1.21.5");
        assert_eq!(p.chosen_loader_version(), None);
        p.loader_version = Some("0.16.14".into());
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
