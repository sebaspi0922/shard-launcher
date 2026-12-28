//! Interaction tests of Content and Servers (phase 4): real clicks and keyboard on the UI;
//! what is requested from the core is recorded (`fixtures::Recorder`) and the test delivers
//! the results to the controllers, as `content_backend` and `servers::CoreServers` would.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::{
    all_by_label as by_label, by_id, click_y_settle as click, key, settle, teclado, type_text,
};

use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use lcore::settings::CloseBehavior;
use shard_ui::accounts::Accounts;
use shard_ui::content::{Content, Filters, InstallRequest, ModpackDone, Outcome, Page};
use shard_ui::controller::Controller;
use shard_ui::curseforge::Keys;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Record;
use shard_ui::servers::Servers;
use shard_ui::window::{Shell, quit_from_tray};
use shard_ui::{
    AccountsState, BackupsState, BedrockContentState, ContentState, CurseforgeKey, FriendsState,
    HomeState, InstanceState, MainWindow, ModpackNotice, ModpackPhase, Notices, Route,
    ScreenshotsState, SelectMenu, SelectOption, ServersState, ShotItem, Tips,
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    content: Rc<Content>,
    keys: Rc<Keys>,
    acc: Rc<Accounts>,
    servers: Rc<Servers>,
    rec: Recorder,
}

fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    let keys = Keys::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let servers = Servers::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    {
        let (c, s) = (content.clone(), servers.clone());
        ctl.on_refresh(move |_| {
            c.refresh();
            s.refresh();
        });
        let c = content.clone();
        keys.on_change(move |has| c.key_state(has));
    }
    keys.state(true);
    ui.show().unwrap();
    settle();
    rec.take();
    App {
        ui,
        ctl,
        content,
        keys,
        acc,
        servers,
        rec,
    }
}

/// The accessible labels of the elements with that id.
fn labels(ui: &MainWindow, id: &str) -> Vec<String> {
    by_id(ui, id)
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect()
}

fn toast(ui: &MainWindow) -> String {
    ui.get_toast_message().to_string()
}

fn fail() -> Failure {
    Failure {
        kind: "network".into(),
        cause: None,
        message: "Sin conexión".into(),
        detail: "network: x".into(),
    }
}

/// Opens Content and answers the first search with the sample data.
fn open_content(a: &App) {
    a.ui.set_route(Route::Content);
    a.ui.invoke_route_changed(Route::Content);
    settle();
    answer(a);
}

/// Answers the search in progress (FakeBridge).
fn answer(a: &App) {
    let s = a.content.search_state();
    a.content.page(
        s.generation(),
        Ok(fixtures::search_page(
            &s.filters,
            0,
            shard_ui::content::PAGE,
        )),
    );
    settle();
}

/// Explore on that kind, with its results.
fn on_kind(a: &App, kind: &str) {
    click(&by_label(&a.ui, kind)[0]);
    answer(a);
    a.rec.take();
}

fn searches(rec: &Recorder) -> Vec<String> {
    rec.take()
        .into_iter()
        .filter(|x| x.starts_with("search "))
        .collect()
}

fn busqueda_filtros_y_texto() {
    let a = app("es");
    a.ui.set_route(Route::Content);
    settle();
    let asked = a.rec.take();
    assert!(asked.contains(&"releases".to_owned()), "{asked:?}");
    assert!(
        asked.contains(&"search modrinth mod «» 0 g1".to_owned()),
        "{asked:?}"
    );
    answer(&a);
    assert_eq!(by_id(&a.ui, "card").len(), 6);
    assert_eq!(
        by_id(&a.ui, "txt-results")[0].accessible_label().unwrap(),
        "6 resultados"
    );

    // Another type: it searches right away, and the old response does not overwrite the new one.
    let old = a.content.search_state().generation();
    click(&by_label(&a.ui, "Shaders")[0]);
    assert_eq!(searches(&a.rec), ["search modrinth shader «» 0 g2"]);
    a.content.page(
        old,
        Ok(Page {
            items: fixtures::sample_projects(),
            total: 10,
        }),
    );
    settle();
    assert_eq!(
        by_id(&a.ui, "card").len(),
        0,
        "respuesta de una búsqueda vieja"
    );
    answer(&a);
    assert_eq!(by_id(&a.ui, "card").len(), 1);

    // Text: it waits for typing to stop and searches only once.
    click(&by_label(&a.ui, "Mods")[0]);
    a.rec.take();
    answer(&a);
    click(&by_id(&a.ui, "search")[0]);
    for ch in "sod".chars() {
        let t: slint::SharedString = ch.to_string().into();
        a.ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        a.ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
        i_slint_backend_testing::testing_backend::mock_elapsed_time(100);
    }
    assert!(searches(&a.rec).is_empty(), "todavía no");
    settle();
    let s = searches(&a.rec);
    assert_eq!(s.len(), 1, "{s:?}");
    assert!(s[0].starts_with("search modrinth mod «sod» 0"), "{s:?}");
    answer(&a);
    assert_eq!(by_id(&a.ui, "card").len(), 1);

    // Order and error with retry.
    a.content.set_filters(
        Filters {
            text: String::new(),
            ..a.content.filters()
        },
        false,
    );
    a.rec.take();
    let g = a.content.search_state().generation();
    a.content.page(g, Err(fail()));
    settle();
    assert_eq!(by_id(&a.ui, "error").len(), 1);
    click(&by_id(&a.ui, "retry")[0]);
    assert_eq!(searches(&a.rec).len(), 1);
    answer(&a);
    assert_eq!(by_id(&a.ui, "card").len(), 6);
}

/// Without results the page offers the way out: the user's version and loader first, then the
/// text. With a target the filters are its instance's: there is nothing to remove.
fn sin_resultados_ofrece_salida() {
    let a = app("es");
    open_content(&a);
    a.rec.take();
    // The search in progress brings nothing.
    let nothing = || {
        a.content.page(
            a.content.search_state().generation(),
            Ok(Page {
                items: vec![],
                total: 0,
            }),
        );
        settle();
    };
    let filter = |mc: Option<&str>, loader: Option<&str>| {
        a.content.set_filters(
            Filters {
                mc: mc.map(Into::into),
                loader: loader.map(Into::into),
                ..a.content.filters()
            },
            false,
        );
        nothing();
        a.rec.take();
    };
    let st = a.ui.global::<ContentState>();
    // Nothing typed and nothing to remove: there is no button.
    click(&by_label(&a.ui, "Shaders")[0]);
    nothing();
    assert_eq!(labels(&a.ui, "empty"), ["Sin resultados"]);
    assert!(by_id(&a.ui, "empty-action").is_empty());
    click(&by_label(&a.ui, "Mods")[0]);

    filter(Some("1.8.9"), Some("quilt"));
    assert!(st.get_has_filters());
    assert_eq!(labels(&a.ui, "empty-action"), ["Quitar filtros"]);
    // Nothing was typed: it does not ask for other words.
    let help = "Quita algún filtro para ampliar la búsqueda.";
    assert_eq!(by_label(&a.ui, help).len(), 1);
    let before = a.content.filters();
    click(&by_id(&a.ui, "empty-action")[0]);
    assert_eq!(searches(&a.rec).len(), 1);
    let f = a.content.filters();
    assert_eq!((f.mc, f.loader), (None, None));
    assert_eq!((f.kind, f.source), (before.kind, before.source));
    assert!(!st.get_has_filters());

    // The button leaves the cursor in the search box.
    nothing();
    type_text(&a.ui, "zzz");
    assert_eq!(a.content.filters().text, "zzz");
    nothing();
    assert_eq!(labels(&a.ui, "empty"), ["Nada coincide con «zzz»"]);
    assert_eq!(labels(&a.ui, "empty-action"), ["Borrar búsqueda"]);
    click(&by_id(&a.ui, "empty-action")[0]);
    assert_eq!(st.get_text(), "");
    assert_eq!(a.content.filters().text, "");

    // A loader chosen in its menu: the button shows «Cualquiera» again, and it can be chosen
    // once more.
    for _ in 0..2 {
        click(&by_id(&a.ui, "filter")[1]);
        let options = by_id(&a.ui, "select-option");
        let is_fabric = |e: &&ElementHandle| e.accessible_label().as_deref() == Some("Fabric");
        click(options.iter().find(is_fabric).expect("Fabric"));
        assert_eq!(a.content.filters().loader.as_deref(), Some("fabric"));
        nothing();
        click(&by_id(&a.ui, "empty-action")[0]);
        assert_eq!(a.content.filters().loader, None);
        let button = by_id(&a.ui, "filter").remove(1);
        assert_eq!(button.accessible_value().as_deref(), Some(""));
    }

    // From an instance.
    a.content.open_for("survival-amigos", Some("mod"), None);
    nothing();
    filter(Some("1.20.1"), Some("quilt"));
    assert_eq!(version_y_loader(&a), ("1.21.4".into(), "fabric".into()));
    assert!(!st.get_has_filters());
    assert_eq!(labels(&a.ui, "empty"), ["Sin resultados"]);
    assert!(by_id(&a.ui, "empty-action").is_empty());
}

fn mas_resultados_al_bajar() {
    let a = app("es");
    open_content(&a);
    a.rec.take();
    // 30 in total: when nearing the end it requests from 20.
    let g = a.content.search_state().generation();
    a.content.set_filters(
        Filters {
            text: "x".into(),
            ..a.content.filters()
        },
        false,
    );
    let g2 = a.content.search_state().generation();
    assert!(g2 > g);
    let page = |ids: std::ops::Range<usize>| Page {
        items: ids
            .map(|i| {
                let mut p = fixtures::sample_projects()[0].clone();
                p.id = format!("p{i}");
                p.icon_url = None;
                p
            })
            .collect(),
        total: 30,
    };
    a.rec.take();
    a.content.page(g2, Ok(page(0..20)));
    settle();
    a.ui.global::<ContentState>().invoke_scrolled(100.0);
    assert_eq!(
        searches(&a.rec),
        [format!("search modrinth mod «x» 20 g{g2}")]
    );
    // Only one request at a time.
    a.ui.global::<ContentState>().invoke_scrolled(50.0);
    assert!(searches(&a.rec).is_empty());

    // The second page fails: scrolling further does not retry by itself, but the footer's
    // «Reintentar» (retry-more) requests that same page again and keeps what was seen.
    a.content.page(g2, Err(fail()));
    settle();
    a.ui.global::<ContentState>().invoke_scrolled(50.0);
    assert!(
        searches(&a.rec).is_empty(),
        "con error no pide más al bajar"
    );
    assert!(a.ui.global::<ContentState>().get_has_error());
    a.ui.global::<ContentState>().invoke_retry_more();
    assert_eq!(
        searches(&a.rec),
        [format!("search modrinth mod «x» 20 g{g2}")]
    );
    assert!(a.ui.global::<ContentState>().get_loading());
    assert!(!a.ui.global::<ContentState>().get_has_error());
    assert_eq!(a.content.search_state().items.len(), 20);

    // How many there are is said at the end of the list, once they are all in it.
    let bottom = || {
        let position = LogicalPosition::new(640.0, 600.0);
        let w = a.ui.window();
        w.dispatch_event(WindowEvent::PointerMoved { position });
        w.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y: -9000.0,
        });
        settle();
        by_id(&a.ui, "txt-results").len()
    };
    assert_eq!(bottom(), 0, "there is more on its way");
    a.content.page(g2, Ok(page(20..30)));
    settle();
    assert_eq!(bottom(), 1);
    assert_eq!(labels(&a.ui, "txt-results"), ["30 resultados"]);
}

/// In a large window a page can be shorter than the list: there is nothing to scroll, so the
/// next one is requested without it.
fn mas_resultados_si_la_pagina_no_llena_la_lista() {
    let a = app("es");
    let page = |from: usize| Page {
        items: (from..from + 20)
            .map(|i| {
                let mut p = fixtures::sample_projects()[0].clone();
                p.id = format!("p{i}");
                p.icon_url = None;
                p
            })
            .collect(),
        total: 200,
    };
    let size = |w: u32, h: u32| {
        a.ui.window().set_size(slint::PhysicalSize::new(w, h));
        settle();
    };
    // Almost a whole 4K screen: with the interface at 1.5, seven rows of three.
    size(3840, 2000);
    a.ui.set_route(Route::Content);
    a.ui.invoke_route_changed(Route::Content);
    settle();
    a.rec.take();
    let g = a.content.search_state().generation();
    a.content.page(g, Ok(page(0)));
    settle();
    // Looking for the cards builds the list, as painting does.
    assert_eq!(by_id(&a.ui, "card").len(), 20);
    assert_eq!(
        searches(&a.rec),
        [format!("search modrinth mod «» 20 g{g}")]
    );
    // With the second there is enough to scroll.
    a.content.page(g, Ok(page(20)));
    settle();
    assert_eq!(a.content.search_state().items.len(), 40);
    assert!(searches(&a.rec).is_empty());

    // Where the page does not fit, only scrolling asks; if the window grows until it fits, the
    // next one is requested.
    size(2560, 800);
    a.content.set_filters(
        Filters {
            text: "x".into(),
            ..a.content.filters()
        },
        false,
    );
    settle();
    assert!(by_id(&a.ui, "card").is_empty());
    a.rec.take();
    let g = a.content.search_state().generation();
    a.content.page(g, Ok(page(0)));
    settle();
    assert!(!by_id(&a.ui, "card").is_empty());
    assert!(searches(&a.rec).is_empty());
    size(3840, 2000);
    assert_eq!(
        searches(&a.rec),
        [format!("search modrinth mod «x» 20 g{g}")]
    );
}

