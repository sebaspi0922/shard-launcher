//! Accounts: list, active account (rail and Skins), panel, Microsoft login with
//! device code and offline sign-up (accounts/*.dart).
//!
//! `Accounts` runs on the UI thread: it copies the state to `AccountsState` and
//! handles its callbacks. The work with the core is done by an `AccountActions`
//! (`backend::CoreAccounts` in the app, a recorder in the tests), which delivers the
//! results with [`post`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Image, ModelRc, SharedPixelBuffer, VecModel};

use crate::controller::{Controller, sync};
use crate::errors::Failure;
use crate::{AccountChip, AccountItem, AccountsState, LoginPhase, MainWindow, face, i18n, skin};

/// An account as the UI uses it (`AccountView` from the bridge).
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub microsoft: bool,
    pub unavailable: bool,
    /// Skin texture (for the face), if it is a Microsoft account and it is known.
    pub skin_url: Option<String>,
    pub active: bool,
}

impl Account {
    pub fn from_core(a: &lcore::auth::Account, active: Option<&str>) -> Self {
        Self {
            id: a.id.clone(),
            name: a.name.clone(),
            microsoft: a.kind == lcore::auth::AccountKind::Msa,
            unavailable: a.kind == lcore::auth::AccountKind::Shard,
            skin_url: a.skin_url.clone(),
            active: active == Some(a.id.as_str()),
        }
    }
}

/// Active account: the marked one or, if there is none, the first (`activeAccountProvider`).
pub fn active(list: &[Account]) -> Option<&Account> {
    let mut available = list.iter().filter(|a| !a.unavailable);
    available
        .clone()
        .find(|a| a.active)
        .or_else(|| available.next())
}

/// Valid offline account name: 3-16 ASCII letters, digits or `_`.
pub fn valid_offline_name(name: &str) -> bool {
    let n = name.trim();
    (3..=16).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `m:ss` (code countdown).
pub fn mmss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// URL without `http(s)://` (the button of the login dialog that opens it).
pub fn bare_uri(uri: &str) -> &str {
    uri.strip_prefix("https://")
        .or_else(|| uri.strip_prefix("http://"))
        .unwrap_or(uri)
}

/// Microsoft device code (without the secret, which stays in the core).
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
}

/// State of the login dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum Login {
    Closed,
    Requesting,
    /// Code on screen; `started_ms` is on the controller's clock.
    Code {
        code: DeviceCode,
        started_ms: u64,
    },
    Expired,
    Failed(Failure),
}

impl Login {
    /// Seconds the code has left at `now_ms`.
    pub fn left(&self, now_ms: u64) -> u64 {
        match self {
            Login::Code { code, started_ms } => code
                .expires_in
                .saturating_sub(now_ms.saturating_sub(*started_ms) / 1000),
            _ => 0,
        }
    }
}

/// What the controller requests outside the UI.
pub trait AccountActions {
    /// Lista de cuentas → [`Accounts::set_accounts`].
    fn load(&self);
    /// The panel opened: `shard account use` or an agent may have changed the accounts →
    /// [`Accounts::set_accounts`]. Without a core nobody else changes them.
    fn panel_opened(&self) {}
    /// → [`Accounts::activated`].
    fn set_active(&self, id: &str);
    /// → [`Accounts::removed`].
    fn remove(&self, id: &str, name: &str);
    /// → [`Accounts::offline_added`] with the same `attempt`.
    fn add_offline(&self, name: &str, attempt: u64);
    /// Requests a code and waits for the user → [`Accounts::login_code`],
    /// [`Accounts::login_done`] or [`Accounts::login_failed`] with `attempt`.
    fn begin_login(&self, attempt: u64);
    fn cancel_login(&self);
    fn open_url(&self, url: &str);
    /// Cara de la skin → [`Accounts::face_loaded`].
    fn load_face(&self, url: &str);
}

