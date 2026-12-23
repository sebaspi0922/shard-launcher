//! Stop: where Play was while the game runs, and in the title bar. It always asks first, it
//! asks the core only once, and it can be pressed again if the game did not close. No game is
//! launched or closed here: `Recorder` notes what the UI asks for.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::teclado::{enter, esc, focused, tab};
use comun::{boton_del_dialogo, by_id, click, click_y_settle, settle};

use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use lcore::events::Event;
use lcore::launch::GameInfo;
use shard_ui::content::{Content, ModpackDone};
use shard_ui::controller::{Controller, StopFailure};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::{
    ContentState, InstanceState, InstanceTab, MainWindow, ModpackNotice, ModpackPhase, Notices,
    Route, SettingsState, StopState, UpdatePhase, i18n,
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    rec: Recorder,
}

/// The window on `route`, still without instances.
fn vacia(route: Route) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    ui.set_route(route);
    ui.show().unwrap();
    settle();
    App {
        ui,
        ctl,
        detail,
        rec,
    }
}

fn app(route: Route) -> App {
    let a = vacia(route);
    a.ctl.set_instances(fixtures::sample_instances());
    settle();
    a.rec.take();
    a
}

impl App {
    fn hay(&self, id: &str) -> bool {
        !by_id(&self.ui, id).is_empty()
    }

    fn pregunta(&self) -> bool {
        self.hay("dialog")
    }

    /// Label and whether it can be pressed.
    fn boton(&self, id: &str) -> (String, bool) {
        let b = &by_id(&self.ui, id)[0];
        (
            b.accessible_label().unwrap_or_default().to_string(),
            b.accessible_enabled() != Some(false),
        )
    }

    fn pulsar(&self, id: &str) {
        click_y_settle(&by_id(&self.ui, id)[0]);
    }

    /// Phase and Stop go with every place that offers it.
    fn poner(&self, id: &str, phase: Phase) {
        self.ctl.set_phase(id, phase);
        settle();
    }

    fn avisa(&self, clave: &str, nombre: &str, error: bool) {
        assert_eq!(
            self.ui.get_toast_message(),
            i18n::text("es", clave).replace("{name}", nombre)
        );
        assert!(self.ui.get_toast_shown());
        assert_eq!(self.ui.get_toast_error(), error);
    }
}

fn detalle(a: &App, id: &str) {
    a.detail.open(id, Some(InstanceTab::Settings));
    settle();
}

fn parar(texto: &str, vivo: bool) -> (String, bool) {
    (texto.to_owned(), vivo)
}