fn ficha_e_instalacion() {
    let a = app("es");
    open_content(&a);
    a.rec.take();
    // Without a destination, «Instalar» opens the detail with the first instance.
    click(&by_id(&a.ui, "card-play")[0]);
    assert!(a.content.sheet_open());
    let asked = a.rec.take();
    assert!(
        asked
            .iter()
            .any(|x| x.starts_with("versions sodium Some(\"1.21.4\") Some(\"fabric\")")),
        "{asked:?}"
    );
    assert!(
        asked.contains(&"installed survival-amigos".to_owned()),
        "{asked:?}"
    );
    a.content
        .installed_loaded("survival-amigos", fixtures::sample_installed());
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(fixtures::sample_versions(
            "sodium",
            Some("1.21.4"),
            Some("fabric"),
        )),
    );
    settle();
    assert_eq!(by_id(&a.ui, "version").len(), 4);
    // The installed one (recognized by its file) says so instead of offering to install it,
    // and the main button names what it changes to.
    let label = |id: &str| -> Vec<String> {
        by_id(&a.ui, id)
            .iter()
            .map(|e| e.accessible_label().unwrap().to_string())
            .collect()
    };
    assert_eq!(label("txt-version-installed"), ["Instalada"]);
    assert_eq!(by_id(&a.ui, "version-play").len(), 3);
    assert_eq!(label("latest-play"), ["Actualizar a 0.6.14"]);
    assert!(label("txt-installed").is_empty());

    // Installed the latest: nothing to press. Something that is not in the list: it is said.
    let installed = |version: &str| {
        let mut list = fixtures::sample_installed();
        for x in &mut list {
            if x.project_id.as_deref() == Some("sodium") {
                x.version_number = Some(version.into());
                x.file = "sodium.jar".into();
            }
        }
        a.content.installed_loaded("survival-amigos", list);
        settle();
    };
    installed("0.6.14");
    assert_eq!(label("txt-up-to-date"), ["Al día"]);
    assert!(label("latest-play").is_empty());
    installed("0.5.0");
    assert_eq!(label("latest-play"), ["Cambiar a 0.6.14"]);
    assert_eq!(by_id(&a.ui, "version-play").len(), 4);
    assert_eq!(
        label("txt-installed"),
        ["Ya está instalado en esta instancia (0.5.0)."]
    );
    // Installed as another kind (a datapack in a world): the core would skip it, so it is said
    // and nothing is offered.
    let mut list = fixtures::sample_installed();
    for x in &mut list {
        x.kind = "datapack".into();
    }
    a.content.installed_loaded("survival-amigos", list);
    settle();
    assert_eq!(label("txt-installed").len(), 1);
    assert!(label("latest-play").is_empty());
    let play = by_id(&a.ui, "version-play");
    assert_eq!(play.len(), 4);
    assert!(play.iter().all(|b| b.accessible_enabled() == Some(false)));
    installed("0.6.13");
    assert_eq!(by_id(&a.ui, "version-play").len(), 3);

    // A specific version: it replaces the installed one; meanwhile, another cannot be.
    click(&by_id(&a.ui, "version-play")[1]);
    assert_eq!(
        a.rec.take(),
        ["install survival-amigos sodium Some(\"sodium-v2\") None replaces mod/sodium.jar"]
    );
    click(&by_id(&a.ui, "latest-play")[0]);
    assert!(a.rec.take().is_empty());
    let req = shard_ui::content::InstallRequest {
        edition: lcore::instance::Edition::Java,
        instance_id: "survival-amigos".into(),
        source: "modrinth".into(),
        project: "sodium".into(),
        project_title: "Sodium".into(),
        version: Some("sodium-v2".into()),
        replaces: None,
        world: None,
    };
    a.content.install_done(
        &req,
        Ok(Outcome {
            new_dependencies: 1,
            ..Default::default()
        }),
    );
    settle();
    assert_eq!(
        toast(&a.ui),
        "Sodium instalado en Survival con amigos con 1 dependencia"
    );
    assert!(!a.content.sheet_open(), "la ficha se cierra al instalar");
    assert_eq!(a.rec.take(), ["installed survival-amigos"]);

    // Opening the detail asks again for what is installed: it may have been removed since. The
    // main button installs exactly the version it names.
    click(&by_id(&a.ui, "card")[0]);
    let asked = a.rec.take();
    assert!(
        asked.contains(&"installed survival-amigos".to_owned()),
        "{asked:?}"
    );
    settle();
    assert!(
        label("latest-play").is_empty(),
        "without the list, what to offer over an installed one is not known"
    );
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(fixtures::sample_versions(
            "sodium",
            Some("1.21.4"),
            Some("fabric"),
        )),
    );
    settle();
    click(&by_id(&a.ui, "latest-play")[0]);
    assert_eq!(
        a.rec.take(),
        ["install survival-amigos sodium Some(\"sodium-v0\") None replaces mod/sodium.jar"]
    );
    a.ui.global::<ContentState>().invoke_sheet_close();
    settle();

    // Another instance in the detail: versions of that one.
    click(&by_id(&a.ui, "card")[1]);
    a.rec.take();
    a.ui.global::<ContentState>()
        .invoke_sheet_pick_instance("create-aeronautica".into());
    settle();
    let asked = a.rec.take();
    assert!(
        asked
            .iter()
            .any(|x| x.starts_with("versions lithium Some(\"1.20.1\") Some(\"forge\")")),
        "{asked:?}"
    );
    // Install error: red notice and the detail stays open.
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(fixtures::sample_versions(
            "lithium",
            Some("1.20.1"),
            Some("forge"),
        )),
    );
    settle();
    click(&by_id(&a.ui, "latest-play")[0]);
    assert_eq!(
        a.rec.take(),
        ["install create-aeronautica lithium None None"]
    );
    let req = shard_ui::content::InstallRequest {
        edition: lcore::instance::Edition::Java,
        instance_id: "create-aeronautica".into(),
        source: "modrinth".into(),
        project: "lithium".into(),
        project_title: "Lithium".into(),
        version: None,
        replaces: None,
        world: None,
    };
    a.content.install_done(&req, Err(fail()));
    settle();
    assert!(a.ui.get_toast_error());
    assert!(a.content.sheet_open());
    click(&by_id(&a.ui, "sheet-close")[0]);
    assert!(!a.content.sheet_open());
}

fn ficha_con_la_instancia_de_inicio_y_respuesta_en_camino() {
    let a = app("es");
    // La ficha empieza en la instancia elegida en Inicio, no en la primera.
    a.ui.global::<HomeState>()
        .invoke_select("vanilla-puro".into());
    open_content(&a);
    click(&by_label(&a.ui, "Paquetes de recursos")[0]);
    answer(&a);
    a.rec.take();
    click(&by_id(&a.ui, "card")[0]);
    assert_eq!(
        a.ui.global::<ContentState>().get_sheet_instance(),
        "vanilla-puro"
    );
    let asked = a.rec.take();
    assert!(
        asked
            .iter()
            .any(|x| x.starts_with("versions fresh-animations Some(\"1.21.4\") None")),
        "{asked:?}"
    );
    // Another instance with the same filters while the response arrives: it is not requested
    // again and the response on its way is still valid.
    let seq = a.content.versions_seq();
    a.ui.global::<ContentState>()
        .invoke_sheet_pick_instance("survival-amigos".into());
    settle();
    assert!(!a.rec.take().iter().any(|x| x.starts_with("versions ")));
    a.content.versions_loaded(
        seq,
        Ok(fixtures::sample_versions(
            "fresh-animations",
            Some("1.21.4"),
            None,
        )),
    );
    settle();
    assert_eq!(by_id(&a.ui, "version").len(), 4);

    // Closing with a query on the way and opening another detail without instances: the old
    // response does not reach the new one, which also does not stay loading.
    click(&by_id(&a.ui, "sheet-close")[0]);
    click(&by_id(&a.ui, "card")[0]);
    let seq = a.content.versions_seq();
    click(&by_id(&a.ui, "sheet-close")[0]);
    a.ctl.set_instances(Vec::new());
    click(&by_id(&a.ui, "card")[0]);
    a.content.versions_loaded(
        seq,
        Ok(fixtures::sample_versions(
            "fresh-animations",
            Some("1.21.4"),
            None,
        )),
    );
    settle();
    assert!(by_id(&a.ui, "version").is_empty());
    assert_eq!(
        a.ui.global::<ContentState>().get_sheet_state(),
        shard_ui::LoadState::Ready
    );
}

/// A Vanilla instance does not load mods: the sheet of one offers nothing to install in it.
fn a_mod_is_not_offered_to_a_vanilla_instance() {
    let a = app("en");
    a.ui.global::<HomeState>()
        .invoke_select("vanilla-puro".into());
    open_content(&a);
    a.rec.take();
    click(&by_id(&a.ui, "card")[0]);
    let st = a.ui.global::<ContentState>();
    assert_ne!(st.get_sheet_instance(), "vanilla-puro");
    // If the versions are asked for, the core answers with the ones of that Minecraft.
    if a.rec
        .take()
        .iter()
        .any(|x| x.starts_with("versions sodium "))
    {
        a.content.versions_loaded(
            a.content.versions_seq(),
            Ok(fixtures::sample_versions(
                "sodium",
                Some("1.21.4"),
                Some("fabric"),
            )),
        );
        settle();
    }
    for id in ["version-play", "latest-play"] {
        if let Some(button) = by_id(&a.ui, id).first() {
            click(button);
        }
        assert_eq!(installs(&a.rec), [""; 0], "{id}");
    }
}

fn destino_desde_una_instancia() {
    let a = app("es");
    a.content.open_for("survival-amigos", Some("mod"), None);
    settle();
    assert_eq!(a.ui.get_route(), Route::Content);
    let f = a.content.filters();
    assert_eq!(
        (f.mc.as_deref(), f.loader.as_deref()),
        (Some("1.21.4"), Some("fabric"))
    );
    a.content
        .installed_loaded("survival-amigos", fixtures::sample_installed());
    answer(&a);
    assert_eq!(by_id(&a.ui, "target").len(), 1);
    // Sodium is already there: it says so instead of a button.
    let items = a.ui.global::<ContentState>().get_items();
    assert!(items.row_data(0).unwrap().installed);
    assert!(!items.row_data(3).unwrap().installed);
    a.rec.take();
    // With a destination, «Instalar» installs the newest compatible one right away.
    let plays = by_id(&a.ui, "card-play");
    // Installed or not, a card has the same height and its data line in the same place.
    let cards = by_id(&a.ui, "card");
    let metas = by_id(&a.ui, "txt-card-meta");
    assert!(cards.iter().all(|c| c.size().height == 120.0));
    let line = |i: usize| metas[i].absolute_position().y - cards[i].absolute_position().y;
    assert_eq!(line(0), line(3));
    assert_eq!(plays.len(), cards.len());
    assert_eq!(plays[0].accessible_label().unwrap(), "Instalado");
    assert_ne!(
        plays[0].accessible_role(),
        Some(i_slint_backend_testing::AccessibleRole::Button)
    );
    assert_eq!(
        plays[3].accessible_label().unwrap(),
        "Instalar en Survival con amigos"
    );
    let width = plays[3].size().width;
    click(&plays[3]);
    assert_eq!(
        a.rec.take(),
        ["install survival-amigos entityculling None None"]
    );
    assert!(!a.content.sheet_open());
    // While it installs it cannot be pressed, and nothing moves.
    let busy = &by_id(&a.ui, "card-play")[3];
    assert_eq!(busy.accessible_enabled(), Some(false));
    assert_eq!(busy.size().width, width);
    // The arrow goes back to the instance.
    assert_eq!(
        labels(&a.ui, "back-to-instance"),
        ["Volver a Survival con amigos"]
    );
    click(&by_id(&a.ui, "back-to-instance")[0]);
    assert_eq!(a.rec.take(), ["open-instance survival-amigos"]);
    // «Sin instancia»: version and loader come back, at «Cualquiera».
    assert_eq!(by_id(&a.ui, "filter").len(), 1);
    elegir_destino(&a, "Sin instancia");
    assert!(a.content.target().is_none());
    assert!(by_id(&a.ui, "target").is_empty());
    assert!(by_id(&a.ui, "back-to-instance").is_empty());
    assert_eq!(by_id(&a.ui, "filter").len(), 3);
    assert_eq!(searches(&a.rec).len(), 1);
    assert_eq!(version_y_loader(&a), (String::new(), String::new()));
}

/// Version and loader of the search; "" = any.
fn version_y_loader(a: &App) -> (String, String) {
    let f = a.content.filters();
    (f.mc.unwrap_or_default(), f.loader.unwrap_or_default())
}

/// Picks in the open menu the option with that text.
fn elegir(a: &App, name: &str) {
    let options = by_id(&a.ui, "select-option");
    let option = options
        .iter()
        .find(|e| e.accessible_label().as_deref() == Some(name));
    click(option.unwrap_or_else(|| panic!("«{name}» is not in the menu")));
}

/// Picks an instance in «Instalar en».
fn elegir_destino(a: &App, name: &str) {
    click(&by_id(&a.ui, "target")[0]);
    elegir(a, name);
}

/// The sample instances with a change in one.
fn con(id: &str, change: impl Fn(&mut Record)) -> Vec<Record> {
    let mut list = fixtures::sample_instances();
    change(list.iter_mut().find(|r| r.id == id).unwrap());
    list
}

/// The sample instances without one.
fn sin(id: &str) -> Vec<Record> {
    let mut list = fixtures::sample_instances();
    list.retain(|r| r.id != id);
    list
}

/// Explore to add mods to Survival, with its results.
fn anadir_a_survival() -> App {
    let a = app("es");
    a.content.open_for("survival-amigos", Some("mod"), None);
    answer(&a);
    a.rec.take();
    a
}

/// What was asked to install since the last time.
fn installs(rec: &Recorder) -> Vec<String> {
    rec.take()
        .into_iter()
        .filter(|x| x.starts_with("install "))
        .collect()
}

/// The install of the newest version of a project.
fn pedido(instance: &str, project: &str, title: &str) -> InstallRequest {
    InstallRequest {
        edition: lcore::instance::Edition::Java,
        instance_id: instance.into(),
        source: "modrinth".into(),
        project: project.into(),
        project_title: title.into(),
        version: None,
        replaces: None,
        world: None,
    }
}

/// That install ended well.
fn instalado(a: &App, instance: &str, project: &str, title: &str) {
    a.content
        .install_done(&pedido(instance, project, title), Ok(Outcome::default()));
    settle();
}

/// The target is set before the list has its instance: the filters arrive with it.
fn el_destino_fija_los_filtros_al_llegar_la_lista() {
    let a = app("es");
    a.ctl.set_instances(vec![]);
    a.content.open_for("survival-amigos", Some("mod"), None);
    settle();
    assert!(by_id(&a.ui, "target").is_empty());
    a.rec.take();
    a.ctl.set_instances(fixtures::sample_instances());
    settle();
    assert_eq!(version_y_loader(&a), ("1.21.4".into(), "fabric".into()));
    assert_eq!(searches(&a.rec).len(), 1);
    let button = by_id(&a.ui, "target").remove(0);
    assert_eq!(
        button.accessible_value().as_deref(),
        Some("Survival con amigos")
    );
    // The same list again changes nothing, with the search still on its way.
    a.ctl.set_instances(fixtures::sample_instances());
    settle();
    assert!(searches(&a.rec).is_empty());
}

/// The search follows the instance: its version changes, or it is left without a mod loader.
fn el_destino_cambia_de_version() {
    let a = anadir_a_survival();
    a.ctl
        .set_instances(con("survival-amigos", |r| r.mc = "1.21.5".into()));
    settle();
    assert_eq!(version_y_loader(&a), ("1.21.5".into(), "fabric".into()));
    assert_eq!(searches(&a.rec).len(), 1);
    answer(&a);
    assert_eq!(
        labels(&a.ui, "kind-pill"),
        ["Mods", "Paquetes de recursos", "Shaders", "Datapacks"]
    );

    a.rec.take();
    a.ctl
        .set_instances(con("survival-amigos", |r| r.loader = "vanilla".into()));
    settle();
    assert_eq!(a.content.filters().kind, "resourcepack");
    assert_eq!(version_y_loader(&a), ("1.21.4".into(), String::new()));
    assert_eq!(searches(&a.rec).len(), 1);
    assert_eq!(
        labels(&a.ui, "kind-pill"),
        ["Paquetes de recursos", "Shaders", "Datapacks"]
    );
}

/// The instance is deleted with Explore open: nothing is installed in it any more.
fn el_destino_desaparece() {
    let a = anadir_a_survival();
    a.ctl.set_instances(sin("survival-amigos"));
    settle();
    assert_eq!(a.content.target(), None);
    assert_eq!(
        toast(&a.ui),
        "Survival con amigos ya no está en tus instancias. Buscas sin instancia."
    );
    assert!(a.ui.get_toast_error(), "it is not something that went well");
    assert_eq!(by_id(&a.ui, "filter").len(), 3);
    assert_eq!(version_y_loader(&a), (String::new(), String::new()));
    answer(&a);
    a.rec.take();
    click(&by_id(&a.ui, "card-play")[3]);
    assert!(a.content.sheet_open());
    assert!(installs(&a.rec).is_empty());

    // One that has never been in the list may still arrive: it stays, and meanwhile nothing goes
    // to it.
    let a = app("es");
    a.ctl.set_instances(sin("survival-amigos"));
    a.content.open_for("survival-amigos", Some("mod"), None);
    answer(&a);
    a.ctl.set_instances(sin("survival-amigos"));
    settle();
    assert!(a.content.target().is_some());
    assert_eq!(toast(&a.ui), "");
    a.rec.take();
    click(&by_id(&a.ui, "card-play")[3]);
    assert!(a.content.sheet_open());
    assert_eq!(a.ui.global::<ContentState>().get_sheet_instance(), "");
    assert!(installs(&a.rec).is_empty());
}

