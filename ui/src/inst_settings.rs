//! Instance Settings tab (instance_settings_tab.dart): name, memory, JVM arguments and game
//! window.
//!
//! [`InstSettings`] runs on the UI thread. The form is edited in `InstSettingsState` (view
//! state); on each change Rust reads it, validates it (width fields of digits only),
//! decides whether there are unsaved changes and, when saving, asks the core for
//! `update_instance` with an [`InstSettingsActions`] ([`CoreInstSettings`] in the app,
//! `fixtures::Recorder` in the tests).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lcore::instance::Instance;
use slint::ComponentHandle;

use crate::backend::{Backend, Saving};
use crate::controller::Controller;
use crate::errors::Failure;
use crate::fixtures::Recorder;
use crate::instance::{DetailEvent, InstanceDetail};
use crate::settings::split_args;
use crate::{InstSettingsState, InstanceTab, MainWindow, i18n};

/// Global settings that the tab shows when the instance uses its own ones, and the
/// machine's RAM (slider cap).
#[derive(Clone, Debug, PartialEq)]
pub struct Globals {
    pub memory_mb: u32,
    pub jvm_args: Vec<String>,
    pub total_mb: u64,
}

impl Default for Globals {
    /// What Flutter uses while they have not arrived (`?? 4096`).
    fn default() -> Self {
        Self {
            memory_mb: 4096,
            jvm_args: Vec::new(),
            total_mb: 0,
        }
    }
}

/// Numeric field: digits only and at most 5 (`digitsOnly` +
/// `LengthLimitingTextInputFormatter(5)`).
pub fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).take(5).collect()
}

/// `int.tryParse` of an already filtered field.
fn number(s: &str) -> Option<u32> {
    s.trim().parse().ok()
}

/// The form as it is edited.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub name: String,
    pub custom_memory: bool,
    pub memory_mb: u32,
    pub custom_jvm: bool,
    pub jvm: String,
    pub width: String,
    pub height: String,
    pub fullscreen: bool,
}

/// What is saved (`None` in memory/JVM = the globals).
#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    pub name: String,
    pub memory_mb: Option<u32>,
    pub jvm_args: Option<Vec<String>>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fullscreen: bool,
}

/// Fields of [`Values`] (the ones `Values::apply` writes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fields(u8);

impl Fields {
    pub const NONE: Self = Self(0);
    pub const NAME: Self = Self(1);
    pub const MEMORY: Self = Self(1 << 1);
    pub const JVM_ARGS: Self = Self(1 << 2);
    pub const WIDTH: Self = Self(1 << 3);
    pub const HEIGHT: Self = Self(1 << 4);
    pub const FULLSCREEN: Self = Self(1 << 5);
    pub const ALL: Self = Self(0x3F);

    /// Does it include all the fields of `other`?
    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl Values {
    /// What the bridge's `update_instance_settings` does, but only with the fields in
    /// `fields`: the rest stays as it is on the instance (Doctor, the CLI or the MCP may have
    /// changed it while the form was open).
    pub fn apply(&self, i: &mut Instance, fields: Fields) {
        if fields.has(Fields::NAME) {
            i.name = self.name.clone();
        }
        if fields.has(Fields::MEMORY) {
            i.java.memory_mb = self.memory_mb;
        }
        if fields.has(Fields::JVM_ARGS) {
            i.java.jvm_args = self.jvm_args.clone();
        }
        if fields.has(Fields::WIDTH) {
            i.window.width = self.width;
        }
        if fields.has(Fields::HEIGHT) {
            i.window.height = self.height;
        }
        if fields.has(Fields::FULLSCREEN) {
            i.window.fullscreen = self.fullscreen;
        }
    }

    /// The fields in which `self` differs from `other`.
    pub fn diff(&self, other: &Self) -> Fields {
        let mut f = 0;
        let mut set = |changed: bool, bit: Fields| {
            if changed {
                f |= bit.0;
            }
        };
        set(self.name != other.name, Fields::NAME);
        set(self.memory_mb != other.memory_mb, Fields::MEMORY);
        set(self.jvm_args != other.jvm_args, Fields::JVM_ARGS);
        set(self.width != other.width, Fields::WIDTH);
        set(self.height != other.height, Fields::HEIGHT);
        set(self.fullscreen != other.fullscreen, Fields::FULLSCREEN);
        Fields(f)
    }
}

impl Form {
    /// `_load`: the instance, with the global memory if it has none of its own.
    pub fn load(i: &Instance, global_memory: u32) -> Self {
        Self {
            name: i.name.clone(),
            custom_memory: i.java.memory_mb.is_some(),
            memory_mb: i.java.memory_mb.unwrap_or(global_memory),
            custom_jvm: i.java.jvm_args.is_some(),
            jvm: i.java.jvm_args.as_deref().unwrap_or_default().join(" "),
            width: i.window.width.map(|w| w.to_string()).unwrap_or_default(),
            height: i.window.height.map(|h| h.to_string()).unwrap_or_default(),
            fullscreen: i.window.fullscreen,
        }
    }

