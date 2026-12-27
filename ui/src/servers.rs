//! Servers (servers_page.dart, server_dialog.dart): reorderable list with live status (MOTD,
//! players, ping and favicon), instance and account per server, «Entrar», add, edit,
//! remove, copy the address and import from `servers.dat`.
//!
//! The list and the statuses are kept by `Controller` (Home uses them too); here they are
//! painted, the `ServersState` callbacks are handled and the core is asked through a
//! [`ServerActions`], which answers with [`post`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::accounts::{Accounts, active};
use crate::content::{instance_badge, instance_option, plain_option};
use crate::controller::{Controller, fill, sync};
use crate::errors::Failure;
use crate::home::{self, Server, Status};
use crate::instances::{Model, Record};
use crate::{MainWindow, ServerCard, ServerMenu, ServersState, i18n};

/// `host`, `host:puerto` or a name with dots and hyphens (`_addressRe`), with a port and
/// brackets that the core accepts.
pub fn valid_address(a: &str) -> bool {
    let a = a.trim();
    !a.is_empty()
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_[]:".contains(c))
        && lcore::servers::split_address(a).is_ok()
}

/// What is saved from the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// `None` = servidor nuevo.
    pub id: Option<String>,
    pub name: String,
    pub address: String,
    pub instance_id: Option<String>,
    pub account_id: Option<String>,
}

/// What the screen requests outside the UI.
pub trait ServerActions {
    /// → [`Servers::saved`]; if it goes well, the list is read again.
    fn save(&self, draft: &Draft);
    /// → [`Servers::removed`].
    fn remove(&self, id: &str, name: &str);
    /// Reordena y guarda → [`Servers::moved`].
    fn move_to(&self, id: &str, index: usize);
    /// `servers.dat` of an instance → [`Servers::imported`].
    fn import(&self, instance_id: &str, instance_name: &str);
    /// Reads the list again and queries the statuses again.
    fn reload(&self);
    /// Copies the address to the clipboard; `false` if it could not be done.
    fn copy_address(&self, address: &str) -> bool;
}

thread_local! {
    static SERVERS: RefCell<Option<Rc<Servers>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with the Servers controller.
pub fn post(f: impl FnOnce(&Servers) + Send + 'static) {
    crate::slot::post_to(&SERVERS, move |x| f(x));
}

/// The instance assigned to `s`, if it is still there. It may be one that cannot enter servers:
/// the card says so.
pub fn joins_with<'a>(m: &'a Model, s: &Server) -> Option<&'a Record> {
    s.instance_id.as_deref().and_then(|id| m.by_id(id))
}

/// Open dialog.
#[derive(Debug, Clone, Default)]
struct Dialog {
    open: bool,
    editing: Option<String>,
    instance: Option<String>,
    account: Option<String>,
    busy: bool,
    touched: bool,
    error: Option<Failure>,
}

pub struct Servers {
    ui: slint::Weak<MainWindow>,
    shell: Rc<Controller>,
    accounts: Rc<Accounts>,
    actions: Box<dyn ServerActions>,
    dialog: RefCell<Dialog>,
    /// Why the list could not be read, until it is.
    load_error: RefCell<Option<Failure>>,
    /// Querying the statuses («Actualizar» button with its spinner).
    pinging: Cell<bool>,
    /// Order while a drag is being saved (it already looks moved).
    order: RefCell<Option<Vec<String>>>,
    cards: Rc<VecModel<ServerCard>>,
}