/// The instance chosen in an open sheet is deleted: nothing of it stays in the sheet.
fn la_instancia_de_la_ficha_desaparece() {
    let a = anadir_a_survival();
    a.content.open_sheet("sodium");
    let con_datos = |instance: &str, mc: &str, loader: &str, offer: &str| {
        let world = ("mundo".to_owned(), "Mundo".to_owned());
        a.content
            .installed_loaded(instance, fixtures::sample_installed());
        a.content.worlds_loaded(instance, vec![world]);
        a.content.versions_loaded(
            a.content.versions_seq(),
            Ok(fixtures::sample_versions("sodium", Some(mc), Some(loader))),
        );
        settle();
        assert_eq!(by_id(&a.ui, "version").len(), 4);
        assert_eq!(labels(&a.ui, "latest-play"), [offer]);
        assert!(a.ui.global::<ContentState>().get_sheet_has_worlds());
    };
    let vacia = || {
        let st = a.ui.global::<ContentState>();
        assert!(a.content.sheet_open());
        assert_eq!(st.get_sheet_instance(), "");
        assert!(!st.get_sheet_has_worlds());
        assert!(by_id(&a.ui, "version").is_empty());
        assert!(by_id(&a.ui, "txt-installed").is_empty());
        assert_eq!(
            labels(&a.ui, "txt-no-versions"),
            ["Elige una instancia para ver las versiones compatibles."]
        );
        let latest = by_id(&a.ui, "latest-play").remove(0);
        assert_eq!(latest.accessible_enabled(), Some(false));
    };
    // The target's.
    con_datos("survival-amigos", "1.21.4", "fabric", "Actualizar a 0.6.14");
    a.ctl.set_instances(sin("survival-amigos"));
    settle();
    vacia();
    // One picked in the sheet, without a target.
    a.ui.global::<ContentState>()
        .invoke_sheet_pick_instance("create-aeronautica".into());
    con_datos("create-aeronautica", "1.20.1", "forge", "Cambiar a 0.6.14");
    assert_eq!(by_id(&a.ui, "txt-installed").len(), 1);
    a.ctl.set_instances(sin("create-aeronautica"));
    settle();
    vacia();
}

/// The versions of the sheet are the ones of its instance as it is now, the target or not: a
/// row installs that exact file.
fn la_ficha_sigue_a_su_instancia() {
    for con_destino in [false, true] {
        let a = app("es");
        if con_destino {
            a.content.open_for("create-aeronautica", Some("mod"), None);
            answer(&a);
        } else {
            open_content(&a);
        }
        a.content.open_sheet("sodium");
        a.ui.global::<ContentState>()
            .invoke_sheet_pick_instance("survival-amigos".into());
        a.content.versions_loaded(
            a.content.versions_seq(),
            Ok(fixtures::sample_versions(
                "sodium",
                Some("1.21.4"),
                Some("fabric"),
            )),
        );
        settle();
        assert_eq!(by_id(&a.ui, "version-play").len(), 4);
        a.rec.take();
        let versions = || {
            let mut asked = a.rec.take();
            asked.retain(|x| x.starts_with("versions "));
            asked
        };
        // The same list: nothing to ask.
        a.ctl.set_instances(fixtures::sample_instances());
        settle();
        assert_eq!(versions(), [""; 0]);

        a.ctl
            .set_instances(con("survival-amigos", |r| r.mc = "1.21.5".into()));
        settle();
        let asked = versions();
        assert_eq!(asked.len(), 1, "{asked:?}");
        let expected = "versions sodium Some(\"1.21.5\") Some(\"fabric\") ";
        assert!(asked[0].starts_with(expected), "{asked:?}");
        assert!(by_id(&a.ui, "version-play").is_empty());
        let st = a.ui.global::<ContentState>();
        assert_eq!(st.get_sheet_instance(), "survival-amigos");
    }
}

/// Another instance in «Instalar en»: from then on everything is for that one, and what was on
/// its way still says where it went.
fn cambiar_de_destino() {
    let a = anadir_a_survival();
    let busy = |i: usize| {
        let items = a.ui.global::<ContentState>().get_items();
        items.row_data(i).unwrap().busy
    };
    click(&by_id(&a.ui, "card-play")[3]);
    assert_eq!(
        installs(&a.rec),
        ["install survival-amigos entityculling None None"]
    );
    assert!(busy(3));
    elegir_destino(&a, "Create: Aeronáutica");
    assert_eq!(version_y_loader(&a), ("1.20.1".into(), "forge".into()));
    answer(&a);
    assert!(!busy(3), "that wait is of the other instance");
    a.rec.take();
    let play = by_id(&a.ui, "card-play").remove(3);
    assert_eq!(
        play.accessible_label().unwrap(),
        "Instalar en Create: Aeronáutica"
    );
    click(&play);
    assert_eq!(
        installs(&a.rec),
        ["install create-aeronautica entityculling None None"]
    );
    instalado(&a, "survival-amigos", "entityculling", "Entity Culling");
    assert_eq!(
        toast(&a.ui),
        "Entity Culling instalado en Survival con amigos"
    );
    assert!(busy(3), "the one of Create goes on");
    // One that fails also says what was left out, and of which instance.
    let request = pedido("survival-amigos", "lithium", "Lithium");
    a.content.install_done(&request, Err(fail()));
    settle();
    assert!(a.ui.get_toast_error());
    assert_eq!(
        toast(&a.ui),
        "No se pudo instalar Lithium en Survival con amigos. Sin conexión"
    );
    assert!(busy(3));
    instalado(&a, "create-aeronautica", "entityculling", "Entity Culling");
    assert!(!busy(3));
    a.rec.take();
    click(&by_id(&a.ui, "back-to-instance")[0]);
    assert_eq!(a.rec.take(), ["open-instance create-aeronautica"]);

    // The sheet waits for its own install, not for the one of the same project in Survival.
    a.content.open_sheet("sodium");
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(fixtures::sample_versions(
            "sodium",
            Some("1.20.1"),
            Some("forge"),
        )),
    );
    settle();
    click(&by_id(&a.ui, "latest-play")[0]);
    assert_eq!(
        installs(&a.rec),
        ["install create-aeronautica sodium None None"]
    );
    let waiting = || {
        let st = a.ui.global::<ContentState>();
        a.content.sheet_open() && st.get_sheet_latest_busy()
    };
    instalado(&a, "survival-amigos", "sodium", "Sodium");
    assert!(waiting());
    instalado(&a, "create-aeronautica", "sodium", "Sodium");
    assert!(!a.content.sheet_open());

    // Only the instances that take what is being searched.
    click(&by_id(&a.ui, "target")[0]);
    assert_eq!(
        labels(&a.ui, "select-option"),
        [
            "Sin instancia",
            "Survival con amigos",
            "Create: Aeronáutica",
            "Skyblock técnico",
            "Pruebas de shaders"
        ]
    );
    key(&a.ui, Key::Escape.into());
    settle();
    click(&by_label(&a.ui, "Paquetes de recursos")[0]);
    elegir_destino(&a, "Vanilla puro");
    assert_eq!(a.content.filters().kind, "resourcepack");
    assert_eq!(version_y_loader(&a), ("1.21.4".into(), String::new()));
}

/// The menu of the widest button: a long name is cut before the ✓, which stays inside.
fn el_menu_del_destino_con_un_nombre_largo() {
    let a = anadir_a_survival();
    let long = "Una instancia con un nombre que no cabe en el botón ni en su menú";
    a.ctl
        .set_instances(con("survival-amigos", |r| r.name = long.into()));
    settle();
    click(&by_id(&a.ui, "target")[0]);
    let end = |e: &ElementHandle| e.absolute_position().x + e.size().width;
    let menu = end(&by_id(&a.ui, "select-menu")[0]);
    let options = by_id(&a.ui, "select-option");
    assert_eq!(options.len(), 5);
    for option in options {
        assert!(end(&option) <= menu - 6.0, "{} of {menu}", end(&option));
    }
}

/// By keyboard, «Sin instancia» takes its own button away: the focus goes to the search box.
fn sin_instancia_deja_el_foco_en_buscar() {
    let a = anadir_a_survival();
    teclado::tab_hasta(&a.ui, 40, |f| f.id == "target").expect("Tab reaches «Instalar en»");
    teclado::enter(&a.ui);
    teclado::pulsar(&a.ui, &[], Key::Home);
    teclado::enter(&a.ui);
    assert_eq!(a.content.target(), None);
    type_text(&a.ui, "sod");
    assert_eq!(a.content.filters().text, "sod");
}

/// At the usual size the name has the room before the version: two instances with a long name
/// are told apart.
fn el_nombre_del_destino_antes_que_su_version() {
    let name = "Survival de los martes con los amigos 2";
    let a = anadir_a_survival();
    a.ctl
        .set_instances(con("survival-amigos", |r| r.name = name.into()));
    settle();
    let text = by_id(&a.ui, "target")[0]
        .query_descendants()
        .match_accessible_role(i_slint_backend_testing::AccessibleRole::Text)
        .match_accessible_label(name)
        .find_first()
        .expect("name of the target");
    // 268 px is the whole name.
    assert!(text.size().width >= 267.0, "{}", text.size().width);
}

/// The versions of the filter that did not arrive are asked for again when coming back.
fn versions_that_failed_are_asked_again() {
    let a = app("es");
    open_content(&a);
    let come_back = || {
        a.rec.take();
        a.ui.set_route(Route::Home);
        settle();
        a.ui.set_route(Route::Content);
        settle();
        a.rec.take().contains(&"releases".to_owned())
    };
    assert!(!come_back(), "they are on their way");
    a.content.releases_failed();
    assert!(come_back());
    a.content.releases_loaded(vec!["1.21.4".into()]);
    assert!(!come_back());
}

/// A dropdown says what Rust has, also after a pick in it.
fn los_controles_dicen_lo_que_se_busca() {
    let a = app("es");
    a.content
        .releases_loaded(vec!["1.21.4".into(), "1.8.9".into()]);
    open_content(&a);
    let value = |id: &str| by_id(&a.ui, id)[0].accessible_value().unwrap().to_string();
    // To a screen reader too: the name of the control and the text of the option, not its id.
    assert_eq!(
        labels(&a.ui, "filter"),
        ["Versión", "Loader", "Ordenar por"]
    );
    assert_eq!(
        by_id(&a.ui, "filter")[2].accessible_value().unwrap(),
        "Relevancia"
    );
    click(&by_id(&a.ui, "filter")[0]);
    elegir(&a, "1.8.9");
    assert_eq!(value("filter"), "1.8.9");
    a.content.page(
        a.content.search_state().generation(),
        Ok(Page {
            items: vec![],
            total: 0,
        }),
    );
    settle();
    click(&by_id(&a.ui, "empty-action")[0]);
    assert_eq!(a.content.filters().mc, None);
    assert_eq!(value("filter"), "");

    // Two instances with a world folder of the same name: the world picked for one is not picked
    // for the other.
    click(&by_label(&a.ui, "Datapacks")[0]);
    answer(&a);
    a.rec.take();
    click(&by_id(&a.ui, "card-play")[0]);
    // The mod that the same project may have is not asked for.
    let asked = a.rec.take();
    let datapack = |x: &String| x.starts_with("versions ") && x.contains("Some(\"datapack\")");
    assert!(asked.iter().any(datapack), "{asked:?}");
    for id in ["survival-amigos", "create-aeronautica"] {
        a.content
            .worlds_loaded(id, vec![("Mundo".into(), "Mundo nuevo".into())]);
    }
    settle();
    assert_eq!(labels(&a.ui, "sheet-select"), ["Instalar en"]);
    assert_eq!(labels(&a.ui, "world-select"), ["Mundo"]);
    click(&by_id(&a.ui, "world-select")[0]);
    elegir(&a, "Mundo nuevo");
    assert_eq!(value("world-select"), "Mundo");
    click(&by_id(&a.ui, "sheet-select")[0]);
    elegir(&a, "Create: Aeronáutica");
    assert_eq!(value("sheet-select"), "create-aeronautica");
    assert_eq!(value("world-select"), "");
}

/// The options of a dropdown go away with the first click: the second one of a double click does not
/// open what was behind.
fn a_double_click_on_an_option_presses_nothing_behind() {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    open_content(&a);
    let cards: Vec<_> = by_id(&a.ui, "card").iter().map(comun::edges).collect();
    click(by_id(&a.ui, "filter").last().unwrap());
    let point = by_id(&a.ui, "select-option")
        .iter()
        .map(comun::edges)
        .find_map(|o| cards.iter().find_map(|c| comun::shared_point(o, *c)))
        .expect("an option over a card");
    comun::click_at(&a.ui, point);
    // The filter asks for the list again, and the cards are back before the second click.
    let s = a.content.search_state();
    a.content.page(
        s.generation(),
        Ok(fixtures::search_page(
            &s.filters,
            0,
            shard_ui::content::PAGE,
        )),
    );
    i_slint_backend_testing::testing_backend::mock_elapsed_time(300);
    comun::click_at(&a.ui, point);
    settle();
    assert!(by_id(&a.ui, "select-option").is_empty());
    assert!(
        !a.content.sheet_open(),
        "the second click opened the project that was behind"
    );
}

/// In the smallest window «Instalar en» is whole, whatever the name of the instance measures,
/// and nothing covers anything.
fn explorar_en_960() {
    let long = "Una instancia con un nombre que no cabe en una ventana pequeña";
    for lang in ["es", "en"] {
        let a = app(lang);
        a.content.open_for("survival-amigos", Some("mod"), None);
        answer(&a);
        let sf = a.ui.window().scale_factor();
        a.ui.window().dispatch_event(WindowEvent::Resized {
            size: slint::LogicalSize::new(768.0 / sf, 480.0 / sf),
        });
        settle();
        let width = 768.0 / a.ui.window().scale_factor();
        assert!((width - 960.0).abs() < 0.5, "logical width {width}");
        // Left edge and right edge.
        let span = |id: &str| {
            let e = &by_id(&a.ui, id)[0];
            let x = e.absolute_position().x;
            (x, x + e.size().width)
        };
        let prefix = || {
            let text = shard_ui::i18n::text(lang, "installIn");
            let words = by_id(&a.ui, "target")[0]
                .query_descendants()
                .match_accessible_role(i_slint_backend_testing::AccessibleRole::Text)
                .match_accessible_label(text)
                .find_first();
            words.expect("«Instalar en»").size().width
        };
        let whole = prefix();
        a.ctl
            .set_instances(con("survival-amigos", |r| r.name = long.into()));
        settle();
        assert!((prefix() - whole).abs() < 0.5, "{lang}: {}", prefix());
        let (search, target, order) = (span("search"), span("target"), span("filter"));
        assert!(search.1 - search.0 >= 200.0, "{lang}: {search:?}");
        assert!(search.1 <= target.0, "{lang}: {search:?} {target:?}");
        assert!(target.1 <= order.0, "{lang}: {target:?} {order:?}");
        assert!(order.1 <= width - 32.0 + 0.5, "{lang}: {order:?}");
        // The glyph of the arrow, 20 px, is in the middle of its button.
        let (back, title) = (span("back-to-instance"), span("txt-title"));
        assert!((back.0 + back.1) / 2.0 + 10.0 < title.0, "{lang}: {back:?}");
        assert!(title.1 <= span("source").0, "{lang}: {title:?}");

        // «Importar» is short here, and is still called by its whole name.
        elegir_destino(&a, &shard_ui::i18n::text(lang, "contentNoInstance"));
        click(&by_label(&a.ui, "Modpacks")[0]);
        let pills = by_id(&a.ui, "kind-pill");
        assert_eq!(pills.len(), 5);
        let end = pills[4].absolute_position().x + pills[4].size().width;
        assert!(end <= span("import").0, "{lang}: {end}");
        assert!(span("import").1 <= width - 32.0 + 0.5, "{lang}");
        assert_eq!(
            labels(&a.ui, "import"),
            [shard_ui::i18n::text(lang, "modpackImport")]
        );
    }
}

