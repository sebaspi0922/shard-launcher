//! LAB: friends with Shard in the Friends tab, in its two designs. What is asked of the network
//! is recorded and the test delivers its answers, as `CorePeople` would. With
//! `PEOPLE_SHOTS=folder` it leaves screenshots of each state there, in Spanish and in English, at
//! 960×600 and 1280×720.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::click_y_settle as click;
use comun::{by_id, key, settle};

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use lcore::events::Event;
use shard_friends as net;
use shard_friends::{
    Friend, InviteState, Outcome, Person, Presence, Received, Service, Share, Snapshot,
};
use shard_ui::accounts::{Account, Accounts};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::friends::{Check, Friends};
use shard_ui::instance::InstanceDetail;
use shard_ui::people::{People, Stage};
use shard_ui::{
    FriendsState, FriendsView, InstanceTab, MainWindow, PeopleDesign, PeopleState, i18n,
};
use slint::platform::Key;
use slint::{ComponentHandle, Model};

const FABRIC: &str = "survival-amigos";
const DOMAIN: &str = "tierra-roja.sa.e4mc.link";
const SIZES: [(u32, u32); 2] = [(960, 600), (1280, 720)];

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    friends: Rc<Friends>,
    people: Rc<People>,
    accounts: Rc<Accounts>,
    rec: Recorder,
    lang: &'static str,
    design: PeopleDesign,
    out: Option<PathBuf>,
}

fn id(n: u8) -> net::PeerId {
    net::SecretKey::from_bytes(&[n; 32]).public()
}

fn world(loader: &str, mods: u16) -> net::World {
    net::World {
        mc: "1.21.4".into(),
        loader: loader.into(),
        loader_version: None,
        mods,
    }
}

fn friend(n: u8, name: &str, presence: Presence) -> Friend {
    Friend {
        id: id(n),
        name: name.into(),
        presence,
        invited: None,
    }
}

fn person(n: u8, name: &str) -> Person {
    Person {
        id: id(n),
        name: name.into(),
    }
}

/// Four friends: one with a world, one online and two that are not there.
fn sample() -> Snapshot {
    Snapshot {
        service: Service::Ready,
        name: "NadiaK".into(),
        friends: vec![
            friend(1, "Tomás", Presence::Offline),
            friend(2, "Luna", Presence::Online { world: None }),
            friend(3, "Rafa", Presence::Outdated),
            friend(
                4,
                "Mei",
                Presence::Online {
                    world: Some(world("fabric", 0)),
                },
            ),
        ],
        ..Snapshot::default()
    }
}

fn call(loader: &str, mods: u16) -> Received {
    Received {
        from: id(4),
        name: "Mei".into(),
        world: world(loader, mods),
        joining: false,
        until: Instant::now() + Duration::from_secs(600),
    }
}

