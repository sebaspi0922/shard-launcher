//! Pestaña Contenido de una instancia Bedrock: los packs (comportamiento, recursos, skins), los
//! mundos y las plantillas del motor que lista `bedrock_list_content`, con su tipo y en qué
//! mundos está activo cada pack. Se puede quitar (sin copia), importar un archivo, activar o
//! desactivar un pack en un mundo (menú por fila) y «Añadir» abre Explorar en Bedrock. Si el
//! motor no deja instalar (Blockintosh, mcpelauncher en macOS), lo dice y cómo hacerlo en él.
//!
//! `BedrockContent` corre en el hilo de la UI y copia el estado a `BedrockContentState`. El
//! trabajo lo hace un [`BedrockActions`] ([`CoreBedrock`] en la app, `fixtures::Recorder` en
//! los tests) que entrega los resultados con [`post`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use lcore::bedrock::content::{BedrockContent as CoreItem, ContentType};

use crate::backend::Backend;
use crate::controller::{Controller, fill, sync};
use crate::errors::Failure;
use crate::inst_content::plural;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::{BedrockContentState, BedrockRow, BedrockWorld, InstanceTab, LoadState, MainWindow};
use crate::{PillItem, i18n};

/// Un pack, mundo o plantilla del motor.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// `behavior_pack`, `resource_pack`, `skin_pack`, `world` o `world_template`.
    pub kind: String,
    /// Id del núcleo (`behavior_packs/<carpeta>`, `minecraftWorlds/<carpeta>`…).
    pub file: String,
    pub name: String,
    pub version: Option<String>,
    pub marketplace: bool,
    /// Packs: ids de los mundos donde está activo.
    pub worlds: Vec<String>,
    /// Mundos: cuántos packs tiene activos.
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

    /// Se activa por mundo (packs de comportamiento y de recursos que no son de Marketplace).
    pub fn activable(&self) -> bool {
        !self.marketplace && matches!(self.kind.as_str(), "behavior_pack" | "resource_pack")
    }

    /// Shard lo puede borrar: los packs y las plantillas que no son de Marketplace. Los mundos
    /// se borran desde el juego.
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

/// Lo que dio la lista.
#[derive(Clone, Debug, PartialEq)]
pub enum Listing {
    Items(Vec<Item>),
    /// El motor guarda el contenido por su cuenta: se importa desde su app (id y nombre).
    FromEngine {
        engine: String,
        name: String,
    },
    /// Falta la carpeta de datos del motor: la instancia nunca se abrió.
    NoDataFolder,
}

/// Filtro por tipo, en el orden de las píldoras.
pub const FILTERS: [&str; 3] = ["all", "packs", "worlds"];

/// ¿Pasa el filtro?
pub fn matches(c: &Item, filter: &str) -> bool {
    match filter {
        "packs" => !c.is_world(),
        "worlds" => c.is_world(),
        _ => true,
    }
}

/// Segunda línea de la fila: la versión y, en un pack, en qué mundos está activo (por su
/// nombre); en un mundo, cuántos packs tiene.
pub fn details(lang: &str, c: &Item, worlds: &[Item]) -> String {
    let mut parts: Vec<String> = c.version.iter().cloned().collect();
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
    parts.join("  ·  ")
}

/// Lo que se instaló al importar: los nombres y cuántos se omitieron.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Imported {
    pub installed: Vec<String>,
    pub skipped: usize,
}

/// Lo que la pestaña pide fuera de la UI. Cada resultado vuelve con el mismo `id` de instancia.
pub trait BedrockActions {
    /// → [`BedrockContent::listed`] con el mismo `seq`.
    fn list(&self, id: &str, seq: u64);
    /// Elegir un archivo y instalarlo → [`BedrockContent::imported`] (nada si se cancela).
    fn import(&self, id: &str, filter_label: &str);
    /// → [`BedrockContent::removed`].
    fn remove(&self, id: &str, file: &str, name: &str);
    /// Activar o desactivar un pack en un mundo → [`BedrockContent::activated`].
    fn set_active(&self, id: &str, file: &str, world: &str, on: bool);
}

thread_local! {
    static BEDROCK: RefCell<Option<Rc<BedrockContent>>> = const { RefCell::new(None) };
}

/// Ejecuta `f` en el hilo de la UI con el controlador de la pestaña.
pub fn post(f: impl FnOnce(&BedrockContent) + Send + 'static) {
    crate::slot::post_to(&BEDROCK, move |x| f(x));
}