fn curseforge_solo_con_clave() {
    let a = app("es");
    open_content(&a);
    // `app()` starts with a key: there is a selector and CurseForge searches.
    assert_eq!(by_id(&a.ui, "source").len(), 1);
    a.rec.take();
    click(&by_label(&a.ui, "CurseForge")[0]);
    assert_eq!(searches(&a.rec), ["search curseforge mod «» 0 g2"]);
    // The key is removed: nothing of CurseForge is left and Modrinth is searched.
    a.keys.cleared(Ok(()));
    settle();
    assert!(by_label(&a.ui, "CurseForge").is_empty());
    assert!(by_id(&a.ui, "source").is_empty());
    assert_eq!(a.content.filters().source, "modrinth");
    assert_eq!(searches(&a.rec), ["search modrinth mod «» 0 g3"]);
    answer(&a);
    // Without a key, even asking for it from code, CurseForge is not searched.
    a.content.set_filters(
        Filters {
            source: "curseforge".into(),
            ..a.content.filters()
        },
        false,
    );
    assert_eq!(a.content.filters().source, "modrinth");
    assert!(searches(&a.rec).is_empty());
    // The key is saved from Settings › Integraciones; without restarting, the selector appears
    // and CurseForge searches.
    a.ui.global::<CurseforgeKey>().invoke_open_dialog();
    settle();
    type_text(&a.ui, "  abc123  ");
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert_eq!(a.rec.take(), ["set-key (6 caracteres)"]);
    a.keys.saved(Ok(()));
    settle();
    assert_eq!(toast(&a.ui), "Clave guardada");
    assert_eq!(by_id(&a.ui, "source").len(), 1);
    click(&by_label(&a.ui, "CurseForge")[0]);
    assert_eq!(a.content.filters().source, "curseforge");
    assert_eq!(searches(&a.rec).len(), 1);
    a.keys.saved(Err(fail()));
    assert!(a.ui.get_toast_error());
}

/// The keyring may be locked: the key that was pasted is still there to try again.
fn a_key_that_was_not_saved_stays_in_its_dialog() {
    let a = app("es");
    a.ui.global::<CurseforgeKey>().invoke_open_dialog();
    settle();
    type_text(&a.ui, "abc123");
    let save = |a: &App| click(&by_id(&a.ui, "filled").last().unwrap().clone());
    a.rec.take();
    save(&a);
    assert_eq!(a.rec.take(), ["set-key (6 caracteres)"]);
    a.keys.saved(Err(fail()));
    settle();
    assert!(
        a.ui.global::<CurseforgeKey>().get_dialog_open(),
        "the dialog went away with the key"
    );
    // Without typing it again.
    save(&a);
    assert_eq!(a.rec.take(), ["set-key (6 caracteres)"]);
    a.keys.saved(Ok(()));
    settle();
    assert!(!a.ui.global::<CurseforgeKey>().get_dialog_open());
}

/// «¿Cerrar Shard?» goes above the dialog of the key: when it is cancelled, the keyboard goes
/// back to the key.
fn the_key_dialog_waits_under_the_close_question() {
    let a = app("es");
    a.ui.global::<CurseforgeKey>().invoke_open_dialog();
    settle();
    type_text(&a.ui, "abc");
    a.ui.set_close_dialog_open(true);
    settle();
    teclado::esc(&a.ui);
    assert!(!a.ui.get_close_dialog_open());
    assert!(a.ui.global::<CurseforgeKey>().get_dialog_open());
    teclado::esc(&a.ui);
    assert!(
        !a.ui.global::<CurseforgeKey>().get_dialog_open(),
        "the keyboard does not go back to the key"
    );
}

/// The keyring may ask to unlock it while the key turns out to be the wrong one: its dialog is
/// cancelled and another key goes in the next one.
fn a_late_answer_does_not_close_the_next_key_dialog() {
    let a = app("es");
    let open = || a.ui.global::<CurseforgeKey>().get_dialog_open();
    let press = |id: &str| click(&by_id(&a.ui, id).last().unwrap().clone());
    let write = |key: &str| {
        a.ui.global::<CurseforgeKey>().invoke_open_dialog();
        settle();
        type_text(&a.ui, key);
    };
    write("wrong1");
    a.rec.take();
    press("filled");
    assert_eq!(a.rec.take(), ["set-key (6 caracteres)"]);
    // What is written while it saves would be lost when it ends.
    let field = by_id(&a.ui, "field").last().unwrap().clone();
    let before = field.accessible_value();
    type_text(&a.ui, "x");
    assert_eq!(field.accessible_value(), before);
    press("cancel");
    assert!(!open());

    // The answer arrives while the next one is being written.
    write("right-key");
    a.keys.saved(Ok(()));
    settle();
    assert!(open(), "the next dialog went away with its key");
    press("filled");
    assert_eq!(a.rec.take(), ["set-key (9 caracteres)"]);
    press("cancel");

    // Or after it was saved: it is sent then, so that the last key is the one that stays.
    write("the-last-key");
    press("filled");
    assert!(a.rec.take().is_empty());
    a.keys.saved(Err(fail()));
    settle();
    assert!(open());
    assert_eq!(a.rec.take(), ["set-key (12 caracteres)"]);
    a.keys.saved(Ok(()));
    settle();
    assert!(!open());
}

/// A key that waits for the keyring is not sent if its dialog was closed meanwhile.
fn a_key_that_waits_is_taken_back_by_closing_its_dialog() {
    let a = app("es");
    let press = |id: &str| click(&by_id(&a.ui, id).last().unwrap().clone());
    let write = |key: &str| {
        a.ui.global::<CurseforgeKey>().invoke_open_dialog();
        settle();
        type_text(&a.ui, key);
        press("filled");
    };
    write("wrong1");
    press("cancel");
    a.rec.take();
    write("wrong22");
    press("cancel");
    a.keys.saved(Err(fail()));
    settle();
    assert!(
        a.rec.take().is_empty(),
        "the key of a closed dialog is saved"
    );
    // Nor the previous one when another dialog is open.
    write("wrong1");
    press("cancel");
    write("wrong22");
    press("cancel");
    a.ui.global::<CurseforgeKey>().invoke_open_dialog();
    settle();
    a.rec.take();
    a.keys.saved(Err(fail()));
    settle();
    assert!(
        a.rec.take().is_empty(),
        "the key of a closed dialog is saved"
    );
    // The keyring is free again.
    type_text(&a.ui, "right-key");
    press("filled");
    assert_eq!(a.rec.take(), ["set-key (9 caracteres)"]);
}

fn modpacks() {
    let a = app("es");
    open_content(&a);
    assert!(by_id(&a.ui, "import").is_empty(), "only with Modpacks");
    on_kind(&a, "Modpacks");
    click(&by_id(&a.ui, "import")[0]);
    assert!(a.ui.global::<ContentState>().get_modpack_open());
    // Without a file or URL it cannot be installed.
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "modpack-file")[0]);
    assert_eq!(a.rec.take(), ["pick-modpack"]);
    a.content.modpack_picked(Some("/tmp/pack.mrpack".into()));
    settle();
    click(&by_label(&a.ui, "URL")[0]);
    click(&by_id(&a.ui, "modpack-url")[0]);
    type_text(&a.ui, "https://x.net/p.mrpack");
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert_eq!(a.rec.take(), ["modpack https://x.net/p.mrpack None a1"]);
    assert_eq!(
        a.ui.global::<ContentState>().get_modpack_phase(),
        ModpackPhase::Installing
    );
    // While installing the dialog can go and come back; the install does not notice.
    click(&by_id(&a.ui, "modpack-background")[0]);
    assert!(!a.ui.global::<ContentState>().get_modpack_open());
    assert_eq!(
        a.ui.global::<ContentState>().get_modpack_phase(),
        ModpackPhase::Installing
    );
    assert_eq!(by_id(&a.ui, "modpack-banner").len(), 1);
    click(&by_id(&a.ui, "modpack-show")[0]);
    assert!(a.ui.global::<ContentState>().get_modpack_open());
    assert!(by_id(&a.ui, "modpack-banner").is_empty());
    a.content.on_event(&lcore::events::Event::Progress {
        task_id: 1,
        owner: None,
        stage: "modpack".into(),
        done: 5,
        total: 10,
        unit: lcore::events::ProgressUnit::Files,
    });
    assert_eq!(a.ui.global::<ContentState>().get_modpack_progress(), 0.5);
    // A result from an old attempt is ignored.
    a.content.modpack_done(0, Err(fail()));
    assert_eq!(
        a.ui.global::<ContentState>().get_modpack_phase(),
        ModpackPhase::Installing
    );
    let inst = fixtures::sample_instances()[0].clone();
    a.content.modpack_done(
        1,
        Ok(ModpackDone {
            instance: inst,
            files_total: 10,
            files_downloaded: 10,
            warnings: vec![lcore::notice::pack_file_no_hash("a.jar")],
        }),
    );
    settle();
    assert_eq!(
        a.ui.global::<ContentState>().get_modpack_phase(),
        ModpackPhase::Done
    );
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert!(!a.ui.global::<ContentState>().get_modpack_open());
    assert_eq!(a.rec.take(), ["open-instance survival-amigos"]);

    // Error: it is shown and can be retried.
    click(&by_id(&a.ui, "import")[0]);
    a.content.modpack_picked(Some("/tmp/pack.mrpack".into()));
    settle();
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert_eq!(a.rec.take(), ["modpack /tmp/pack.mrpack None a2"]);
    a.content.modpack_done(2, Err(fail()));
    settle();
    assert_eq!(by_id(&a.ui, "error").len(), 1);
    assert_eq!(
        a.ui.global::<ContentState>().get_modpack_phase(),
        ModpackPhase::Form
    );
    click(&by_id(&a.ui, "cancel").last().unwrap().clone());
    assert!(!a.ui.global::<ContentState>().get_modpack_open());

    // From the detail: the SHA-1 that the API gives travels with the URL to the install.
    a.content.open_modpack_sha1(
        Some("https://cdn.modrinth.com/data/fo/pack.mrpack".into()),
        Some("abc123".into()),
        "Fo",
    );
    settle();
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert_eq!(
        a.rec.take(),
        ["modpack https://cdn.modrinth.com/data/fo/pack.mrpack sha1=abc123 Some(\"Fo\") a3"]
    );
}

fn progress(a: &App, done: u64, total: u64) {
    a.content.on_event(&lcore::events::Event::Progress {
        task_id: 1,
        owner: None,
        stage: "modpack".into(),
        done,
        total,
        unit: lcore::events::ProgressUnit::Files,
    });
    settle();
}

/// The pack installed as the first sample instance, with that many warnings.
fn installed(warnings: usize) -> Result<ModpackDone, Failure> {
    Ok(ModpackDone {
        instance: fixtures::sample_instances()[0].clone(),
        files_total: 10,
        files_downloaded: 10,
        warnings: (1..=warnings)
            .map(|i| lcore::notice::pack_file_no_hash(format!("{i}.jar")))
            .collect(),
    })
}

/// Content with the page of a project open and, over it, a pack from its page being installed.
fn installing_over_a_sheet() -> App {
    let a = app("es");
    open_content(&a);
    a.content.open_sheet("sodium");
    a.content
        .open_modpack(Some("https://x.net/fo.mrpack".into()), "Fo");
    settle();
    a.rec.take();
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert_eq!(
        a.rec.take(),
        ["modpack https://x.net/fo.mrpack Some(\"Fo\") a1"]
    );
    a
}

/// What the modpack strip says: state, title and line.
fn modpack_notice(a: &App) -> (ModpackNotice, String, String) {
    let n = a.ui.global::<Notices>();
    let shown = n.get_modpack() != ModpackNotice::None;
    assert_eq!(by_id(&a.ui, "modpack-banner").len(), usize::from(shown));
    (
        n.get_modpack(),
        n.get_modpack_title().into(),
        n.get_modpack_line().into(),
    )
}

fn is_notice(a: &App, state: ModpackNotice, title: &str, line: &str) {
    assert_eq!(modpack_notice(a), (state, title.into(), line.into()));
}

fn modpack_en_segundo_plano() {
    let a = installing_over_a_sheet();
    let st = a.ui.global::<ContentState>();
    assert_eq!(st.get_modpack_title(), "Instalando «Fo»");
    assert_eq!(st.get_modpack_status(), "Preparando la instalación…");
    assert_eq!(modpack_notice(&a).0, ModpackNotice::None);
    click(&by_id(&a.ui, "modpack-background")[0]);
    assert!(!a.content.sheet_open() && !st.get_modpack_open());
    assert_eq!(a.ui.get_route(), Route::Content);
    let title = "Instalando «Fo»";
    is_notice(
        &a,
        ModpackNotice::Installing,
        title,
        "Preparando la instalación…",
    );
    progress(&a, 5, 10);
    is_notice(
        &a,
        ModpackNotice::Installing,
        title,
        "Descargando archivos · 5 de 10",
    );
    assert_eq!(a.ui.global::<Notices>().get_modpack_progress(), 0.5);
    progress(&a, 10, 10);
    is_notice(
        &a,
        ModpackNotice::Installing,
        title,
        "Terminando la instalación…",
    );
    a.content.modpack_done(1, installed(0));
    settle();
    is_notice(
        &a,
        ModpackNotice::Ready,
        "Se instaló «Survival con amigos»",
        "Se descargaron 10 de 10 archivos.",
    );
    assert!(!st.get_modpack_open());
    assert!(
        by_id(&a.ui, "modpack-show").is_empty(),
        "no warnings to see"
    );
    click(&by_id(&a.ui, "modpack-open")[0]);
    assert_eq!(a.rec.take(), ["open-instance survival-amigos"]);
    assert_eq!(modpack_notice(&a).0, ModpackNotice::None);
}

fn modpack_que_falla_en_segundo_plano() {
    let a = installing_over_a_sheet();
    let st = a.ui.global::<ContentState>();
    click(&by_id(&a.ui, "modpack-background")[0]);
    let failed = |a: &App| {
        a.content.modpack_done(1, Err(fail()));
        settle();
        is_notice(
            a,
            ModpackNotice::Failed,
            "No se pudo instalar «Fo»",
            "Sin conexión",
        );
    };
    let retry = |a: &App| {
        click(&by_id(&a.ui, "modpack-retry")[0]);
        assert_eq!(
            a.rec.take(),
            ["modpack https://x.net/fo.mrpack Some(\"Fo\") a1"]
        );
        assert_eq!(modpack_notice(a).0, ModpackNotice::Installing);
        assert!(!a.ui.global::<ContentState>().get_modpack_open());
    };
    failed(&a);
    retry(&a);
    failed(&a);
    // «Detalles»: the form, with its data and the error.
    click(&by_id(&a.ui, "modpack-show")[0]);
    assert_eq!(st.get_modpack_phase(), ModpackPhase::Form);
    assert_eq!(st.get_modpack_name(), "Fo");
    assert_eq!(by_id(&a.ui, "error").len(), 1);
    click(&by_id(&a.ui, "cancel").last().unwrap().clone());
    assert!(!st.get_modpack_open());
    assert_eq!(modpack_notice(&a).0, ModpackNotice::None);

    let a = installing_over_a_sheet();
    click(&by_id(&a.ui, "modpack-background")[0]);
    failed(&a);
    let banner = &by_id(&a.ui, "modpack-banner")[0];
    let close = banner
        .query_descendants()
        .match_predicate(|e| e.accessible_label().as_deref() == Some("Cerrar"))
        .find_first()
        .unwrap();
    click(&close);
    assert_eq!(modpack_notice(&a).0, ModpackNotice::None);
}