/// From every place: ask, cancel, accept, fail and ask again.
fn desde_cada_sitio() {
    type Sitio = (&'static str, Route, fn(&App), &'static str);
    let sitios: [Sitio; 6] = [
        (
            "header-play",
            Route::Instances,
            |a| detalle(a, "survival-amigos"),
            "survival-amigos",
        ),
        ("card-play", Route::Instances, |_| {}, "survival-amigos"),
        (
            "row-play",
            Route::Instances,
            |a| {
                a.ctl.model.borrow_mut().grid = false;
                a.ctl.refresh();
                settle();
            },
            "survival-amigos",
        ),
        ("hero-play-btn", Route::Home, |_| {}, "survival-amigos"),
        ("mini-play", Route::Home, |_| {}, "vanilla-puro"),
        ("pill-stop", Route::Content, |_| {}, "survival-amigos"),
    ];
    for (boton, route, preparar, id) in sitios {
        let a = app(route);
        preparar(&a);
        a.poner(id, Phase::Running);
        assert_eq!(a.boton(boton), parar("Parar", true), "{boton}");
        a.rec.take();

        let nombre = a.ctl.instance_item(id).unwrap().name;
        a.pulsar(boton);
        assert!(a.pregunta(), "{boton}: no pregunta");
        assert!(a.hay("confirm-stop"), "{boton}");
        assert_eq!(a.ui.global::<StopState>().get_name(), nombre);
        click_y_settle(&boton_del_dialogo(&a.ui, "Cancelar"));
        assert!(!a.pregunta(), "{boton}: Cancelar no cierra");
        assert!(
            a.rec.take().is_empty(),
            "{boton}: sin aceptar no se pide nada"
        );
        assert_eq!(a.boton(boton), parar("Parar", true), "{boton}");

        a.pulsar(boton);
        click_y_settle(&boton_del_dialogo(&a.ui, "Parar"));
        assert!(!a.pregunta(), "{boton}");
        assert_eq!(a.rec.take(), [format!("stop {id}")], "{boton}");
        assert_eq!(a.boton(boton), parar("Parando…", false), "{boton}");
        // What depends on the phase stays locked meanwhile.
        assert_eq!(a.ctl.model.borrow().phase(id), Phase::Running);
        // Neither the button (off: on a card the click reaches the card) nor a late accept
        // asks the core again.
        by_id(&a.ui, boton)[0].invoke_accessible_default_action();
        a.ctl.ask_stop(id);
        a.ctl.accept_stop();
        settle();
        assert!(!a.pregunta(), "{boton}: ya se pidió");
        assert!(a.rec.take().is_empty(), "{boton}: ya se pidió");

        a.ctl.stop_done(id, Err(StopFailure::StillOpen));
        settle();
        a.avisa("stopFailed", &nombre, true);
        assert_eq!(
            a.boton(boton),
            parar("Parar", true),
            "{boton}: se puede repetir"
        );
        a.pulsar(boton);
        click_y_settle(&boton_del_dialogo(&a.ui, "Parar"));
        assert_eq!(a.rec.take(), [format!("stop {id}")], "{boton}: segunda vez");
        a.ui.hide().unwrap();
    }
}

fn el_doble_clic_no_cierra_la_pregunta() {
    let a = app(Route::Instances);
    a.poner("survival-amigos", Phase::Running);
    let b = by_id(&a.ui, "card-play")[0].clone();
    click(&b);
    click(&b);
    assert!(a.pregunta(), "el segundo clic cae en el velo");
    esc(&a.ui);
    assert!(a.pregunta(), "recién abierta tampoco la cierra Esc");
    settle();
    esc(&a.ui);
    settle();
    assert!(!a.pregunta(), "pasado un momento Esc cierra");
    // And so does a click on the scrim, each time it opens.
    click(&b);
    click(&b);
    assert!(a.pregunta(), "la segunda vez también");
    settle();
    clic_en(&a, 300.0, 700.0);
    settle();
    assert!(!a.pregunta());
    assert!(a.rec.take().is_empty());
    a.ui.hide().unwrap();
}

fn clic_en(a: &App, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for e in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        a.ui.window().dispatch_event(e);
    }
}

/// Left, top, right and bottom.
fn caja(e: &ElementHandle) -> [f32; 4] {
    let (p, s) = (e.absolute_position(), e.size());
    [p.x, p.y, p.x + s.width, p.y + s.height]
}