/// `f` con el controlador, ya en el hilo de la UI (si existe).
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
    /// Instancia Bedrock cuya pestaña Contenido se ve.
    id: RefCell<Option<String>>,
    load: RefCell<Load>,
    filter: RefCell<String>,
    seq: Cell<u64>,
    importing: Cell<bool>,
    rows: Rc<VecModel<BedrockRow>>,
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
        });
        BEDROCK.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<BedrockContentState>();
        st.set_rows(ModelRc::from(me.rows.clone()));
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

    /// Instancia cuya pestaña se ve.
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

    fn request_list(&self, id: &str) {
        self.seq.set(self.seq.get() + 1);
        self.actions.list(id, self.seq.get());
    }

    fn items(&self) -> Vec<Item> {
        match &*self.load.borrow() {
            Load::Ready(Listing::Items(l)) => l.clone(),
            _ => Vec::new(),
        }
    }

    // --- Resultados -------------------------------------------------------

    /// Resultado de [`BedrockActions::list`]; solo vale el de la última petición.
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

    /// Como [`Self::listed`], con la última petición (pruebas y escenas).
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
                    [] => i18n::text(&lang, "bedrockNothingNew"),
                    [one] => fill(i18n::text(&lang, "bedrockInstalledOne"), &[("name", one)]),
                    many => plural(&lang, "bedrockInstalledMany", many.len()),
                };
                self.ctl.toast(&msg, false);
            }
            Err(f) => self.ctl.toast(&f.message, true),
        }
        if self.is_current(id) {
            self.request_list(id);
        }
        self.refresh();
    }

    /// Se cerró el selector de archivos sin elegir nada.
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

    /// Menú de mundos de un pack: cada mundo, con una marca si el pack está activo en él.
    fn open_menu(&self, file: &str) {
        let items = self.items();
        let Some(pack) = items.iter().find(|c| c.file == file && c.activable()) else {
            return;
        };
        let worlds: Vec<BedrockWorld> = items
            .iter()
            .filter(|w| w.kind == "world")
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
        let worlds: Vec<Item> = items
            .iter()
            .filter(|c| c.kind == "world")
            .cloned()
            .collect();
        let filter = self.filter.borrow().clone();
        let rows: Vec<BedrockRow> = items
            .iter()
            .filter(|c| matches(c, &filter))
            .map(|c| BedrockRow {
                file: c.file.as_str().into(),
                kind: c.kind.as_str().into(),
                kind_label: t(kind_key(&c.kind)).into(),
                name: c.name.as_str().into(),
                details: details(&lang, c, &worlds).into(),
                marketplace: c.marketplace,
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
                icon: "".into(),
                count: items.iter().filter(|c| matches(c, f)).count() as i32,
            })
            .collect();
        st.set_filters(ModelRc::new(VecModel::from(pills)));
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
            // Sin el nombre del motor: «Abre Microsoft Store» diría otra cosa.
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

/// [`BedrockActions`] contra el núcleo.
pub struct CoreBedrock(pub Backend);

/// ¿Falló porque el motor aún no tiene carpeta de datos (la instancia nunca se abrió)? El
/// núcleo lo da como `invalid_input`, igual que otros errores: se pregunta solo al fallar.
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

/// El error de una acción de Bedrock para la UI; si falta la carpeta de datos, dice qué hacer
/// en vez del texto genérico de `invalid_input`.
pub fn failure(lang: &str, e: &lcore::Error, no_data_folder: bool) -> Failure {
    let mut f = Failure::new(lang, e);
    if no_data_folder {
        f.message = i18n::text(lang, "bedrockNoDataFolder");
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
                // Blockintosh y mcpelauncher en macOS: se importa desde la app del motor.
                if !engine.installs_content(lcore::bedrock::Os::current()) {
                    return Ok(Listing::FromEngine {
                        engine: engine.as_str().into(),
                        name: engine.name().into(),
                    });
                }
                match core.bedrock_list_content(&inst).await {
                    Ok(list) => Ok(Listing::Items(list.iter().map(Item::from_core).collect())),
                    // Una instancia nueva: el motor crea su carpeta la primera vez que se abre.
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
                    &["mcpack", "mcaddon", "mcworld", "mctemplate", "zip"],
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
                skipped: r.skipped.len(),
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
            "1.2.0  ·  Activo en Isla, minecraftWorlds/zzz"
        );
        pack.worlds.clear();
        assert_eq!(
            details("es", &pack, &worlds),
            "1.2.0  ·  Sin activar en ningún mundo"
        );
        let mut m = mundo;
        assert_eq!(details("es", &m, &worlds), "Sin packs activos");
        m.packs = 3;
        assert_eq!(details("en", &m, &worlds), "3 active packs");
        // Los skins no se activan por mundo: solo la versión.
        let skins = item("skin_pack", "skin_packs/s", "Skins");
        assert_eq!(details("es", &skins, &worlds), "");
    }

    #[test]
    fn sin_carpeta_de_datos_dice_que_se_abra_el_juego() {
        let e = lcore::Error::InvalidInput("Could not find the data folder".into());
        let f = failure("es", &e, true);
        assert_eq!(f.message, i18n::text("es", "bedrockNoDataFolder"));
        assert_eq!(f.kind, "invalid_input");
        assert!(f.detail.contains("data folder"), "{}", f.detail);
        // Otro `invalid_input`: el texto de siempre.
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