fn un_modpack_a_la_vez() {
    let one = "Solo se instala un modpack a la vez. Cuando termine este, podrás instalar otro.";
    let a = installing_over_a_sheet();
    let st = a.ui.global::<ContentState>();
    assert_ne!(st.get_modpack_hint(), one);
    click(&by_id(&a.ui, "modpack-background")[0]);
    on_kind(&a, "Modpacks");
    click(&by_id(&a.ui, "import")[0]);
    assert!(st.get_modpack_open());
    assert_eq!(st.get_modpack_phase(), ModpackPhase::Installing);
    assert_eq!(st.get_modpack_title(), "Instalando «Fo»");
    assert_eq!(st.get_modpack_hint(), one);
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "modpack-background")[0]);
    on_kind(&a, "Mods");

    // The same from the page of another project, which stays under the dialog.
    a.content.open_sheet("iris");
    a.content
        .open_modpack(Some("https://x.net/otro.mrpack".into()), "Otro");
    settle();
    assert_eq!(st.get_modpack_title(), "Instalando «Fo»");
    assert_eq!(st.get_modpack_hint(), one);
    key(&a.ui, Key::Escape.into());
    settle();
    assert!(!st.get_modpack_open() && a.content.sheet_open());
    key(&a.ui, Key::Escape.into());
    settle();
    assert!(!a.content.sheet_open(), "Esc goes back to the page");
    // «Ver progreso» is not asking for another.
    click(&by_id(&a.ui, "modpack-show")[0]);
    assert_ne!(st.get_modpack_hint(), one);
    // The first one is still the one that ends.
    a.content.modpack_done(1, installed(0));
    settle();
    assert_eq!(st.get_modpack_phase(), ModpackPhase::Done);
}

/// Quitting would cancel the install: with `close_behavior = quit` it asks first.
fn cerrar_con_un_modpack_instalando() {
    let a = app("es");
    let _shell = Shell::new(&a.ui, CloseBehavior::Quit, None);
    a.content
        .open_modpack(Some("https://x.net/p.mrpack".into()), "Pack");
    settle();
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    click(&by_id(&a.ui, "modpack-background")[0]);
    a.ui.invoke_close_requested();
    settle();
    assert!(a.ui.get_close_dialog_open());
    let warning = "Si sales, se cancela la instalación de «Pack».";
    assert_eq!(by_label(&a.ui, warning).len(), 1);
    a.content.modpack_done(1, installed(0));
    settle();
    assert_eq!(a.ui.global::<ContentState>().get_modpack_running(), "");
    assert!(by_label(&a.ui, warning).is_empty());
}

/// «Salir» in the tray with the window minimized: the question comes where it can be seen.
fn salir_desde_la_bandeja_con_un_modpack_instalando() {
    let a = installing_over_a_sheet();
    let shown = Rc::new(std::cell::Cell::new(false));
    let seen = shown.clone();
    let notice: shard_ui::window::Shown =
        std::cell::RefCell::new(Some(Box::new(move |s| seen.set(s))));
    a.ui.window().set_minimized(true);
    quit_from_tray(Some(&a.ui), &notice);
    settle();
    assert!(a.ui.get_close_dialog_open());
    assert!(a.ui.window().is_visible() && !a.ui.window().is_minimized());
    assert!(shown.get(), "the background moves again");
}

/// The close dialog over the one of the install: the keyboard is of the one on top, also if the
/// install ends meanwhile, and goes back to the one below.
fn el_dialogo_de_cerrar_encima_del_modpack() {
    let escape = |a: &App| {
        key(&a.ui, Key::Escape.into());
        settle();
    };
    let a = installing_over_a_sheet();
    let st = a.ui.global::<ContentState>();
    a.ui.set_close_dialog_open(true);
    settle();
    escape(&a);
    assert!(!a.ui.get_close_dialog_open() && st.get_modpack_open());
    escape(&a);
    assert!(!st.get_modpack_open(), "Esc goes on in the background");

    let a = installing_over_a_sheet();
    let st = a.ui.global::<ContentState>();
    a.ui.set_close_dialog_open(true);
    settle();
    a.content.modpack_done(1, installed(6));
    settle();
    escape(&a);
    assert!(!a.ui.get_close_dialog_open());
    assert!(st.get_modpack_open(), "its warnings were not seen yet");
    assert_eq!(st.get_modpack_phase(), ModpackPhase::Done);
    escape(&a);
    assert!(!st.get_modpack_open());
}

/// «Abrir instancia» does not stay after deleting that instance.
fn modpack_borrado() {
    let a = installing_over_a_sheet();
    let detail = InstanceDetail::new(&a.ui, a.ctl.clone(), Box::new(a.rec.clone()));
    click(&by_id(&a.ui, "modpack-background")[0]);
    a.content.modpack_done(1, installed(0));
    settle();
    detail.deleted("otra", "Otra", Ok(()));
    settle();
    assert_eq!(modpack_notice(&a).0, ModpackNotice::Ready);
    detail.deleted("survival-amigos", "Survival con amigos", Ok(()));
    settle();
    assert_eq!(modpack_notice(&a).0, ModpackNotice::None);
}

/// The dialog lists four warnings and says how many are left; the strip says how many there are.
fn avisos_del_modpack() {
    for (lang, more, line) in [
        ("es", "• Y 2 avisos más", "Con 6 avisos"),
        ("en", "• And 2 more warnings", "With 6 warnings"),
    ] {
        let a = app(lang);
        a.content
            .open_modpack(Some("https://x.net/p.mrpack".into()), "Pack");
        settle();
        click(&by_id(&a.ui, "filled").last().unwrap().clone());
        click(&by_id(&a.ui, "modpack-background")[0]);
        a.content.modpack_done(1, installed(6));
        settle();
        assert_eq!(modpack_notice(&a).2, line);
        click(&by_id(&a.ui, "modpack-show")[0]);
        let st = a.ui.global::<ContentState>();
        assert_eq!(st.get_modpack_phase(), ModpackPhase::Done);
        let shown = st.get_modpack_warnings();
        assert_eq!(shown.row_count(), 5);
        assert_eq!(shown.row_data(4).unwrap(), more);
    }
}

/// Servers with list and statuses.
fn open_servers(a: &App) {
    a.ctl.set_servers(fixtures::sample_servers());
    a.ctl.set_statuses(fixtures::sample_statuses_all());
    a.ui.set_route(Route::Servers);
    settle();
    a.rec.take();
}

fn servidores_lista_y_entrar() {
    let a = app("es");
    open_servers(&a);
    assert_eq!(by_id(&a.ui, "server").len(), 4);
    assert_eq!(
        a.ui.global::<ServersState>().get_subtitle(),
        "4 servidores · 3 en línea"
    );
    // The state is said once, on the right; the instance goes next to the address.
    assert_eq!(
        labels(&a.ui, "server-status"),
        [
            "3 / 20 · 23 ms",
            "31,8\u{a0}mil / 200\u{a0}mil · 118 ms",
            "0 / 12 · 64 ms",
            "No responde"
        ]
    );
    assert_eq!(by_label(&a.ui, "No responde").len(), 1);
    let instances = labels(&a.ui, "server-instance");
    assert_eq!(instances[0], "con Survival con amigos");
    assert_eq!(instances[3], "Sin instancia asignada");
    // The pointer on the state shows who is playing.
    let status = &by_id(&a.ui, "server-status")[0];
    let (p, s) = (status.absolute_position(), status.size());
    a.ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0),
    });
    settle();
    slint::platform::update_timers_and_animations();
    let tips = a.ui.global::<Tips>();
    assert!(tips.get_shown());
    assert_eq!(tips.get_text(), "NadiaK\nRulo\nMai");
    // Somebody leaves with the tooltip in view: it still goes away with the pointer.
    let mut statuses = fixtures::sample_statuses_all();
    statuses[0].1.sample.retain(|p| p != "Rulo");
    a.ctl.set_statuses(statuses);
    settle();
    a.ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(640.0, 60.0),
    });
    settle();
    assert!(!tips.get_shown(), "the tooltip stays without the pointer");
    // «Entrar» launches its instance with the address; the one without an instance does not.
    click(&by_id(&a.ui, "server-play")[0]);
    assert_eq!(
        a.rec.take(),
        ["join survival-amigos mc.amigos.example None"]
    );
    click(&by_id(&a.ui, "server-play")[3]);
    assert!(a.rec.take().is_empty());
    // «Actualizar estado»: forgets the statuses and queries.
    click(&by_id(&a.ui, "refresh")[0]);
    assert_eq!(a.rec.take(), ["reload-servers"]);
    assert!(a.ui.global::<ServersState>().get_pinging());
    let items = a.ui.global::<ServersState>().get_items();
    assert_eq!(items.row_data(0).unwrap().motd, "");
    assert_eq!(labels(&a.ui, "server-status")[0], "Consultando…");
    a.ctl.set_statuses(fixtures::sample_statuses_all());
    settle();
    assert!(!a.ui.global::<ServersState>().get_pinging());
}

/// If the game does not open after «Entrar», the page says so.
fn a_failed_join_is_told_on_servers() {
    let a = app("es");
    open_servers(&a);
    click(&by_id(&a.ui, "server-play")[0]);
    assert_eq!(
        a.rec.take(),
        ["join survival-amigos mc.amigos.example None"]
    );
    a.ctl.launch_done(
        "survival-amigos",
        Err(shard_ui::launch::Failure::Launch {
            kind: "java_required".into(),
            cause: None,
            message: "hace falta Java 21".into(),
        }),
    );
    settle();
    use i_slint_backend_testing::ElementRoot;
    let told = |text: &str| {
        text.contains("No se pudo iniciar") || text.contains("Falta la versión de Java")
    };
    let shown = a.ui.get_toast_shown() && told(&toast(&a.ui));
    let on_page =
        a.ui.root_element()
            .query_descendants()
            .match_predicate(move |e| e.accessible_label().is_some_and(|l| told(&l)))
            .find_first()
            .is_some();
    assert!(
        shown || on_page,
        "the join failed and the page says nothing"
    );
}

/// The servers are Java ones, and no Bedrock engine opens the game on a server: its instances
/// are not offered to join with, nor to import from.
fn a_bedrock_instance_is_not_offered_for_a_server() {
    let a = app("es");
    a.ctl.set_instances(comun::mixta());
    open_servers(&a);
    let bedrock = "survival-amigos";
    assert_eq!(a.ctl.home_instance_id().as_deref(), Some(bedrock));
    click(&by_id(&a.ui, "add")[0]);
    let st = a.ui.global::<ServersState>();
    let options: Vec<String> = st
        .get_dialog_instance_options()
        .iter()
        .map(|o| o.value.to_string())
        .collect();
    assert!(options.iter().any(|o| o == "vanilla-puro"), "{options:?}");
    assert!(!options.iter().any(|o| o == bedrock), "{options:?}");
    assert_ne!(st.get_dialog_instance(), bedrock);
    assert!(st.get_import_items().iter().all(|i| i.value != bedrock));
    st.invoke_dialog_close();
    // One that was already linked to it cannot be joined, and says why.
    let linked = st.get_items().row_data(0).unwrap();
    assert!(!linked.can_join && linked.has_instance);
    assert_eq!(
        linked.join_tooltip,
        "Survival con amigos es Bedrock: Shard no puede abrirla en un servidor"
    );
    st.invoke_edit(linked.id);
    assert_eq!(st.get_dialog_instance(), "");
}

/// In the smallest window, names and addresses that do not fit are cut and nothing else is: the
/// states and the buttons stay whole and in their columns.
fn servidores_estrecho_con_nombres_largos() {
    let a = app("es");
    let mut instances = fixtures::sample_instances();
    for i in &mut instances {
        i.name = format!("{} con un nombre que no cabe en la fila", i.name);
    }
    a.ctl.set_instances(instances);
    let long = |i: usize| format!("{i}{}", "abcdefghi.".repeat(8));
    let mut servers = fixtures::sample_servers();
    let mut statuses = fixtures::sample_statuses_all();
    for (i, s) in servers.iter_mut().enumerate() {
        statuses
            .iter_mut()
            .filter(|(address, _)| *address == s.address)
            .for_each(|(address, _)| *address = long(i));
        s.address = long(i);
        s.name = long(i);
    }
    a.ctl.set_servers(servers);
    a.ctl.set_statuses(statuses);
    a.ui.set_route(Route::Servers);
    // 768 × 480 physical is the minimum, 960 × 600 logical: the UI shrinks.
    let sf = a.ui.window().scale_factor();
    a.ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(768.0 / sf, 480.0 / sf),
    });
    settle();
    let width = 768.0 / a.ui.window().scale_factor();
    assert!((width - 960.0).abs() < 0.5, "logical width {width}");

    let boxes = |id: &str| {
        let v: Vec<(f32, f32)> = by_id(&a.ui, id)
            .iter()
            .map(|e| {
                let x = e.absolute_position().x;
                (x, x + e.size().width)
            })
            .collect();
        assert_eq!(v.len(), 4, "{id}");
        v
    };
    let (status, instance) = (boxes("server-status"), boxes("server-instance"));
    let (join, more) = (boxes("server-play"), boxes("server-more"));
    for i in 0..4 {
        assert!(status[i].1 <= join[i].0, "row {i}: {status:?} {join:?}");
        assert!(join[i].1 <= more[i].0, "row {i}: {join:?} {more:?}");
        assert!(more[i].1 <= width, "row {i}: {more:?}");
        assert!(
            instance[i].1 - instance[i].0 >= 80.0,
            "row {i}: {instance:?}"
        );
        assert!(instance[i].1 <= status[i].0, "row {i}: {instance:?}");
        assert_eq!(status[i].0, status[0].0, "row {i}: the states line up");
        assert_eq!(join[i].0, join[0].0, "row {i}: the buttons line up");
    }
}

fn servidores_dialogo() {
    let a = app("es");
    // Without servers there is a single «Añadir servidor», in the centre.
    a.ctl.set_servers(vec![]);
    a.ui.set_route(Route::Servers);
    settle();
    assert!(by_id(&a.ui, "add").is_empty());
    click(&by_id(&a.ui, "empty-action")[0]);
    assert!(a.servers.dialog_open());
    a.ui.global::<ServersState>().invoke_dialog_close();
    settle();
    open_servers(&a);
    click(&by_id(&a.ui, "add")[0]);
    assert!(a.servers.dialog_open());
    // Instancia por defecto: la de Inicio.
    assert_eq!(
        a.ui.global::<ServersState>().get_dialog_instance(),
        "survival-amigos"
    );
    // The account option names the active one, and says that it follows it.
    let active = || {
        let options = a.ui.global::<ServersState>().get_dialog_account_options();
        let first = options.row_data(0).unwrap();
        assert_eq!(first.value, "");
        (first.label.to_string(), first.subtitle.to_string())
    };
    let follows = "La que esté activa al entrar";
    assert_eq!(
        active(),
        ("Cuenta activa (NadiaK)".to_owned(), follows.to_owned())
    );
    assert_eq!(
        labels(&a.ui, "select"),
        ["Instancia con la que entrar", "Cuenta"]
    );
    // Empty or invalid address: error and it is not saved.
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert!(a.rec.take().is_empty());
    assert_eq!(
        a.ui.global::<ServersState>().get_dialog_error(),
        "Escribe una dirección válida (host o host:puerto)."
    );
    type_text(&a.ui, "mi server");
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    assert!(a.rec.take().is_empty());
    // Corregida, Intro guarda.
    a.ui.global::<ServersState>().set_dialog_address("".into());
    click(&by_id(&a.ui, "field")[0]);
    type_text(&a.ui, "play.nuevo.net");
    assert_eq!(a.ui.global::<ServersState>().get_dialog_error(), "");
    a.ui.global::<ServersState>()
        .invoke_dialog_account_changed("a2".into());
    settle();
    let account = by_id(&a.ui, "select")[1].accessible_value().unwrap();
    let accounts = fixtures::sample_accounts();
    let chosen = accounts.iter().find(|a| a.id == "a2").unwrap();
    assert_eq!(account, chosen.name.as_str(), "not the id of the account");
    a.ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "\n".into() });
    a.ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "\n".into() });
    settle();
    assert_eq!(
        a.rec.take(),
        ["save-server None «» play.nuevo.net Some(\"survival-amigos\") Some(\"a2\")"]
    );
    // Core error: it is shown and the dialog stays.
    a.servers.saved(Err(fail()));
    settle();
    assert!(a.servers.dialog_open());
    assert_eq!(by_id(&a.ui, "error").len(), 1);
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    a.rec.take();
    a.servers.saved(Ok(()));
    settle();
    assert!(!a.servers.dialog_open());
    assert_eq!(a.rec.take(), ["reload-servers"]);

    // Edit: fields with what was saved.
    click(&by_id(&a.ui, "server-more")[1]);
    click(&by_id(&a.ui, "menu-edit")[0]);
    let st = a.ui.global::<ServersState>();
    assert!(st.get_dialog_editing());
    assert_eq!(
        (
            st.get_dialog_address().as_str(),
            st.get_dialog_name().as_str()
        ),
        ("mc.hypixel.net", "Hypixel")
    );
    assert_eq!(st.get_dialog_instance(), "vanilla-puro");
    st.invoke_dialog_instance_changed("".into());
    click(&by_id(&a.ui, "filled").last().unwrap().clone());
    // The active account was not chosen: none is saved.
    assert_eq!(
        a.rec.take(),
        ["save-server Some(\"s2\") «Hypixel» mc.hypixel.net None None"]
    );
    a.servers.saved(Ok(()));
    // Without accounts there is no name to give.
    a.acc.set_accounts(Ok(vec![]));
    a.servers.open_dialog(None);
    settle();
    assert_eq!(active(), ("Cuenta activa".to_owned(), follows.to_owned()));
}