impl App {
    fn new(lang: &'static str, design: PeopleDesign) -> App {
        let ui = MainWindow::new().unwrap();
        ui.set_animate_background(false);
        let rec = Recorder::default();
        let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(rec.clone()));
        ctl.set_instances(fixtures::sample_instances());
        let accounts = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
        accounts.set_accounts(Ok(fixtures::sample_accounts()));
        let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
        let friends = Friends::new(&ui, &detail, Box::new(rec.clone()));
        let people = People::new(
            &ui,
            ctl.clone(),
            accounts.clone(),
            Box::new(rec.clone()),
            design,
        );
        ui.window().set_size(slint::LogicalSize::new(1280.0, 720.0));
        ui.show().unwrap();
        detail.open(FABRIC, Some(InstanceTab::Friends));
        detail.loaded(FABRIC, Ok(fixtures::detail::sample_detail(FABRIC).unwrap()));
        settle();
        rec.take();
        let out = std::env::var_os("PEOPLE_SHOTS").map(PathBuf::from);
        App {
            ui,
            ctl,
            friends,
            people,
            accounts,
            rec,
            lang,
            design,
            out,
        }
    }

    fn t(&self, key: &str) -> String {
        i18n::text(self.lang, key)
    }

    fn state(&self) -> PeopleState<'_> {
        self.ui.global::<PeopleState>()
    }

    fn table(&self) -> bool {
        self.design == PeopleDesign::Table
    }

    fn snap(&self, name: &str) {
        let Some(out) = &self.out else { return };
        for (w, h) in SIZES {
            self.resize(w, h);
            i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
            let design = if self.table() { "b" } else { "a" };
            let dir = out.join(format!("{design}-{}-{w}x{h}", self.lang));
            std::fs::create_dir_all(&dir).unwrap();
            let buf = self.ui.window().take_snapshot().expect("a screenshot");
            let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
            let mut png =
                png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
            png.set_color(png::ColorType::Rgba);
            png.set_depth(png::BitDepth::Eight);
            png.write_header()
                .unwrap()
                .write_image_data(buf.as_bytes())
                .unwrap();
        }
        self.resize(1280, 720);
    }

    /// Without an event loop the notice of the new size does not always arrive. Shard draws
    /// smaller in a small window, and the size of the page depends on that scale.
    fn resize(&self, w: u32, h: u32) {
        let window = self.ui.window();
        window.set_size(slint::PhysicalSize::new(w, h));
        self.ctl.appearance.resized(w as f32, h as f32);
        settle();
        let scale = window.scale_factor();
        window.dispatch_event(slint::platform::WindowEvent::Resized {
            size: slint::LogicalSize::new(w as f32 / scale, h as f32 / scale),
        });
        settle();
    }

    fn one(&self, id: &str) -> ElementHandle {
        let v = by_id(&self.ui, id);
        assert_eq!(v.len(), 1, "«{id}» is there {} times", v.len());
        v.into_iter().next().unwrap()
    }

    fn label(&self, id: &str) -> String {
        self.one(id).accessible_label().unwrap_or_default().into()
    }

    fn button(&self, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(&self.ui, label)
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .last()
            .unwrap_or_else(|| panic!("there is no button «{label}»"))
    }

    fn show(&self, s: Snapshot) {
        self.people.shown(s);
        settle();
    }

    /// The names in the list, from top to bottom, also those out of sight.
    fn names(&self) -> Vec<String> {
        let people = self.state().get_people();
        people.iter().map(|p| p.name.into()).collect()
    }

    fn open_world(&self) {
        self.ctl.play(FABRIC);
        self.ctl.launch_done(FABRIC, Ok(7));
        self.ctl.on_event(&Event::LanLink {
            game_id: 7,
            instance_id: FABRIC.into(),
            domain: DOMAIN.into(),
        });
        settle();
    }
}

fn turning_it_on(a: &App) {
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    // Nothing is connected before reading what it uses.
    assert_eq!(a.label("people-privacy"), a.t("peoplePrivacy"));
    assert_eq!(a.state().get_name(), "NadiaK", "the active account's name");
    // Without friends in Shard, playing through e4mc is where it was.
    assert_eq!(a.label("friends-lead"), a.t("peopleWorldReady"));
    a.snap("01-intro");
    a.state().set_name("".into());
    a.state().invoke_name_edited("".into());
    click(&a.one("people-turn-on"));
    assert!(a.rec.take().is_empty(), "without a name it does not start");
    a.state().set_name("NadiaK".into());
    a.state().invoke_name_edited("NadiaK".into());
    click(&a.one("people-turn-on"));
    assert_eq!(a.rec.take(), ["people-on NadiaK"]);
    // The first time fails, and trying again is still turning it on.
    a.people.staged(Stage::Failed("peopleFailedKeyring"));
    settle();
    click(&a.button(&a.t("retry")));
    assert_eq!(a.rec.take(), ["people-on NadiaK"]);
    a.people.staged(Stage::On);
    settle();
    assert_eq!(a.rec.take(), ["host -"]);
    a.show(Snapshot {
        friends: Vec::new(),
        ..sample()
    });
    assert_eq!(a.label("people-empty"), a.t("peopleNobody"));
    a.snap("02-nobody");
}

