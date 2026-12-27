//! «Unirme a un amigo» (docs/jugar-con-amigos.md, "Joining a friend"): the button of Servidores,
//! the dialog and each thing that can be missing to enter. What is requested from the core is
//! recorded (`fixtures::Recorder`) and the test delivers the answers, as `CoreJoin` would.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::click_y_settle as click;
use comun::{by_id, settle, teclado};

use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use lcore::instance::LoaderKind;
use lcore::lan::{JoinInstance, JoinPlan};
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::join::JoinFriend;
use shard_ui::{AccountsState, InstanceTab, JoinState, MainWindow, Route, i18n};
use slint::ComponentHandle;

const CODIGO: &str = "tierra-roja.cl.e4mc.link";
const ID: &str = "survival-amigos";

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    join: Rc<JoinFriend>,
    rec: Recorder,
    lang: &'static str,
}

impl App {
    /// Servidores at 1280 × 720 with the dialog open, through its button.
    fn new(lang: &'static str) -> App {
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1280.0, 720.0));
        ui.set_animate_background(false);
        let rec = Recorder::default();
        let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(rec.clone()));
        ctl.set_instances(fixtures::sample_instances());
        ctl.set_account(Some("Nadia"));
        let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
        let join = JoinFriend::new(&ui, ctl.clone(), Box::new(rec.clone()));
        ui.set_route(Route::Servers);
        ui.invoke_route_changed(Route::Servers);
        ui.show().unwrap();
        settle();
        let a = App {
            ui,
            ctl,
            detail,
            join,
            rec,
            lang,
        };
        a.show();
        a.rec.take();
        a
    }

    /// Back to Servidores, with the dialog open again.
    fn servidores(&self) {
        self.ui.set_route(Route::Servers);
        self.ui.invoke_route_changed(Route::Servers);
        settle();
        self.show();
        self.rec.take();
    }

    fn show(&self) {
        click(&self.one("join-friend"));
        assert!(self.open());
    }

    fn t(&self, key: &str) -> String {
        i18n::text(self.lang, key)
    }

    /// A text with its values in place.
    fn con(&self, key: &str, args: &[(&str, &str)]) -> String {
        args.iter()
            .fold(self.t(key), |s, (k, v)| s.replace(&format!("{{{k}}}"), v))
    }

    fn open(&self) -> bool {
        self.ui.global::<JoinState>().get_open()
    }

    fn error(&self) -> String {
        self.ui.global::<JoinState>().get_error().to_string()
    }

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

    /// Everything the dialog shows is inside its 480 px and the height of the window.
    fn cabe(&self) {
        // At this size the app draws itself smaller: the units are its own.
        let w = self.ui.window();
        let v = w.size().to_logical(w.scale_factor());
        for id in [
            "join-code",
            "join-note",
            "join-cancel",
            "join-skip",
            "join-accept",
        ] {
            for e in by_id(&self.ui, id) {
                let (p, s) = (e.absolute_position(), e.size());
                let izquierda = (v.width - 480.0) / 2.0;
                assert!(
                    p.x >= izquierda
                        && p.y >= 0.0
                        && p.x + s.width <= izquierda + 480.0
                        && p.y + s.height <= v.height,
                    "{} «{id}» se sale: {p:?} {s:?}",
                    self.lang
                );
            }
        }
    }

    /// Pastes the code and answers with `r`.
    fn pide(&self, r: Result<JoinPlan, Failure>) {
        let st = self.ui.global::<JoinState>();
        st.set_code(CODIGO.into());
        st.invoke_edited();
        settle();
        click(&self.one("join-accept"));
        assert_eq!(self.rec.take(), [format!("join-plan {CODIGO}")]);
        assert!(st.get_busy());
        self.join.planned(self.join.attempt(), r);
        settle();
        self.cabe();
    }
}