/// In a wide and low window, with two editions, a card has its Parar where the dialog puts its
/// buttons (1506 × 720 logical: the UI is at its smallest scale, 0.8).
fn el_doble_clic_no_contesta_la_pregunta() {
    let a = vacia(Route::Instances);
    a.ui.window()
        .set_size(slint::LogicalSize::new(1205.0, 576.0));
    let mut l: Vec<_> = (0..10)
        .map(|i| {
            let mut r = fixtures::sample_instances()[0].clone();
            r.id = format!("i{i}");
            r
        })
        .collect();
    l[9].edition = "bedrock".into();
    let ids: Vec<_> = l.iter().map(|r| r.id.clone()).collect();
    a.ctl.set_instances(l);
    for id in &ids {
        a.ctl.set_phase(id, Phase::Running);
    }
    settle();
    a.rec.take();
    let tarjetas: Vec<_> = by_id(&a.ui, "card-play").iter().map(caja).collect();
    // Parar last: it leaves that card stopping.
    for texto in ["Cancelar", "Parar"] {
        click_y_settle(&by_id(&a.ui, "card-play")[0]);
        let b = caja(&boton_del_dialogo(&a.ui, texto));
        esc(&a.ui);
        settle();
        assert!(!a.pregunta());
        // What a card's Parar and the button of the dialog share.
        let [x0, y0, x1, y1] = tarjetas
            .iter()
            .map(|t| {
                [
                    t[0].max(b[0]),
                    t[1].max(b[1]),
                    t[2].min(b[2]),
                    t[3].min(b[3]),
                ]
            })
            .find(|c| c[2] - c[0] > 2.0 && c[3] - c[1] > 2.0)
            .unwrap_or_else(|| panic!("ninguna tarjeta bajo «{texto}» {b:?}: {tarjetas:?}"));
        let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        clic_en(&a, x, y);
        clic_en(&a, x, y);
        assert!(a.pregunta(), "{texto}: el segundo clic no la contesta");
        assert!(a.rec.take().is_empty(), "{texto}");
        settle();
        assert!(a.pregunta(), "{texto}");
        clic_en(&a, x, y);
        settle();
        assert!(!a.pregunta(), "{texto}: pasado un momento sí");
        assert_eq!(a.rec.take().len(), usize::from(texto == "Parar"));
    }
    a.ui.hide().unwrap();
}

/// Two games whose names only differ at the end: the question shows both whole.
fn la_pregunta_ensena_el_nombre_entero() {
    let a = vacia(Route::Instances);
    let mut l = fixtures::sample_instances();
    l[0].name = "Survival con amigos temporada 3".into();
    let id = l[0].id.clone();
    a.ctl.set_instances(l);
    a.poner(&id, Phase::Running);
    a.ctl.ask_stop(&id);
    settle();
    let t = &by_id(&a.ui, "txt-dialog-title")[0];
    assert_eq!(
        t.accessible_label().as_deref(),
        Some("¿Parar «Survival con amigos temporada 3»?")
    );
    assert_eq!(t.size().height, 52.0, "en dos líneas, sin cortar");
    a.ui.hide().unwrap();
}

fn intro_abre_pero_no_acepta() {
    let a = app(Route::Instances);
    a.poner("survival-amigos", Phase::Running);
    let llego = (0..40).any(|_| {
        tab(&a.ui);
        focused(&a.ui).is_some_and(|f| f.id == "card-play")
    });
    assert!(llego, "Tab no llega a Parar");
    enter(&a.ui);
    assert!(a.pregunta());
    enter(&a.ui);
    settle();
    enter(&a.ui);
    assert!(a.pregunta() && a.rec.take().is_empty(), "Intro no acepta");
    // Tab goes to Cancelar and then to Parar, which does.
    tab(&a.ui);
    tab(&a.ui);
    enter(&a.ui);
    assert_eq!(a.rec.take(), ["stop survival-amigos"]);
    a.ui.hide().unwrap();
}