fn adding(a: &App) {
    let asked = net::Event::Asked {
        name: "Iker".into(),
    };
    // Someone used the code: the dialog does not cover their request...
    click(&a.one("people-add"));
    a.people.happened(&asked);
    assert!(!a.state().get_add_open());
    assert_eq!(a.rec.take(), ["share", "stop-sharing"]);
    // ...unless this person is writing one.
    click(&a.one("people-add"));
    a.state().set_address("7QK2M".into());
    a.people.happened(&asked);
    assert!(a.state().get_add_open());
    a.state().set_address("".into());
    assert_eq!(a.rec.take(), ["share"]);
    a.show(Snapshot {
        friends: Vec::new(),
        share: Some(Share {
            code: "7QK2M-XV4TD".into(),
            link: "shard://friend/abc".into(),
            until: Instant::now() + Duration::from_secs(599),
        }),
        ..sample()
    });
    assert_eq!(a.label("people-code"), "7QK2M-XV4TD");
    a.snap("03-add");
    click(&a.one("people-copy-link"));
    assert_eq!(a.rec.take(), ["copy shard://friend/abc", "keep-link"]);
    // A typo does not reach the network.
    a.state().set_address("7QK2M-XV4TA".into());
    settle();
    click(&a.one("people-send"));
    assert!(a.rec.take().is_empty());
    assert_eq!(a.state().get_add_error(), a.t("peopleErrTypo"));
    a.snap("04-add-typo");
    a.state()
        .set_address(net::Code::random().to_string().into());
    a.state().invoke_address_edited();
    settle();
    click(&a.one("people-send"));
    assert_eq!(a.rec.take(), ["add 1"]);
    assert!(a.state().get_add_busy());
    a.people.added(1, Err("peopleErrNoAnswer"));
    assert_eq!(a.state().get_add_error(), a.t("peopleErrNoAnswer"));
    click(&a.one("people-send"));
    a.people.added(1, Ok(Outcome::Sent));
    settle();
    assert_eq!(a.ui.get_toast_message(), a.t("peopleRequestSent"));
    assert!(!a.state().get_add_open());
    assert_eq!(a.rec.take(), ["add 1", "stop-sharing"]);
    // What comes late does not touch the dialog opened after it.
    click(&a.one("people-add"));
    a.people.added(1, Ok(Outcome::Sent));
    a.people.added(1, Err("peopleErrNoAnswer"));
    assert_eq!(a.ui.get_toast_message(), a.t("peopleErrNoAnswer"));
    assert!(a.state().get_add_open());
    assert_eq!(a.state().get_add_error(), "");
    // They had asked already: nobody has to accept.
    a.people.happened(&net::Event::Added {
        name: "Iker".into(),
    });
    let friends = a.ui.get_toast_message();
    a.people.added(2, Ok(Outcome::Friends));
    settle();
    assert_eq!(a.ui.get_toast_message(), friends);
    assert_eq!(a.rec.take(), ["share", "stop-sharing"]);

    // Requests in both directions.
    a.show(Snapshot {
        asking: vec![person(5, "Iker")],
        asked: vec![person(6, "")],
        ..sample()
    });
    let names = a.names();
    assert_eq!(
        names[..3],
        ["Iker", "Mei", "Luna"],
        "who asks, a world, online"
    );
    assert_eq!(names.last().unwrap(), &a.t("peopleLineAskedNew"));
    a.snap("05-requests");
    click(&a.one("person-accept"));
    click(&a.one("person-refuse"));
    let (who, asked) = (id(5), id(6));
    assert_eq!(
        a.rec.take(),
        [format!("answer {who} true"), format!("answer {who} false")]
    );
    // It is at the end of the list, out of sight in the small window.
    a.state().invoke_remove(asked.to_string().into());
    assert_eq!(a.rec.take(), [format!("remove {asked}")]);
}

fn inviting(a: &App) {
    a.show(sample());
    assert!(
        by_id(&a.ui, "person-invite").is_empty(),
        "no world, no invitations"
    );
    a.snap("06-friends");
    a.open_world();
    assert_eq!(
        a.rec.take().last().unwrap(),
        &format!("host {FABRIC} {DOMAIN}")
    );
    a.snap("07-world-open");
    let mut s = sample();
    if a.table() {
        assert!(by_id(&a.ui, "people-invite").is_empty());
        for row in &by_id(&a.ui, "person")[..2] {
            click(row);
        }
        assert_eq!(a.state().get_selected(), 2);
        a.snap("08-picked");
        click(&a.one("people-invite"));
        assert_eq!(
            a.rec.take(),
            [format!("invite {}", id(4)), format!("invite {}", id(2))]
        );
        s.friends[3].invited = Some(InviteState::Coming);
    } else {
        click(&by_id(&a.ui, "person-invite")[1]);
        assert_eq!(a.rec.take(), [format!("invite {}", id(2))]);
    }
    s.friends[1].invited = Some(InviteState::Waiting);
    a.show(s.clone());
    a.snap("09-invited");
    s.friends[1].invited = Some(InviteState::Coming);
    a.show(s);
    a.snap("10-coming");
    // Their game may close, and then they need another invitation.
    let luna = |p: &shard_ui::PersonItem| p.name == "Luna" && p.can_invite;
    assert!(a.state().get_people().iter().any(|p| luna(&p)));
    // The world closes: nobody can be invited and the invitations mean nothing.
    a.ctl.on_event(&Event::GameExited {
        game_id: 7,
        instance_id: FABRIC.into(),
        code: Some(0),
        seconds_played: 60,
    });
    settle();
    assert_eq!(a.rec.take().last().unwrap(), "host -");
    assert_eq!(a.state().get_selected(), 0);
    assert!(by_id(&a.ui, "person-invite").is_empty());
}