fn servidores_menu_importar_y_orden() {
    let a = app("es");
    open_servers(&a);
    // Copy requests the address to the clipboard and notifies; remove asks for confirmation.
    click(&by_id(&a.ui, "server-more")[2]);
    click(&by_id(&a.ui, "menu-copy")[0]);
    assert_eq!(a.rec.take(), ["copy-address create.smp.example:25570"]);
    assert_eq!(toast(&a.ui), "Copiado");
    click(&by_id(&a.ui, "server-more")[3]);
    click(&by_id(&a.ui, "menu-remove")[0]);
    assert_eq!(by_id(&a.ui, "confirm").len(), 1);
    assert!(a.rec.take().is_empty());
    click(&by_label(&a.ui, "Quitar").last().unwrap().clone());
    assert_eq!(a.rec.take(), ["remove-server s4 «Servidor de pruebas»"]);
    a.servers.removed(Ok(()));
    assert_eq!(a.rec.take(), ["reload-servers"]);

    // Import from an instance.
    click(&by_id(&a.ui, "import")[0]);
    assert_eq!(by_id(&a.ui, "import-menu").len(), 1);
    click(
        &by_label(&a.ui, "Create: Aeronáutica")
            .last()
            .unwrap()
            .clone(),
    );
    assert_eq!(a.rec.take(), ["import-servers create-aeronautica"]);
    a.servers.imported("Create: Aeronáutica", Ok(2));
    assert_eq!(
        toast(&a.ui),
        "2 servidores importados de Create: Aeronáutica"
    );
    assert_eq!(a.rec.take(), ["reload-servers"]);
    a.servers.imported("Create: Aeronáutica", Ok(0));
    assert_eq!(
        toast(&a.ui),
        "Create: Aeronáutica no tiene servidores nuevos"
    );

    // Dragging the first one two places down: it is seen moved and saved.
    let card = &by_id(&a.ui, "server")[0];
    let (p, _) = (card.absolute_position(), card.size());
    let start = LogicalPosition::new(p.x + 20.0, p.y + 42.0);
    let end = LogicalPosition::new(start.x, start.y + 2.0 * 96.0 + 10.0);
    let w = a.ui.window();
    w.dispatch_event(WindowEvent::PointerPressed {
        position: start,
        button: PointerEventButton::Left,
    });
    w.dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(start.x, start.y + 100.0),
    });
    w.dispatch_event(WindowEvent::PointerMoved { position: end });
    w.dispatch_event(WindowEvent::PointerReleased {
        position: end,
        button: PointerEventButton::Left,
    });
    settle();
    assert_eq!(a.rec.take(), ["move-server s1 2"]);
    let items = a.ui.global::<ServersState>().get_items();
    let order: Vec<String> = (0..items.row_count())
        .map(|i| items.row_data(i).unwrap().id.to_string())
        .collect();
    assert_eq!(order, ["s2", "s3", "s1", "s4"]);
    // If saving fails, notice and it is read again.
    a.servers.moved(Err(fail()));
    assert!(a.ui.get_toast_error());
    assert_eq!(a.rec.take(), ["reload-servers"]);
}

/// The notices of installing a modpack come out in the interface language (the core gives
/// them in English with a `kind`); an unknown `kind` is shown as is.
fn modpack_avisos_en_el_idioma_de_la_interfaz() {
    for (lang, esperado) in [
        ("es", "• a.jar: la API no da el hash; no se pudo verificar"),
        ("en", "• a.jar: the API gives no hash; could not verify"),
    ] {
        let a = app(lang);
        open_content(&a);
        on_kind(&a, "Modpacks");
        click(&by_id(&a.ui, "import")[0]);
        a.content.modpack_picked(Some("/tmp/pack.mrpack".into()));
        settle();
        click(&by_id(&a.ui, "filled").last().unwrap().clone());
        let nuevo = lcore::notice::Notice {
            kind: "de_una_version_futura",
            params: Default::default(),
            message: "something new".into(),
            error: None,
        };
        a.content.modpack_done(
            1,
            Ok(ModpackDone {
                instance: fixtures::sample_instances()[0].clone(),
                files_total: 10,
                files_downloaded: 10,
                warnings: vec![lcore::notice::pack_file_no_hash("a.jar"), nuevo],
            }),
        );
        settle();
        let shown: Vec<String> =
            a.ui.global::<ContentState>()
                .get_modpack_warnings()
                .iter()
                .map(|s| s.to_string())
                .collect();
        assert_eq!(shown, [esperado, "• something new"], "{lang}");
    }
}

/// Twelve servers in a window of 1280 × 720, with the list at its end.
fn many_servers() -> App {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let mut list = Vec::new();
    for i in 0..12 {
        let mut s = fixtures::sample_servers()[0].clone();
        s.id = format!("m{i}");
        s.name = format!("Servidor {i}");
        list.push(s);
    }
    a.ctl.set_servers(list);
    a.ui.set_route(Route::Servers);
    settle();
    a.rec.take();
    comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], -5000.0);
    a
}

/// The last server is where the list ends: its menu has no room below, and it is still whole.
fn the_menu_of_the_last_server_is_inside_the_window() {
    let a = many_servers();
    let last = by_id(&a.ui, "server-more").pop().unwrap();
    comun::assert_in_window(&a.ui, &last, "the button of the last server");
    click(&last);
    assert_eq!(a.ui.global::<ServersState>().get_menu(), "m11");
    comun::assert_in_window(
        &a.ui,
        &by_id(&a.ui, "server-menu")[0],
        "the menu of the last server",
    );
    click(&by_id(&a.ui, "menu-remove")[0]);
    assert_eq!(a.ui.global::<ServersState>().get_confirm_id(), "m11");
}

/// With more instances than fit, the import menu stays in the window and its wheel reaches the
/// last one.
fn the_import_menu_with_many_instances_is_inside_the_window() {
    let a = app("es");
    let list = (0..30).map(|i| {
        let mut r = fixtures::sample_instances()[0].clone();
        r.id = format!("i{i}");
        r.name = format!("Instancia {i}");
        r
    });
    a.ctl.set_instances(list.collect());
    open_servers(&a);
    click(&by_id(&a.ui, "import")[0]);
    let menu = by_id(&a.ui, "import-menu").remove(0);
    comun::assert_in_window(&a.ui, &menu, "the import menu");
    let items = a.ui.global::<ServersState>().get_import_items();
    let last = items.row_data(items.row_count() - 1).unwrap();
    comun::wheel(&a.ui, &menu, -5000.0);
    let row = by_label(&a.ui, &last.label).pop().unwrap();
    comun::assert_in_window(&a.ui, &row, "the last instance");
    click(&row);
    assert_eq!(a.rec.take(), [format!("import-servers {}", last.value)]);
}

/// With many instances the import menu opens over its button: a double click there does not
/// choose the instance that appears under the pointer.
fn a_double_click_on_import_chooses_nothing() {
    let a = app("es");
    let list = (0..30).map(|i| {
        let mut r = fixtures::sample_instances()[0].clone();
        r.id = format!("i{i}");
        r
    });
    a.ctl.set_instances(list.collect());
    open_servers(&a);
    a.rec.take();
    let e = comun::edges(&by_id(&a.ui, "import")[0]);
    comun::double_click_at(&a.ui, ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0));
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the second click imports: {asked:?}");
    assert_eq!(a.ui.global::<ServersState>().get_menu(), "import");
}

/// Without servers «Importar» is the last button on the right: its menu still fits.
fn the_import_menu_without_servers_is_inside_the_window() {
    for (w, h) in [(1280.0, 720.0), (960.0, 600.0)] {
        let a = app("es");
        a.ui.window().set_size(slint::LogicalSize::new(w, h));
        a.ctl.set_servers(vec![]);
        a.ui.set_route(Route::Servers);
        settle();
        click(&by_id(&a.ui, "import")[0]);
        let menu = by_id(&a.ui, "import-menu").remove(0);
        comun::assert_in_window(&a.ui, &menu, "the import menu");
    }
}

/// A long instance name does not push the import menu out of the window.
fn the_import_menu_with_a_long_name_is_inside_the_window() {
    let a = app("es");
    let mut list = fixtures::sample_instances();
    list[0].name = "Un nombre de instancia que no cabe entero ".repeat(5);
    a.ctl.set_instances(list);
    open_servers(&a);
    click(&by_id(&a.ui, "import")[0]);
    let menu = by_id(&a.ui, "import-menu").remove(0);
    comun::assert_in_window(&a.ui, &menu, "the import menu");
}

/// With more servers than fit, the handle moves the server at once: the list does not scroll in
/// its place.
fn a_quick_drag_moves_a_server_of_a_long_list() {
    for n in [5, 12] {
        let a = app("es");
        a.ui.window()
            .set_size(slint::LogicalSize::new(1280.0, 720.0));
        let list = (0..n).map(|i| {
            let mut s = fixtures::sample_servers()[0].clone();
            s.id = format!("m{i}");
            s
        });
        a.ctl.set_servers(list.collect());
        a.ui.set_route(Route::Servers);
        settle();
        a.rec.take();
        let p = by_id(&a.ui, "server")[0].absolute_position();
        let from = (p.x + 20.0, p.y + 42.0);
        comun::drag(&a.ui, from, (from.0, from.1 + 2.0 * 96.0));
        assert_eq!(a.rec.take(), ["move-server m0 2"], "{n} servers");
        assert_eq!(by_id(&a.ui, "server")[0].absolute_position(), p);
    }
}

/// `n` projects of a search with 40 results, from `from` on.
fn forty(from: usize, n: usize) -> Page {
    let items = (from..from + n).map(|i| {
        let mut p = fixtures::sample_projects()[0].clone();
        p.id = format!("p{i}");
        p.title = format!("Proyecto {i}");
        p
    });
    Page {
        items: items.collect(),
        total: 40,
    }
}

/// The card with the keyboard focus keeps it when more results arrive below.
fn more_results_leave_the_focus_on_its_card() {
    use comun::teclado;
    let a = app("es");
    a.ui.set_route(Route::Content);
    a.ui.invoke_route_changed(Route::Content);
    settle();
    let g = a.content.search_state().generation();
    a.content.page(g, Ok(forty(0, 20)));
    settle();
    a.rec.take();
    teclado::tab_hasta(&a.ui, 60, |f| f.etiqueta == "Proyecto 3").expect("Tab reaches the card");
    // The list is near its end: it asks for the next page.
    a.ui.global::<ContentState>().invoke_scrolled(0.0);
    let asked = searches(&a.rec);
    assert_eq!(asked, [format!("search modrinth mod «» 20 g{g}")]);
    let focus = || teclado::focused(&a.ui).map(|f| f.nombre());
    assert_eq!(focus().as_deref(), Some("Proyecto 3"));
    a.content.page(g, Ok(forty(20, 20)));
    settle();
    assert_eq!(a.ui.global::<ContentState>().get_items().row_count(), 40);
    assert_eq!(focus().as_deref(), Some("Proyecto 3"), "the focus is lost");
}

/// A double click on ⋮ of the last server in view does not choose an entry of the menu that
/// opens over the button.
fn a_double_click_on_the_dots_of_the_last_server_chooses_nothing() {
    let a = many_servers();
    comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], 5000.0);
    let e = by_id(&a.ui, "server-more")
        .iter()
        .map(comun::edges)
        .rfind(|e| e[3] <= 720.0)
        .unwrap();
    comun::double_click_at(&a.ui, ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0));
    let st = a.ui.global::<ServersState>();
    let removing = st.get_confirm_id();
    assert_eq!(removing, "", "the second click asks to remove it");
    assert!(!st.get_dialog_open(), "the second click edits it");
    assert_eq!(a.ui.get_toast_message(), "", "the second click copies it");
}

/// With a menu, a drop-down, a dialog or a project's page open, the wheel does not move the list
/// behind: the menu of a server would end up beside another one.
fn the_wheel_does_not_move_what_is_behind_a_menu_a_dialog_or_a_page() {
    let top = |a: &App, id: &str| by_id(&a.ui, id)[0].absolute_position().y;
    let mut moved = Vec::new();

    let a = many_servers();
    comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], 5000.0);
    let at = top(&a, "server");
    let st = a.ui.global::<ServersState>();
    click(&by_id(&a.ui, "server-more")[0]);
    assert_eq!(st.get_menu(), "m0");
    comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], -300.0);
    // A menu that closes when its list moves is not beside another server either.
    if st.get_menu() == "m0" && top(&a, "server") != at {
        moved.push("the servers behind the menu of one of them");
    }
    st.set_menu("".into());
    comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], 5000.0);
    assert_eq!(top(&a, "server"), at);
    click(&by_id(&a.ui, "add")[0]);
    assert!(st.get_dialog_open());
    comun::wheel(&a.ui, &by_id(&a.ui, "server-icon")[1], -300.0);
    if top(&a, "server") != at {
        moved.push("the servers behind «Añadir servidor»");
    }
    st.set_dialog_open(false);
    settle();
    // The layers of the other screens are the same with any page behind.
    type Open = fn(&MainWindow, bool);
    let layers: [(&str, Open); 6] = [
        ("the menu of an instance", |ui, on| {
            ui.global::<InstanceState>().set_menu_open(on)
        }),
        ("the menu of a backup", |ui, on| {
            ui.global::<BackupsState>().set_menu_open(on)
        }),
        ("the menu of «Amigos»", |ui, on| {
            ui.global::<FriendsState>().set_menu_open(on)
        }),
        ("the menu of a Bedrock pack", |ui, on| {
            let file = if on { "pack" } else { "" };
            ui.global::<BedrockContentState>()
                .set_menu_file(file.into())
        }),
        ("the accounts", |ui, on| {
            ui.global::<AccountsState>().set_panel_open(on)
        }),
        ("the viewer of screenshots", |ui, on| {
            let st = ui.global::<ScreenshotsState>();
            st.set_items([ShotItem::default()].into());
            st.set_viewer_open(on)
        }),
    ];
    for (name, open) in layers {
        open(&a.ui, true);
        settle();
        comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], -300.0);
        if top(&a, "server") != at {
            moved.push(name);
        }
        open(&a.ui, false);
        settle();
        comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], 5000.0);
        assert_eq!(top(&a, "server"), at);
    }
    comun::wheel(&a.ui, &by_id(&a.ui, "server")[2], -300.0);
    assert!(
        top(&a, "server") < at,
        "with nothing open the wheel moves it"
    );

    let a = app("es");
    a.ui.set_route(Route::Content);
    a.ui.invoke_route_changed(Route::Content);
    settle();
    let g = a.content.search_state().generation();
    a.content.page(g, Ok(forty(0, 20)));
    settle();
    let at = top(&a, "card");
    let wheel = |delta| comun::wheel(&a.ui, &by_id(&a.ui, "card-icon")[0], delta);
    wheel(-300.0);
    assert!(top(&a, "card") < at, "with nothing open the wheel moves it");
    wheel(5000.0);
    assert_eq!(top(&a, "card"), at);
    click(&by_id(&a.ui, "filter")[0]);
    assert_eq!(by_id(&a.ui, "select-menu").len(), 1);
    wheel(-300.0);
    if by_id(&a.ui, "select-menu").len() == 1 && top(&a, "card") != at {
        moved.push("the projects behind a drop-down");
    }
    key(&a.ui, Key::Escape.into());
    settle();
    // A long list inside it does move.
    let many = (0..30).map(|i| SelectOption {
        value: format!("v{i}").into(),
        label: format!("Opción {i}").into(),
        ..Default::default()
    });
    a.ui.global::<SelectMenu>().invoke_show(
        -1,
        many.collect::<Vec<_>>().as_slice().into(),
        "v0".into(),
        200.0,
        400.0,
        100.0,
        200.0,
        40.0,
    );
    settle();
    let first = top(&a, "select-option");
    comun::wheel(&a.ui, &by_id(&a.ui, "select-menu")[0], -100.0);
    let after = by_label(&a.ui, "Opción 2")[0].absolute_position().y;
    assert!(
        after < first + 38.0,
        "the wheel moves the list of a drop-down"
    );
    key(&a.ui, Key::Escape.into());
    settle();
    wheel(5000.0);
    assert_eq!(top(&a, "card"), at);
    a.content.open_sheet("p0");
    settle();
    wheel(-300.0);
    if top(&a, "card") != at {
        moved.push("the projects beside the page of one of them");
    }
    wheel(5000.0);
    comun::wheel(&a.ui, &by_id(&a.ui, "sheet")[0], -300.0);
    if top(&a, "card") != at {
        moved.push("the projects behind the page of one of them");
    }
    assert!(moved.is_empty(), "the wheel moves {moved:#?}");
}