fn la_partida_que_acaba_cierra_la_pregunta() {
    let a = app(Route::Instances);
    a.ctl.restore_game("survival-amigos", 7);
    settle();
    a.pulsar("card-play");
    assert!(a.pregunta());
    a.ctl.on_event(&Event::GameExited {
        game_id: 7,
        instance_id: "survival-amigos".into(),
        code: Some(0),
        seconds_played: 60,
    });
    settle();
    assert!(!a.pregunta());
    // The next game is already open: accepting the old question must not close it.
    a.ctl.restore_game("survival-amigos", 8);
    a.ui.global::<StopState>().invoke_accept();
    assert!(a.rec.take().is_empty());
    assert!(!a.ctl.model.borrow().launches.stopping("survival-amigos"));

    // Stopping and closed: Play again, without a failure.
    a.pulsar("card-play");
    click_y_settle(&boton_del_dialogo(&a.ui, "Parar"));
    a.ctl.stop_done("survival-amigos", Ok(true));
    settle();
    assert_eq!(
        a.boton("card-play"),
        parar("Parando…", false),
        "falta que se cierre"
    );
    a.ctl.on_event(&Event::GameExited {
        game_id: 8,
        instance_id: "survival-amigos".into(),
        code: None,
        seconds_played: 60,
    });
    settle();
    assert_eq!(a.boton("card-play"), parar("Jugar", true));
    assert!(!a.ctl.launch_failure("survival-amigos").present);
    assert!(a.hay("activity-idle"));

    // It saw no game to close: Stop comes back, without a notice.
    a.ctl.restore_game("survival-amigos", 9);
    a.ui.set_toast_shown(false);
    a.ctl.ask_stop("survival-amigos");
    a.ctl.accept_stop();
    a.ctl.stop_done("survival-amigos", Ok(false));
    settle();
    assert_eq!(a.boton("card-play"), parar("Parar", true));
    assert!(!a.ui.get_toast_shown());

    // Doctor is using it.
    a.ctl.accept_stop();
    a.ctl.stop_done("survival-amigos", Err(StopFailure::Bisect));
    let nombre = a.ctl.instance_item("survival-amigos").unwrap().name;
    a.avisa("stopBisect", &nombre, true);
    a.ui.hide().unwrap();
}

fn sin_proceso_no_hay_parar() {
    let a = app(Route::Instances);
    for phase in [
        Phase::Preparing,
        Phase::Downloading { done: 3, total: 9 },
        Phase::Starting,
    ] {
        a.poner("survival-amigos", phase);
        assert!(a.hay("pill") && a.hay("pill-open"), "{phase:?}");
        assert!(!a.hay("pill-stop") && !a.hay("pill-logs"), "{phase:?}");
        assert!(!a.boton("card-play").1, "{phase:?}");
        a.ctl.ask_stop("survival-amigos");
        settle();
        assert!(!a.pregunta(), "{phase:?}");
    }
    a.ui.hide().unwrap();
}

fn varias_a_la_vez() {
    let a = app(Route::Instances);
    a.poner("create-aeronautica", Phase::Running);
    assert_eq!(a.ui.get_activity().others, 0);
    a.poner("vanilla-puro", Phase::Running);
    let act = a.ui.get_activity();
    // The first in "recents" order.
    assert_eq!((act.instance_id.as_str(), act.others), ("vanilla-puro", 1));
    a.pulsar("pill-stop");
    click_y_settle(&boton_del_dialogo(&a.ui, "Parar"));
    assert_eq!(a.rec.take(), ["stop vanilla-puro"], "la que nombra");
    assert_eq!(a.boton("pill-stop"), parar("Parando…", false));
    let etiquetas: Vec<_> = by_id(&a.ui, "card-play")
        .iter()
        .map(|b| b.accessible_label().unwrap_or_default().to_string())
        .collect();
    assert_eq!(etiquetas[..3], ["Jugar", "Parando…", "Parar"]);

    // One that failed is not running; a busy one goes first and hides Stop.
    a.poner("survival-amigos", Phase::Error);
    assert_eq!(a.ui.get_activity().others, 1);
    a.poner("survival-amigos", Phase::Preparing);
    let act = a.ui.get_activity();
    assert_eq!(
        (act.instance_id.as_str(), act.others),
        ("survival-amigos", 2)
    );
    assert!(!act.stopping && !a.hay("pill-stop"));
    a.ui.hide().unwrap();
}