impl Servers {
    pub fn new(
        ui: &MainWindow,
        shell: Rc<Controller>,
        accounts: Rc<Accounts>,
        actions: Box<dyn ServerActions>,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            shell,
            accounts,
            actions,
            dialog: RefCell::default(),
            load_error: RefCell::default(),
            pinging: Cell::new(false),
            order: RefCell::default(),
            cards: Rc::new(VecModel::default()),
        });
        SERVERS.with(|s| *s.borrow_mut() = Some(me.clone()));
        let st = ui.global::<ServersState>();
        st.set_items(ModelRc::from(me.cards.clone()));
        on!(me, st, on_shown, |c| c.shown());
        on!(me, st, on_refresh, |c| c.refresh_status());
        on!(me, st, on_add, |c| c.open_dialog(None));
        on!(me, st, on_edit, |c, id| c.open_dialog(Some(id.to_string())));
        on!(me, st, on_join, |c, id| c.shell.join(&id));
        on!(me, st, on_copy, |c, id| c.copy(&id));
        on!(me, st, on_remove, |c, id| c.remove(&id));
        on!(me, st, on_import, |c, id| c.import(&id));
        on!(me, st, on_move, |c, id, index| c
            .move_to(&id, index.max(0) as usize));
        on!(me, st, on_dialog_instance_changed, |c, v| {
            c.dialog.borrow_mut().instance = Some(v.to_string()).filter(|s| !s.is_empty());
            c.refresh();
        });
        on!(me, st, on_dialog_account_changed, |c, v| {
            c.dialog.borrow_mut().account = Some(v.to_string()).filter(|s| !s.is_empty());
            c.refresh();
        });
        on!(me, st, on_dialog_save, |c| c.save());
        on!(me, st, on_dialog_close, |c| c.close_dialog());
        on!(me, st, on_address_edited, |c| c.refresh_dialog_error());
        me.refresh();
        me
    }

    fn lang(&self) -> String {
        self.shell.lang()
    }

    fn server(&self, id: &str) -> Option<Server> {
        self.shell
            .servers()
            .unwrap_or_default()
            .into_iter()
            .find(|s| s.id == id)
    }

    /// List in the order it is seen (with a drag half saved).
    fn list(&self) -> Vec<Server> {
        let mut list = self.shell.servers().unwrap_or_default();
        if let Some(order) = self.order.borrow().as_ref() {
            list.sort_by_key(|s| {
                order
                    .iter()
                    .position(|id| *id == s.id)
                    .unwrap_or(usize::MAX)
            });
        }
        list
    }

    // --- Acciones ---

    /// The page was opened: the list is read again, since another Shard process may have changed
    /// it (the core keeps each answer for 30 s).
    pub fn shown(&self) {
        if self.pinging.get() {
            return;
        }
        let missing = match self.shell.servers() {
            None => true,
            Some(l) => l.iter().any(|s| self.shell.status(&s.address).is_none()),
        };
        self.pinging.set(missing);
        self.actions.reload();
        self.refresh();
    }

    /// «Actualizar estado»: forgets the statuses and queries again.
    pub fn refresh_status(&self) {
        if self.pinging.replace(true) {
            return;
        }
        self.shell.clear_statuses();
        self.actions.reload();
        self.refresh();
    }

    /// The list could not be read: the page says why and can ask again.
    pub fn load_failed(&self, e: &lcore::Error) {
        self.pinging.set(false);
        let f = Failure::new(&self.lang(), e);
        if self.shell.servers().is_some() {
            self.shell.toast(&f.message, true);
        } else {
            *self.load_error.borrow_mut() = Some(f);
        }
        self.refresh();
    }

    /// Copies the address and notifies.
    fn copy(&self, id: &str) {
        let Some(s) = self.server(id) else { return };
        if self.actions.copy_address(&s.address) {
            self.shell.toast(&i18n::text(&self.lang(), "copied"), false);
        }
    }

    fn remove(&self, id: &str) {
        if let Some(s) = self.server(id) {
            self.actions.remove(&s.id, &s.name);
        }
    }

    pub fn removed(&self, result: Result<(), Failure>) {
        if let Err(f) = result {
            self.shell.toast(&f.message, true);
        }
        // Also if it failed: another process may have removed it before.
        self.actions.reload();
    }

    fn import(&self, instance_id: &str) {
        let name = self
            .shell
            .model
            .borrow()
            .by_id(instance_id)
            .map(|r| r.name.clone());
        if let Some(name) = name {
            self.actions.import(instance_id, &name);
        }
    }

    pub fn imported(&self, instance_name: &str, result: Result<usize, Failure>) {
        let lang = self.lang();
        match result {
            Ok(0) => self.shell.toast(
                &i18n::text(&lang, "serversImportNone").replace("{instance}", instance_name),
                false,
            ),
            Ok(n) => {
                let text = crate::content::message(
                    &lang,
                    "serversImported",
                    &[("count", &n.to_string()), ("instance", instance_name)],
                );
                self.shell.toast(&text, false);
                self.actions.reload();
            }
            Err(f) => self.shell.toast(&f.message, true),
        }
    }

    /// Drag dropped: it already looks in place and is saved.
    pub fn move_to(&self, id: &str, index: usize) {
        let mut ids: Vec<String> = self.list().into_iter().map(|s| s.id).collect();
        let Some(from) = ids.iter().position(|x| x == id) else {
            return;
        };
        let index = index.min(ids.len() - 1);
        if from == index {
            return;
        }
        let s = ids.remove(from);
        ids.insert(index, s);
        *self.order.borrow_mut() = Some(ids);
        self.actions.move_to(id, index);
        self.refresh();
    }

    pub fn moved(&self, result: Result<Vec<Server>, Failure>) {
        *self.order.borrow_mut() = None;
        match result {
            Ok(list) => self.shell.set_servers(list),
            Err(f) => {
                self.shell.toast(&f.message, true);
                self.actions.reload();
            }
        }
        self.refresh();
    }

    // --- Dialog ---

    /// Add (`None`) or edit.
    pub fn open_dialog(&self, id: Option<String>) {
        let server = id.as_deref().and_then(|id| self.server(id));
        if id.is_some() && server.is_none() {
            return;
        }
        // Only an instance that can enter a server is proposed or stays chosen.
        let m = self.shell.model.borrow();
        let able = |id: &String| m.by_id(id).is_none_or(Record::enters_servers);
        let (instance, account) = match &server {
            Some(s) => (s.instance_id.clone().filter(able), s.account_id.clone()),
            None => {
                let recent = || m.all.iter().find(|r| r.enters_servers());
                let home = self.shell.home_instance_id().filter(able);
                (home.or_else(|| recent().map(|r| r.id.clone())), None)
            }
        };
        drop(m);
        *self.dialog.borrow_mut() = Dialog {
            open: true,
            editing: server.as_ref().map(|s| s.id.clone()),
            instance,
            account,
            ..Default::default()
        };
        if let Some(ui) = self.ui.upgrade() {
            let st = ui.global::<ServersState>();
            st.set_dialog_address(
                server
                    .as_ref()
                    .map(|s| s.address.clone())
                    .unwrap_or_default()
                    .into(),
            );
            // Without a name the core keeps the address as its name: it is not one the person chose.
            st.set_dialog_name(
                server
                    .as_ref()
                    .filter(|s| s.name != s.address)
                    .map(|s| s.name.clone())
                    .unwrap_or_default()
                    .into(),
            );
        }
        self.refresh();
    }

    fn close_dialog(&self) {
        let busy = self.dialog.borrow().busy;
        if !busy {
            self.dialog.borrow_mut().open = false;
            self.refresh();
        }
    }

    fn refresh_dialog_error(&self) {
        if self.dialog.borrow().touched {
            self.refresh();
        }
    }

    fn save(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<ServersState>();
        let address = st.get_dialog_address().trim().to_owned();
        let draft = {
            let mut d = self.dialog.borrow_mut();
            if d.busy {
                return;
            }
            d.touched = true;
            if !valid_address(&address) {
                drop(d);
                self.refresh();
                return;
            }
            d.busy = true;
            d.error = None;
            Draft {
                id: d.editing.clone(),
                name: st.get_dialog_name().trim().to_owned(),
                address,
                instance_id: d.instance.clone(),
                account_id: d.account.clone(),
            }
        };
        self.actions.save(&draft);
        self.refresh();
    }

    pub fn saved(&self, result: Result<(), Failure>) {
        {
            let mut d = self.dialog.borrow_mut();
            d.busy = false;
            match result {
                Ok(()) => d.open = false,
                Err(f) => d.error = Some(f),
            }
        }
        if !self.dialog.borrow().open {
            // `ref.invalidate(serverStatusProvider)`: lista y estados de nuevo.
            self.actions.reload();
        }
        self.refresh();
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog.borrow().open
    }

    // --- Vista ---

    fn card(&self, lang: &str, s: &Server, st: Option<&Status>) -> ServerCard {
        let t = |k: &str| i18n::text(lang, k);
        let m = self.shell.model.borrow();
        let instance = joins_with(&m, s);
        let ls = instance
            .map(|r| m.launches.state(&r.id))
            .unwrap_or_default();
        let running = ls.phase == crate::instances::Phase::Running;
        let favicon = st
            .and_then(|st| st.favicon_png_base64.as_deref())
            .and_then(|b64| self.shell.favicon(b64));
        ServerCard {
            id: s.id.as_str().into(),
            name: s.name.as_str().into(),
            address: s.address.as_str().into(),
            motd: st
                .filter(|s| s.online)
                .map(|s| s.motd.clone())
                .unwrap_or_default()
                .into(),
            known: st.is_some(),
            online: st.is_some_and(|s| s.online),
            version: st
                .filter(|s| s.online)
                .map(|s| s.version_name.clone())
                .unwrap_or_default()
                .into(),
            status: if st.is_none() && self.pinging.get() {
                t("serverPinging")
            } else {
                home::status_line(lang, st)
            }
            .into(),
            sample: st.map(|s| s.sample.join("\n")).unwrap_or_default().into(),
            icon: favicon
                .unwrap_or_else(|| self.shell.landscape(&s.address, 56.0 / 6.0, 56.0, 56.0)),
            has_instance: instance.is_some(),
            instance: instance.map(instance_badge).unwrap_or_default(),
            can_join: instance.is_some_and(Record::enters_servers) && !ls.busy() && !running,
            busy: ls.busy(),
            running,
            join_tooltip: match instance {
                None => t("serverNoInstance"),
                Some(r) if !r.enters_servers() => {
                    t("serverBedrockInstance").replace("{instance}", &r.name)
                }
                Some(r) if running => t("serverAlreadyRunning").replace("{instance}", &r.name),
                Some(r) => t("serverJoinWith").replace("{instance}", &r.name),
            }
            .into(),
        }
    }

    /// Copies the state to the UI.
    pub fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let lang = self.lang();
        let t = |k: &str| i18n::text(&lang, k);
        let st = ui.global::<ServersState>();
        let loaded = self.shell.servers();
        let list = self.list();
        let statuses: Vec<Option<Status>> =
            list.iter().map(|s| self.shell.status(&s.address)).collect();
        let online = statuses.iter().flatten().filter(|s| s.online).count();
        // The query ends when all addresses have a status.
        if self.pinging.get() && loaded.is_some() && statuses.iter().all(Option::is_some) {
            self.pinging.set(false);
        }
        st.set_loaded(loaded.is_some());
        if loaded.is_some() {
            *self.load_error.borrow_mut() = None;
            st.set_error("".into());
        } else if let Some(f) = &*self.load_error.borrow() {
            st.set_error(f.text(&lang).into());
            st.set_error_detail(f.detail.as_str().into());
        }
        st.set_subtitle(
            if list.is_empty() {
                t("serversSubtitle")
            } else {
                crate::content::message(
                    &lang,
                    "serversCount",
                    &[
                        ("count", &list.len().to_string()),
                        ("online", &online.to_string()),
                    ],
                )
            }
            .into(),
        );
        st.set_pinging(self.pinging.get());
        let cards: Vec<ServerCard> = list
            .iter()
            .zip(&statuses)
            .map(|(s, st)| self.card(&lang, s, st.as_ref()))
            .collect();
        sync(&self.cards, cards);
        // Import: the instances, as in the Flutter menu.
        let m = self.shell.model.borrow();
        let imports: Vec<ServerMenu> = m
            .all
            .iter()
            .filter(|r| r.enters_servers())
            .map(|r| ServerMenu {
                value: r.id.as_str().into(),
                label: r.name.as_str().into(),
                instance: instance_badge(r),
            })
            .collect();
        st.set_has_instances(!imports.is_empty());
        st.set_import_items(ModelRc::from(Rc::new(VecModel::from(imports))));

        // Dialog.
        let d = self.dialog.borrow();
        st.set_dialog_open(d.open);
        if !d.open {
            return;
        }
        st.set_dialog_editing(d.editing.is_some());
        st.set_dialog_busy(d.busy);
        let address = st.get_dialog_address();
        st.set_dialog_error(
            if d.touched && !valid_address(&address) {
                t("serverAddressInvalid")
            } else {
                String::new()
            }
            .into(),
        );
        let mut iopts = vec![plain_option("", &t("serverInstanceNone"))];
        iopts.extend(
            m.all
                .iter()
                .filter(|r| r.enters_servers())
                .map(|r| crate::SelectOption {
                    lead_image: self.shell.instance_icon(&r.id, 20.0),
                    ..instance_option(&lang, r)
                }),
        );
        // An instance or an account that is gone is not in its list: what applies then is the first
        // option. The server keeps it, since an instance can come back from the trash.
        let chosen = |options: &[crate::SelectOption], id: &Option<String>| {
            let id = id.as_deref().unwrap_or_default();
            let there = options.iter().any(|o| o.value == id);
            slint::SharedString::from(if there { id } else { "" })
        };
        st.set_dialog_instance(chosen(&iopts, &d.instance));
        st.set_dialog_instance_options(ModelRc::from(Rc::new(VecModel::from(iopts))));
        let accounts = self.accounts.accounts();
        // This option stores no account in the server: the name is the one active now, and the
        // subtitle says that it follows it.
        let active = match active(&accounts) {
            Some(a) => fill(t("serverAccountActive"), &[("name", &a.name)]),
            None => t("serverAccountActiveNone"),
        };
        let mut aopts = vec![crate::SelectOption {
            subtitle: t("serverAccountActiveDesc").into(),
            ..plain_option("", &active)
        }];
        aopts.extend(accounts.iter().map(|a| {
            crate::SelectOption {
                value: a.id.as_str().into(),
                label: a.name.as_str().into(),
                subtitle: t(if a.microsoft {
                    "accountMicrosoft"
                } else {
                    "accountOffline"
                })
                .into(),
                lead_image: self.accounts.face(a),
            }
        }));
        st.set_dialog_account(chosen(&aopts, &d.account));
        st.set_dialog_account_options(ModelRc::from(Rc::new(VecModel::from(aopts))));
        st.set_dialog_has_error(d.error.is_some());
        if let Some(e) = &d.error {
            st.set_dialog_error_message(e.message.as_str().into());
            st.set_dialog_error_detail(e.detail.as_str().into());
        }
    }
}