fn being_invited(a: &App) {
    let with = |c: Received| Snapshot {
        invites: vec![c],
        ..sample()
    };
    a.show(with(call("fabric", 4)));
    assert!(!a.state().get_call_open(), "an invitation opens nothing");
    a.snap("11-invitation");
    click(&a.one("call-see"));
    a.snap("12-invitation-open");
    assert!(a.label("call-plan").contains("Survival con amigos"));
    assert!(by_id(&a.ui, "call-account").is_empty());
    assert!(a.rec.take().is_empty(), "looking at it accepts nothing");
    click(&a.one("call-accept"));
    let target = format!("Existing {{ id: \"{FABRIC}\", name: \"Survival con amigos\" }}");
    assert_eq!(a.rec.take(), [format!("join {} {target} a1", id(4))]);
    assert!(a.state().get_call_joining());
    a.people
        .joined(Ok((FABRIC.into(), DOMAIN.into(), "a1".into())));
    settle();
    assert_eq!(
        a.rec.take()[0],
        format!("join {FABRIC} {DOMAIN} Some(\"a1\")")
    );
    a.ctl.on_event(&Event::GameExited {
        game_id: 7,
        instance_id: FABRIC.into(),
        code: Some(0),
        seconds_played: 60,
    });
    a.show(sample());
    assert!(by_id(&a.ui, "call-banner").is_empty());

    // Without an instance like it, one is created.
    a.show(with(call("quilt", 1)));
    click(&a.one("call-see"));
    a.snap("13-invitation-new-instance");
    a.rec.take();
    click(&a.one("call-decline"));
    assert_eq!(a.rec.take(), [format!("decline {}", id(4))]);
    a.show(sample());

    // Offline accounts cannot get in, and it is said before.
    a.accounts.set_accounts(Ok(fixtures::offline_accounts()));
    a.show(with(call("fabric", 0)));
    click(&a.one("call-see"));
    assert_eq!(a.label("call-account"), a.t("peopleCallAccountNone"));
    a.snap("14-invitation-offline-account");
    a.rec.take();
    click(&a.one("call-accept"));
    assert!(a.rec.take().is_empty(), "the button is off");
    // With a Microsoft account that is not the active one, that one joins.
    let mut both: Vec<Account> = fixtures::sample_accounts();
    both[0].active = false;
    both[1].active = true;
    a.accounts.set_accounts(Ok(both));
    settle();
    a.snap("15-invitation-other-account");
    a.rec.take();
    click(&a.one("call-accept"));
    assert_eq!(a.rec.take(), [format!("join {} {target} a1", id(4))]);
    a.people.joined(Err(a.t("peopleErrGone")));
    settle();
    assert_eq!(a.ui.get_toast_message(), a.t("peopleErrGone"));
    a.show(sample());
}

fn leaving(a: &App) {
    click(&by_id(&a.ui, "person-more")[0]);
    a.snap("16-menu");
    click(&a.button(&a.t("peopleBlock")));
    a.snap("17-block");
    assert!(a.rec.take().is_empty(), "it asks first");
    click(&a.button(&a.t("peopleBlock")));
    assert_eq!(a.rec.take(), [format!("block {}", id(4))]);
    click(&by_id(&a.ui, "person-more")[0]);
    click(&a.button(&a.t("peopleRemove")));
    click(&a.button(&a.t("peopleRemove")));
    assert_eq!(a.rec.take(), [format!("remove {}", id(4))]);
    a.show(Snapshot {
        blocked: vec![person(7, "Bruno")],
        ..sample()
    });
    click(&a.one("people-more"));
    click(&a.button(&a.t("peopleBlocked")));
    a.snap("18-blocked");
    click(&a.one("person-unblock"));
    assert_eq!(a.rec.take(), [format!("unblock {}", id(7))]);
    click(&a.button(&a.t("close")));

    // The service is down: it says so and what can still be done.
    let mut s = sample();
    s.service = Service::Unreachable;
    s.friends
        .iter_mut()
        .for_each(|f| f.presence = Presence::Offline);
    a.show(s);
    assert_eq!(a.label("people-summary"), a.t("peopleUnreachable"));
    a.snap("19-no-service");
    a.people.staged(Stage::Failed("peopleFailedKeyring"));
    settle();
    a.snap("20-no-keyring");
    click(&a.button(&a.t("retry")));
    assert_eq!(a.rec.take(), ["people-open"]);
    a.people.staged(Stage::Elsewhere);
    settle();
    a.snap("21-another-shard");
}