/// The whole box of a field takes the click: also its magnifying glass and its padding.
fn a_click_on_the_edge_of_a_field_puts_the_cursor_in_it() {
    let a = app("es");
    // `x` from the left of the field and `y` from its bottom.
    let type_at = |id: &str, x: f32, y: f32| {
        let b = comun::edges(&by_id(&a.ui, id)[0]);
        comun::click_at(&a.ui, (b[0] + x, b[3] - y));
        settle();
        type_text(&a.ui, "z");
        let field = by_id(&a.ui, id)[0].accessible_value().unwrap();
        field.to_string()
    };
    let mut lost = Vec::new();
    open_content(&a);
    if type_at("search", 24.0, 24.0) != "z" {
        lost.push("the magnifying glass of the search box");
    }
    open_servers(&a);
    click(&by_id(&a.ui, "add")[0]);
    if type_at("field-2", 6.0, 20.0) != "z" {
        lost.push("the left edge of the name of a server");
    }
    assert!(lost.is_empty(), "typing after a click is lost on {lost:#?}");
}

/// The clipboard of Windows ends a copied cell or line with «\r\n». A one-line field keeps none of
/// it: the «\r» draws a second line inside the box.
fn a_pasted_line_break_does_not_split_a_one_line_field() {
    use i_slint_core::platform::Clipboard;
    use i_slint_core::window::WindowInner;

    let a = app("es");
    open_servers(&a);
    click(&by_id(&a.ui, "add")[0]);
    WindowInner::from_pub(a.ui.window())
        .context()
        .platform()
        .set_clipboard_text("uno\r\ndos\r\n", Clipboard::DefaultClipboard);
    let paste = || {
        teclado::pulsar_texto(&a.ui, &[teclado::Mod::Ctrl], "v");
        settle();
    };
    click(&by_id(&a.ui, "field-2")[0]);
    paste();
    let name = a.ui.global::<ServersState>().get_dialog_name();
    a.ui.global::<ServersState>().invoke_dialog_close();
    open_content(&a);
    click(&by_id(&a.ui, "search")[0]);
    paste();
    let search = by_id(&a.ui, "search")[0].accessible_value().unwrap();
    assert_eq!(
        [name.trim_end(), search.trim_end()],
        ["uno dos"; 2],
        "the name of a server and the search box"
    );

    // The cursor stays after what has been pasted.
    let set = |text: &str| {
        WindowInner::from_pub(a.ui.window())
            .context()
            .platform()
            .set_clipboard_text(text, Clipboard::DefaultClipboard)
    };
    set("1\r\n2");
    teclado::pulsar_texto(&a.ui, &[teclado::Mod::Ctrl], "a");
    type_text(&a.ui, "ab");
    teclado::izquierda(&a.ui, &[]);
    paste();
    type_text(&a.ui, "z");
    let search = by_id(&a.ui, "search")[0].accessible_value().unwrap();
    assert_eq!(search, "a1 2zb");
}

/// Without a target, a click on «Instalar» or on a card of Explore opens the page of the project,
/// where the instance is chosen. The second click of a double click neither installs there nor
/// closes it.
fn a_double_click_in_explore_leaves_the_page_open() {
    let explore = || {
        let a = app("es");
        a.ui.window()
            .set_size(slint::LogicalSize::new(1280.0, 720.0));
        open_content(&a);
        a
    };
    let versions = |a: &App| {
        let list = fixtures::sample_versions("sodium", Some("1.21.4"), Some("fabric"));
        a.content
            .versions_loaded(a.content.versions_seq(), Ok(list));
    };
    let double = |a: &App, point: (f32, f32)| {
        comun::click_at(&a.ui, point);
        // The versions seen a moment ago come at once.
        versions(a);
        i_slint_backend_testing::testing_backend::mock_elapsed_time(450);
        comun::click_at(&a.ui, point);
        settle();
    };
    let mut wrong = Vec::new();

    let a = explore();
    let plays: Vec<_> = by_id(&a.ui, "card-play").iter().map(comun::edges).collect();
    let card = comun::edges(&by_id(&a.ui, "card")[0]);
    a.content.open_sheet("sodium");
    versions(&a);
    settle();
    let point = ["latest-play", "version-play"]
        .iter()
        .flat_map(|id| by_id(&a.ui, id))
        .find_map(|b| {
            let b = comun::edges(&b);
            plays.iter().find_map(|p| comun::shared_point(*p, b))
        })
        .expect("an «Instalar» of the page over the one of a card");
    a.ui.global::<ContentState>().invoke_sheet_close();
    settle();
    a.rec.take();
    double(&a, point);
    let asked = installs(&a.rec);
    if !asked.is_empty() {
        wrong.push(format!("the second click asked for this: {asked:?}"));
    }

    let a = explore();
    double(&a, (card[0] + 30.0, card[3] - 20.0));
    if !a.content.sheet_open() {
        wrong.push("the second click closed the page".into());
    }

    let a = explore();
    comun::click_at(&a.ui, (card[0] + 30.0, card[3] - 20.0));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(150);
    comun::click_at(&a.ui, (card[0] + 90.0, card[3] - 20.0));
    settle();
    if a.content.sheet_open() {
        wrong.push("a quick click outside the page was lost".into());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An instance without a loader does not take mods: the page of a mod does not offer it, as the
/// target selector already does.
fn a_mod_page_does_not_offer_an_instance_without_a_loader() {
    let a = app("es");
    open_content(&a);
    click(&by_id(&a.ui, "card")[0]);
    let options: Vec<String> =
        a.ui.global::<ContentState>()
            .get_sheet_instance_options()
            .iter()
            .map(|o| o.value.to_string())
            .collect();
    assert!(
        options.contains(&"survival-amigos".to_owned()),
        "{options:?}"
    );
    assert!(!options.contains(&"vanilla-puro".to_owned()), "{options:?}");
}

/// With an instance without a loader chosen in Home, the page of a mod has nothing to install.
fn a_mod_page_cannot_install_in_an_instance_without_a_loader() {
    let a = app("es");
    a.ui.global::<HomeState>()
        .invoke_select("vanilla-puro".into());
    open_content(&a);
    click(&by_id(&a.ui, "card")[0]);
    // What the core answers without a loader to filter by: the versions of every loader.
    let mut all = fixtures::sample_versions("sodium", Some("1.21.4"), Some("fabric"));
    all.extend(fixtures::sample_versions(
        "sodium",
        Some("1.21.4"),
        Some("neoforge"),
    ));
    a.content.versions_loaded(a.content.versions_seq(), Ok(all));
    settle();
    a.rec.take();
    if let Some(play) = by_id(&a.ui, "latest-play").first() {
        click(play);
    }
    assert!(
        installs(&a.rec).is_empty(),
        "a mod was sent to an instance that cannot load it"
    );
}

/// The answer to the versions of the sheet, all of them installable.
fn sodium_versions(a: &App) {
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(fixtures::sample_versions(
            "sodium",
            Some("1.21.4"),
            Some("fabric"),
        )),
    );
    settle();
}

/// Presses every «Instalar» of the open sheet, and says what was asked for.
fn press_the_sheet(a: &App) -> Vec<String> {
    for id in ["latest-play", "version-play"] {
        for b in by_id(&a.ui, id) {
            click(&b);
        }
    }
    installs(&a.rec)
}

/// Closing the page of a project does not stop its install: the card and the page opened again
/// still wait for it, and do not start another (it would leave two versions of the mod).
fn closing_a_page_does_not_forget_its_install() {
    let a = anadir_a_survival();
    a.content.open_sheet("sodium");
    sodium_versions(&a);
    click(&by_id(&a.ui, "version-play")[1]);
    assert_eq!(installs(&a.rec).len(), 1);
    click(&by_id(&a.ui, "sheet-close")[0]);
    let busy = || {
        let items = a.ui.global::<ContentState>().get_items();
        items.iter().find(|p| p.id == "sodium").unwrap().busy
    };
    assert!(busy(), "the card forgot the install");
    a.content.open_sheet("sodium");
    sodium_versions(&a);
    let again = press_the_sheet(&a);
    assert!(again.is_empty(), "a second install started: {again:?}");
    a.content.install_done(
        &InstallRequest {
            version: Some("sodium-v1".into()),
            ..pedido("survival-amigos", "sodium", "Sodium")
        },
        Err(fail()),
    );
    settle();
    assert!(!busy());
}

/// The same when the install started from the card and the page is opened afterwards.
fn a_page_knows_the_install_started_from_its_card() {
    let a = anadir_a_survival();
    click(&by_id(&a.ui, "card-play")[0]);
    assert_eq!(
        installs(&a.rec),
        ["install survival-amigos sodium None None"]
    );
    a.content.open_sheet("sodium");
    sodium_versions(&a);
    let again = press_the_sheet(&a);
    assert!(again.is_empty(), "a second install started: {again:?}");
}

/// Two installs that end together, one of them badly: its notice is the only place that says it,
/// so the good one does not take it away before it can be read.
fn a_failed_install_can_be_read_when_another_one_ends() {
    let a = anadir_a_survival();
    a.content.install_done(
        &pedido("survival-amigos", "lithium", "Lithium"),
        Err(fail()),
    );
    a.content.install_done(
        &pedido("survival-amigos", "sodium", "Sodium"),
        Ok(Outcome::default()),
    );
    // Half seconds, of the next eight, in which the failure is on screen.
    let mut shown = 0;
    for _ in 0..16 {
        let text = toast(&a.ui);
        if a.ui.get_toast_shown() && a.ui.get_toast_error() && text.contains("Lithium") {
            shown += 1;
        }
        settle();
    }
    assert!(shown >= 4, "the failure was on screen {shown} half seconds");
    assert!(toast(&a.ui).contains("Sodium"), "the good one came after");
    assert!(!a.ui.get_toast_error());
}

/// Without an instance to choose, the page of a mod does not ask to choose one.
fn a_mod_page_without_instances_does_not_ask_to_choose_one() {
    let a = app("es");
    a.ctl.set_instances(vec![]);
    open_content(&a);
    click(&by_id(&a.ui, "card-play")[0]);
    let st = a.ui.global::<ContentState>();
    assert!(st.get_sheet_open());
    let options = st.get_sheet_instance_options();
    assert!(
        options.iter().all(|o| o.value.is_empty()),
        "no instance to choose"
    );
    assert_ne!(
        st.get_sheet_empty_text(),
        shard_ui::i18n::text("es", "chooseInstanceFirst").as_str()
    );
}

/// Half seconds, of the next eight, in which a notice with `what` is on screen.
fn half_seconds_shown(a: &App, what: &str) -> usize {
    let mut shown = 0;
    for _ in 0..16 {
        if a.ui.get_toast_shown() && toast(&a.ui).contains(what) {
            shown += 1;
        }
        settle();
    }
    shown
}

fn partial() -> Result<Outcome, Failure> {
    Ok(Outcome {
        skipped: 1,
        ..Default::default()
    })
}

/// While the notice of a good install waits, another part of the app says something: it is read.
fn a_waiting_notice_does_not_cover_what_came_later() {
    let a = anadir_a_survival();
    let id = "survival-amigos";
    a.content
        .install_done(&pedido(id, "lithium", "Lithium"), Err(fail()));
    a.content
        .install_done(&pedido(id, "sodium", "Sodium"), Ok(Outcome::default()));
    settle();
    // What «Actualizar todo» says when one of them failed.
    a.ctl
        .toast("3 actualizados, 1 con error. Sin conexión", true);
    let shown = half_seconds_shown(&a, "1 con error");
    assert!(shown >= 4, "on screen {shown} half seconds");
}

/// Several installs fail together: each failure is shown at once, and the ones that it covered
/// before they could be read come back.
fn failures_that_come_together_are_all_read() {
    let a = anadir_a_survival();
    let id = "survival-amigos";
    let fails = |project: &str, title: &str, result| {
        a.content.install_done(&pedido(id, project, title), result);
        assert!(a.ui.get_toast_shown() && a.ui.get_toast_error());
        assert!(toast(&a.ui).contains(title), "{}", toast(&a.ui));
    };
    fails("lithium", "Lithium", Err(fail()));
    fails("iris", "Iris", partial());
    settle();
    fails("sodium", "Sodium", Err(fail()));
    assert!(half_seconds_shown(&a, "Lithium") >= 4);
    assert!(half_seconds_shown(&a, "Iris") >= 4);
    // Each one is said again only once.
    settle();
    assert!(!a.ui.get_toast_shown(), "{}", toast(&a.ui));
}

/// A failure that has had its time does not come back after the next one.
fn a_failure_already_read_does_not_come_back() {
    let a = anadir_a_survival();
    let id = "survival-amigos";
    a.content
        .install_done(&pedido(id, "lithium", "Lithium"), Err(fail()));
    for _ in 0..6 {
        settle();
    }
    assert!(a.ui.get_toast_shown());
    a.content
        .install_done(&pedido(id, "sodium", "Sodium"), Err(fail()));
    assert!(toast(&a.ui).contains("Sodium"));
    assert_eq!(half_seconds_shown(&a, "Lithium"), 0);
}

/// An install that left out a dependency is said nowhere else either.
fn an_install_with_something_missing_can_be_read() {
    let a = anadir_a_survival();
    let id = "survival-amigos";
    a.content
        .install_done(&pedido(id, "iris", "Iris"), partial());
    a.content
        .install_done(&pedido(id, "sodium", "Sodium"), Ok(Outcome::default()));
    let shown = half_seconds_shown(&a, "Iris");
    assert!(shown >= 4, "on screen {shown} half seconds");
}

/// The project that failed is installed at last: that waits for the failure of another one to be
/// read, and what its first try said does not come back.
fn a_new_try_that_ends_well_replaces_its_failure() {
    let a = anadir_a_survival();
    let id = "survival-amigos";
    let lithium = pedido(id, "lithium", "Lithium");
    a.content.install_done(&lithium, Err(fail()));
    a.content
        .install_done(&pedido(id, "iris", "Iris"), partial());
    settle();
    a.content.install_done(&lithium, Ok(Outcome::default()));
    assert!(toast(&a.ui).contains("Iris") && a.ui.get_toast_error());
    while toast(&a.ui).contains("Iris") {
        settle();
    }
    assert!(toast(&a.ui).contains("Lithium") && !a.ui.get_toast_error());
    assert!(half_seconds_shown(&a, "Lithium") >= 4);
    assert!(!a.ui.get_toast_shown());
}

/// Two installs fail at once and the first is tried again: while it downloads, the notice of its
/// first try does not come up.
fn a_new_try_drops_the_waiting_notice_of_the_one_before() {
    for from_page in [false, true] {
        let a = anadir_a_survival();
        let id = "survival-amigos";
        a.content
            .install_done(&pedido(id, "sodium", "Sodium"), Err(fail()));
        a.content
            .install_done(&pedido(id, "lithium", "Lithium"), Err(fail()));
        settle();
        if from_page {
            a.content.open_sheet("sodium");
            sodium_versions(&a);
            assert_eq!(press_the_sheet(&a).len(), 1);
        } else {
            click(&by_id(&a.ui, "card-play")[0]);
            assert_eq!(installs(&a.rec).len(), 1);
        }
        let shown = half_seconds_shown(&a, "Sodium");
        assert_eq!(shown, 0, "said during the new try (page: {from_page})");
    }
}

/// The last good install is said even if another one fails while its notice waits.
fn a_failure_does_not_lose_a_good_notice_that_waits() {
    let a = anadir_a_survival();
    let id = "survival-amigos";
    a.content
        .install_done(&pedido(id, "lithium", "Lithium"), Err(fail()));
    a.content
        .install_done(&pedido(id, "sodium", "Sodium"), Ok(Outcome::default()));
    settle();
    a.content
        .install_done(&pedido(id, "iris", "Iris"), Err(fail()));
    assert!(toast(&a.ui).contains("Iris"), "a failure is said at once");
    assert!(half_seconds_shown(&a, "Iris") >= 4);
    let shown = half_seconds_shown(&a, "Sodium");
    assert!(shown >= 4, "on screen {shown} half seconds");
}

/// The project page moved to another instance while it installs in the first one: it offers to
/// install there too, and the end of the first install does not close it.
fn the_page_on_another_instance_does_not_wait_for_the_first_one() {
    let a = anadir_a_survival();
    a.content.open_sheet("lithium");
    let versions = |mc: &str, loader: &str| {
        a.content.versions_loaded(
            a.content.versions_seq(),
            Ok(fixtures::sample_versions("lithium", Some(mc), Some(loader))),
        );
        settle();
    };
    versions("1.21.4", "fabric");
    click(&by_id(&a.ui, "latest-play")[0]);
    assert_eq!(
        installs(&a.rec),
        ["install survival-amigos lithium None None"]
    );
    let st = a.ui.global::<ContentState>();
    assert!(st.get_sheet_latest_busy());

    let pick = |id: &str| {
        a.ui.global::<ContentState>()
            .invoke_sheet_pick_instance(id.into());
        settle();
    };
    pick("quilt-pruebas");
    versions("1.21.5", "quilt");
    let wrong_wait = st.get_sheet_latest_busy();
    // Back on the first one, its install is still on its way.
    pick("survival-amigos");
    versions("1.21.4", "fabric");
    assert!(st.get_sheet_latest_busy(), "it goes on in Survival");
    pick("quilt-pruebas");
    versions("1.21.5", "quilt");

    instalado(&a, "survival-amigos", "lithium", "Lithium");
    assert_eq!(toast(&a.ui), "Lithium instalado en Survival con amigos");
    let open = a.content.sheet_open();
    assert!(
        !wrong_wait && open,
        "on the page of another instance: spinner = {wrong_wait}, still open at the end = {open}"
    );
    assert_eq!(st.get_sheet_instance(), "quilt-pruebas");
    a.rec.take();
    click(&by_id(&a.ui, "latest-play")[0]);
    assert_eq!(
        installs(&a.rec),
        ["install quilt-pruebas lithium None None"]
    );
    instalado(&a, "quilt-pruebas", "lithium", "Lithium");
    assert!(!a.content.sheet_open(), "its own install closes it");
}

/// The project page moved to another world of the same instance while a datapack is installed in
/// the first one: the end of that install does not close it.
fn the_page_on_another_world_stays_when_the_first_one_ends() {
    let a = app("es");
    open_content(&a);
    on_kind(&a, "Datapacks");
    a.content.open_sheet("terralith");
    let st = a.ui.global::<ContentState>();
    st.invoke_sheet_pick_instance("survival-amigos".into());
    let world = |x: &str| (x.to_owned(), x.to_owned());
    a.content
        .worlds_loaded("survival-amigos", vec![world("Uno"), world("Dos")]);
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(fixtures::sample_versions("terralith", Some("1.21.4"), None)),
    );
    settle();
    click(&by_id(&a.ui, "world-select")[0]);
    elegir(&a, "Uno");
    a.rec.take();
    click(&by_id(&a.ui, "latest-play")[0]);
    assert_eq!(
        installs(&a.rec),
        ["install survival-amigos terralith None Some(\"Uno\")"]
    );
    click(&by_id(&a.ui, "world-select")[0]);
    elegir(&a, "Dos");
    let mut first = pedido("survival-amigos", "terralith", "Terralith");
    first.world = Some("Uno".into());
    a.content.install_done(&first, Ok(Outcome::default()));
    settle();
    assert!(
        a.content.sheet_open(),
        "the page closed by itself with «Dos» chosen and nothing installed there"
    );
    assert_eq!(st.get_sheet_world(), "Dos");
    click(&by_id(&a.ui, "latest-play")[0]);
    assert_eq!(
        installs(&a.rec),
        ["install survival-amigos terralith None Some(\"Dos\")"]
    );
}

