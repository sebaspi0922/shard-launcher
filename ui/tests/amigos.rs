//! Friends tab of the instance detail (docs/jugar-con-amigos.md, «Java con e4mc»): each
//! state of the table, the `LanLink`, `LanLinkEnded` and `GameExited` events, «Copiar
//! invitación», the «Más» menu, the privacy notice and the Vanilla dialog. What is
//! requested from the core is recorded (`fixtures::Recorder`) and the test delivers the
//! results to the controller, as `CoreFriends` would. It leaves screenshots of each state in
//! es and in en in `target/amigos-capturas/` (or `AMIGOS_CAPTURAS`) for review.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::click_y_settle as click;
use comun::{by_id, settle};

use std::path::{Path, PathBuf};
use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use lcore::events::Event;
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::friends::{Check, E4MC_URL, Friends};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Record;
use shard_ui::{FriendsState, FriendsView, InstanceState, InstanceTab, MainWindow, i18n};
use slint::ComponentHandle;

const FABRIC: &str = "survival-amigos";
const FORGE: &str = "create-aeronautica";
const VANILLA: &str = "vanilla-puro";
const DOMINIO: &str = "tierra-roja.sa.e4mc.link";

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    friends: Rc<Friends>,
    rec: Recorder,
    lang: &'static str,
    out: PathBuf,
}

impl App {
    fn new(lang: &'static str, list: Vec<Record>) -> App {
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
        ui.set_animate_background(false);
        let rec = Recorder::default();
        let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(rec.clone()));
        ctl.set_instances(list);
        let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
        let friends = Friends::new(&ui, &detail, Box::new(rec.clone()));
        ui.show().unwrap();
        rec.take();
        App {
            ui,
            ctl,
            detail,
            friends,
            rec,
            lang,
            out: out_dir(),
        }
    }

    /// Friends tab of `id` with the full instance already loaded.
    fn open(&self, id: &str) {
        self.detail.open(id, Some(InstanceTab::Friends));
        self.detail
            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
        settle();
    }

    fn t(&self, key: &str) -> String {
        i18n::text(self.lang, key)
    }

    fn view(&self) -> FriendsView {
        self.ui.global::<FriendsState>().get_view()
    }

    fn snap(&self, name: &str) {
        snap(
            &self.ui,
            &self.out.join(format!("{}-{name}.png", self.lang)),
        );
    }

    fn toast(&self) -> String {
        self.ui.get_toast_message().to_string()
    }

    /// The only element with that id.
    fn one(&self, id: &str) -> ElementHandle {
        let v = by_id(&self.ui, id);
        assert_eq!(v.len(), 1, "«{id}»: {} a la vista", v.len());
        v.into_iter().next().unwrap()
    }

    fn label(&self, id: &str) -> String {
        self.one(id)
            .accessible_label()
            .unwrap_or_default()
            .to_string()
    }

    /// Button with that accessible name.
    fn button(&self, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(&self.ui, label)
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .last()
            .unwrap_or_else(|| panic!("no hay botón «{label}»"))
    }

    fn event(&self, e: Event) {
        self.ctl.on_event(&e);
        settle();
    }
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("AMIGOS_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/amigos-capturas")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn snap(ui: &MainWindow, path: &Path) {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    // Another turn for the deferred landscape (0 ms Timer).
    i_slint_backend_testing::testing_backend::mock_elapsed_time(0);
    let buf = ui.window().take_snapshot().expect("captura");
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(buf.as_bytes())
        .unwrap();
}

fn fail(kind: &str, message: &str) -> Failure {
    Failure {
        kind: kind.into(),
        cause: None,
        message: message.into(),
        detail: format!("{kind}: algo"),
    }
}