/// Friends on, with the ones of [`sample`].
fn ready(lang: &'static str, design: PeopleDesign) -> App {
    let a = App::new(lang, design);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    a.people.staged(Stage::On);
    a.show(sample());
    a.rec.take();
    a
}

type Case = (&'static str, fn(&App));

/// What goes wrong around the usual way, each one in its own window.
const CASES: &[Case] = &[
    ("the strip says that it declines", |a| {
        a.show(Snapshot {
            invites: vec![call("fabric", 0)],
            ..sample()
        });
        click(&a.button(&a.t("peopleDecline")));
        assert_eq!(a.rec.take(), [format!("decline {}", id(4))]);
    }),
    ("unblocking keeps the keyboard in the dialog", |a| {
        let blocked = vec![person(7, "Bruno")];
        a.show(Snapshot {
            blocked,
            ..sample()
        });
        a.state().set_blocked_open(true);
        settle();
        for _ in 0..5 {
            key(&a.ui, Key::Tab.into());
            key(&a.ui, Key::Return.into());
            if !a.rec.take().is_empty() {
                break;
            }
        }
        assert!(a.state().get_blocked_open(), "it was «Desbloquear»");
        a.show(sample());
        key(&a.ui, Key::Escape.into());
        settle();
        assert!(!a.state().get_blocked_open());
    }),
    ("only the tab of the open world invites", |a| {
        a.open_world();
        // The tab of another instance, that is not open.
        a.ui.global::<FriendsState>().set_view(FriendsView::Ready);
        settle();
        assert!(by_id(&a.ui, "person-invite").is_empty());
        if a.table() {
            a.rec.take();
            click(&by_id(&a.ui, "person")[0]);
            assert_eq!(a.state().get_selected(), 0);
        }
    }),
    ("to prepare it the game has to close, and it says so", |a| {
        let st = a.ui.global::<FriendsState>();
        st.set_view(FriendsView::Setup);
        st.set_game_open(true);
        settle();
        assert_eq!(a.label("friends-body"), a.t("closeGameFirst"));
    }),
    ("the list follows the language", |a| {
        a.ctl.set_language("en");
        settle();
        let line = a.state().get_people().row_data(3).unwrap().line;
        assert_eq!(line, i18n::text("en", "peopleLineOffline"));
        i18n::select(a.lang);
    }),
    ("a name that was not saved is not kept", |a| {
        a.state().set_name_open(true);
        settle();
        a.state().set_name("Otra".into());
        a.state().invoke_name_edited("Otra".into());
        click(&a.button(&a.t("cancel")));
        assert_eq!(a.state().get_name(), "NadiaK");
    }),
    ("declining while it joins is not a failure", |a| {
        a.show(Snapshot {
            invites: vec![call("fabric", 0)],
            ..sample()
        });
        click(&a.one("call-see"));
        click(&a.one("call-accept"));
        click(&a.one("call-decline"));
        a.show(sample());
        a.people.joined(Err(a.t("peopleErrGone")));
        settle();
        assert_ne!(a.ui.get_toast_message(), a.t("peopleErrGone"));
    }),
    ("without a connection a code does not look good", |a| {
        click(&a.one("people-add"));
        a.show(Snapshot {
            service: Service::Unreachable,
            share: Some(Share {
                code: "7QK2M-XV4TD".into(),
                link: "shard://friend/abc".into(),
                until: Instant::now() + Duration::from_secs(599),
            }),
            ..sample()
        });
        assert_eq!(a.label("people-code-left"), a.t("peopleFailedNet"));
        a.people.added(0, Err("peopleErrNoAnswer"));
        assert_eq!(a.state().get_add_error(), a.t("peopleFailedNet"));
    }),
];

fn around() {
    let mut failed = Vec::new();
    for (what, case) in CASES {
        for design in [PeopleDesign::List, PeopleDesign::Table] {
            let a = ready("es", design);
            let run = std::panic::AssertUnwindSafe(|| case(&a));
            if std::panic::catch_unwind(run).is_err() {
                failed.push(format!("{what} ({design:?})"));
            }
            a.ui.hide().unwrap();
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn friends_with_shard() {
    comun::plataforma();
    for lang in ["es", "en"] {
        for design in [PeopleDesign::List, PeopleDesign::Table] {
            let a = App::new(lang, design);
            turning_it_on(&a);
            adding(&a);
            inviting(&a);
            being_invited(&a);
            leaving(&a);
            a.ui.hide().unwrap();
        }
    }
    around();
}