thread_local! {
    static ACCOUNTS: RefCell<Option<Rc<Accounts>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the accounts controller.
pub fn post(f: impl FnOnce(&Accounts) + Send + 'static) {
    crate::slot::post_to(&ACCOUNTS, move |x| f(x));
}

/// Aviso de cuenta activa nueva (o de su cara).
type ActiveListener = Box<dyn Fn(Option<&Account>, AccountChip)>;

pub struct Accounts {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    actions: Box<dyn AccountActions>,
    /// Monotonic clock in ms (fixed in the parity scenes).
    now_ms: Box<dyn Fn() -> u64>,
    list: RefCell<Vec<Account>>,
    loaded: Cell<bool>,
    login: RefCell<Login>,
    attempt: Cell<u64>,
    credentials_attempt: Cell<u64>,
    /// Skin faces by URL (`None` = on its way: generated face).
    faces: RefCell<HashMap<String, Option<Image>>>,
    tick: slint::Timer,
    items: Rc<VecModel<AccountItem>>,
    listeners: RefCell<Vec<ActiveListener>>,
}

fn rgba_image(px: &[u8], w: u32, h: u32) -> Image {
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(px, w, h))
}

impl Accounts {
    /// Creates the controller, registers it for [`post`] and requests the list.
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        actions: Box<dyn AccountActions>,
        now_ms: Box<dyn Fn() -> u64>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            actions,
            now_ms,
            list: RefCell::default(),
            loaded: Cell::new(false),
            login: RefCell::new(Login::Closed),
            attempt: Cell::new(0),
            credentials_attempt: Cell::new(0),
            faces: RefCell::default(),
            tick: slint::Timer::default(),
            items: Rc::new(VecModel::default()),
            listeners: RefCell::default(),
        });
        ACCOUNTS.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<AccountsState>();
        st.set_items(ModelRc::from(me.items.clone()));
        st.set_loading(true);
        st.on_offline_valid(|n| valid_offline_name(&n));
        let weak = Rc::downgrade(&me);
        let with = move |f: Box<dyn Fn(&Accounts)>| {
            let weak = weak.clone();
            move || {
                if let Some(a) = weak.upgrade() {
                    f(&a)
                }
            }
        };
        st.on_shown(with(Box::new(|a| a.actions.panel_opened())));
        st.on_add_microsoft(with(Box::new(|a| a.start_login())));
        st.on_login_retry(with(Box::new(|a| a.start_login())));
        st.on_login_cancel(with(Box::new(|a| a.cancel_login())));
        st.on_open_browser(with(Box::new(|a| {
            if let Login::Code { code, .. } = &*a.login.borrow() {
                a.actions.open_url(&code.verification_uri);
            }
        })));
        st.on_copied(with(Box::new(|a| a.toast("copied", false))));
        st.on_add_offline(with(Box::new(|a| a.open_credentials())));
        let weak = Rc::downgrade(&me);
        st.on_offline_submit(move |name| {
            if let Some(a) = weak.upgrade()
                && valid_offline_name(&name)
            {
                a.actions.add_offline(name.trim(), a.submit_credentials());
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_select(move |id| {
            if let Some(a) = weak.upgrade()
                && a.list
                    .borrow()
                    .iter()
                    .any(|item| item.id == id.as_str() && !item.unavailable)
            {
                a.actions.set_active(&id);
            }
        });
        let weak = Rc::downgrade(&me);
        st.on_remove(move |id| {
            if let Some(a) = weak.upgrade() {
                let name = a
                    .list
                    .borrow()
                    .iter()
                    .find(|x| x.id == id.as_str())
                    .map(|x| x.name.clone())
                    .unwrap_or_default();
                a.actions.remove(&id, &name);
            }
        });
        me.actions.load();
        me
    }

    /// Opens the offline sign-up dialog, clean.
    fn open_credentials(&self) {
        // New dialog: whatever arrives from earlier submissions is no longer its own.
        self.credentials_attempt
            .set(self.credentials_attempt.get() + 1);
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<AccountsState>();
        st.set_offline_error("".into());
        st.set_offline_error_detail("".into());
        st.set_offline_busy(false);
        st.set_offline_open(true);
    }

    fn lang(&self) -> String {
        self.shell.lang()
    }

    fn toast(&self, key: &str, error: bool) {
        self.shell.toast(&i18n::text(&self.lang(), key), error);
    }

    fn toast_with(&self, key: &str, arg: &str) {
        self.shell
            .toast(&fill(&i18n::text(&self.lang(), key), arg), false);
    }

    /// Calls `f` with the active account and its face every time they change.
    pub fn on_active(&self, f: impl Fn(Option<&Account>, AccountChip) + 'static) {
        let list = self.list.borrow();
        f(active(&list), self.chip(active(&list)));
        self.listeners.borrow_mut().push(Box::new(f));
    }

    /// Reads the list again (after changing the skin, core events...).
    pub fn reload(&self) {
        self.actions.load();
    }

    pub fn accounts(&self) -> Vec<Account> {
        self.list.borrow().clone()
    }

    pub fn login_state(&self) -> Login {
        self.login.borrow().clone()
    }

    /// Face of the account: the one from its skin if it is ready, otherwise the generated one.
    pub fn face(&self, a: &Account) -> slint::Image {
        a.skin_url
            .as_ref()
            .and_then(|u| self.faces.borrow().get(u).cloned().flatten())
            .unwrap_or_else(|| face::generated_face_image(&a.name))
    }

    fn chip(&self, a: Option<&Account>) -> AccountChip {
        let Some(a) = a else {
            return AccountChip::default();
        };
        AccountChip {
            present: true,
            name: a.name.as_str().into(),
            face: self.face(a),
        }
    }

    /// List from the core. If it cannot be read, the one that was known stays: it is read again on
    /// each return to the window.
    pub fn set_accounts(&self, list: Result<Vec<Account>, Failure>) {
        let read = list.is_ok();
        let list = list.unwrap_or_else(|f| {
            tracing::warn!(detail = %f.detail, "no se pudieron leer las cuentas");
            self.accounts()
        });
        for url in list.iter().filter_map(|a| a.skin_url.clone()) {
            if !self.faces.borrow().contains_key(&url) {
                self.faces.borrow_mut().insert(url.clone(), None);
                self.actions.load_face(&url);
            }
        }
        let playing = |list: &[Account]| active(list).map(|a| a.id.clone());
        let now = playing(&list);
        let before = playing(&self.list.replace(list));
        self.loaded.set(true);
        self.refresh();
        if now.is_some() {
            self.shell.account_available();
        }
        // Another account plays now, or none: the one that had to sign in again is not it.
        if read && before.is_some() && before != now {
            self.shell.account_signed_in();
        }
    }

    pub fn face_loaded(&self, url: &str, face: Option<Vec<u8>>) {
        match face {
            Some(px) => {
                let face = Some(rgba_image(&px, 8, 8));
                self.faces.borrow_mut().insert(url.to_owned(), face);
            }
            // The next time the accounts are read it is asked for again.
            None => {
                self.faces.borrow_mut().remove(url);
            }
        }
        self.refresh();
    }

    fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let list = self.list.borrow();
        let act = active(&list);
        let rows: Vec<AccountItem> = list
            .iter()
            .map(|a| AccountItem {
                id: a.id.as_str().into(),
                name: a.name.as_str().into(),
                microsoft: a.microsoft,
                unavailable: a.unavailable,
                active: act.is_some_and(|x| x.id == a.id),
                chip: self.chip(Some(a)),
            })
            .collect();
        let st = ui.global::<AccountsState>();
        let row = rows.iter().position(|r| r.active);
        st.set_active_row(row.map_or(-1, |i| i as i32));
        // In place: the row just chosen with Enter keeps the focus.
        sync(&self.items, rows);
        st.set_loading(!self.loaded.get());
        let chip = self.chip(act);
        // The rail: the generated face painted at its size (Controller), or the skin's face once
        // it is ready.
        self.shell.set_account(act.map(|a| a.name.as_str()));
        if act
            .and_then(|a| a.skin_url.as_ref())
            .is_some_and(|u| matches!(self.faces.borrow().get(u), Some(Some(_))))
        {
            ui.set_account(chip.clone());
        }
        for f in self.listeners.borrow().iter() {
            f(act, chip.clone());
        }
    }

    pub fn activated(&self, r: Result<(), Failure>) {
        match r {
            Ok(()) => self.actions.load(),
            Err(f) => {
                tracing::warn!(detail = %f.detail, "no se pudo cambiar de cuenta");
                self.shell.toast(&f.message, true);
            }
        }
    }

    pub fn removed(&self, name: &str, r: Result<(), Failure>) {
        match r {
            Ok(()) => {
                self.toast_with("accountRemoved", name);
                self.actions.load();
            }
            Err(f) => {
                tracing::warn!(detail = %f.detail, "no se pudo quitar la cuenta");
                self.shell.toast(&f.message, true);
            }
        }
    }

    /// New submission of the sign-up dialog: the results of earlier submissions no
    /// longer touch it.
    fn submit_credentials(&self) -> u64 {
        let attempt = self.credentials_attempt.get() + 1;
        self.credentials_attempt.set(attempt);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<AccountsState>().set_offline_busy(true);
        }
        attempt
    }

    /// Current attempt of the sign-up dialog (tests).
    pub fn credentials_attempt(&self) -> u64 {
        self.credentials_attempt.get()
    }

    /// Resultado de un alta offline.
    pub fn offline_added(&self, attempt: u64, r: Result<String, Failure>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<AccountsState>();
        // It is from an earlier submission or the dialog is already closed: like Flutter, no
        // notice; if it was saved, only the list is refreshed.
        if attempt != self.credentials_attempt.get() || !st.get_offline_open() {
            if r.is_ok() {
                self.actions.load();
            }
            return;
        }
        st.set_offline_busy(false);
        match r {
            Ok(name) => {
                st.set_offline_open(false);
                self.toast_with("accountAdded", &name);
                self.actions.load();
            }
            Err(f) => {
                st.set_offline_error(f.message.into());
                st.set_offline_error_detail(f.detail.into());
            }
        }
    }

    // --- Login de Microsoft -------------------------------------------------

    fn start_login(&self) {
        let attempt = self.attempt.get() + 1;
        self.attempt.set(attempt);
        self.tick.stop();
        *self.login.borrow_mut() = Login::Requesting;
        self.show_login();
        self.actions.begin_login(attempt);
    }

    fn cancel_login(&self) {
        self.attempt.set(self.attempt.get() + 1);
        self.tick.stop();
        self.actions.cancel_login();
        *self.login.borrow_mut() = Login::Closed;
        self.show_login();
    }

    pub fn login_code(&self, attempt: u64, code: DeviceCode) {
        if attempt != self.attempt.get() {
            return;
        }
        *self.login.borrow_mut() = Login::Code {
            code,
            started_ms: (self.now_ms)(),
        };
        self.show_login();
        let weak = self.ui.clone();
        self.tick.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(1),
            move || {
                if weak.upgrade().is_some() {
                    ACCOUNTS.with(|c| {
                        if let Some(a) = c.borrow().as_ref() {
                            a.on_tick();
                        }
                    });
                }
            },
        );
    }

    fn on_tick(&self) {
        let left = self.login.borrow().left((self.now_ms)());
        if left == 0 && matches!(*self.login.borrow(), Login::Code { .. }) {
            // Like Flutter: it is shown as expired, but not aborted (if Microsoft already
            // accepted, the core may be finishing with Xbox).
            self.tick.stop();
            *self.login.borrow_mut() = Login::Expired;
        }
        self.show_login();
    }

    pub fn login_done(&self, attempt: u64, id: &str, name: &str) {
        if attempt != self.attempt.get() {
            return;
        }
        self.tick.stop();
        *self.login.borrow_mut() = Login::Closed;
        self.show_login();
        self.toast_with("msSignedIn", name);
        // Signing in to another account does not make it the active one.
        if active(&self.list.borrow()).is_some_and(|a| a.id == id) {
            self.shell.account_signed_in();
        }
        self.actions.load();
        crate::skins::with(|s| s.signed_in());
    }

    pub fn login_failed(&self, attempt: u64, f: Failure) {
        if attempt != self.attempt.get() || f.kind == "cancelled" {
            return;
        }
        self.tick.stop();
        *self.login.borrow_mut() = if f.kind == "auth_device_code_expired" {
            Login::Expired
        } else {
            Login::Failed(f)
        };
        self.show_login();
    }

    fn show_login(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<AccountsState>();
        let login = self.login.borrow();
        st.set_login_open(*login != Login::Closed);
        match &*login {
            Login::Closed => {}
            Login::Requesting => st.set_login_phase(LoginPhase::Requesting),
            Login::Expired => st.set_login_phase(LoginPhase::Expired),
            Login::Failed(f) => {
                st.set_login_error(f.message.as_str().into());
                st.set_login_error_detail(f.detail.as_str().into());
                st.set_login_phase(LoginPhase::Failed);
            }
            Login::Code { code, .. } => {
                let left = login.left((self.now_ms)());
                st.set_user_code(code.user_code.as_str().into());
                st.set_verification_label(bare_uri(&code.verification_uri).into());
                st.set_expires_label(mmss(left).into());
                st.set_expires_soon(left < 60);
                st.set_login_phase(LoginPhase::Code);
            }
        }
    }
}