/// The page closes by itself when its install ends, and takes its open menu with it.
fn the_menu_of_the_page_closes_with_it() {
    let a = anadir_a_survival();
    a.content.open_sheet("lithium");
    a.content.versions_loaded(
        a.content.versions_seq(),
        Ok(fixtures::sample_versions(
            "lithium",
            Some("1.21.4"),
            Some("fabric"),
        )),
    );
    settle();
    click(&by_id(&a.ui, "latest-play")[0]);
    click(&by_id(&a.ui, "sheet-select")[0]);
    assert!(a.ui.global::<SelectMenu>().get_open());
    instalado(&a, "survival-amigos", "lithium", "Lithium");
    assert!(!a.content.sheet_open());
    assert!(
        !a.ui.global::<SelectMenu>().get_open(),
        "the menu stays over Explore, without its page"
    );
}

/// The dialog of a server shows what applies when its instance or its account is gone: the chosen
/// value is always one of the options, or the field would be blank.
fn the_server_dialog_shows_what_applies_when_its_instance_or_account_is_gone() {
    let a = app("en");
    let mut list = fixtures::sample_servers();
    list.truncate(1);
    list[0].instance_id = Some("deleted".into());
    list[0].account_id = Some("removed".into());
    open_servers(&a);
    a.ctl.set_servers(list);
    settle();
    let st = a.ui.global::<ServersState>();
    let card = st.get_items().row_data(0).unwrap();
    assert_eq!(card.join_tooltip, "No instance assigned");
    st.invoke_edit(card.id);
    settle();
    let shown = |options: slint::ModelRc<shard_ui::SelectOption>, value: slint::SharedString| {
        options
            .iter()
            .find(|o| o.value == value)
            .map(|o| o.label.to_string())
    };
    let instance = shown(st.get_dialog_instance_options(), st.get_dialog_instance());
    let account = shown(st.get_dialog_account_options(), st.get_dialog_account());
    let default = |options: slint::ModelRc<shard_ui::SelectOption>| {
        Some(options.row_data(0).unwrap().label.to_string())
    };
    assert_eq!(
        (instance, account),
        (
            default(st.get_dialog_instance_options()),
            default(st.get_dialog_account_options())
        ),
        "(instance, account) written in the dialog"
    );
}

/// A link to an instance or an account that is gone stays while nobody touches it, and choosing
/// the option shown in its place takes it away.
fn a_server_link_that_is_gone_can_be_taken_away() {
    let a = app("en");
    let mut list = fixtures::sample_servers();
    list.truncate(1);
    list[0].instance_id = Some("deleted".into());
    list[0].account_id = Some("removed".into());
    open_servers(&a);
    a.ctl.set_servers(list);
    settle();
    let st = a.ui.global::<ServersState>();
    let id = st.get_items().row_data(0).unwrap().id;
    let save = || {
        a.rec.take();
        click(by_id(&a.ui, "filled").last().unwrap());
        a.rec.take().concat()
    };
    st.invoke_edit(id.clone());
    settle();
    let untouched = save();
    assert!(
        untouched.ends_with(r#" Some("deleted") Some("removed")"#),
        "{untouched}"
    );
    st.invoke_dialog_close();
    st.invoke_edit(id);
    settle();
    for (select, first) in [(0, "None"), (1, "Active account")] {
        click(&by_id(&a.ui, "select")[select]);
        let option = &by_id(&a.ui, "select-option")[0];
        let label = option.accessible_label().unwrap();
        assert!(label.starts_with(first), "{label}");
        click(option);
    }
    let chosen = save();
    assert!(chosen.ends_with(" None None"), "{chosen}");
}

/// A command had deleted the instance of that name; the pack installed again in the background
/// takes its id, and the list that comes after the install does not take its notice away.
fn the_notice_of_a_pack_that_takes_the_id_of_a_deleted_one() {
    let a = installing_over_a_sheet();
    click(&by_id(&a.ui, "modpack-background")[0]);
    let mut done = installed(1).unwrap();
    done.instance.created_at += 1000;
    let mut list = fixtures::sample_instances();
    assert_eq!(list[0].id, done.instance.id);
    list[0].created_at = done.instance.created_at;
    a.content.modpack_done(1, Ok(done));
    settle();
    assert_eq!(modpack_notice(&a).0, ModpackNotice::Ready);
    a.ctl.set_instances(list);
    settle();
    assert_eq!(modpack_notice(&a).0, ModpackNotice::Ready, "after the list");
}

/// An error that is on the screen changes with the language, like the rest of its page.
fn an_error_on_the_screen_follows_the_language() {
    use shard_ui::SettingsState;
    let offline = lcore::Error::Offline { url: "x".into() };
    let a = app("es");
    a.ui.set_route(Route::Content);
    a.content.shown();
    let generation = a.content.search_state().generation();
    a.content
        .page(generation, Err(Failure::new("es", &offline)));
    a.ctl
        .update_check_failed(Failure::new("es", &offline), true);
    a.servers.load_failed(&offline);
    a.ctl
        .set_failed_read(u64::MAX, Failure::new("es", &offline));
    settle();
    let written = |lang: &str| {
        let t = |k| shard_ui::i18n::text(lang, k);
        [
            t("errOffline"),
            format!("{}: {}", t("updateFailed"), t("errOffline")),
            t("errOffline"),
            t("errOffline"),
        ]
    };
    let shown = || {
        [
            a.ui.global::<ContentState>().get_error_message(),
            a.ui.global::<SettingsState>().get_update_description(),
            a.ui.global::<ServersState>().get_error(),
            a.ui.global::<shard_ui::HomeState>().get_error_message(),
        ]
        .map(|s| s.to_string())
    };
    assert_eq!(shown(), written("es"));
    a.ctl.set_language("en");
    settle();
    assert_eq!(shown(), written("en"), "[Explore, Updates, Servers, Home]");
}

#[test]
fn contenido_y_servidores() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    the_notice_of_a_pack_that_takes_the_id_of_a_deleted_one();
    busqueda_filtros_y_texto();
    sin_resultados_ofrece_salida();
    mas_resultados_al_bajar();
    mas_resultados_si_la_pagina_no_llena_la_lista();
    ficha_e_instalacion();
    ficha_con_la_instancia_de_inicio_y_respuesta_en_camino();
    a_mod_is_not_offered_to_a_vanilla_instance();
    destino_desde_una_instancia();
    el_destino_fija_los_filtros_al_llegar_la_lista();
    el_destino_cambia_de_version();
    el_destino_desaparece();
    la_instancia_de_la_ficha_desaparece();
    la_ficha_sigue_a_su_instancia();
    cambiar_de_destino();
    the_page_on_another_instance_does_not_wait_for_the_first_one();
    the_menu_of_the_page_closes_with_it();
    the_page_on_another_world_stays_when_the_first_one_ends();
    el_menu_del_destino_con_un_nombre_largo();
    el_nombre_del_destino_antes_que_su_version();
    sin_instancia_deja_el_foco_en_buscar();
    versions_that_failed_are_asked_again();
    los_controles_dicen_lo_que_se_busca();
    explorar_en_960();
    a_double_click_on_an_option_presses_nothing_behind();
    curseforge_solo_con_clave();
    a_key_that_was_not_saved_stays_in_its_dialog();
    the_key_dialog_waits_under_the_close_question();
    a_late_answer_does_not_close_the_next_key_dialog();
    a_key_that_waits_is_taken_back_by_closing_its_dialog();
    modpacks();
    modpack_en_segundo_plano();
    modpack_que_falla_en_segundo_plano();
    un_modpack_a_la_vez();
    cerrar_con_un_modpack_instalando();
    salir_desde_la_bandeja_con_un_modpack_instalando();
    el_dialogo_de_cerrar_encima_del_modpack();
    modpack_borrado();
    avisos_del_modpack();
    modpack_avisos_en_el_idioma_de_la_interfaz();
    servidores_lista_y_entrar();
    a_failed_join_is_told_on_servers();
    a_bedrock_instance_is_not_offered_for_a_server();
    servidores_estrecho_con_nombres_largos();
    servidores_dialogo();
    servidores_menu_importar_y_orden();
    the_menu_of_the_last_server_is_inside_the_window();
    the_import_menu_with_many_instances_is_inside_the_window();
    a_double_click_on_import_chooses_nothing();
    the_import_menu_without_servers_is_inside_the_window();
    the_import_menu_with_a_long_name_is_inside_the_window();
    a_double_click_on_the_dots_of_the_last_server_chooses_nothing();
    a_quick_drag_moves_a_server_of_a_long_list();
    more_results_leave_the_focus_on_its_card();
    the_wheel_does_not_move_what_is_behind_a_menu_a_dialog_or_a_page();
    a_click_on_the_edge_of_a_field_puts_the_cursor_in_it();
    a_pasted_line_break_does_not_split_a_one_line_field();
    a_double_click_in_explore_leaves_the_page_open();
    a_mod_page_does_not_offer_an_instance_without_a_loader();
    a_mod_page_cannot_install_in_an_instance_without_a_loader();
    closing_a_page_does_not_forget_its_install();
    a_page_knows_the_install_started_from_its_card();
    a_failed_install_can_be_read_when_another_one_ends();
    a_mod_page_without_instances_does_not_ask_to_choose_one();
    a_waiting_notice_does_not_cover_what_came_later();
    failures_that_come_together_are_all_read();
    a_failure_already_read_does_not_come_back();
    an_install_with_something_missing_can_be_read();
    a_new_try_that_ends_well_replaces_its_failure();
    a_failure_does_not_lose_a_good_notice_that_waits();
    a_new_try_drops_the_waiting_notice_of_the_one_before();
    the_server_dialog_shows_what_applies_when_its_instance_or_account_is_gone();
    a_server_link_that_is_gone_can_be_taken_away();
    an_error_on_the_screen_follows_the_language();
}