/// Everything ready: the instance that fits and the account.
fn plan() -> JoinPlan {
    JoinPlan {
        address: CODIGO.into(),
        mc: "1.21.1".into(),
        loader: LoaderKind::Vanilla,
        instance: Some(JoinInstance {
            id: ID.into(),
            name: "Survival con amigos".into(),
        }),
        missing_mods: Vec::new(),
        unnamed_mods: 0,
        account: Some("nadia".into()),
    }
}

/// The game opens in that world with that account.
fn entra(cuenta: &str) -> String {
    let rec = Recorder::default();
    let account = (!cuenta.is_empty()).then_some(cuenta);
    shard_ui::controller::Actions::join_server(&rec, ID, CODIGO, account);
    rec.take().remove(0)
}

/// Paste, one button, and the game opens in the friend's world.
fn directo(lang: &'static str) {
    let a = App::new(lang);
    assert_eq!(a.label("join-accept"), a.t("serverJoin"));
    assert!(by_id(&a.ui, "join-note").is_empty());
    assert!(by_id(&a.ui, "join-skip").is_empty());
    a.cabe();
    // The field has the focus: paste and Enter are enough.
    a.ui.global::<JoinState>().set_code(CODIGO.into());
    teclado::enter(&a.ui);
    assert_eq!(a.rec.take(), [format!("join-plan {CODIGO}")]);
    // While the world answers, another Enter does not ask again.
    a.ui.global::<JoinState>().invoke_accept();
    assert!(a.rec.take().is_empty());
    a.join.planned(a.join.attempt(), Ok(plan()));
    settle();
    assert!(!a.open());
    assert_eq!(a.ui.global::<JoinState>().get_code(), "");
    // On its page the player sees the progress and, if it fails, why.
    let pedido = a.rec.take();
    assert_eq!(pedido[0], entra("nadia"));
    assert_eq!(a.detail.id().as_deref(), Some(ID));
    assert_eq!(
        a.ui.get_toast_message(),
        a.con("joinEntering", &[("instance", "Survival con amigos")])
    );
    a.ui.hide().unwrap();
}

/// The error is said under the field, and writing removes it.
fn errores(lang: &'static str) {
    let a = App::new(lang);
    let mensaje = a.t("errInviteWorldClosed");
    a.pide(Err(Failure {
        kind: "invite_world_closed".into(),
        cause: None,
        message: mensaje.clone(),
        detail: "x".into(),
    }));
    assert!(a.open());
    assert_eq!(a.error(), mensaje);
    assert_eq!(
        a.label("join-accept"),
        a.t("serverJoin"),
        "se puede reintentar"
    );
    a.ui.global::<JoinState>().invoke_edited();
    assert_eq!(a.error(), "");
    // With that instance already open, it does not enter: it says so.
    a.ctl.set_phase(ID, Phase::Running);
    a.rec.take();
    a.pide(Ok(plan()));
    assert!(a.open());
    assert_eq!(
        a.error(),
        a.con(
            "serverAlreadyRunning",
            &[("instance", "Survival con amigos")]
        )
    );
    assert!(a.rec.take().is_empty());
    a.ui.hide().unwrap();
}

/// Without that version, it is prepared with one click and then it enters by itself.
fn preparar(lang: &'static str) {
    let a = App::new(lang);
    a.pide(Ok(JoinPlan {
        instance: None,
        ..plan()
    }));
    assert_eq!(
        a.label("join-note"),
        a.con("joinPrepareBody", &[("version", "Minecraft 1.21.1")])
    );
    assert_eq!(a.label("join-accept"), a.t("joinPrepare"));
    assert!(a.rec.take().is_empty(), "nada se crea sin el clic");
    click(&a.one("join-accept"));
    let nombre = a.con("joinInstanceName", &[("version", "1.21.1")]);
    assert_eq!(
        a.rec.take(),
        [format!("join-prepare 1.21.1 vanilla {nombre}")]
    );
    a.join
        .prepared(a.join.attempt(), Ok((ID.into(), nombre.clone())));
    settle();
    assert!(!a.open());
    assert_eq!(a.rec.take()[0], entra("nadia"));
    a.ui.hide().unwrap();
}