/// A Bedrock and a Horizon at once in the mixed library: each Stop asks about its own game,
/// and only the BedrockOnLinux one warns that it may close without saving.
fn dos_ediciones_a_la_vez() {
    let a = vacia(Route::Instances);
    a.ctl.set_instances(comun::mixta());
    let (bedrock, horizon) = ("survival-amigos", "skyblock-tecnico");
    a.poner(bedrock, Phase::Running);
    a.poner(horizon, Phase::Running);
    a.rec.take();
    let etiquetas = |id: &str| -> Vec<String> {
        by_id(&a.ui, id)
            .iter()
            .map(|b| b.accessible_label().unwrap_or_default().to_string())
            .collect()
    };
    let st = a.ui.global::<StopState>();
    let pregunta = |boton: &ElementHandle, id: &str, nombre: &str, aviso: &str| {
        click_y_settle(boton);
        assert_eq!((st.get_id(), st.get_name()), (id.into(), nombre.into()));
        comun::by_label(&a.ui, &i18n::text("es", aviso));
        click_y_settle(&boton_del_dialogo(&a.ui, "Cancelar"));
    };
    for (boton, route, grid) in [
        ("card-play", Route::Instances, true),
        ("row-play", Route::Instances, false),
        ("mini-play", Route::Home, true),
    ] {
        a.ctl.model.borrow_mut().grid = grid;
        a.ctl.refresh();
        a.ui.set_route(route);
        settle();
        let k: Vec<_> = (0..)
            .zip(etiquetas(boton))
            .filter_map(|(k, e)| (e == "Parar").then_some(k))
            .collect();
        let b = by_id(&a.ui, boton);
        // At home the first one is in the big card.
        let primero = match boton {
            "mini-play" => by_id(&a.ui, "hero-play-btn")[0].clone(),
            _ => b[k[0]].clone(),
        };
        pregunta(&primero, bedrock, "Survival con amigos", "stopBodyBedrock");
        let otro = &b[*k.last().unwrap()];
        pregunta(otro, horizon, "Skyblock técnico", "stopBody");
    }
    assert!(a.rec.take().is_empty());
    let otro = by_id(&a.ui, "mini-play")
        .into_iter()
        .find(|b| b.accessible_label().as_deref() == Some("Parar"))
        .unwrap();
    click_y_settle(&otro);
    click_y_settle(&boton_del_dialogo(&a.ui, "Parar"));
    assert_eq!(a.rec.take(), [format!("stop {horizon}")]);
    a.ui.set_route(Route::Instances);
    settle();
    assert_eq!(
        etiquetas("card-play"),
        ["Parar", "Jugar", "Jugar", "Parando…", "Jugar"]
    );
    a.ui.hide().unwrap();
}

