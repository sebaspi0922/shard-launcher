//! LAB PROTOTYPE: friends with Shard (`shard-friends`) inside the Friends tab, in the two designs
//! of `people.slint`.
//!
//! `People` runs on the UI thread: it keeps the last [`Snapshot`], the world that is open to LAN
//! (told by `friends::Friends`) and copies both to `PeopleState`. What touches the network, the
//! keyring or the core is done by a [`PeopleActions`] ([`CorePeople`] in the app,
//! `fixtures::Recorder` in the tests). Accepting an invitation is the only thing that opens a
//! game, and only with the person's click.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::friends::FriendsSeat;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use shard_friends::{
    Address, Book, Error, Event, Friend, Hosting, InviteState, Net, Node, Options, Outcome,
    ParseError, PeerId, Presence, Received, Relays, Service, Snapshot, World,
};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::accounts::{self, Account, Accounts};
use crate::backend::Backend;
use crate::controller::{Controller, sync};
use crate::instances::{Phase, Record, loader_label};
use crate::{
    BlockedItem, InstanceTab, MainWindow, Notices, PeopleDesign, PeopleStage, PeopleState,
    PersonItem, PersonKind, i18n,
};

/// How often what depends on the clock is looked at (how long the code has left).
const TICK: Duration = Duration::from_secs(5);

/// The design of the tab: `SHARD_FRIENDS_DESIGN=a` (list), `b` (table) or `off`.
pub fn design(wanted: Option<&str>) -> PeopleDesign {
    match wanted {
        Some("off") => PeopleDesign::None,
        Some("b") => PeopleDesign::Table,
        _ => PeopleDesign::List,
    }
}

/// The relays of a lab (`SHARD_FRIENDS_RELAY`, separated by commas) or the public ones.
fn relays(wanted: Option<String>) -> Relays {
    match wanted.filter(|u| !u.is_empty()) {
        Some(urls) => Relays::Custom(urls.split(',').map(str::to_owned).collect()),
        None => Relays::Public,
    }
}

/// Where the connection is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Off,
    Starting,
    On,
    Elsewhere,
    /// Key of the text that says why.
    Failed(&'static str),
}

/// The instance an invitation opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Existing {
        id: String,
        name: String,
    },
    /// None is like it: one is created with this name.
    New {
        name: String,
    },
}

/// The account that will join. Worlds open to LAN check Microsoft accounts and Shard does not
/// turn that off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Joiner {
    /// The active one can.
    Active {
        id: String,
    },
    /// The active one cannot, but this other one can.
    Other {
        id: String,
        name: String,
        active: String,
    },
    /// Only offline accounts.
    Offline,
    NoAccount,
}

impl Joiner {
    fn account(&self) -> Option<&str> {
        match self {
            Self::Active { id } | Self::Other { id, .. } => Some(id),
            Self::Offline | Self::NoAccount => None,
        }
    }
}

pub fn joiner(list: &[Account]) -> Joiner {
    let Some(active) = accounts::active(list) else {
        return Joiner::NoAccount;
    };
    if active.microsoft {
        return Joiner::Active {
            id: active.id.clone(),
        };
    }
    match list.iter().find(|a| a.microsoft) {
        Some(other) => Joiner::Other {
            id: other.id.clone(),
            name: other.name.clone(),
            active: active.name.clone(),
        },
        None => Joiner::Offline,
    }
}

/// The instance with the same version and loader played last or, without one, a new one.
pub fn target(records: &[Record], world: &World, new_name: String) -> Target {
    records
        .iter()
        .filter(|r| r.mc == world.mc && r.loader == world.loader)
        .max_by_key(|r| r.last_played.unwrap_or(r.created_at))
        .map_or(Target::New { name: new_name }, |r| Target::Existing {
            id: r.id.clone(),
            name: r.name.clone(),
        })
}

/// `template` with each `{name}` replaced. In one pass: a friend's name is not a template.
fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}').map(|e| start + e) else {
            break;
        };
        out.push_str(&rest[..start]);
        match args.iter().find(|(k, _)| *k == &rest[start + 1..end]) {
            Some((_, value)) => out.push_str(value),
            None => out.push_str(&rest[start..=end]),
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

fn say(lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    fill(&i18n::text(lang, key), args)
}

/// Text for an error of `shard-friends`.
pub fn error_key(e: &Error) -> &'static str {
    match e {
        Error::NoAnswer => "peopleErrNoAnswer",
        Error::Own => "peopleErrOwn",
        Error::Already => "peopleErrAlready",
        Error::Blocked => "peopleErrBlocked",
        Error::TooMany => "peopleErrTooMany",
        Error::Offline => "peopleErrOffline",
        Error::Gone => "peopleErrGone",
        Error::NoWorld => "peopleErrNoWorld",
        Error::Book(_) => "peopleFailedFile",
        Error::Start(_) | Error::Closed | Error::Name => "peopleErrOther",
    }
}

