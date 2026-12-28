//! CurseForge API key (curseforge_key_dialog.dart and `curseforgeKeyProvider`): know
//! whether there is one, save it from the dialog (`CurseforgeKey` in
//! `components/curseforge_key.slint`) and delete it. The key goes to the system keyring
//! through the core and never comes back to the UI.
//!
//! Used by Content (CurseForge only appears with a key) and Settings → Integrations.
//! Whoever needs to know whether there is a key subscribes with [`Keys::on_change`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::controller::Controller;
use crate::errors::Failure;
use crate::{CurseforgeKey, MainWindow, i18n};

/// What is requested from the core; each method delivers its result with [`post`].
pub trait KeyActions {
    /// Is there a key? → [`Keys::state`].
    fn check(&self);
    /// → [`Keys::saved`].
    fn set(&self, key: &str);
    /// → [`Keys::cleared`].
    fn clear(&self);
}

thread_local! {
    static KEYS: RefCell<Option<Rc<Keys>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the key's controller.
pub fn post(f: impl FnOnce(&Keys) + Send + 'static) {
    crate::slot::post_to(&KEYS, move |x| f(x));
}

/// Asks again whether there is a key: `shard` may have saved or removed it with the window open.
pub fn recheck() {
    crate::slot::with_slot(&KEYS, |k| k.actions.check());
}

type Listener = Box<dyn Fn(bool)>;

pub struct Keys {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn KeyActions>,
    /// `None` = not known yet.
    has: Cell<Option<bool>>,
    /// Goes up each time the dialog opens: the answer of a save is only for the one that sent it.
    dialog: Cell<u32>,
    /// Dialog of the key that the keyring is saving.
    saving: Cell<Option<u32>>,
    /// Dialog and key saved meanwhile: it is sent after it, so that the last one stays.
    next: RefCell<Option<(u32, String)>>,
    listeners: RefCell<Vec<Listener>>,
}

impl Keys {
    /// Creates the controller, registers it for [`post`] and asks whether there is a key.
    pub fn new(ui: &MainWindow, shell: Rc<Controller>, actions: Box<dyn KeyActions>) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            has: Cell::new(None),
            dialog: Cell::default(),
            saving: Cell::default(),
            next: RefCell::default(),
            listeners: RefCell::default(),
        });
        KEYS.with(|k| *k.borrow_mut() = Some(me.clone()));
        let ck = ui.global::<CurseforgeKey>();
        let weak = Rc::downgrade(&me);
        ck.on_open_dialog(move || {
            if let Some(k) = weak.upgrade() {
                k.open_dialog();
            }
        });
        let weak = Rc::downgrade(&me);
        ck.on_save(move |key| {
            if let Some(k) = weak.upgrade() {
                k.save(&key);
            }
        });
        let weak = Rc::downgrade(&me);
        ck.on_clear(move || {
            if let Some(k) = weak.upgrade() {
                k.actions.clear();
            }
        });
        me.actions.check();
        me
    }

    /// `None` while it is not known.
    pub fn has_key(&self) -> Option<bool> {
        self.has.get()
    }

    /// Calls `f` every time whether there is a key changes.
    pub fn on_change(&self, f: impl Fn(bool) + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    pub fn open_dialog(&self) {
        self.dialog.set(self.dialog.get() + 1);
        if let Some(ui) = self.ui.upgrade() {
            let ck = ui.global::<CurseforgeKey>();
            ck.set_saving(false);
            ck.set_dialog_open(true);
        }
    }

    fn save(&self, key: &str) {
        let key = key.trim();
        if key.is_empty() {
            return;
        }
        if let Some(ui) = self.ui.upgrade() {
            let ck = ui.global::<CurseforgeKey>();
            if ck.get_saving() {
                return;
            }
            ck.set_saving(true);
        }
        if self.saving.get().is_some() {
            *self.next.borrow_mut() = Some((self.dialog.get(), key.to_owned()));
        } else {
            self.send(self.dialog.get(), key);
        }
    }

    fn send(&self, dialog: u32, key: &str) {
        self.saving.set(Some(dialog));
        self.actions.set(key);
    }

    /// Respuesta de [`KeyActions::check`] (y tras guardar o borrar).
    pub fn state(&self, has: bool) {
        let was = self.has.replace(Some(has));
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<CurseforgeKey>().set_has_key(has);
        }
        if was != Some(has) {
            for f in self.listeners.borrow().iter() {
                f(has);
            }
        }
    }

    /// If it was not saved, the dialog stays with the key: it is hidden and cannot be copied back.
    pub fn saved(&self, result: Result<(), Failure>) {
        let of_this_dialog = self.saving.take() == Some(self.dialog.get());
        if let (Some(ui), true) = (self.ui.upgrade(), of_this_dialog) {
            let ck = ui.global::<CurseforgeKey>();
            ck.set_saving(false);
            if result.is_ok() {
                ck.set_dialog_open(false);
            }
        }
        match result {
            Ok(()) => {
                self.shell
                    .toast(&i18n::text(&self.shell.lang(), "cfKeySaved"), false);
                self.state(true);
            }
            Err(f) => self.shell.toast(&f.message, true),
        }
        // Only if its dialog still waits for it: closing it takes the key back.
        let next = self.next.take();
        if let Some((dialog, key)) = next
            && dialog == self.dialog.get()
            && self
                .ui
                .upgrade()
                .is_some_and(|ui| ui.global::<CurseforgeKey>().get_dialog_open())
        {
            self.send(dialog, &key);
        }
    }

    pub fn cleared(&self, result: Result<(), Failure>) {
        match result {
            Ok(()) => self.state(false),
            Err(f) => self.shell.toast(&f.message, true),
        }
    }
}

/// [`KeyActions`] against the core (system keyring).
pub struct CoreKeys {
    pub backend: crate::backend::Backend,
    pub lang: i18n::Lang,
}

impl KeyActions for CoreKeys {
    fn check(&self) {
        let core = self.backend.core.clone();
        self.backend.rt.spawn(async move {
            match core.has_curseforge_key().await {
                Ok(has) => post(move |k| k.state(has)),
                // Without a readable keyring it is treated as no key (Flutter: `?? false`), unless
                // the answer was already known.
                Err(e) => {
                    tracing::warn!(error = %e, "no se pudo saber si hay clave de CurseForge");
                    post(|k| k.state(k.has_key().unwrap_or(false)));
                }
            }
        });
    }

    fn set(&self, key: &str) {
        let (core, lang, key) = (self.backend.core.clone(), self.lang.clone(), key.to_owned());
        self.backend.rt.spawn(async move {
            let r = core
                .set_curseforge_key(&key)
                .await
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |k| k.saved(r));
        });
    }

    fn clear(&self) {
        let (core, lang) = (self.backend.core.clone(), self.lang.clone());
        self.backend.rt.spawn(async move {
            let r = core
                .clear_curseforge_key()
                .await
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |k| k.cleared(r));
        });
    }
}

/// Without a core: no key, and nowhere to save one.
pub struct NoKeys;

impl KeyActions for NoKeys {
    fn check(&self) {
        post(|k| k.state(false));
    }
    fn set(&self, _: &str) {
        post(|k| {
            let e = lcore::Error::Secrets("the data folder could not be opened".into());
            k.saved(Err(Failure::new(&k.shell.lang(), &e)));
        });
    }
    fn clear(&self) {}
}