/// Fabric without e4mc → privacy notice → install → ready → Jugar → waiting → link → copy
/// → link ends → game closes → «Más» menu.
fn fabric(lang: &'static str) {
    let a = App::new(lang, fixtures::sample_instances());
    a.open(FABRIC);
    assert!(a.ui.global::<InstanceState>().get_friends());
    assert_eq!(
        by_id(&a.ui, "tab").len(),
        7,
        "Amigos entre Mundos y Capturas"
    );
    assert_eq!(
        a.rec.take(),
        [
            format!("load-instance {FABRIC}"),
            format!("lan-status {FABRIC}")
        ]
    );
    assert_eq!(a.view(), FriendsView::Loading);
    a.snap("0-cargando");

    // Without e4mc: a filled button, «Preparar para amigos», and the notice before installing.
    a.friends.checked(FABRIC, Ok(Check::Missing));
    settle();
    assert_eq!(a.view(), FriendsView::Setup);
    assert_eq!(a.label("friends-lead"), a.t("friendsIntroTitle"));
    assert_eq!(a.label("friends-action"), a.t("friendsSetup"));
    assert!(by_id(&a.ui, "friends-close-game").is_empty());
    a.snap("1-sin-e4mc");
    click(&a.one("friends-action"));
    assert!(a.ui.global::<FriendsState>().get_confirm_open());
    assert!(a.rec.take().is_empty(), "nada se instala sin confirmar");
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsConfirmTitle"))
            .next()
            .is_some(),
        "el diálogo"
    );
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsPrivacy"))
            .next()
            .is_some(),
        "el aviso de privacidad"
    );
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsVanillaBody"))
            .next()
            .is_none(),
        "sin el cambio a Fabric"
    );
    a.snap("2-aviso-de-privacidad");
    // Cancelar no instala.
    click(&a.button(&a.t("cancel")));
    assert!(!a.ui.global::<FriendsState>().get_confirm_open());
    assert!(a.rec.take().is_empty());
    click(&a.one("friends-action"));
    click(&a.button(&a.t("friendsInstall")));
    assert_eq!(
        a.rec.take(),
        [format!(
            "lan-setup {FABRIC} switch=false {}",
            a.t("friendsBackupLabel")
        )]
    );
    assert!(a.ui.global::<FriendsState>().get_busy());
    a.snap("3-instalando");

    // Installed and the game closed: «Jugar».
    a.friends.set_up(FABRIC, Ok(Check::Enabled));
    settle();
    assert!(!a.ui.global::<FriendsState>().get_busy());
    assert_eq!(a.view(), FriendsView::Ready);
    // The detail is read again (the loader may have changed) and with it the state.
    assert_eq!(
        a.rec.take(),
        [format!("load-instance {FABRIC}")],
        "recarga la instancia"
    );
    a.detail
        .loaded(FABRIC, Ok(fixtures::detail::sample_detail(FABRIC).unwrap()));
    assert_eq!(a.rec.take(), [format!("lan-status {FABRIC}")]);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    assert_eq!(a.label("friends-action"), a.t("play"));
    a.snap("4-listo");
    click(&a.one("friends-action"));
    assert_eq!(a.rec.take(), [format!("play {FABRIC}")]);
    assert!(a.ui.global::<FriendsState>().get_launching());
    assert_eq!(a.view(), FriendsView::Ready);

    // Game open, no link: the log is read (in case another process opened it).
    a.ctl.launch_done(FABRIC, Ok(7));
    settle();
    assert_eq!(a.view(), FriendsView::Waiting);
    assert!(
        by_id(&a.ui, "friends-action").is_empty(),
        "esperando: sin botón"
    );
    assert_eq!(a.rec.take(), [format!("lan-link {FABRIC}")]);
    a.snap("5-esperando-el-link");
    // While waiting, it looks at the log again.
    i_slint_backend_testing::testing_backend::mock_elapsed_time(
        shard_ui::friends::LINK_POLL.as_millis() as u64,
    );
    assert_eq!(a.rec.take(), [format!("lan-link {FABRIC}")]);
    // An empty read changes nothing.
    a.friends
        .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(None));
    assert_eq!(a.view(), FriendsView::Waiting);

    // The link over the bus.
    a.event(Event::LanLink {
        game_id: 7,
        instance_id: FABRIC.into(),
        domain: DOMINIO.into(),
    });
    assert_eq!(a.view(), FriendsView::Link);
    assert_eq!(a.label("friends-domain"), DOMINIO);
    assert_eq!(a.label("friends-action"), a.t("friendsCopy"));
    a.snap("6-link-recibido");
    // With the link, the log is no longer read.
    i_slint_backend_testing::testing_backend::mock_elapsed_time(
        2 * shard_ui::friends::LINK_POLL.as_millis() as u64,
    );
    assert!(a.rec.take().is_empty());
    // Nor does a read that found nothing remove it: `LanLinkEnded` does.
    a.friends
        .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(None));
    assert_eq!(a.view(), FriendsView::Link);
    // «Copiar invitación» asks which mods the friend needs. Without any, or if they could not
    // be read, it copies only the address.
    let invitar = format!("lan-invite {FABRIC} {DOMINIO}");
    for code in [Ok(DOMINIO.to_owned()), Err(fail("io", "No se pudo leer"))] {
        click(&a.one("friends-action"));
        assert_eq!(a.rec.take(), std::slice::from_ref(&invitar));
        a.friends.invited(DOMINIO, code);
        assert_eq!(a.rec.take(), [format!("copy {DOMINIO}")]);
        assert_eq!(a.toast(), a.t("friendsCopied"));
    }
    // With mods that the friend needs too, they go in the code and it says so.
    let code = format!("{DOMINIO} fabric farmersdelight");
    click(&a.one("friends-action"));
    assert_eq!(a.rec.take(), [invitar]);
    a.friends.invited(DOMINIO, Ok(code.clone()));
    assert_eq!(a.rec.take(), [format!("copy {code}")]);
    assert_eq!(a.toast(), a.t("friendsCopiedMods"));
    // For a friend without Shard, only the address.
    click(&a.one("friends-more"));
    a.snap("7-menu-mas-con-link");
    click(&a.button(&a.t("friendsCopyAddress")));
    assert!(!a.ui.global::<FriendsState>().get_menu_open());
    assert_eq!(a.rec.take(), [format!("copy {DOMINIO}")]);
    assert_eq!(a.toast(), a.t("friendsCopiedAddress"));
    // The open game keeps e4mc and its world published: turning it off waits for it to close.
    click(&a.one("friends-more"));
    click(&a.button(&a.t("friendsTurnOff")));
    assert_eq!(a.rec.take(), [""; 0]);
    assert_eq!(a.toast(), a.t("closeGameFirst"));

    // The link of another instance does not get mixed in.
    a.event(Event::LanLinkEnded {
        game_id: 99,
        instance_id: FORGE.into(),
    });
    assert_eq!(a.view(), FriendsView::Link);
    // It stopped publishing: it waits again.
    a.event(Event::LanLinkEnded {
        game_id: 7,
        instance_id: FABRIC.into(),
    });
    assert_eq!(a.view(), FriendsView::Waiting);
    a.event(Event::LanLink {
        game_id: 7,
        instance_id: FABRIC.into(),
        domain: "otra-vez.sa.e4mc.link".into(),
    });
    assert_eq!(a.label("friends-domain"), "otra-vez.sa.e4mc.link");
    // The game closes: no link and ready for another game.
    a.event(Event::GameExited {
        game_id: 7,
        instance_id: FABRIC.into(),
        code: Some(0),
        seconds_played: 600,
    });
    assert_eq!(a.view(), FriendsView::Ready);
    assert!(by_id(&a.ui, "friends-domain").is_empty());
    a.rec.take();

    // «Más» menu: «Qué es e4mc» opens the web; «Desactivar e4mc» disables it.
    click(&a.one("friends-more"));
    assert!(a.ui.global::<FriendsState>().get_menu_open());
    a.snap("7-menu-mas");
    click(&a.button(&a.t("friendsAbout")));
    assert!(!a.ui.global::<FriendsState>().get_menu_open());
    assert_eq!(a.rec.take(), [format!("open {E4MC_URL}")]);
    click(&a.one("friends-more"));
    click(&a.button(&a.t("friendsTurnOff")));
    assert_eq!(a.rec.take(), [format!("lan-off {FABRIC}")]);
    a.friends.turned_off(FABRIC, Ok(Check::Missing));
    settle();
    assert_eq!(a.view(), FriendsView::Setup);
    assert_eq!(a.toast(), a.t("friendsTurnedOff"));
    // Without e4mc, the menu does not offer to remove it.
    click(&a.one("friends-more"));
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, &a.t("friendsTurnOff"))
            .next()
            .is_none()
    );
    a.ui.global::<FriendsState>().set_menu_open(false);
    settle();

    // With the game open it is not prepared: the button is disabled and says so.
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Running);
    settle();
    assert_eq!(a.view(), FriendsView::Setup);
    assert_eq!(a.one("friends-action").accessible_enabled(), Some(false));
    assert_eq!(a.label("friends-close-game"), a.t("closeGameFirst"));
    a.snap("8-juego-abierto-sin-e4mc");
    // A failure when installing is reported and leaves the button as it was.
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Idle);
    settle();
    a.ui.global::<FriendsState>().invoke_setup();
    a.rec.take();
    a.friends
        .set_up(FABRIC, Err(fail("offline", "Sin conexión")));
    settle();
    assert_eq!(a.toast(), "Sin conexión");
    assert_eq!(a.view(), FriendsView::Setup);
    assert!(!a.ui.global::<FriendsState>().get_busy());

    // The notice stayed open and the game started elsewhere: accepting does not install.
    click(&a.one("friends-action"));
    assert!(a.ui.global::<FriendsState>().get_confirm_open());
    a.ctl
        .set_phase(FABRIC, shard_ui::instances::Phase::Preparing);
    settle();
    click(&a.button(&a.t("friendsInstall")));
    assert!(
        a.rec.take().is_empty(),
        "con el juego en marcha no se instala"
    );
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Idle);
    settle();

    // Installing in one, going to another and coming back: it is still busy and is not
    // launched again.
    a.ui.global::<FriendsState>().invoke_setup();
    assert_eq!(a.rec.take().len(), 1);
    a.open(FORGE);
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Missing));
    settle();
    assert!(a.ui.global::<FriendsState>().get_busy(), "sigue instalando");
    a.ui.global::<FriendsState>().invoke_setup();
    assert!(
        !a.rec.take().iter().any(|c| c.starts_with("lan-setup")),
        "un solo lan_setup a la vez"
    );
    // The result arrives even if another instance is being viewed and releases it.
    a.open(FORGE);
    a.friends.set_up(FABRIC, Ok(Check::Enabled));
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    assert!(!a.ui.global::<FriendsState>().get_busy());
    assert_eq!(a.view(), FriendsView::Ready);
    a.ui.hide().unwrap();
}