fn la_barra_dice_lo_que_sabe() {
    // While the list loads, or if it failed, it says nothing.
    let a = vacia(Route::Instances);
    assert!(!a.hay("activity-idle") && !a.hay("pill"), "cargando");
    a.ctl.set_failed("x".into(), "y".into());
    settle();
    assert!(!a.hay("activity-idle"), "no se pudo leer");
    a.ctl.set_instances(vec![]);
    settle();
    assert!(
        a.hay("activity-idle"),
        "sin instancias no hay nada en marcha"
    );

    // Nor while it downloads something that shows its own progress.
    let a = app(Route::Instances);
    type Pone = fn(&App, bool);
    let descargas: [Pone; 3] = [
        |a, si| {
            let fase = [ModpackPhase::Form, ModpackPhase::Installing][usize::from(si)];
            a.ui.global::<ContentState>().set_modpack_phase(fase)
        },
        |a, si| {
            let fase = [UpdatePhase::Available, UpdatePhase::Installing][usize::from(si)];
            a.ui.global::<Notices>().set_update_phase(fase)
        },
        |a, si| a.ui.global::<SettingsState>().set_java_installing(si),
    ];
    for (k, poner) in descargas.into_iter().enumerate() {
        poner(&a, true);
        settle();
        assert!(!a.hay("activity-idle"), "descarga {k}");
        poner(&a, false);
        settle();
        assert!(a.hay("activity-idle"), "descarga {k}");
    }

    // Opened by an app that Shard cannot follow.
    let partida = |pid| GameInfo {
        game_id: 4,
        instance_id: "vanilla-puro".into(),
        pid,
        started_at: 0,
    };
    a.ctl.play("vanilla-puro");
    a.ctl.launched("vanilla-puro", &partida(Some(1)));
    assert!(!a.ui.get_toast_shown(), "con proceso Shard la sigue");
    a.ctl.on_event(&Event::GameExited {
        game_id: 4,
        instance_id: "vanilla-puro".into(),
        code: Some(0),
        seconds_played: 0,
    });
    a.ctl.launched("vanilla-puro", &partida(None));
    settle();
    a.avisa("launchOutside", "Vanilla puro", false);
    assert_eq!(a.ctl.model.borrow().phase("vanilla-puro"), Phase::Idle);
    assert!(a.hay("activity-idle") && !a.hay("pill-stop"));

    // The name opens the instance; Registros, its logs.
    a.poner("create-aeronautica", Phase::Running);
    let st = a.ui.global::<InstanceState>();
    a.pulsar("pill-logs");
    assert_eq!(st.get_id(), "create-aeronautica");
    assert_eq!(st.get_tab(), InstanceTab::Logs);
    a.detail.close();
    settle();
    a.pulsar("pill-open");
    assert_eq!(st.get_id(), "create-aeronautica");
    a.detail.close();

    // A very long name leaves room for the buttons, in the smallest window.
    let mut l = fixtures::sample_instances();
    l[0].name = "Una instancia con un nombre larguísimo que no cabe en la barra".into();
    let id = l[0].id.clone();
    a.ctl.set_instances(l);
    a.poner(&id, Phase::Running);
    a.ui.window()
        .set_size(slint::LogicalSize::new(960.0, 600.0));
    settle();
    let caja = |id: &str| {
        let e = by_id(&a.ui, id)[0].clone();
        let (p, s) = (e.absolute_position(), e.size());
        (p.x, p.x + s.width)
    };
    let (pill, open) = (caja("pill"), caja("pill-open"));
    assert!(open.1 - open.0 <= 420.0, "el nombre se corta: {open:?}");
    let minimizar = comun::by_label(&a.ui, "Minimizar").absolute_position().x;
    assert!(pill.1 <= minimizar, "{pill:?} llega a {minimizar}");
    assert!(caja("pill-stop").0 >= open.1 && caja("pill-logs").1 <= pill.1 + 0.5);
    a.ui.hide().unwrap();
}

/// «¿Cerrar Shard?» over the question: the keyboard is of the one on top and goes back to the one
/// below, and a game that ends there does not take it away.
fn cerrar_shard_encima_de_la_pregunta() {
    let a = app(Route::Instances);
    a.ctl.restore_game("survival-amigos", 7);
    settle();
    a.pulsar("card-play");
    a.ui.set_close_dialog_open(true);
    settle();
    assert_eq!(by_id(&a.ui, "dialog").len(), 2);
    esc(&a.ui);
    settle();
    assert!(!a.ui.get_close_dialog_open() && a.pregunta(), "una por Esc");
    // From its start, as when it opened: Cancelar, Parar.
    tab(&a.ui);
    assert_eq!(focused(&a.ui).unwrap().nombre(), "Cancelar");
    esc(&a.ui);
    settle();
    assert!(!a.pregunta() && a.rec.take().is_empty());

    a.pulsar("card-play");
    a.ui.set_close_dialog_open(true);
    settle();
    a.ctl.on_event(&Event::GameExited {
        game_id: 7,
        instance_id: "survival-amigos".into(),
        code: Some(0),
        seconds_played: 60,
    });
    settle();
    assert!(
        a.ui.get_close_dialog_open(),
        "la de cerrar no depende de la partida"
    );
    assert_eq!(by_id(&a.ui, "dialog").len(), 1, "la pregunta se fue");
    esc(&a.ui);
    settle();
    assert!(!a.pregunta(), "la de cerrar sigue con el teclado");
    a.ui.hide().unwrap();
}