/// `26.3 · Fabric`.
fn version(lang: &str, w: &World) -> String {
    format!("{} · {}", w.mc, loader_label(lang, &w.loader))
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// A friend's row. `open`: this computer has a world to invite them to.
fn row(lang: &str, f: &Friend, open: bool, picked: &HashSet<String>) -> PersonItem {
    let t = |key: &str| i18n::text(lang, key);
    let (online, mut line) = match &f.presence {
        Presence::Offline => (false, t("peopleLineOffline")),
        Presence::Outdated => (false, t("peopleLineOutdated")),
        Presence::Online { world: None } => (true, t("peopleLineOnline")),
        Presence::Online { world: Some(w) } => (
            true,
            say(lang, "peopleLineWorld", &[("version", &version(lang, w))]),
        ),
    };
    let sent = f.invited.filter(|_| open);
    if let Some(state) = sent {
        line = t(match state {
            InviteState::Waiting => "peopleLineWaiting",
            InviteState::Coming => "peopleLineComing",
            InviteState::Declined => "peopleLineDeclined",
            InviteState::Expired => "peopleLineExpired",
        });
    }
    // Whoever accepted may need another one: their game closed, or never opened.
    let waiting = sent == Some(InviteState::Waiting);
    let id = f.id.to_string();
    let can_invite = open && online && !waiting;
    PersonItem {
        selected: can_invite && picked.contains(&id),
        id: id.into(),
        name: f.name.as_str().into(),
        initial: initial(&f.name).into(),
        kind: PersonKind::Friend,
        line: line.into(),
        online,
        can_invite,
        invited: sent.is_some(),
        coming: sent == Some(InviteState::Coming),
    }
}

/// Everyone in the order of the list: who asks, who is there (a world first), who is not and the
/// requests without an answer.
pub fn rows(lang: &str, s: &Snapshot, open: bool, picked: &HashSet<String>) -> Vec<PersonItem> {
    let other = |id: String, name: &str, kind, key: &str| PersonItem {
        id: id.into(),
        initial: initial(name).into(),
        name: if name.is_empty() {
            i18n::text(lang, "peopleLineAskedNew").into()
        } else {
            name.into()
        },
        kind,
        line: i18n::text(lang, key).into(),
        online: kind == PersonKind::Asking,
        ..Default::default()
    };
    let mut friends: Vec<&Friend> = s.friends.iter().collect();
    friends.sort_by_key(|f| {
        let place = match f.presence {
            Presence::Online { world: Some(_) } => 0,
            Presence::Online { world: None } => 1,
            Presence::Outdated | Presence::Offline => 2,
        };
        (place, f.name.to_lowercase(), f.id)
    });
    let asking = s.asking.iter().map(|p| {
        other(
            p.id.to_string(),
            &p.name,
            PersonKind::Asking,
            "peopleLineAsking",
        )
    });
    let asked = s.asked.iter().map(|p| {
        other(
            p.id.to_string(),
            &p.name,
            PersonKind::Asked,
            "peopleLineAsked",
        )
    });
    asking
        .chain(friends.into_iter().map(|f| row(lang, f, open, picked)))
        .chain(asked)
        .collect()
}

/// What the controller asks for outside the UI. Whoever does it answers with [`post`].
pub trait PeopleActions {
    /// Connects if the person had turned it on → [`People::staged`] and [`People::shown`].
    fn open(&self);
    fn turn_on(&self, name: &str);
    fn turn_off(&self);
    fn rename(&self, name: &str);
    /// A code to be added with → the snapshot.
    fn share(&self);
    fn keep_link(&self);
    fn stop_sharing(&self);
    /// → [`People::added`] with the same `attempt`.
    fn add(&self, attempt: u32, address: Address);
    fn answer(&self, who: &str, accept: bool);
    fn remove(&self, who: &str);
    fn block(&self, who: &str);
    fn unblock(&self, who: &str);
    /// The instance with a world open to LAN and its address, or that there is none.
    fn host(&self, world: Option<(String, String)>);
    fn invite(&self, who: &str);
    /// The person said yes → [`People::joined`].
    fn join(&self, from: &str, target: Target, account: &str);
    fn decline(&self, from: &str);
    fn copy(&self, text: &str) -> bool;
}

thread_local! {
    static PEOPLE: RefCell<Option<Rc<People>>> = const { RefCell::new(None) };
}

/// Runs `f` on the UI thread with this controller.
pub fn post(f: impl FnOnce(&People) + Send + 'static) {
    crate::slot::post_to(&PEOPLE, move |x| f(x));
}

/// `f` with this controller, already on the UI thread.
pub fn with(f: impl FnOnce(&People)) {
    crate::slot::with_slot(&PEOPLE, |x| f(x));
}

pub struct People {
    ui: slint::Weak<MainWindow>,
    ctl: Rc<Controller>,
    accounts: Rc<Accounts>,
    actions: Box<dyn PeopleActions>,
    stage: RefCell<Stage>,
    snapshot: RefCell<Snapshot>,
    /// Instance and address of the world open to LAN.
    world: RefCell<Option<(String, String)>>,
    picked: RefCell<HashSet<String>>,
    /// Who the invitation on screen is from: with another one, its dialog closes.
    caller: RefCell<Option<PeerId>>,
    joining: Cell<bool>,
    /// The person said no while it was joining: that it did not join is not a failure.
    declined: Cell<bool>,
    /// Which [`PeopleActions::add`] the open dialog waits for.
    attempt: Cell<u32>,
    /// The name with which it is being turned on, until it works.
    turning_on: RefCell<Option<String>>,
    people: Rc<VecModel<PersonItem>>,
    guests: Rc<VecModel<PersonItem>>,
    blocked: Rc<VecModel<BlockedItem>>,
    clock: slint::Timer,
}

impl People {
    pub fn new(
        ui: &MainWindow,
        ctl: Rc<Controller>,
        accounts: Rc<Accounts>,
        actions: Box<dyn PeopleActions>,
        design: PeopleDesign,
    ) -> Rc<Self> {
        let me = Rc::new(Self {
            ui: ui.as_weak(),
            ctl: ctl.clone(),
            accounts: accounts.clone(),
            actions,
            stage: RefCell::new(Stage::Off),
            snapshot: RefCell::default(),
            world: RefCell::default(),
            picked: RefCell::default(),
            caller: RefCell::default(),
            joining: Cell::default(),
            declined: Cell::default(),
            attempt: Cell::default(),
            turning_on: RefCell::default(),
            people: Rc::default(),
            guests: Rc::default(),
            blocked: Rc::default(),
            clock: slint::Timer::default(),
        });
        PEOPLE.with(|c| *c.borrow_mut() = Some(me.clone()));
        let st = ui.global::<PeopleState>();
        st.set_design(design);
        st.set_people(ModelRc::from(me.people.clone()));
        st.set_guests(ModelRc::from(me.guests.clone()));
        st.set_blocked(ModelRc::from(me.blocked.clone()));
        on!(me, st, on_name_edited, |p, t| p.name_edited(&t));
        on!(me, st, on_turn_on, |p| p.turn_on());
        on!(me, st, on_turn_off, |p| p.actions.turn_off());
        on!(me, st, on_save_name, |p| p.save_name());
        on!(me, st, on_close_name, |p| {
            p.state(|st| st.set_name_open(false));
            let name = p.snapshot.borrow().name.clone();
            p.set_name(&name);
        });
        on!(me, st, on_retry, |p| {
            p.staged(Stage::Starting);
            match &*p.turning_on.borrow() {
                Some(name) => p.actions.turn_on(name),
                None => p.actions.open(),
            }
        });
        on!(me, st, on_open_add, |p| p.open_add());
        on!(me, st, on_close_add, |p| p.close_add());
        on!(me, st, on_address_edited, |p| p
            .state(|st| st.set_add_error("".into())));
        on!(me, st, on_add, |p| p.add());
        on!(me, st, on_copy_code, |p| p.copy_code());
        on!(me, st, on_copy_link, |p| p.copy_link());
        on!(me, st, on_accept, |p, id| p.actions.answer(&id, true));
        on!(me, st, on_refuse, |p, id| p.actions.answer(&id, false));
        on!(me, st, on_invite, |p, id| p.actions.invite(&id));
        on!(me, st, on_toggle, |p, id| p.toggle(&id));
        on!(me, st, on_invite_selected, |p| p.invite_selected());
        on!(me, st, on_remove, |p, id| p.actions.remove(&id));
        on!(me, st, on_block, |p, id| p.actions.block(&id));
        on!(me, st, on_unblock, |p, id| p.actions.unblock(&id));
        on!(me, st, on_call_accept, |p| p.accept_call());
        on!(me, st, on_call_decline, |p| p.decline_call());
        let notices = ui.global::<Notices>();
        on!(me, notices, on_call_decline, |p| p.decline_call());
        on!(me, notices, on_call_see, |p| p
            .state(|st| st.set_call_open(true)));
        // The instances and the accounts decide what an invitation would open, and the language,
        // every text.
        let weak = Rc::downgrade(&me);
        ctl.on_refresh(move |_| {
            if let Some(p) = weak.upgrade() {
                p.render();
            }
        });
        let weak = Rc::downgrade(&me);
        accounts.on_active(move |_, _| {
            // The list is still borrowed here.
            let weak = weak.clone();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(p) = weak.upgrade() {
                    p.suggest_name();
                    p.render_call();
                }
            });
        });
        if design != PeopleDesign::None {
            me.actions.open();
        }
        me
    }

    fn lang(&self) -> String {
        self.ctl.lang()
    }

    fn state(&self, f: impl FnOnce(&PeopleState)) {
        if let Some(ui) = self.ui.upgrade() {
            f(&ui.global::<PeopleState>());
        }
    }

    fn toast(&self, key: &str, name: &str, error: bool) {
        self.ctl
            .toast(&say(&self.lang(), key, &[("name", name)]), error);
    }

    /// The connection changed: off, starting, working or not.
    pub fn staged(&self, stage: Stage) {
        let on = stage == Stage::On;
        *self.stage.borrow_mut() = stage;
        if on {
            *self.turning_on.borrow_mut() = None;
            self.actions.host(self.world.borrow().clone());
        } else {
            *self.snapshot.borrow_mut() = Snapshot::default();
        }
        self.render();
        self.suggest_name();
    }

    /// The name that was saved, before connecting.
    pub fn named(&self, name: &str) {
        if !name.is_empty() {
            self.set_name(name);
        }
    }

    /// The first time, the name of the active account is proposed.
    fn suggest_name(&self) {
        if *self.stage.borrow() != Stage::Off {
            return;
        }
        let list = self.accounts.accounts();
        let account = accounts::active(&list).map(|a| a.name.clone());
        let empty = self
            .ui
            .upgrade()
            .is_some_and(|ui| ui.global::<PeopleState>().get_name().is_empty());
        if let Some(name) = account.filter(|_| empty) {
            self.set_name(&name);
        }
    }

    fn set_name(&self, name: &str) {
        self.state(|st| st.set_name(name.into()));
        self.name_edited(name);
    }

    fn name_edited(&self, name: &str) {
        let ok = shard_friends::text::name(name).is_some();
        self.state(|st| st.set_name_valid(ok));
    }

    fn typed_name(&self) -> Option<String> {
        let ui = self.ui.upgrade()?;
        shard_friends::text::name(&ui.global::<PeopleState>().get_name())
    }

    fn turn_on(&self) {
        let Some(name) = self.typed_name() else {
            return;
        };
        if matches!(*self.stage.borrow(), Stage::Starting | Stage::On) {
            return;
        }
        self.staged(Stage::Starting);
        self.actions.turn_on(&name);
        *self.turning_on.borrow_mut() = Some(name);
    }

    fn save_name(&self) {
        if let Some(name) = self.typed_name() {
            self.actions.rename(&name);
            self.state(|st| st.set_name_open(false));
        }
    }

    /// What the connection says now.
    pub fn shown(&self, s: Snapshot) {
        if *self.stage.borrow() != Stage::On {
            return;
        }
        *self.snapshot.borrow_mut() = s;
        self.render();
    }

    /// Something that just happened.
    pub fn happened(&self, e: &Event) {
        match e {
            Event::Asked { name } => {
                self.toast("peopleToastAsked", name, false);
                // The code did its work, and the dialog covers the answer.
                let ui = self.ui.upgrade();
                if ui.is_some_and(|ui| {
                    let st = ui.global::<PeopleState>();
                    st.get_add_open() && st.get_address().is_empty()
                }) {
                    self.close_add();
                }
            }
            Event::Added { name } => self.toast("peopleToastAdded", name, false),
            Event::Coming { name } => self.toast("peopleToastComing", name, false),
            Event::Declined { name } => self.toast("peopleToastDeclined", name, false),
            // It has its own strip.
            Event::Invited { .. } => {}
        }
    }

    /// Something the person asked for did not work.
    pub fn failed(&self, key: &'static str) {
        self.toast(key, "", true);
    }

    /// The world open to LAN changed (`friends::Friends`).
    pub fn world_changed(&self, world: Option<(String, String)>) {
        if *self.world.borrow() == world {
            return;
        }
        *self.world.borrow_mut() = world.clone();
        self.picked.borrow_mut().clear();
        if *self.stage.borrow() == Stage::On {
            self.actions.host(world);
        }
        self.render();
    }

    fn render(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<PeopleState>();
        let lang = self.lang();
        let stage = self.stage.borrow().clone();
        if let Stage::Failed(key) = stage {
            st.set_failure(i18n::text(&lang, key).into());
        }
        st.set_stage(match stage {
            Stage::Off => PeopleStage::Off,
            Stage::Starting => PeopleStage::Starting,
            Stage::On => PeopleStage::On,
            Stage::Elsewhere => PeopleStage::Elsewhere,
            Stage::Failed(_) => PeopleStage::Failed,
        });
        let s = self.snapshot.borrow();
        let open = self.world.borrow().is_some();
        let list = rows(&lang, &s, open, &self.picked.borrow());
        let online = s
            .friends
            .iter()
            .filter(|f| matches!(f.presence, Presence::Online { .. }))
            .count();
        let summary = match s.service {
            Service::Connecting => i18n::text(&lang, "peopleConnecting"),
            Service::Unreachable => i18n::text(&lang, "peopleUnreachable"),
            Service::Ready if s.friends.is_empty() => String::new(),
            Service::Ready => match online {
                0 => i18n::text(&lang, "peopleNoneOnline"),
                n => say(
                    &lang,
                    "peopleSomeOnline",
                    &[
                        ("count", &n.to_string()),
                        ("total", &s.friends.len().to_string()),
                    ],
                ),
            },
        };
        st.set_summary(summary.into());
        st.set_trouble(s.service == Service::Unreachable);
        let picked: Vec<&PersonItem> = list.iter().filter(|p| p.selected).collect();
        st.set_selected(picked.len() as i32);
        // It keeps its text while it goes away.
        match picked.as_slice() {
            [] => {}
            [one] => {
                st.set_invite_label(say(&lang, "peopleInviteOne", &[("name", &one.name)]).into())
            }
            many => st.set_invite_label(
                say(
                    &lang,
                    "peopleInviteSome",
                    &[("count", &many.len().to_string())],
                )
                .into(),
            ),
        }
        sync(
            &self.guests,
            list.iter().filter(|p| p.invited).cloned().collect(),
        );
        sync(&self.people, list);
        sync(
            &self.blocked,
            s.blocked
                .iter()
                .map(|p| BlockedItem {
                    id: p.id.to_string().into(),
                    name: p.name.as_str().into(),
                })
                .collect(),
        );
        if stage == Stage::On && !s.name.is_empty() && !st.get_name_open() {
            st.set_name(s.name.as_str().into());
            st.set_name_valid(true);
        }
        drop(s);
        self.render_code();
        self.render_call();
    }

    // --- Adding a friend ---

    fn open_add(&self) {
        self.state(|st| {
            st.set_address("".into());
            st.set_add_error("".into());
            st.set_add_busy(false);
            st.set_code("".into());
            st.set_code_left("".into());
            st.set_add_open(true);
        });
        self.actions.share();
        let weak = PEOPLE.with(|p| p.borrow().as_ref().map(Rc::downgrade));
        self.clock.start(slint::TimerMode::Repeated, TICK, move || {
            if let Some(p) = weak.as_ref().and_then(std::rc::Weak::upgrade) {
                p.tick();
            }
        });
    }

    fn close_add(&self) {
        self.clock.stop();
        self.attempt.set(self.attempt.get() + 1);
        self.state(|st| st.set_add_open(false));
        self.actions.stop_sharing();
    }

    /// With the dialog open there is always a code: when one ends, another comes.
    fn tick(&self) {
        if self.snapshot.borrow().share.is_none() {
            self.actions.share();
        }
        self.render_code();
    }

    fn render_code(&self) {
        let s = self.snapshot.borrow();
        let Some(share) = &s.share else { return };
        let left = share.until.saturating_duration_since(Instant::now());
        let minutes = left.as_secs() / 60;
        let lang = self.lang();
        let text = match minutes {
            _ if s.service == Service::Unreachable => i18n::text(&lang, "peopleFailedNet"),
            0 => i18n::text(&lang, "peopleCodeLast"),
            n => say(&lang, "peopleCodeLeft", &[("minutes", &n.to_string())]),
        };
        self.state(|st| {
            st.set_code(share.code.as_str().into());
            st.set_code_left(text.into());
        });
    }

    fn copy_code(&self) {
        let code = self
            .snapshot
            .borrow()
            .share
            .as_ref()
            .map(|s| s.code.clone());
        if let Some(code) = code {
            self.copied(&code, "peopleCodeCopied");
        }
    }

    fn copy_link(&self) {
        let link = self
            .snapshot
            .borrow()
            .share
            .as_ref()
            .map(|s| s.link.clone());
        if let Some(link) = link
            && self.copied(&link, "peopleLinkCopied")
        {
            self.actions.keep_link();
        }
    }

    fn copied(&self, text: &str, key: &str) -> bool {
        let ok = self.actions.copy(text);
        self.toast(if ok { key } else { "peopleAddressCopyFailed" }, "", !ok);
        ok
    }

    fn add(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let st = ui.global::<PeopleState>();
        if st.get_add_busy() || st.get_address().trim().is_empty() {
            return;
        }
        match st.get_address().parse::<Address>() {
            Ok(address) => {
                st.set_add_busy(true);
                st.set_add_error("".into());
                self.actions.add(self.attempt.get(), address);
            }
            Err(e) => {
                let key = match e {
                    ParseError::Newer => "peopleErrVersion",
                    _ => "peopleErrTypo",
                };
                st.set_add_error(i18n::text(&self.lang(), key).into());
            }
        }
    }

    /// Result of [`PeopleActions::add`], or the key of the text that says why not.
    pub fn added(&self, attempt: u32, result: Result<Outcome, &'static str>) {
        // The dialog it came from may be closed, and another one open.
        let here = attempt == self.attempt.get();
        // Without a connection the friend's code is not to blame.
        let offline = self.snapshot.borrow().service == Service::Unreachable;
        let result = result.map_err(|key| match key {
            "peopleErrNoAnswer" if offline => "peopleFailedNet",
            key => key,
        });
        if here {
            self.state(|st| st.set_add_busy(false));
        }
        match result {
            Ok(outcome) => {
                if here {
                    self.close_add();
                }
                // `Event::Added` says it when they are friends.
                if outcome == Outcome::Sent {
                    self.toast("peopleRequestSent", "", false);
                }
            }
            Err(key) if !here => self.toast(key, "", true),
            Err(key) => {
                let text = i18n::text(&self.lang(), key);
                self.state(|st| st.set_add_error(text.into()));
            }
        }
    }

    // --- Inviting ---

    fn toggle(&self, id: &str) {
        {
            let mut picked = self.picked.borrow_mut();
            if !picked.remove(id) {
                picked.insert(id.to_owned());
            }
        }
        self.render();
    }

    fn invite_selected(&self) {
        let ids: Vec<String> = {
            use slint::Model;
            let people = self.people.iter();
            people.filter(|p| p.selected).map(|p| p.id.into()).collect()
        };
        self.picked.borrow_mut().clear();
        for id in ids {
            self.actions.invite(&id);
        }
        self.render();
    }

    // --- Being invited ---

    fn call(&self) -> Option<Received> {
        self.snapshot.borrow().invites.first().cloned()
    }

    fn target(&self, call: &Received) -> Target {
        let name = say(&self.lang(), "peopleCallInstance", &[("name", &call.name)]);
        target(&self.ctl.model.borrow().all, &call.world, name)
    }

    fn render_call(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (st, notices) = (ui.global::<PeopleState>(), ui.global::<Notices>());
        let call = self.call();
        let from = call.as_ref().map(|c| c.from);
        if *self.caller.borrow() != from {
            *self.caller.borrow_mut() = from;
            self.joining.set(false);
            st.set_call_open(false);
        }
        notices.set_call_shown(call.is_some());
        st.set_call_shown(call.is_some());
        let Some(call) = call else { return };
        let lang = self.lang();
        let title = say(&lang, "peopleCallTitle", &[("name", &call.name)]);
        let version = version(&lang, &call.world);
        notices.set_call_title(title.as_str().into());
        notices.set_call_line(version.as_str().into());
        st.set_call_title(title.into());
        let (plan, busy) = match self.target(&call) {
            Target::Existing { id, name } => {
                let busy = !matches!(
                    self.ctl.model.borrow().phase(&id),
                    Phase::Idle | Phase::Error
                );
                let key = if busy {
                    "peopleCallRunning"
                } else {
                    "peopleCallPlan"
                };
                (
                    say(&lang, key, &[("version", &version), ("instance", &name)]),
                    busy,
                )
            }
            Target::New { name } => (
                say(
                    &lang,
                    "peopleCallPlanNew",
                    &[("version", &version), ("instance", &name)],
                ),
                false,
            ),
        };
        st.set_call_plan(plan.into());
        st.set_call_mods(
            match call.world.mods {
                0 => String::new(),
                1 => i18n::text(&lang, "peopleCallModsOne"),
                n => say(&lang, "peopleCallModsSome", &[("count", &n.to_string())]),
            }
            .into(),
        );
        let who = joiner(&self.accounts.accounts());
        let (account, action) = match &who {
            Joiner::Active { .. } => (String::new(), i18n::text(&lang, "peopleCallJoin")),
            Joiner::Other { name, active, .. } => (
                say(
                    &lang,
                    "peopleCallAccountOther",
                    &[("name", active), ("other", name)],
                ),
                say(&lang, "peopleCallJoinAs", &[("name", name)]),
            ),
            Joiner::Offline => (
                i18n::text(&lang, "peopleCallAccountNone"),
                i18n::text(&lang, "peopleCallJoin"),
            ),
            Joiner::NoAccount => (
                i18n::text(&lang, "peopleCallAccountMissing"),
                i18n::text(&lang, "peopleCallJoin"),
            ),
        };
        st.set_call_account(account.into());
        st.set_call_action(action.into());
        st.set_call_ready(who.account().is_some() && !busy);
        st.set_call_joining(self.joining.get() || call.joining);
    }

    fn accept_call(&self) {
        let Some(call) = self.call() else { return };
        let who = joiner(&self.accounts.accounts());
        let Some(account) = who.account() else { return };
        if call.joining || self.joining.replace(true) {
            return;
        }
        self.declined.set(false);
        let target = self.target(&call);
        self.actions.join(&call.from.to_string(), target, account);
        self.render_call();
    }

    fn decline_call(&self) {
        if let Some(call) = self.call() {
            self.state(|st| st.set_call_open(false));
            self.declined.set(self.joining.get());
            self.actions.decline(&call.from.to_string());
        }
    }

    /// Result of [`PeopleActions::join`]: the instance to open, the address of the world and the
    /// account, or the key of the text that says why not.
    pub fn joined(&self, result: Result<(String, String, String), String>) {
        self.joining.set(false);
        self.state(|st| st.set_call_open(false));
        match result {
            Ok((instance, domain, account)) => {
                self.ctl.join_address(&instance, &domain, Some(&account));
                self.ctl
                    .open_instance(&instance, Some(InstanceTab::Friends));
            }
            Err(_) if self.declined.get() => {}
            Err(message) => self.ctl.toast(&message, true),
        }
        self.render_call();
    }
}