/// A game that was already open (another session, the CLI or the MCP): the link comes from
/// the log when the tab is shown.
fn juego_de_otro_proceso() {
    let a = App::new("es", fixtures::sample_instances());
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Running);
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    assert_eq!(a.view(), FriendsView::Waiting);
    assert_eq!(
        a.rec.take(),
        [
            format!("load-instance {FABRIC}"),
            format!("lan-status {FABRIC}"),
            format!("lan-link {FABRIC}"),
        ]
    );
    a.friends
        .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(Some(DOMINIO.into())));
    settle();
    assert_eq!(a.view(), FriendsView::Link);
    // A read requested before the link ended (`/e4mc stop`) comes back late with the old link:
    // it does not bring it back.
    let antes = a.friends.epoch(FABRIC);
    a.event(Event::LanLinkEnded {
        game_id: 7,
        instance_id: FABRIC.into(),
    });
    assert_eq!(a.view(), FriendsView::Waiting);
    a.friends.link_read(FABRIC, antes, Ok(Some(DOMINIO.into())));
    settle();
    assert_eq!(a.view(), FriendsView::Waiting, "lectura vieja");
    // One requested afterwards does count.
    a.friends.link_read(
        FABRIC,
        a.friends.epoch(FABRIC),
        Ok(Some("nuevo.sa.e4mc.link".into())),
    );
    settle();
    assert_eq!(a.label("friends-domain"), "nuevo.sa.e4mc.link");
    // With the game closed, a late read does not bring an old link.
    a.ctl.set_phase(FABRIC, shard_ui::instances::Phase::Idle);
    settle();
    assert_eq!(a.view(), FriendsView::Ready);
    a.friends
        .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(Some(DOMINIO.into())));
    settle();
    assert_eq!(a.view(), FriendsView::Ready);
    a.ui.hide().unwrap();
}