/// A modpack installs in the background while a game runs: the title bar has the game, the strip
/// has the modpack, and neither changes what the other says or asks.
fn con_un_modpack_en_segundo_plano() {
    let a = app(Route::Instances);
    let content = Content::new(&a.ui, a.ctl.clone(), Box::new(a.rec.clone()));
    content.open_modpack(Some("https://x.net/fo.mrpack".into()), "Fo");
    settle();
    let instalar = by_id(&a.ui, "filled").last().unwrap().clone();
    click_y_settle(&instalar);
    a.pulsar("modpack-background");
    a.rec.take();
    let aviso = a.ui.global::<Notices>();
    assert_eq!(aviso.get_modpack(), ModpackNotice::Installing);
    assert!(!a.hay("activity-idle") && !a.hay("pill"), "algo se instala");

    a.poner("survival-amigos", Phase::Running);
    assert_eq!(
        a.ui.get_activity().others,
        0,
        "el modpack no es una partida"
    );
    a.ui.window()
        .set_size(slint::LogicalSize::new(960.0, 600.0));
    settle();
    let [_, _, _, barra] = caja(&by_id(&a.ui, "pill")[0]);
    let [_, franja, _, fin] = caja(&by_id(&a.ui, "modpack-banner")[0]);
    let w = a.ui.window();
    let alto = w.size().to_logical(w.scale_factor()).height;
    let sitio = [barra, franja, fin].map(f32::round);
    assert_eq!(sitio, [44.0, alto - 52.0, alto].map(f32::round));

    // Closing Shard warns about the modpack, that it would lose; the question, about the game.
    let de_cerrar = i18n::text("es", "closeDialogModpack").replace("{name}", "Fo");
    let dice = |texto: &str| {
        ElementHandle::find_by_accessible_label(&a.ui, texto)
            .next()
            .is_some()
    };
    a.pulsar("pill-stop");
    assert!(dice(&i18n::text("es", "stopBody")) && !dice(&de_cerrar));
    // Its progress and its end leave the question as it is.
    content.set_modpack_progress(3, 9);
    settle();
    assert!(a.hay("confirm-stop"));
    a.ui.set_close_dialog_open(true);
    settle();
    assert!(dice(&de_cerrar));
    esc(&a.ui);
    settle();
    let done = ModpackDone {
        instance: fixtures::sample_instances()[1].clone(),
        files_total: 9,
        files_downloaded: 9,
        warnings: vec![],
    };
    content.modpack_done(1, Ok(done));
    settle();
    assert_eq!(aviso.get_modpack(), ModpackNotice::Ready);
    assert!(a.hay("confirm-stop") && a.rec.take().is_empty());
    click_y_settle(&boton_del_dialogo(&a.ui, "Parar"));
    assert_eq!(a.rec.take(), ["stop survival-amigos"]);
    assert_eq!(a.boton("pill-stop"), parar("Parando…", false));
    assert_eq!(aviso.get_modpack(), ModpackNotice::Ready);
    a.poner("survival-amigos", Phase::Idle);
    assert!(a.hay("activity-idle") && a.hay("modpack-banner"));
    a.ui.hide().unwrap();
}

#[test]
fn parar_una_partida() {
    comun::plataforma();
    desde_cada_sitio();
    el_doble_clic_no_cierra_la_pregunta();
    el_doble_clic_no_contesta_la_pregunta();
    la_pregunta_ensena_el_nombre_entero();
    intro_abre_pero_no_acepta();
    la_partida_que_acaba_cierra_la_pregunta();
    sin_proceso_no_hay_parar();
    varias_a_la_vez();
    dos_ediciones_a_la_vez();
    la_barra_dice_lo_que_sabe();
    cerrar_shard_encima_de_la_pregunta();
    con_un_modpack_en_segundo_plano();
}