    pub fn values(&self) -> Values {
        Values {
            name: self.name.trim().to_owned(),
            memory_mb: self.custom_memory.then_some(self.memory_mb),
            jvm_args: self.custom_jvm.then(|| split_args(&self.jvm)),
            width: number(&self.width),
            height: number(&self.height),
            fullscreen: self.fullscreen,
        }
    }

    /// `_dirty`: is there anything to save? The same as [`Form::edited`], so that the «Cambios
    /// sin guardar» ("Unsaved changes") bar and what is written never disagree (an
    /// un-normalized `instance.json` does not leave it on after saving).
    pub fn dirty(&self, base: &Instance) -> bool {
        !self.edited(base).is_empty()
    }

    /// The fields the user changed since the form was opened with `base`: the only thing that
    /// is written on save.
    pub fn edited(&self, base: &Instance) -> Fields {
        // The freshly loaded, untouched form: the global memory has no influence (without its own
        // memory the value is `None` anyway).
        self.values().diff(&Self::load(base, 0).values())
    }

    /// It can be saved (`_save` does nothing with an empty name).
    pub fn can_save(&self) -> bool {
        !self.name.trim().is_empty()
    }
}

/// What the tab requests outside the UI.
pub trait InstSettingsActions {
    /// Ajustes globales y RAM → [`InstSettings::globals_loaded`].
    fn load_globals(&self);
    /// `update_instance` with only the edited `fields` → [`InstSettings::saved`] (and reload
    /// the list).
    fn save(&self, id: &str, values: &Values, fields: Fields);
}

thread_local! {
    static SETTINGS: RefCell<Option<Rc<InstSettings>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the tab's controller.
pub fn post(f: impl FnOnce(&InstSettings) + Send + 'static) {
    crate::slot::post_to(&SETTINGS, move |x| f(x));
}

/// Complete instance open in the detail, if it has arrived.
fn current_detail() -> Option<crate::instance::Detail> {
    let mut out = None;
    crate::instance::with(|d| out = d.detail());
    out
}

pub struct InstSettings {
    ui: slint::Weak<MainWindow>,
    ctl: Rc<Controller>,
    actions: Box<dyn InstSettingsActions>,
    globals: RefCell<Globals>,
    /// Instance on which the changes are edited (`_base`).
    base: RefCell<Option<Instance>>,
    form: RefCell<Option<Form>>,
    saving: Cell<bool>,
    /// The form as it was sent with the save in progress: if it changed before the answer,
    /// what was typed meanwhile is kept.
    sent: RefCell<Option<Form>>,
}

impl InstSettings {
    pub fn new(
        ui: &MainWindow,
        detail: &InstanceDetail,
        actions: Box<dyn InstSettingsActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            ctl: detail.controller().clone(),
            actions,
            globals: RefCell::default(),
            base: RefCell::default(),
            form: RefCell::default(),
            saving: Cell::new(false),
            sent: RefCell::default(),
        });
        SETTINGS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<InstSettingsState>();
        let weak = Rc::downgrade(&me);
        st.on_edited(move || {
            if let Some(s) = weak.upgrade() {
                s.edited();
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_discard(move || {
            if let Some(s) = weak.upgrade() {
                // The instance as the detail has it now: a `Loaded` that arrived with pending
                // edits (the Doctor changed the memory, say) did not replace `base`.
                let base = s.base.borrow().clone();
                let ahora = current_detail()
                    .map(|d| d.instance)
                    .filter(|i| base.as_ref().is_some_and(|b| b.id == i.id));
                if let Some(i) = ahora.or(base) {
                    s.load(&i);
                }
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_save(move || {
            if let Some(s) = weak.upgrade() {
                s.save();
            }
        });
        let weak = Rc::downgrade(&me);
        detail.on(move |e| {
            let Some(s) = weak.upgrade() else { return };
            match e {
                // The tab is created anew each time it is opened: it loads the instance as it is
                // (without half-made changes).
                DetailEvent::Shown {
                    tab: InstanceTab::Settings,
                    ..
                } => {
                    s.actions.load_globals();
                    match current_detail() {
                        Some(d) => {
                            s.load(&d.instance);
                            // The CLI or an agent may have changed it since it was read.
                            crate::instance::with(|d| d.reload());
                        }
                        None => s.forget(),
                    }
                }
                DetailEvent::Closed => s.forget(),
                // `didUpdateWidget`: another instance (or an empty form) is always loaded; the same
                // one, if it changed outside and there are no pending changes of its own.
                DetailEvent::Loaded(d) => {
                    let base = s.base.borrow().clone();
                    let other = base.as_ref().is_none_or(|b| b.id != d.instance.id);
                    let pending = s.saving.get() || s.is_dirty();
                    if other || (!pending && base.as_ref() != Some(&d.instance)) {
                        s.load(&d.instance);
                    }
                }
                _ => {}
            }
        });
        me
    }

    /// Formulario actual (tests).
    pub fn form(&self) -> Option<Form> {
        self.form.borrow().clone()
    }

    pub fn is_dirty(&self) -> bool {
        match (&*self.form.borrow(), &*self.base.borrow()) {
            (Some(f), Some(b)) => f.dirty(b),
            _ => false,
        }
    }

    /// Resultado de [`InstSettingsActions::load_globals`].
    pub fn globals_loaded(&self, g: Globals) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<InstSettingsState>();
        st.set_global_memory_mb(g.memory_mb as i32);
        st.set_global_jvm(g.jvm_args.join(" ").into());
        st.set_total_mb(g.total_mb.min(i32::MAX as u64) as i32);
        // Without its own memory, the slider starts at the global one.
        if let Some(f) = self.form.borrow_mut().as_mut()
            && !f.custom_memory
        {
            f.memory_mb = g.memory_mb;
            st.set_memory_mb(f.memory_mb as i32);
        }
        *self.globals.borrow_mut() = g;
    }

    /// `_load`: the form goes back to being the instance.
    fn load(&self, i: &Instance) {
        let form = Form::load(i, self.globals.borrow().memory_mb);
        *self.base.borrow_mut() = Some(i.clone());
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<InstSettingsState>();
            st.set_name(form.name.as_str().into());
            st.set_custom_memory(form.custom_memory);
            st.set_memory_mb(form.memory_mb as i32);
            st.set_custom_jvm(form.custom_jvm);
            st.set_jvm(form.jvm.as_str().into());
            st.set_width(form.width.as_str().into());
            st.set_height(form.height.as_str().into());
            st.set_fullscreen(form.fullscreen);
            st.set_error("".into());
            st.set_error_detail("".into());
            st.set_ready(true);
        }
        *self.form.borrow_mut() = Some(form);
        self.refresh();
    }

    fn forget(&self) {
        *self.base.borrow_mut() = None;
        *self.form.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<InstSettingsState>().set_ready(false);
        }
        self.refresh();
    }

    /// Something changed in the form: read it, filter the numbers and, when the JVM switches to
    /// its own with the field empty, fill it with the global one.
    fn edited(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<InstSettingsState>();
        let prev = self.form.borrow().clone();
        let mut f = Form {
            name: st.get_name().into(),
            custom_memory: st.get_custom_memory(),
            memory_mb: st.get_memory_mb().max(0) as u32,
            custom_jvm: st.get_custom_jvm(),
            jvm: st.get_jvm().into(),
            width: digits(&st.get_width()),
            height: digits(&st.get_height()),
            fullscreen: st.get_fullscreen(),
        };
        if f.width != st.get_width().as_str() {
            st.set_width(f.width.as_str().into());
        }
        if f.height != st.get_height().as_str() {
            st.set_height(f.height.as_str().into());
        }
        if f.custom_jvm && !prev.as_ref().is_some_and(|p| p.custom_jvm) && f.jvm.is_empty() {
            f.jvm = self.globals.borrow().jvm_args.join(" ");
            st.set_jvm(f.jvm.as_str().into());
        }
        *self.form.borrow_mut() = Some(f);
        self.refresh();
    }

    fn save(&self) {
        let form = self.form.borrow().clone();
        let base = self.base.borrow().clone();
        let id = current_detail().map(|d| d.instance.id);
        let (Some(form), Some(base), Some(id)) = (form, base, id) else {
            return;
        };
        if !form.can_save() || self.saving.get() {
            return;
        }
        self.saving.set(true);
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<InstSettingsState>();
            st.set_error("".into());
            st.set_error_detail("".into());
        }
        self.refresh();
        self.actions.save(&id, &form.values(), form.edited(&base));
        *self.sent.borrow_mut() = Some(form);
    }

    /// Result of [`InstSettingsActions::save`]: the form becomes what was saved, a «Cambios
    /// guardados» ("Changes saved") notice and the detail is read again.
    pub fn saved(&self, id: &str, result: Result<Instance, Failure>) {
        self.saving.set(false);
        let sent = self.sent.borrow_mut().take();
        let current = self.base.borrow().as_ref().map(|i| i.id.clone());
        if current.as_deref() != Some(id) {
            self.refresh();
            return;
        }
        match result {
            Ok(i) => {
                // Edited while it was being saved: only the base becomes what was saved, and
                // the form keeps what was typed (with the bar, if it differs).
                if sent.is_some_and(|s| self.form.borrow().as_ref() != Some(&s)) {
                    *self.base.borrow_mut() = Some(i);
                    self.refresh();
                } else {
                    self.load(&i);
                }
                self.ctl
                    .toast(&i18n::text(&self.ctl.lang(), "saved"), false);
                crate::instance::with(|d| d.reload());
            }
            Err(f) => {
                if let Some(ui) = self.ui.upgrade() {
                    let st = ui.global::<InstSettingsState>();
                    st.set_error(f.message.into());
                    st.set_error_detail(f.detail.into());
                }
                self.refresh();
            }
        }
    }

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<InstSettingsState>();
        st.set_dirty(self.is_dirty());
        st.set_saving(self.saving.get());
        st.set_can_save(self.form.borrow().as_ref().is_none_or(Form::can_save));
    }
}

/// [`InstSettingsActions`] against the core.
pub struct CoreInstSettings(pub Backend);

impl InstSettingsActions for CoreInstSettings {
    fn load_globals(&self) {
        let core = self.0.core.clone();
        self.0.rt.spawn(async move {
            let s = core.settings().await;
            let total_mb = {
                let mut sys = sysinfo::System::new();
                sys.refresh_memory();
                sys.total_memory() / (1024 * 1024)
            };
            let g = Globals {
                memory_mb: s.default_memory_mb,
                jvm_args: s.default_jvm_args,
                total_mb,
            };
            post(move |x| x.globals_loaded(g));
        });
    }