/// The world has mods: Shard says which and never installs them.
fn mods(lang: &'static str) {
    let a = App::new(lang);
    let con_mods = || JoinPlan {
        loader: LoaderKind::NeoForge,
        missing_mods: vec!["create".into(), "farmersdelight".into()],
        unnamed_mods: 3,
        ..plan()
    };
    let nombres = a.con(
        "joinModsMore",
        &[("mods", "create, farmersdelight"), ("count", "3")],
    );
    let aviso = a.con(
        "joinModsBody",
        &[("instance", "Survival con amigos"), ("mods", &nombres)],
    );
    // «Añadir mods» opens the content of that instance.
    a.pide(Ok(con_mods()));
    assert_eq!(a.label("join-note"), aviso);
    assert_eq!(a.label("join-accept"), a.t("joinAddMods"));
    click(&a.one("join-accept"));
    assert!(!a.open());
    assert_eq!(a.detail.tab(), InstanceTab::Content);
    assert!(!a.rec.take().iter().any(|c| c.contains("install")));

    // «Entrar igual» opens the game.
    a.ui.set_route(Route::Servers);
    a.ui.invoke_route_changed(Route::Servers);
    settle();
    a.show();
    assert_eq!(
        a.ui.global::<JoinState>().get_code(),
        CODIGO,
        "el código sigue"
    );
    a.rec.take();
    a.pide(Ok(con_mods()));
    assert_eq!(a.label("join-skip"), a.t("joinAnyway"));
    click(&a.one("join-skip"));
    assert_eq!(a.rec.take()[0], entra("nadia"));

    // Without an instance either: it is created with that loader, without entering, because the
    // mods are missing.
    a.ctl.set_phase(ID, Phase::Idle);
    a.servidores();
    a.rec.take();
    a.pide(Ok(JoinPlan {
        instance: None,
        ..con_mods()
    }));
    assert_eq!(
        a.label("join-note"),
        a.con(
            "joinPrepareModsBody",
            &[("version", "NeoForge 1.21.1"), ("mods", &nombres)]
        )
    );
    click(&a.one("join-accept"));
    let nombre = a.con("joinInstanceName", &[("version", "1.21.1")]);
    assert_eq!(
        a.rec.take(),
        [format!("join-prepare 1.21.1 neoforge {nombre}")]
    );
    a.join
        .prepared(a.join.attempt(), Ok((ID.into(), nombre.clone())));
    settle();
    assert!(!a.open());
    assert_eq!(a.detail.tab(), InstanceTab::Content);
    assert!(!a.rec.take().contains(&entra("nadia")));
    assert_eq!(
        a.ui.get_toast_message(),
        a.con("joinPrepared", &[("instance", &nombre)])
    );
    a.ui.hide().unwrap();
}

/// The named mods are there, but the world has more than the code names.
fn mods_sin_nombre(lang: &'static str) {
    let a = App::new(lang);
    a.pide(Ok(JoinPlan {
        loader: LoaderKind::Fabric,
        unnamed_mods: 7,
        ..plan()
    }));
    let cuantos = a.con("joinModsUnnamed", &[("count", "7")]);
    assert_eq!(
        a.label("join-note"),
        a.con(
            "joinModsBody",
            &[("instance", "Survival con amigos"), ("mods", &cuantos)]
        )
    );
    assert!(a.rec.take().is_empty());
    a.ui.hide().unwrap();
}