/// [`ServerActions`] against the core.
pub struct CoreServers {
    pub backend: crate::backend::Backend,
    pub lang: i18n::Lang,
}

impl ServerActions for CoreServers {
    fn save(&self, d: &Draft) {
        let (b, lang, d) = (self.backend.clone(), self.lang.clone(), d.clone());
        self.backend.rt.spawn(async move {
            let r = match &d.id {
                None => b
                    .core
                    .add_server(lcore::servers::NewServer {
                        name: d.name.clone(),
                        address: d.address.clone(),
                        instance_id: d.instance_id.clone(),
                        account_id: d.account_id.clone(),
                    })
                    .await
                    .map(|_| ()),
                Some(id) => b
                    .core
                    .update_server(
                        id,
                        lcore::servers::ServerPatch {
                            name: Some(d.name.clone()),
                            address: Some(d.address.clone()),
                            instance_id: Some(d.instance_id.clone()),
                            account_id: Some(d.account_id.clone()),
                        },
                    )
                    .await
                    .map(|_| ()),
            };
            let r = r.map_err(|e| Failure::new(&lang.get(), &e));
            post(move |s| s.saved(r));
        });
    }

    fn remove(&self, id: &str, _name: &str) {
        let (core, lang, id) = (self.backend.core.clone(), self.lang.clone(), id.to_owned());
        self.backend.rt.spawn(async move {
            let r = core
                .remove_server(&id)
                .await
                .map(|_| ())
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |s| s.removed(r));
        });
    }

    fn move_to(&self, id: &str, index: usize) {
        let (core, lang, id) = (self.backend.core.clone(), self.lang.clone(), id.to_owned());
        self.backend.rt.spawn(async move {
            let r = core
                .move_server(&id, index)
                .await
                .map(|l| l.into_iter().map(Server::from).collect())
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |s| s.moved(r));
        });
    }

    fn import(&self, instance_id: &str, instance_name: &str) {
        let (core, lang, id, name) = (
            self.backend.core.clone(),
            self.lang.clone(),
            instance_id.to_owned(),
            instance_name.to_owned(),
        );
        self.backend.rt.spawn(async move {
            let r = core
                .import_servers_dat(&id)
                .await
                .map_err(|e| Failure::new(&lang.get(), &e));
            post(move |s| s.imported(&name, r));
        });
    }

    fn reload(&self) {
        self.backend.load_servers();
    }

    fn copy_address(&self, address: &str) -> bool {
        crate::clipboard::copy_text(address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direcciones_validas() {
        assert!(valid_address("mc.hypixel.net"));
        assert!(valid_address(" play.example.net:25565 "));
        assert!(valid_address("[::1]:25565"));
        assert!(valid_address("localhost"));
        assert!(!valid_address(""));
        assert!(!valid_address("   "));
        assert!(!valid_address("mi servidor"));
        assert!(!valid_address("http://x.net/"));
        assert!(!valid_address("ñandú.net"));
    }

    /// What the core will not accept is said under the field, before saving.
    #[test]
    fn an_address_with_a_wrong_port_is_not_valid() {
        for bad in [
            "mc.example.net:99999",
            "mc.example.net:abc",
            "mc.example.net:0",
            "mc.example.net:",
            ":25565",
            "[::1",
        ] {
            assert!(lcore::servers::split_address(bad).is_err(), "{bad}");
            assert!(!valid_address(bad), "{bad}");
        }
    }
}