    fn save(&self, id: &str, values: &Values, fields: Fields) {
        let b = self.0.clone();
        let (id, values) = (id.to_owned(), values.clone());
        let saving = Saving::start();
        self.0.rt.spawn(async move {
            let _saving = saving;
            let r = b
                .core
                .update_instance(&id, |i| values.apply(i, fields))
                .await;
            if r.is_ok() {
                // Nombre y ajustes nuevos en la lista y en la cabecera.
                b.load();
            }
            post(move |x| {
                let lang = x.ctl.lang();
                x.saved(&id, r.map_err(|e| Failure::new(&lang, &e)));
            });
        });
    }
}

impl InstSettingsActions for Recorder {
    fn load_globals(&self) {
        self.push("settings globals".into());
    }
    fn save(&self, id: &str, v: &Values, _: Fields) {
        self.push(format!(
            "settings save {id} name={} memory={:?} jvm={:?} window={:?}x{:?} fullscreen={}",
            v.name, v.memory_mb, v.jvm_args, v.width, v.height, v.fullscreen
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amigos() -> Instance {
        crate::fixtures::detail::sample_detail("survival-amigos")
            .unwrap()
            .instance
    }

    #[test]
    fn argumentos_y_digitos() {
        assert_eq!(digits("1a9b20x"), "1920");
        assert_eq!(digits("1234567"), "12345");
        assert_eq!(digits(""), "");
    }

    #[test]
    fn carga_la_instancia_y_no_hay_cambios() {
        let i = amigos();
        let f = Form::load(&i, 4096);
        assert_eq!(f.name, "Survival con amigos");
        assert!(f.custom_memory);
        assert_eq!(f.memory_mb, 6144);
        assert_eq!(f.jvm, "-XX:+UseG1GC -XX:MaxGCPauseMillis=50");
        assert_eq!((f.width.as_str(), f.height.as_str()), ("1600", "900"));
        assert!(!f.dirty(&i));
        // Without its own memory: the global one in the slider, and still no changes.
        let mut j = i.clone();
        j.java.memory_mb = None;
        j.java.jvm_args = None;
        j.window = Default::default();
        let f = Form::load(&j, 8192);
        assert_eq!((f.custom_memory, f.memory_mb), (false, 8192));
        assert_eq!(
            (f.custom_jvm, f.jvm.as_str(), f.width.as_str()),
            (false, "", "")
        );
        assert!(!f.dirty(&j));
    }

    #[test]
    fn que_cuenta_como_cambio() {
        let i = amigos();
        let base = Form::load(&i, 4096);
        let changed = |m: fn(&mut Form)| {
            let mut f = base.clone();
            m(&mut f);
            f.dirty(&i)
        };
        assert!(
            !changed(|f| f.name = "  Survival con amigos ".into()),
            "el nombre se compara sin espacios"
        );
        assert!(changed(|f| f.name = "Otro".into()));
        assert!(changed(|f| f.memory_mb = 4096));
        assert!(changed(|f| f.custom_memory = false));
        assert!(
            !changed(|f| f.jvm = " -XX:+UseG1GC   -XX:MaxGCPauseMillis=50 ".into()),
            "mismos argumentos"
        );
        assert!(changed(|f| f.custom_jvm = false));
        assert!(changed(|f| f.width = "".into()));
        assert!(
            !changed(|f| f.height = "0900".into()),
            "int.tryParse(\"0900\") = 900"
        );
        assert!(changed(|f| f.fullscreen = true));
        // Global memory: the slider's value does not count.
        let mut f = base.clone();
        f.custom_memory = false;
        let mut g = f.clone();
        g.memory_mb = 1024;
        assert_eq!(f.values(), g.values());
    }

    #[test]
    fn guardar_aplica_lo_del_bridge() {
        let mut i = amigos();
        let mut f = Form::load(&i, 4096);
        f.name = " Nuevo ".into();
        f.custom_memory = false;
        f.jvm = "-Xmx1G".into();
        f.width = "".into();
        f.fullscreen = true;
        assert!(f.can_save());
        f.values().apply(&mut i, Fields::ALL);
        assert_eq!(i.name, "Nuevo");
        assert_eq!(i.java.memory_mb, None);
        assert_eq!(i.java.jvm_args, Some(vec!["-Xmx1G".to_owned()]));
        assert_eq!(
            (i.window.width, i.window.height, i.window.fullscreen),
            (None, Some(900), true)
        );
        assert!(!f.dirty(&i));
        f.name = "   ".into();
        assert!(!f.can_save());
    }

    #[test]
    fn instancia_sin_normalizar_no_cuenta_como_cambio() {
        // A hand-written instance.json: name with spaces and a JVM argument with a space inside.
        let mut i = amigos();
        i.name = "Survival con amigos ".into();
        i.java.jvm_args = Some(vec!["-Dx=a b".to_owned()]);
        let f = Form::load(&i, 4096);
        assert!(!f.dirty(&i), "sin tocar nada no hay barra de cambios");
        assert!(f.edited(&i).is_empty(), "y no se escribe nada");
        // Editing a field does count, and only that one.
        let mut g = f.clone();
        g.fullscreen = true;
        assert!(g.dirty(&i));
        assert_eq!(g.edited(&i), Fields::FULLSCREEN);
    }

    #[test]
    fn solo_se_escribe_lo_editado() {
        let i = amigos();
        let base = Form::load(&i, 4096);
        assert!(base.edited(&i).is_empty());
        // What does not count as a change is not written either.
        let mut f = base.clone();
        f.name = " Survival con amigos ".into();
        f.height = "0900".into();
        f.jvm = "  -XX:+UseG1GC -XX:MaxGCPauseMillis=50 ".into();
        assert!(f.edited(&i).is_empty());
        let mut f = base.clone();
        f.name = "Otro".into();
        f.fullscreen = true;
        let campos = f.edited(&i);
        assert_eq!(campos, Fields(Fields::NAME.0 | Fields::FULLSCREEN.0));
        // Someone else changed memory and width; on save only the name and the full screen are
        // affected.
        let mut en_disco = i.clone();
        en_disco.java.memory_mb = Some(2048);
        en_disco.window.width = Some(1111);
        f.values().apply(&mut en_disco, campos);
        assert_eq!(en_disco.name, "Otro");
        assert!(en_disco.window.fullscreen);
        assert_eq!(en_disco.java.memory_mb, Some(2048));
        assert_eq!(en_disco.window.width, Some(1111));
    }
}