/// A game of another process sends no events: with the link in view, the log is still read, and a
/// new link or its end reaches the tab.
fn the_link_of_another_process_follows_its_log() {
    let a = App::new("es", fixtures::sample_instances());
    a.ctl.sync_external_games(&[FABRIC.to_owned()]);
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    let read = |link: Option<&str>| {
        a.friends
            .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(link.map(str::to_owned)));
        settle();
    };
    read(Some(DOMINIO));
    assert_eq!(a.label("friends-domain"), DOMINIO);
    a.rec.take();
    i_slint_backend_testing::testing_backend::mock_elapsed_time(
        shard_ui::friends::LINK_POLL.as_millis() as u64,
    );
    assert_eq!(
        a.rec.take(),
        [format!("lan-link {FABRIC}")],
        "the log is not read again"
    );
    // The world was opened to LAN again.
    read(Some("otra-vez.sa.e4mc.link"));
    assert_eq!(a.label("friends-domain"), "otra-vez.sa.e4mc.link");
    // And closed.
    read(None);
    assert_eq!(a.view(), FriendsView::Waiting);
    a.ui.hide().unwrap();
}

/// Turning e4mc off with the world open does not close it: the notice does not say only that it
/// is off, and the address can still be copied.
fn turning_e4mc_off_with_the_world_open(lang: &'static str) {
    let a = App::new(lang, fixtures::sample_instances());
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    a.ctl.launch_done(FABRIC, Ok(7));
    a.event(Event::LanLink {
        game_id: 7,
        instance_id: FABRIC.into(),
        domain: DOMINIO.into(),
    });
    click(&a.one("friends-more"));
    click(&a.button(&a.t("friendsTurnOff")));
    a.friends.turned_off(FABRIC, Ok(Check::Missing));
    settle();
    assert_eq!(a.view(), FriendsView::Link, "the world is still open");
    assert_ne!(a.toast(), a.t("friendsTurnedOff"));
    click(&a.one("friends-more"));
    a.button(&a.t("friendsCopyAddress"));
    a.ui.hide().unwrap();
}