/// Mods that make a world reachable and do not change it: the friend does not need them.
const NOT_COUNTED: [&str; 2] = [lcore::lan::E4MC_PROJECT, "P7dR8mSH"];

struct Running {
    node: Node,
    /// While it lives, no other Shard uses this key.
    _seat: FriendsSeat,
    tasks: Vec<tokio::task::AbortHandle>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.tasks.iter().for_each(tokio::task::AbortHandle::abort);
    }
}

/// [`PeopleActions`] against the core and the network.
#[derive(Clone)]
pub struct CorePeople {
    backend: Backend,
    running: Arc<tokio::sync::Mutex<Option<Running>>>,
    relays: Relays,
}

impl CorePeople {
    pub fn new(backend: Backend) -> Self {
        Self {
            backend,
            running: Arc::default(),
            relays: relays(std::env::var("SHARD_FRIENDS_RELAY").ok()),
        }
    }

    /// Says goodbye, so that the friends see it at once and not after a while of silence.
    pub fn close(&self) {
        let me = self.clone();
        let goodbye = async move {
            if let Some(r) = me.running.lock().await.take() {
                r.node.close().await;
            }
        };
        let _ = self
            .backend
            .rt
            .block_on(async { tokio::time::timeout(Duration::from_secs(2), goodbye).await });
    }