/// Puts `arg` in the single `{nombre}` of an ARB text.
pub fn fill(template: &str, arg: &str) -> String {
    match (template.find('{'), template.find('}')) {
        (Some(a), Some(b)) if a < b => format!("{}{arg}{}", &template[..a], &template[b + 1..]),
        _ => template.to_owned(),
    }
}

/// 8 × 8 face of a skin texture as PNG (`None` if it is not a skin).
pub fn face_from_png(bytes: &[u8]) -> Option<Vec<u8>> {
    skin::SkinTexture::decode(bytes).map(|t| skin::face_rgba(&t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_offline() {
        for ok in ["Pruebas_01", "abc", "A_b_C_1234567890", "  Steve  "] {
            assert!(valid_offline_name(ok), "{ok}");
        }
        for bad in ["ab", "A_b_C_12345678901", "con espacio", "ñandú", ""] {
            assert!(!valid_offline_name(bad), "{bad}");
        }
    }

    #[test]
    fn cuenta_atras() {
        assert_eq!(mmss(900), "15:00");
        assert_eq!(mmss(61), "1:01");
        assert_eq!(mmss(0), "0:00");
        let code = DeviceCode {
            user_code: "X".into(),
            verification_uri: "https://www.microsoft.com/link".into(),
            expires_in: 900,
        };
        let l = Login::Code {
            code,
            started_ms: 1_000,
        };
        assert_eq!(l.left(1_000), 900);
        assert_eq!(l.left(1_999), 900);
        assert_eq!(l.left(2_000), 899);
        assert_eq!(l.left(1_000_000), 0);
        assert_eq!(
            bare_uri("https://www.microsoft.com/link"),
            "www.microsoft.com/link"
        );
    }

    #[test]
    fn textos_con_un_argumento() {
        assert_eq!(
            fill("Cuenta «{name}» quitada", "Pruebas_01"),
            "Cuenta «Pruebas_01» quitada"
        );
        assert_eq!(fill("sin nada", "x"), "sin nada");
    }

    #[test]
    fn activa_es_la_marcada_o_la_primera() {
        let a = |id: &str, active| Account {
            id: id.into(),
            name: id.into(),
            microsoft: true,
            unavailable: false,
            skin_url: None,
            active,
        };
        assert_eq!(active(&[a("1", false), a("2", true)]).unwrap().id, "2");
        assert_eq!(active(&[a("1", false), a("2", false)]).unwrap().id, "1");
        assert!(active(&[]).is_none());
    }
}