/// Preparing or turning e4mc off fails while another instance is in view: the notice, which
/// belongs to the window, says it anyway.
fn a_failure_is_said_with_another_instance_in_view() {
    let a = App::new("es", fixtures::sample_instances());
    let mut seen = Vec::new();
    for on in [false, true] {
        a.open(FABRIC);
        let check = if on { Check::Enabled } else { Check::Missing };
        a.friends.checked(FABRIC, Ok(check));
        settle();
        a.rec.take();
        let failure = Err(fail("network", "Sin conexión"));
        let st = a.ui.global::<FriendsState>();
        if on {
            st.invoke_turn_off();
        } else {
            st.invoke_setup();
        }
        assert_eq!(a.rec.take().len(), 1);
        a.open(VANILLA);
        a.ui.set_toast_message("".into());
        a.ui.set_toast_error(false);
        if on {
            a.friends.turned_off(FABRIC, failure);
        } else {
            a.friends.set_up(FABRIC, failure);
        }
        settle();
        seen.push((a.toast().contains("Sin conexión"), a.ui.get_toast_error()));
    }
    assert_eq!(seen, [(true, true), (true, true)]);
    a.ui.hide().unwrap();
}

/// With the game of another process no `LanLink` or `LanLinkEnded` arrives: the tab goes on
/// reading the log, so that the link changes when the world is opened again and goes away when
/// it is closed.
fn link_of_another_process_stays_up_to_date() {
    let a = App::new("es", fixtures::sample_instances());
    let read = |link: Option<&str>| {
        a.friends
            .link_read(FABRIC, a.friends.epoch(FABRIC), Ok(link.map(str::to_owned)));
        settle();
    };
    let asks = [format!("lan-link {FABRIC}")];
    a.ctl.sync_external_games(&[FABRIC.into()]);
    a.open(FABRIC);
    a.friends.checked(FABRIC, Ok(Check::Enabled));
    settle();
    read(Some(DOMINIO));
    assert_eq!(a.label("friends-domain"), DOMINIO);
    a.rec.take();

    // The world is closed and opened again: another link in the log.
    i_slint_backend_testing::testing_backend::mock_elapsed_time(
        shard_ui::friends::LINK_POLL.as_millis() as u64,
    );
    assert_eq!(a.rec.take(), asks, "with a link, the log is still read");
    read(Some("otra-vez.sa.e4mc.link"));
    assert_eq!(a.label("friends-domain"), "otra-vez.sa.e4mc.link");

    // Out of view the log is not read; when the tab is back, at once.
    a.detail.select_tab(InstanceTab::Logs);
    settle();
    a.rec.take();
    i_slint_backend_testing::testing_backend::mock_elapsed_time(
        2 * shard_ui::friends::LINK_POLL.as_millis() as u64,
    );
    assert!(!a.rec.take().contains(&asks[0]));
    a.detail.select_tab(InstanceTab::Friends);
    settle();
    assert!(a.rec.take().contains(&asks[0]));

    // The world is closed: the log has no link.
    read(None);
    assert_eq!(a.view(), FriendsView::Waiting);
    a.ui.hide().unwrap();
}