    async fn start(&self, name: Option<String>) -> Result<Stage, &'static str> {
        const FILE: &str = "peopleFailedFile";
        let mut running = self.running.lock().await;
        if running.is_some() {
            return Ok(Stage::On);
        }
        let core = &self.backend.core;
        let path = core.friends_file();
        let warn = |what: &'static str, e: &dyn std::fmt::Display| {
            tracing::warn!(error = %e, what, "could not connect with friends");
            what
        };
        let mut book = Book::load(&path).map_err(|e| warn(FILE, &e))?;
        let known = book.name.clone();
        post(move |p| p.named(&known));
        if name.is_none() && !book.enabled {
            return Ok(Stage::Off);
        }
        // With friends in the list there has to be a key: with another one, none of them would
        // know this computer.
        let new = (!book.has_people()).then(shard_friends::new_key);
        let seat = core
            .friends_seat(&book.device, new)
            .await
            .map_err(|e| warn("peopleFailedKeyring", &e))?;
        let Some(seat) = seat else {
            return Ok(Stage::Elsewhere);
        };
        let Some(key) = seat.key else {
            return Err("peopleFailedKey");
        };
        if let Some(name) = name {
            book.name = name;
            book.enabled = true;
            book.save(&path).map_err(|e| warn(FILE, &e))?;
        }
        let mut opts = Options::new(key, path);
        opts.net = Net {
            relays: self.relays.clone(),
            ..Net::default()
        };
        let (node, mut events) = Node::start(opts)
            .await
            .map_err(|e| warn("peopleFailedNet", &e))?;
        let mut shown = node.snapshot();
        // The stage goes first: a snapshot before it is ignored.
        post(|p| p.staged(Stage::On));
        let snapshots = tokio::spawn(async move {
            loop {
                let now = shown.borrow_and_update().clone();
                post(move |p| p.shown(now));
                if shown.changed().await.is_err() {
                    break;
                }
            }
        });
        let happened = tokio::spawn(async move {
            while let Some(e) = events.recv().await {
                post(move |p| p.happened(&e));
            }
        });
        *running = Some(Running {
            node,
            _seat: seat,
            tasks: vec![snapshots.abort_handle(), happened.abort_handle()],
        });
        Ok(Stage::On)
    }

    fn begin(&self, name: Option<String>) {
        let me = self.clone();
        self.backend.rt.spawn(async move {
            let stage = me.start(name).await.unwrap_or_else(Stage::Failed);
            if stage != Stage::On {
                post(move |p| p.staged(stage));
            }
        });
    }

    async fn node(&self) -> Option<Node> {
        self.running.lock().await.as_ref().map(|r| r.node.clone())
    }

    /// Does `f` with the connection, if there is one.
    fn run<F>(&self, f: impl FnOnce(Node) -> F + Send + 'static)
    where
        F: Future<Output = Result<(), Error>> + Send,
    {
        let me = self.clone();
        self.backend.rt.spawn(async move {
            if let Some(node) = me.node().await
                && let Err(e) = f(node).await
            {
                tracing::debug!(error = %e, "friends");
                post(move |p| p.failed(error_key(&e)));
            }
        });
    }

    /// The same about one person.
    fn about<F>(&self, who: &str, f: impl FnOnce(Node, PeerId) -> F + Send + 'static)
    where
        F: Future<Output = Result<(), Error>> + Send,
    {
        if let Ok(id) = who.parse::<PeerId>() {
            self.run(move |n| f(n, id));
        }
    }

    /// What the friends need to know of the world of `instance`.
    async fn hosting(&self, instance: &str, domain: String) -> Option<Hosting> {
        let core = &self.backend.core;
        let game = core.find_instance(instance).await.ok()?.game;
        let mods = core
            .list_content(instance)
            .await
            .unwrap_or_default()
            .iter()
            .filter(|c| c.enabled && c.kind == lcore::content::types::ContentKind::Mod)
            .filter(|c| !NOT_COUNTED.contains(&c.project_id.as_deref().unwrap_or_default()))
            .count();
        let world = World {
            mc: game.mc,
            loader: game.loader.as_str().to_owned(),
            loader_version: game.loader_version,
            mods: mods.try_into().unwrap_or(u16::MAX),
        };
        world.is_valid().then_some(Hosting { world, domain })
    }

    async fn accept(
        &self,
        from: PeerId,
        target: Target,
        lang: &str,
    ) -> Result<(String, String), String> {
        let failed = |e: Error| i18n::text(lang, error_key(&e));
        let node = self.node().await.ok_or_else(|| failed(Error::Closed))?;
        let Hosting { world, domain } = node.join(from).await.map_err(failed)?;
        let id = match target {
            Target::Existing { id, .. } => id,
            Target::New { name } => {
                let core = &self.backend.core;
                let game = GameVersion {
                    loader: LoaderKind::parse(&world.loader).ok_or_else(|| failed(Error::Gone))?,
                    mc: world.mc,
                    loader_version: world.loader_version,
                    extra: Default::default(),
                };
                let made = core.create_instance(NewInstance { name, game }).await;
                let made = made.map_err(|e| crate::errors::describe(lang, &e).0)?;
                crate::create_instance::reload_instances(core).await;
                made.id
            }
        };
        Ok((id, domain))
    }
}

impl PeopleActions for CorePeople {
    fn open(&self) {
        self.begin(None);
    }

    fn turn_on(&self, name: &str) {
        self.begin(Some(name.to_owned()));
    }

    fn turn_off(&self) {
        let me = self.clone();
        self.backend.rt.spawn(async move {
            let mut running = me.running.lock().await;
            if let Some(r) = running.take() {
                r.node.close().await;
            }
            let path = me.backend.core.friends_file();
            let saved = Book::load(&path).and_then(|mut book| {
                book.enabled = false;
                book.save(&path)
            });
            let stage = match saved {
                Ok(()) => Stage::Off,
                Err(e) => {
                    tracing::warn!(error = %e, "could not turn off friends");
                    Stage::Failed("peopleFailedFile")
                }
            };
            post(move |p| p.staged(stage));
        });
    }

    fn rename(&self, name: &str) {
        let name = name.to_owned();
        self.run(move |n| async move { n.set_name(&name).await });
    }

    fn share(&self) {
        self.run(|n| async move { n.share().await });
    }

    fn keep_link(&self) {
        self.run(|n| async move {
            n.keep_link().await;
            Ok(())
        });
    }

    fn stop_sharing(&self) {
        self.run(|n| async move {
            n.stop_sharing().await;
            Ok(())
        });
    }

    fn add(&self, attempt: u32, address: Address) {
        let me = self.clone();
        self.backend.rt.spawn(async move {
            let r = match me.node().await {
                Some(node) => node.add(address).await,
                None => Err(Error::Closed),
            };
            post(move |p| p.added(attempt, r.map_err(|e| error_key(&e))));
        });
    }

    fn answer(&self, who: &str, accept: bool) {
        self.about(who, move |n, id| async move { n.answer(id, accept).await });
    }

    fn remove(&self, who: &str) {
        self.about(who, |n, id| async move { n.remove(id).await });
    }

    fn block(&self, who: &str) {
        self.about(who, |n, id| async move { n.block(id).await });
    }

    fn unblock(&self, who: &str) {
        self.about(who, |n, id| async move { n.unblock(id).await });
    }

    fn host(&self, world: Option<(String, String)>) {
        let me = self.clone();
        self.backend.rt.spawn(async move {
            let hosting = match world {
                Some((instance, domain)) => me.hosting(&instance, domain).await,
                None => None,
            };
            if let Some(node) = me.node().await {
                node.host(hosting).await;
            }
        });
    }

    fn invite(&self, who: &str) {
        self.about(who, |n, id| async move { n.invite(id).await });
    }

    fn join(&self, from: &str, target: Target, account: &str) {
        let Ok(from) = from.parse::<PeerId>() else {
            return;
        };
        let (me, account) = (self.clone(), account.to_owned());
        with(|p| {
            let lang = p.lang();
            me.backend.rt.clone().spawn(async move {
                let r = me.accept(from, target, &lang).await;
                post(move |p| p.joined(r.map(|(id, domain)| (id, domain, account))));
            });
        });
    }

    fn decline(&self, from: &str) {
        self.about(from, |n, id| async move {
            n.decline(id).await;
            Ok(())
        });
    }

    fn copy(&self, text: &str) -> bool {
        crate::clipboard::copy_text(text)
    }
}

impl PeopleActions for crate::fixtures::Recorder {
    fn open(&self) {
        self.push("people-open".into());
    }
    fn turn_on(&self, name: &str) {
        self.push(format!("people-on {name}"));
    }
    fn turn_off(&self) {
        self.push("people-off".into());
    }
    fn rename(&self, name: &str) {
        self.push(format!("people-name {name}"));
    }
    fn share(&self) {
        self.push("share".into());
    }
    fn keep_link(&self) {
        self.push("keep-link".into());
    }
    fn stop_sharing(&self) {
        self.push("stop-sharing".into());
    }
    fn add(&self, attempt: u32, _: Address) {
        self.push(format!("add {attempt}"));
    }
    fn answer(&self, who: &str, accept: bool) {
        self.push(format!("answer {who} {accept}"));
    }
    fn remove(&self, who: &str) {
        self.push(format!("remove {who}"));
    }
    fn block(&self, who: &str) {
        self.push(format!("block {who}"));
    }
    fn unblock(&self, who: &str) {
        self.push(format!("unblock {who}"));
    }
    fn host(&self, world: Option<(String, String)>) {
        self.push(match world {
            Some((id, domain)) => format!("host {id} {domain}"),
            None => "host -".into(),
        });
    }
    fn invite(&self, who: &str) {
        self.push(format!("invite {who}"));
    }
    fn join(&self, from: &str, target: Target, account: &str) {
        self.push(format!("join {from} {target:?} {account}"));
    }
    fn decline(&self, from: &str) {
        self.push(format!("decline {from}"));
    }
    fn copy(&self, text: &str) -> bool {
        self.push(format!("copy {text}"));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(mc: &str, loader: &str) -> World {
        World {
            mc: mc.into(),
            loader: loader.into(),
            loader_version: None,
            mods: 0,
        }
    }

    #[test]
    fn the_last_played_instance_with_the_same_version_and_loader() {
        let mut list = crate::fixtures::sample_instances();
        let mut twin = list[0].clone();
        twin.id = "twin".into();
        twin.last_played = list[0].last_played.map(|t| t + 1);
        list.push(twin);
        let find = |mc: &str, loader: &str| target(&list, &world(mc, loader), "New".into());
        assert!(matches!(find("1.21.4", "fabric"), Target::Existing { id, .. } if id == "twin"));
        // Vanilla of the same version is not the same loader.
        assert_eq!(find("1.21.4", "quilt"), Target::New { name: "New".into() });
        assert_eq!(find("1.21", "fabric"), Target::New { name: "New".into() });
    }

    #[test]
    fn only_a_microsoft_account_joins() {
        let mut list = crate::fixtures::sample_accounts();
        assert!(matches!(joiner(&list), Joiner::Active { id } if id == "a1"));
        list[0].active = false;
        list[1].active = true;
        assert!(matches!(joiner(&list), Joiner::Other { id, .. } if id == "a1"));
        assert_eq!(joiner(&list[1..]), Joiner::Offline);
        assert_eq!(joiner(&list[1..]).account(), None);
        assert_eq!(joiner(&[]), Joiner::NoAccount);
    }

    #[test]
    fn a_name_is_not_a_template() {
        assert_eq!(
            fill(
                "{name}: {version}",
                &[("name", "{version}"), ("version", "1")]
            ),
            "{version}: 1"
        );
        assert_eq!(fill("{other} }{", &[]), "{other} }{");
    }

    #[test]
    fn every_error_has_its_text() {
        let all = [
            Error::NoAnswer,
            Error::Own,
            Error::Already,
            Error::Blocked,
            Error::TooMany,
            Error::Offline,
            Error::Gone,
            Error::NoWorld,
            Error::Closed,
            Error::Book(std::io::Error::other("x")),
        ];
        for key in all.iter().map(error_key) {
            for lang in ["es", "en"] {
                assert_ne!(i18n::text(lang, key), key);
            }
        }
    }
}