/// Without a Microsoft account the world does not let the player in: it is said before opening
/// the game.
fn cuenta(lang: &'static str) {
    let a = App::new(lang);
    let sin = || JoinPlan {
        account: None,
        ..plan()
    };
    a.pide(Ok(sin()));
    assert_eq!(a.label("join-note"), a.t("joinAccountBody"));
    assert!(a.rec.take().is_empty());
    click(&a.one("join-accept"));
    assert!(!a.open());
    assert!(a.ui.global::<AccountsState>().get_panel_open());
    a.ui.global::<AccountsState>().set_panel_open(false);
    settle();
    a.show();
    a.rec.take();
    a.pide(Ok(sin()));
    click(&a.one("join-skip"));
    assert_eq!(a.rec.take()[0], entra(""));
    // Without any account there is nothing to go on with.
    a.ctl.set_phase(ID, Phase::Idle);
    a.ctl.set_account(None);
    a.servidores();
    a.pide(Ok(sin()));
    assert!(by_id(&a.ui, "join-skip").is_empty());
    a.ui.hide().unwrap();
}

/// The focus follows the player: writing goes on in the field although the other button goes away
/// with the first key, and if that button had the focus, it stays in the dialog.
fn foco() {
    let a = App::new("es");
    let sin = || JoinPlan {
        account: None,
        instance: None,
        ..plan()
    };
    a.pide(Ok(sin()));
    click(&a.one("join-code"));
    for t in ["x", "y"] {
        teclado::pulsar_texto(&a.ui, &[], t);
    }
    let codigo = a.ui.global::<JoinState>().get_code();
    assert_eq!(codigo.len(), CODIGO.len() + 2, "{codigo}");
    assert!(by_id(&a.ui, "join-skip").is_empty());

    a.pide(Ok(sin()));
    let sigue = a.label("join-skip");
    teclado::tab_hasta(&a.ui, 10, |f| f.etiqueta == sigue).expect("Seguir sin ella");
    teclado::enter(&a.ui);
    assert!(by_id(&a.ui, "join-skip").is_empty());
    teclado::esc(&a.ui);
    assert!(!a.open(), "Esc sigue cerrando");
    // The next code is another one: pasting it does not join it to this one.
    a.show();
    assert_eq!(a.ui.global::<JoinState>().get_code(), "");
    a.ui.hide().unwrap();
}

/// An answer about a code that is no longer there does nothing.
fn respuestas_viejas() {
    let a = App::new("es");
    let st = a.ui.global::<JoinState>();
    st.set_code(CODIGO.into());
    for olvidar in [
        (|a: &App| a.ui.global::<JoinState>().invoke_edited()) as fn(&App),
        // The world takes a while: Cancelar leaves.
        |a| click(&a.one("join-cancel")),
    ] {
        st.invoke_accept();
        assert_eq!(a.rec.take(), [format!("join-plan {CODIGO}")]);
        let viejo = a.join.attempt();
        olvidar(&a);
        assert!(!st.get_busy());
        a.join.planned(viejo, Ok(plan()));
        a.join
            .prepared(viejo, Ok((ID.into(), "Survival con amigos".into())));
        settle();
        assert!(a.rec.take().is_empty(), "no abre el juego");
    }
    a.ui.hide().unwrap();
}

/// The core reads the instances from disk, and the CLI may have just created the one that fits:
/// that the app does not have it in its list yet does not mean that it is open.
fn an_instance_the_list_does_not_have_is_not_open(lang: &'static str) {
    let a = App::new(lang);
    let name = "Nueva";
    a.pide(Ok(JoinPlan {
        instance: Some(JoinInstance {
            id: "nueva".into(),
            name: name.into(),
        }),
        ..plan()
    }));
    assert_ne!(
        a.error(),
        a.con("serverAlreadyRunning", &[("instance", name)]),
        "nothing is running"
    );
    a.ui.hide().unwrap();
}

#[test]
fn unirme_a_un_amigo() {
    comun::plataforma();
    for lang in ["es", "en"] {
        directo(lang);
        errores(lang);
        preparar(lang);
        mods(lang);
        mods_sin_nombre(lang);
        cuenta(lang);
        an_instance_the_list_does_not_have_is_not_open(lang);
    }
    foco();
    respuestas_viejas();
}