/// Vanilla: the dialog says it switches to Fabric with a copy, with the privacy notice, and
/// requests the change.
fn vanilla(lang: &'static str) {
    let a = App::new(lang, fixtures::sample_instances());
    a.open(VANILLA);
    a.rec.take();
    a.friends.checked(VANILLA, Ok(Check::Missing));
    settle();
    assert_eq!(a.view(), FriendsView::Vanilla);
    assert_eq!(a.label("friends-action"), a.t("friendsSetup"));
    a.snap("9-vanilla");
    click(&a.one("friends-action"));
    a.snap("10-cambiar-a-fabric");
    for key in ["friendsVanillaBody", "friendsPrivacy"] {
        assert!(
            ElementHandle::find_by_accessible_label(&a.ui, &a.t(key))
                .next()
                .is_some(),
            "el diálogo explica el cambio y el aviso: {key}"
        );
    }
    click(&a.button(&a.t("friendsSwitchInstall")));
    assert_eq!(
        a.rec.take(),
        [format!(
            "lan-setup {VANILLA} switch=true {}",
            a.t("friendsBackupLabel")
        )]
    );
    a.ui.hide().unwrap();
}

/// Without an e4mc build: it says so with the loader and the version, without a button.
fn sin_build(lang: &'static str) {
    let a = App::new(lang, fixtures::sample_instances());
    a.open(FORGE);
    a.friends.checked(
        FORGE,
        Ok(Check::Unsupported {
            loader: "forge".into(),
            mc: "1.20.1".into(),
        }),
    );
    settle();
    assert_eq!(a.view(), FriendsView::Unsupported);
    assert!(a.label("friends-lead").ends_with("Forge 1.20.1"));
    assert!(by_id(&a.ui, "friends-action").is_empty());
    a.snap("11-sin-build");
    // Also if it finds out when installing.
    let b = App::new(lang, fixtures::sample_instances());
    b.open(FABRIC);
    b.friends.checked(FABRIC, Ok(Check::Missing));
    b.ui.global::<FriendsState>().invoke_setup();
    b.friends.set_up(
        FABRIC,
        Ok(Check::Unsupported {
            loader: "fabric".into(),
            mc: "1.21.4".into(),
        }),
    );
    settle();
    assert_eq!(b.view(), FriendsView::Unsupported);
    a.ui.hide().unwrap();
    b.ui.hide().unwrap();
}

/// Bedrock and Horizon do not have the tab yet; requesting it opens Settings.
fn sin_pestana() {
    let mut list = fixtures::sample_instances();
    list[1].loader = "horizon".into();
    list[2].loader = "bedrock".into();
    let (horizon, bedrock) = (list[1].id.clone(), list[2].id.clone());
    let a = App::new("es", list);
    // Bedrock has Content, Logs and Settings.
    for (id, tabs) in [(horizon, 6), (bedrock, 3)] {
        a.detail.open(&id, Some(InstanceTab::Friends));
        settle();
        assert!(!a.ui.global::<InstanceState>().get_friends(), "{id}");
        assert_eq!(a.detail.tab(), InstanceTab::Settings, "{id}");
        assert_eq!(by_id(&a.ui, "tab").len(), tabs, "{id}");
        assert!(by_id(&a.ui, "friends").is_empty(), "{id}");
    }
    a.ui.hide().unwrap();
}

#[test]
fn pestana_amigos() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .expect("plataforma");
    for lang in ["es", "en"] {
        fabric(lang);
        vanilla(lang);
        sin_build(lang);
    }
    juego_de_otro_proceso();
    the_link_of_another_process_follows_its_log();
    for lang in ["es", "en"] {
        turning_e4mc_off_with_the_world_open(lang);
    }

    a_failure_is_said_with_another_instance_in_view();
    link_of_another_process_stays_up_to_date();
    sin_pestana();
}
