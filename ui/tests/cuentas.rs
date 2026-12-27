//! Interaction tests of accounts and skins (phase 2): real clicks and keyboard on the UI;
//! the core actions are recorded (`fixtures::Recorder`) and the test delivers their results
//! to the controller, as `accounts_backend` would. The assertions are about what is
//! requested from the core and about the UI state, not about pixels.
//!
//! A single `#[test]`: the Slint test backend starts once per process.

mod comun;
use comun::teclado::{enter, focused, quitar_foco, tab};
use comun::{
    NoActions, all_by_label as by_label, by_id, click_y_settle as click, settle, type_text,
};

use std::rc::Rc;

use i_slint_core::window::WindowInner;
use shard_ui::accounts::{Account, Accounts, Login};
use shard_ui::controller::Controller;
use shard_ui::errors::Failure;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::skins::{Apply, Skins};
use shard_ui::{AccountsState, LoginPhase, MainWindow, Route, SkinsState};
use slint::platform::{Clipboard, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, Model};

struct App {
    ui: MainWindow,
    acc: Rc<Accounts>,
    skins: Rc<Skins>,
    rec: Recorder,
    /// Login clock (ms), which the test advances.
    clock: Rc<std::cell::Cell<u64>>,
}

fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    // The controller turns on the animated background according to the preferences.
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let clock = Rc::new(std::cell::Cell::new(0));
    let c = clock.clone();
    let acc = Accounts::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(move || c.get()),
    );
    let skins = Skins::new(&ui, ctl, acc.clone(), Box::new(rec.clone()));
    assert_eq!(rec.take(), ["load"]);
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    // The active account is a Microsoft one: Skins requests its profile.
    assert_eq!(rec.take(), ["profile a1"]);
    ui.show().unwrap();
    settle();
    App {
        ui,
        acc,
        skins,
        rec,
        clock,
    }
}

/// Pixels of the main viewer (without the rest of the screen).
fn stage_pixels(ui: &MainWindow) -> Vec<u8> {
    let snap = ui.window().take_snapshot().unwrap();
    let e = &by_id(ui, "stage")[0];
    let (p, sz) = (e.absolute_position(), e.size());
    let w = snap.width() as usize;
    let mut out = Vec::new();
    // Without the preview label (above) or the help (below).
    for y in (p.y + 60.0) as usize..(p.y + sz.height - 40.0) as usize {
        let row =
            &snap.as_bytes()[(y * w + p.x as usize) * 4..(y * w + (p.x + sz.width) as usize) * 4];
        out.extend_from_slice(row);
    }
    out
}

fn toast(ui: &MainWindow) -> String {
    ui.get_toast_message().to_string()
}

fn clipboard(ui: &MainWindow) -> Option<String> {
    WindowInner::from_pub(ui.window())
        .context()
        .platform()
        .clipboard_text(Clipboard::DefaultClipboard)
}

fn panel_cambia_de_cuenta_y_quita_con_confirmacion() {
    let a = app("es");
    // The avatar in the rail opens the panel with the two accounts.
    click(&by_label(&a.ui, "NadiaK")[0]);
    assert!(a.ui.global::<AccountsState>().get_panel_open());
    assert_eq!(by_id(&a.ui, "account").len(), 2);

    // Click on the active one: nothing; on the other: it is activated.
    click(&by_id(&a.ui, "account")[0]);
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "account")[1]);
    assert_eq!(a.rec.take(), ["activate a2"]);
    a.acc.activated(Ok(()));
    assert_eq!(a.rec.take(), ["load"]);
    let mut list = fixtures::sample_accounts();
    list[0].active = false;
    list[1].active = true;
    a.acc.set_accounts(Ok(list));
    settle();
    assert_eq!(a.ui.get_account().name, "Pruebas_01");

    // Remove asks for confirmation; «Cancelar» removes nothing.
    click(&by_id(&a.ui, "account-remove")[0]);
    assert_eq!(a.ui.global::<AccountsState>().get_remove_name(), "NadiaK");
    assert_eq!(by_id(&a.ui, "confirm-remove").len(), 1);
    click(&by_label(&a.ui, "Cancelar")[0]);
    assert!(by_id(&a.ui, "confirm-remove").is_empty());
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "account-remove")[0]);
    click(&by_label(&a.ui, "Quitar").last().unwrap().clone());
    assert_eq!(a.rec.take(), ["remove a1 NadiaK"]);
    a.acc.removed("NadiaK", Ok(()));
    assert_eq!(toast(&a.ui), "Cuenta «NadiaK» quitada");
    assert_eq!(a.rec.take(), ["load"]);

    // An error when switching accounts shows a notice.
    a.acc.activated(Err(Failure {
        kind: "io".into(),
        cause: None,
        message: "x".into(),
        detail: "y".into(),
    }));
    assert!(a.ui.get_toast_error());
}

/// A list that does not fit opens with the active account in sight, the only one with a mark, and
/// ends or starts at half a row, so that it shows there is more.
fn una_lista_larga_se_ve_cortada_y_con_la_activa() {
    let a = app("es");
    let st = a.ui.global::<AccountsState>();
    // Which one is active and how many rows down the list it shows.
    for (active, down) in [(0, 0.0), (8, 8.0), (9, 8.0), (10, 8.5)] {
        let many = (0..11).map(|i| Account {
            id: format!("c{i}"),
            name: format!("Cuenta_{i:02}"),
            microsoft: false,
            unavailable: false,
            skin_url: None,
            active: i == active,
        });
        st.set_panel_open(false);
        a.acc.set_accounts(Ok(many.collect()));
        settle();
        st.set_panel_open(true);
        settle();
        let title = &by_id(&a.ui, "txt-panel-title")[0];
        let top = title.absolute_position().y + title.size().height + 12.0;
        // The gap over the actions: 8 + 1 + 8.
        let bottom = by_id(&a.ui, "action")[0].absolute_position().y - 17.0;
        assert_eq!((bottom - top) / 58.0, 9.5, "activa {active}");
        // The rows out of sight are not among the elements.
        let name = format!("Cuenta_{active:02}");
        let row = by_id(&a.ui, "account")
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some(name.as_str()))
            .expect("the active account is in sight");
        assert_eq!((row.absolute_position().y - top) / 58.0, down, "{name}");
    }
}

fn alta_offline_valida_el_nombre() {
    let a = app("en");
    click(&by_label(&a.ui, "NadiaK")[0]);
    click(&by_label(&a.ui, "Add offline account")[0]);
    assert!(!a.ui.global::<AccountsState>().get_panel_open());
    assert!(a.ui.global::<AccountsState>().get_offline_open());
    // The field has the focus: typing goes straight in.
    type_text(&a.ui, "ab");
    click(&by_label(&a.ui, "Add")[0]);
    assert!(a.rec.take().is_empty(), "nombre corto: no se pide nada");
    assert!(!by_label(&a.ui, "Use 3–16 characters: letters, digits or underscore.").is_empty());
    type_text(&a.ui, "c_9");
    // Enter also submits.
    a.ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "\n".into() });
    a.ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "\n".into() });
    settle();
    assert_eq!(a.rec.take(), ["offline abc_9"]);
    assert!(a.ui.global::<AccountsState>().get_offline_busy());

    // Core error: it stays open and shows it.
    a.acc.offline_added(
        a.acc.credentials_attempt(),
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "Disk error".into(),
            detail: "io: denied".into(),
        }),
    );
    settle();
    assert!(a.ui.global::<AccountsState>().get_offline_open());
    assert!(!by_label(&a.ui, "Disk error").is_empty());

    // Cancel while saving and submit another: the result of the first submit does not touch
    // the new dialog (if it was saved, it only refreshes the list).
    click(&by_label(&a.ui, "Add")[0]);
    a.rec.take();
    let first = a.acc.credentials_attempt();
    click(&by_label(&a.ui, "Cancel")[0]);
    a.ui.global::<AccountsState>().invoke_add_offline();
    settle();
    // Open without submitting: it does not touch it either.
    a.acc.offline_added(
        first,
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "Viejo".into(),
            detail: String::new(),
        }),
    );
    settle();
    assert!(
        a.ui.global::<AccountsState>().get_offline_open()
            && !a.ui.global::<AccountsState>().get_offline_busy()
    );
    assert!(by_label(&a.ui, "Viejo").is_empty());
    type_text(&a.ui, "abc_9");
    click(&by_label(&a.ui, "Add")[0]);
    assert_eq!(a.rec.take(), ["offline abc_9"]);
    a.acc.offline_added(
        first,
        Err(Failure {
            kind: "io".into(),
            cause: None,
            message: "Viejo".into(),
            detail: String::new(),
        }),
    );
    a.acc.offline_added(first, Ok("abc_9".into()));
    settle();
    assert!(
        a.ui.global::<AccountsState>().get_offline_open()
            && a.ui.global::<AccountsState>().get_offline_busy()
    );
    assert!(by_label(&a.ui, "Viejo").is_empty());
    assert_eq!(a.rec.take(), ["load"]);
    a.acc
        .offline_added(a.acc.credentials_attempt(), Ok("abc_9".into()));
    settle();
    assert!(!a.ui.global::<AccountsState>().get_offline_open());
    assert_eq!(toast(&a.ui), "Account “abc_9” added");
    assert_eq!(a.rec.take(), ["load"]);
}

fn login_de_microsoft_con_codigo_y_caducidad() {
    let a = app("es");
    let st = a.ui.global::<AccountsState>();
    click(&by_label(&a.ui, "NadiaK")[0]);
    click(&by_label(&a.ui, "Añadir cuenta de Microsoft")[0]);
    assert_eq!(a.rec.take(), ["login 1"]);
    assert!(st.get_login_open());
    assert_eq!(st.get_login_phase(), LoginPhase::Requesting);

    a.acc.login_code(1, fixtures::sample_device_code());
    settle();
    assert_eq!(st.get_login_phase(), LoginPhase::Code);
    assert_eq!(st.get_user_code(), "K7QF-M2XP");
    assert_eq!(st.get_verification_label(), "www.microsoft.com/link");
    assert_eq!(st.get_expires_label(), "15:00");

    // The address opens the page and copies nothing.
    let open = "open https://www.microsoft.com/link";
    click(&by_label(&a.ui, "www.microsoft.com/link")[0]);
    assert_eq!(a.rec.take(), [open]);
    assert_eq!((toast(&a.ui).as_str(), clipboard(&a.ui)), ("", None));
    // One press copies the code and opens the page.
    click(&by_label(&a.ui, "Copiar código y abrir")[0]);
    assert_eq!(a.rec.take(), [open]);
    assert_eq!(clipboard(&a.ui).as_deref(), Some("K7QF-M2XP"));
    assert_eq!(toast(&a.ui), "Copiado");
    a.ui.set_toast_message("".into());
    click(&by_label(&a.ui, "Copiar código")[0]);
    assert!(a.rec.take().is_empty(), "solo copia");
    assert_eq!(toast(&a.ui), "Copiado");

    // Time passes: the countdown goes down, warns in the last minute and at 0 it expires.
    for (secs, label, soon) in [
        (61, "13:59", false),
        (840, "1:00", false),
        (841, "0:59", true),
    ] {
        a.clock.set(secs * 1000);
        i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
        assert_eq!(
            (st.get_expires_label().as_str(), st.get_expires_soon()),
            (label, soon)
        );
    }
    a.clock.set(900_000);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    assert_eq!(st.get_login_phase(), LoginPhase::Expired);
    assert!(
        a.rec.take().is_empty(),
        "caducar no aborta: el núcleo puede estar terminando"
    );

    // «Pedir otro código» starts another attempt; a result from the old one does not count.
    click(&by_label(&a.ui, "Pedir otro código")[0]);
    assert_eq!(a.rec.take(), ["login 2"]);
    a.acc.login_done(1, "a3", "Viejo");
    assert!(st.get_login_open());
    a.acc.login_done(2, "a1", "NadiaK");
    settle();
    assert!(!st.get_login_open());
    assert_eq!(toast(&a.ui), "Sesión iniciada como NadiaK");
    assert_eq!(a.rec.take(), ["load"]);

    // Cancelar cierra y aborta.
    st.invoke_add_microsoft();
    settle();
    a.rec.take();
    click(&by_label(&a.ui, "Cancelar")[0]);
    assert!(!st.get_login_open());
    assert_eq!(a.rec.take(), ["cancel-login"]);
    assert_eq!(a.acc.login_state(), Login::Closed);

    // Core error: error note and «Reintentar».
    st.invoke_add_microsoft();
    settle();
    let attempt: u64 = a.rec.take()[0]
        .trim_start_matches("login ")
        .parse()
        .unwrap();
    a.acc.login_failed(
        attempt,
        Failure {
            kind: "network".into(),
            cause: None,
            message: "Sin red".into(),
            detail: "network: x".into(),
        },
    );
    settle();
    assert_eq!(st.get_login_phase(), LoginPhase::Failed);
    assert!(!by_label(&a.ui, "Sin red").is_empty());
    assert!(!by_label(&a.ui, "Reintentar").is_empty());
}

fn skins_cambiar_modelo_capa_y_restablecer() {
    let a = app("es");
    a.ui.set_route(Route::Skins);
    settle();
    let st = a.ui.global::<SkinsState>();
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    let mut asked = a.rec.take();
    asked.sort();
    assert_eq!(
        asked,
        [
            format!("texture {}", fixtures::CAPE_1_URL),
            format!("texture {}", fixtures::CAPE_2_URL),
            format!("texture {}", fixtures::SKIN_URL)
        ]
    );
    for url in [
        fixtures::SKIN_URL,
        fixtures::CAPE_1_URL,
        fixtures::CAPE_2_URL,
    ] {
        a.skins
            .texture_loaded(url, Some(fixtures::sample_texture(url)));
    }
    settle();
    assert!(st.get_has_texture());
    assert!(st.get_slim());
    assert!(!st.get_can_apply());
    // One surface, with the two still sides on it.
    assert_eq!(by_id(&a.ui, "stage").len(), 1);
    assert_eq!(by_id(&a.ui, "skin-side").len(), 2);

    // Switching to «Clásica» repaints the viewer with 4-wide arms and allows applying.
    let before = stage_pixels(&a.ui);
    click(&by_label(&a.ui, "Clásica")[0]);
    assert_ne!(before, stage_pixels(&a.ui), "el visor no cambió de modelo");
    click(&by_label(&a.ui, "Delgada")[0]);
    // Switching to «Clásica» allows applying: same texture, other arms.
    click(&by_label(&a.ui, "Clásica")[0]);
    assert!(!st.get_slim() && st.get_can_apply());
    click(&by_id(&a.ui, "apply")[0]);
    assert_eq!(
        a.rec.take(),
        [format!(
            "apply a1 {:?}",
            Apply::Model {
                url: fixtures::SKIN_URL.into(),
                slim: false
            }
        )]
    );
    assert!(st.get_busy());
    a.skins.changed(
        "a1",
        a.skins.apply_turn(),
        false,
        Ok(fixtures::sample_profile()),
    );
    settle();
    assert_eq!(toast(&a.ui), "Skin actualizada");
    assert!(st.get_slim(), "vuelve al modelo de la skin actual");
    assert_eq!(a.rec.take(), ["load"], "refresca la cara de la cuenta");

    // URL: the field enables «Aplicar».
    click(&by_label(&a.ui, "URL")[0]);
    assert!(st.get_from_url());
    click(&by_id(&a.ui, "url")[0]);
    type_text(&a.ui, "https://x.y/s.png");
    assert!(st.get_can_apply());
    click(&by_id(&a.ui, "apply")[0]);
    assert_eq!(
        a.rec.take(),
        [format!(
            "apply a1 {:?}",
            Apply::Url {
                url: "https://x.y/s.png".into(),
                slim: true
            }
        )]
    );
    a.skins.changed(
        "a1",
        a.skins.apply_turn(),
        false,
        Err(Failure {
            kind: "network".into(),
            cause: None,
            message: "Sin red".into(),
            detail: String::new(),
        }),
    );
    settle();
    assert_eq!(toast(&a.ui), "Sin red");
    assert!(a.ui.get_toast_error());

    // Capes: «Aniversario» and then «Sin capa».
    let capes = st.get_capes();
    let labels: Vec<String> = (0..capes.row_count())
        .map(|i| capes.row_data(i).unwrap().label.to_string())
        .collect();
    assert_eq!(labels, ["Sin capa", "Pionera", "Aniversario"]);
    click(&by_label(&a.ui, "Pionera")[0]);
    assert!(a.rec.take().is_empty(), "la puesta no se vuelve a pedir");
    click(&by_label(&a.ui, "Aniversario")[0]);
    assert_eq!(a.rec.take(), ["cape a1 c2"]);
    click(&by_label(&a.ui, "Sin capa")[0]);
    assert!(a.rec.take().is_empty(), "una a la vez");
    let mut p = fixtures::sample_profile();
    p.capes[0].active = false;
    p.capes[1].active = true;
    a.skins.cape_done("a1", a.skins.cape_turn(), Ok(p));
    settle();
    click(&by_label(&a.ui, "Sin capa")[0]);
    assert_eq!(a.rec.take(), ["cape a1 -"]);
    a.skins
        .cape_done("a1", a.skins.cape_turn(), Ok(fixtures::sample_profile()));
    settle();

    // With the keyboard: the focus stays on the cape while it is applied and afterwards.
    let on_it = || focused(&a.ui).is_some_and(|f| f.id == "cape" && f.etiqueta == "Aniversario");
    let reached = (0..60).any(|_| {
        tab(&a.ui);
        on_it()
    });
    assert!(reached, "Tab no llega a la capa");
    enter(&a.ui);
    assert_eq!(a.rec.take(), ["cape a1 c2"]);
    // Neither does a click on another one, which has to wait, take it away.
    click(&by_label(&a.ui, "Sin capa")[0]);
    assert!(a.rec.take().is_empty(), "una a la vez");
    assert!(on_it(), "el foco se fue a {:?}", focused(&a.ui));
    let mut p = fixtures::sample_profile();
    p.capes[0].active = false;
    p.capes[1].active = true;
    a.skins.cape_done("a1", a.skins.cape_turn(), Ok(p));
    settle();
    assert!(on_it(), "el foco se fue a {:?}", focused(&a.ui));

    // Reset asks for confirmation.
    click(&by_id(&a.ui, "reset")[0]);
    assert_eq!(by_id(&a.ui, "confirm-reset").len(), 1);
    click(&by_label(&a.ui, "Restablecer").last().unwrap().clone());
    assert_eq!(a.rec.take(), ["reset a1"]);
    a.skins.changed(
        "a1",
        a.skins.apply_turn(),
        true,
        Ok(fixtures::sample_profile()),
    );
    settle();
    assert_eq!(toast(&a.ui), "Skin restablecida");
    assert_eq!(a.rec.take(), ["load"]);

    // Dragging rotates the model; double click returns it to the initial angle.
    let before = stage_pixels(&a.ui);
    let st0 = &by_id(&a.ui, "stage")[0];
    let (p, sz) = (st0.absolute_position(), st0.size());
    let at =
        |dx: f32| slint::LogicalPosition::new(p.x + sz.width / 2.0 + dx, p.y + sz.height / 2.0);
    let w = a.ui.window();
    w.dispatch_event(WindowEvent::PointerPressed {
        position: at(0.0),
        button: PointerEventButton::Left,
    });
    for dx in [10.0, 30.0, 60.0] {
        w.dispatch_event(WindowEvent::PointerMoved { position: at(dx) });
    }
    w.dispatch_event(WindowEvent::PointerReleased {
        position: at(60.0),
        button: PointerEventButton::Left,
    });
    settle();
    assert_ne!(before, stage_pixels(&a.ui), "arrastrar no giró el modelo");
    for _ in 0..2 {
        w.dispatch_event(WindowEvent::PointerPressed {
            position: at(0.0),
            button: PointerEventButton::Left,
        });
        w.dispatch_event(WindowEvent::PointerReleased {
            position: at(0.0),
            button: PointerEventButton::Left,
        });
    }
    settle();
    assert!(before == stage_pixels(&a.ui), "doble clic no lo centró");

    // Chosen PNG: it is read and, if it is not a skin, it shows a notice and does not allow
    // applying.
    click(&by_label(&a.ui, "Archivo PNG")[0]);
    click(&by_id(&a.ui, "pick")[0]);
    assert_eq!(a.rec.take(), ["pick"]);
    a.skins.file_picked(Some("/tmp/mala.png".into()));
    assert_eq!(a.rec.take(), ["local /tmp/mala.png"]);
    a.skins.local_loaded("/tmp/mala.png", None);
    settle();
    assert!(st.get_preview_error() && !st.get_can_apply());
    assert_eq!(st.get_file_name(), "mala.png");
    a.skins.file_picked(Some("/tmp/buena.png".into()));
    a.rec.take();
    a.skins
        .local_loaded("/tmp/buena.png", Some(shard_ui::skin::sample_skin()));
    settle();
    assert!(st.get_preview() && st.get_can_apply());
    click(&by_id(&a.ui, "apply")[0]);
    assert_eq!(
        a.rec.take(),
        [format!(
            "apply a1 {:?}",
            Apply::Upload {
                path: "/tmp/buena.png".into(),
                slim: true
            }
        )]
    );
}

fn skins_resultados_viejos_y_reintentos() {
    let a = app("es");
    a.ui.set_route(Route::Skins);
    let st = a.ui.global::<SkinsState>();
    // A texture that could not be downloaded is requested again with the profile.
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    a.rec.take();
    a.skins.texture_loaded(fixtures::SKIN_URL, None);
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    assert_eq!(a.rec.take(), [format!("texture {}", fixtures::SKIN_URL)]);
    a.skins.texture_loaded(
        fixtures::SKIN_URL,
        Some(fixtures::sample_texture(fixtures::SKIN_URL)),
    );
    settle();

    // Apply on a1 and switch account before it answers.
    click(&by_label(&a.ui, "Clásica")[0]);
    click(&by_id(&a.ui, "apply")[0]);
    a.rec.take();
    let other = shard_ui::accounts::Account {
        id: "a3".into(),
        name: "Otra".into(),
        microsoft: true,
        unavailable: false,
        skin_url: None,
        active: true,
    };
    let mut list = fixtures::sample_accounts();
    list[0].active = false;
    list.push(other);
    a.acc.set_accounts(Ok(list));
    assert_eq!(a.rec.take(), ["profile a3"]);
    assert!(!st.get_busy());
    a.ui.set_toast_message("".into());
    a.skins
        .changed("a1", 1, false, Ok(fixtures::sample_profile()));
    a.skins.cape_done("a1", 1, Ok(fixtures::sample_profile()));
    settle();
    // The result of a1 does not overwrite a3 (which is still loading its profile) and shows no
    // notice.
    assert_eq!(st.get_state(), shard_ui::LoadState::Loading);
    assert_eq!(toast(&a.ui), "");
    assert!(a.rec.take().is_empty());

    // A → B → A with a cape on the way: the read of A requested afterwards arrives after the
    // cape result and does not overwrite it.
    a.acc.set_accounts(Ok(fixtures::sample_accounts()));
    assert_eq!(a.rec.take(), ["profile a1"]);
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    settle();
    click(&by_label(&a.ui, "Aniversario")[0]);
    assert_eq!(a.rec.take(), ["cape a1 c2"]);
    st.invoke_retry();
    assert_eq!(a.rec.take(), ["profile a1"]);
    let stale = a.skins.profile_seq();
    let mut newer = fixtures::sample_profile();
    newer.capes[0].active = false;
    newer.capes[1].active = true;
    a.skins.cape_done("a1", a.skins.cape_turn(), Ok(newer));
    a.skins
        .set_profile("a1", stale, Ok(fixtures::sample_profile()));
    settle();
    let capes = st.get_capes();
    assert!(
        capes.row_data(2).unwrap().selected,
        "manda el resultado de la capa, no la lectura vieja"
    );
}

fn skins_sin_cuenta_y_offline() {
    let a = app("en");
    a.ui.set_route(Route::Skins);
    a.acc.set_accounts(Ok(vec![]));
    settle();
    let st = a.ui.global::<SkinsState>();
    assert!(!st.get_has_account());
    let acc = a.ui.global::<AccountsState>();
    let press = |label: &str| {
        let button = by_id(&a.ui, "empty-action").remove(0);
        assert_eq!(button.accessible_label().as_deref(), Some(label));
        click(&button);
    };
    a.rec.take();
    // Straight to the Microsoft login: the panel also offers offline accounts, which have no
    // skins.
    press("Add Microsoft account");
    assert_eq!(a.rec.take(), ["login 1"]);
    assert!(acc.get_login_open() && !acc.get_panel_open());
    acc.invoke_login_cancel();

    a.acc.set_accounts(Ok(fixtures::offline_accounts()));
    settle();
    assert!(st.get_has_account() && !st.get_microsoft());
    a.rec.take();
    press("Add Microsoft account");
    assert!(acc.get_login_open());
    // The cancelled attempt was the second one.
    assert_eq!(a.rec.take(), ["login 3"]);
    acc.invoke_login_cancel();

    // With a Microsoft account in the list it is enough to switch.
    let mut list = fixtures::sample_accounts();
    list[0].active = false;
    list[1].active = true;
    a.acc.set_accounts(Ok(list));
    settle();
    assert!(!st.get_microsoft());
    a.rec.take();
    press("Switch account");
    assert!(acc.get_panel_open() && !acc.get_login_open());
    assert!(a.rec.take().is_empty());
}

/// The light behind the skin is grey: a coloured one would change how its colours are seen.
fn el_escenario_es_neutro() {
    let a = app("es");
    a.ui.set_route(Route::Skins);
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    a.skins.texture_loaded(
        fixtures::SKIN_URL,
        Some(fixtures::sample_texture(fixtures::SKIN_URL)),
    );
    settle();
    let stage = by_id(&a.ui, "stage").remove(0);
    let (p, size) = (stage.absolute_position(), stage.size());
    let snap = a.ui.window().take_snapshot().unwrap();
    let pixel = |x: f32, y: f32| {
        let i = (p.y + y) as usize * snap.width() as usize + (p.x + x) as usize;
        let c = snap.as_slice()[i];
        [c.r, c.g, c.b]
    };
    // A corner, and the space over the head.
    let (far, near) = (pixel(10.0, size.height - 10.0), pixel(240.0, 12.0));
    for c in [far, near] {
        let spread = c.iter().max().unwrap() - c.iter().min().unwrap();
        assert!(spread <= 12, "the stage is tinted: {c:?}");
    }
    assert!(near[0] > far[0], "no light: {near:?} and {far:?}");
}

fn cuenta_antigua_visible_sin_activacion() {
    let a = app("es");
    let mut list = fixtures::sample_accounts();
    list[0].active = false;
    list.push(shard_ui::accounts::Account {
        id: "antigua".into(),
        name: "Antigua".into(),
        microsoft: false,
        unavailable: true,
        skin_url: None,
        active: true,
    });
    a.acc.set_accounts(Ok(list));
    let st = a.ui.global::<AccountsState>();
    st.set_panel_open(true);
    settle();

    let row = st.get_items().row_data(2).unwrap();
    assert!(row.unavailable && !row.active);
    assert!(!by_label(&a.ui, "No disponible").is_empty());
    a.rec.take();
    click(&by_label(&a.ui, "Antigua")[0]);
    st.invoke_select("antigua".into());
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "account-remove")[2]);
    assert_eq!(st.get_remove_id(), "antigua");
}

// The labeled field (LabeledField) has its name above, still, and a click on it goes to the
// field. It also scrolls to the cursor: with a name that does not fit, the end is seen, and
// when going back to the start it returns to its place.
fn campo_con_etiqueta_se_desplaza_hasta_el_cursor() {
    let a = app("en");
    click(&by_label(&a.ui, "NadiaK")[0]);
    click(&by_label(&a.ui, "Add offline account")[0]);
    let field = by_id(&a.ui, "field").into_iter().next().unwrap();
    let part = |id: &str| {
        field
            .query_descendants()
            .match_id(format!("LabeledField::{id}"))
            .find_first()
            .unwrap()
    };
    let (input, label, frame) = (part("input"), part("lab"), part("box"));
    let label_end = || label.absolute_position().y + label.size().height;
    let empty = label_end();
    assert!(empty <= frame.absolute_position().y, "the name is above");
    quitar_foco(&a.ui);
    assert_eq!(focused(&a.ui), None);
    click(&label);
    type_text(&a.ui, "a");
    assert_eq!(field.accessible_value().as_deref(), Some("a"));
    assert_eq!(label_end(), empty, "the name does not move");
    field.set_accessible_value("");
    settle();

    let x0 = input.absolute_position().x;
    // Right edge of the text area (12 margin on the right).
    let right = field.absolute_position().x + field.size().width - 12.0;
    let name = "nombre_demasiado_largo_".repeat(4);
    type_text(&a.ui, &name);
    assert!(
        input.size().width > field.size().width,
        "ancho {}",
        input.size().width
    );
    let end = input.absolute_position().x + input.size().width;
    assert!(
        end <= right + 0.5 && end > right - 4.0,
        "final {end}, visible hasta {right}"
    );
    // To the start with arrow keys (Home does not move the cursor on macOS).
    let left: slint::SharedString = slint::platform::Key::LeftArrow.into();
    for _ in 0..name.chars().count() {
        a.ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: left.clone() });
        a.ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: left.clone() });
    }
    settle();
    assert_eq!(input.absolute_position().x, x0);
    a.ui.global::<AccountsState>().set_offline_open(false);
    settle();
}

/// The note «there's no account to play with» goes away once there is one, on every instance
/// that shows it. A launch that failed for another reason keeps its note.
fn an_account_takes_the_no_account_note_away() {
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec), Box::new(|| 0));
    acc.set_accounts(Ok(Vec::new()));
    let fails = |id: &str, e: lcore::Error| {
        let failure = shard_ui::launch::Failure::from_error(&e);
        ctl.model
            .borrow_mut()
            .launches
            .force(id, shard_ui::instances::Phase::Error, Some(failure));
        ctl.refresh();
    };
    let no_account = || lcore::Error::AccountNotFound(String::new());
    fails("survival-amigos", no_account());
    fails("vanilla-puro", no_account());
    fails(
        "create-aeronautica",
        lcore::Error::InstanceRunning("create-aeronautica".into()),
    );
    let note = |id: &str| ctl.launch_failure(id).present;
    // Reading the list again, still empty, changes nothing: the note is still true.
    acc.set_accounts(Ok(Vec::new()));
    assert!(note("survival-amigos"));

    acc.set_accounts(Ok(fixtures::offline_accounts()));
    assert!(ui.get_account().present, "the avatar shows the account");
    for id in ["survival-amigos", "vanilla-puro"] {
        assert!(
            !note(id),
            "{id} still says there is no account: «{}»",
            ctl.launch_failure(id).title
        );
        let phase = ctl.model.borrow().launches.phase(id);
        assert_eq!(phase, shard_ui::instances::Phase::Idle);
    }
    assert!(
        note("create-aeronautica"),
        "that one is about something else"
    );
}

/// The accounts are read on each return to the window: one reading that fails does not leave the
/// person without an account.
fn a_failed_reading_keeps_the_known_accounts() {
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let acc = Accounts::new(&ui, ctl, Box::new(Recorder::default()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    let name = ui.get_account().name;
    acc.set_accounts(Err(Failure::new(
        "en",
        &lcore::Error::Io {
            path: "accounts.json".into(),
            source: std::io::Error::other("busy"),
        },
    )));
    assert!(ui.get_account().present);
    assert_eq!(ui.get_account().name, name);
}

/// Signing in again, as the note asks, takes it away. Signing in to another account does not: the
/// expired one is still the one that plays.
fn signing_in_again_takes_the_expired_note_away() {
    use lcore::auth::AuthError;
    for e in [AuthError::SessionExpired, AuthError::RefreshTokenMissing] {
        let ui = MainWindow::new().unwrap();
        let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(NoActions));
        ctl.set_instances(fixtures::sample_instances());
        let rec = Recorder::default();
        let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec), Box::new(|| 0));
        acc.set_accounts(Ok(fixtures::sample_accounts()));
        let id = "survival-amigos";
        assert!(ctl.model.borrow_mut().launches.begin(id));
        let failure = shard_ui::launch::Failure::from_error(&lcore::Error::Auth(e));
        ctl.launch_done(id, Err(failure));
        let note = || ctl.launch_failure(id).present;
        // Reading the list again says nothing about the session.
        acc.set_accounts(Ok(fixtures::sample_accounts()));
        assert!(note());

        ui.global::<AccountsState>().invoke_add_microsoft();
        acc.login_done(1, "a2", "Pruebas_01");
        assert!(note(), "the account that plays is still signed out");

        ui.global::<AccountsState>().invoke_add_microsoft();
        acc.login_done(2, "a1", "NadiaK");
        assert!(!note(), "still says: «{}»", ctl.launch_failure(id).detail);
    }
}

/// Choosing another account takes away the note of the one whose session expired: Play uses the
/// new one.
fn choosing_another_account_takes_the_expired_note_away() {
    use lcore::auth::AuthError;
    for e in [AuthError::SessionExpired, AuthError::RefreshTokenMissing] {
        let ui = MainWindow::new().unwrap();
        let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(NoActions));
        ctl.set_instances(fixtures::sample_instances());
        let rec = Recorder::default();
        let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec), Box::new(|| 0));
        let mut list = fixtures::sample_accounts();
        acc.set_accounts(Ok(list.clone()));
        let id = "survival-amigos";
        assert!(ctl.model.borrow_mut().launches.begin(id));
        let failure = shard_ui::launch::Failure::from_error(&lcore::Error::Auth(e));
        ctl.launch_done(id, Err(failure));
        let note = || ctl.launch_failure(id).present;
        acc.set_accounts(Ok(list.clone()));
        assert!(note(), "the same account still plays");
        let unread =
            shard_ui::errors::Failure::new("en", &lcore::Error::Offline { url: "x".into() });
        acc.set_accounts(Err(unread));
        acc.set_accounts(Ok(list.clone()));
        assert!(note(), "a list that could not be read changes no account");

        for a in &mut list {
            a.active = a.id == "a2";
        }
        acc.activated(Ok(()));
        acc.set_accounts(Ok(list));
        settle();
        assert!(
            !note(),
            "with Pruebas_01 it still says: «{}»",
            ctl.launch_failure(id).detail
        );
    }
}

/// The account is changed while its session is still being checked: the late answer is told, but
/// it does not stay next to the new one.
fn an_expired_answer_after_choosing_another_account_leaves_no_note() {
    use shard_ui::instances::Phase;
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "en", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    let rec = Recorder::default();
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec), Box::new(|| 0));
    let mut list = fixtures::sample_accounts();
    acc.set_accounts(Ok(list.clone()));
    let id = "survival-amigos";
    let expired = || {
        let e = lcore::Error::Auth(lcore::auth::AuthError::SessionExpired);
        ctl.launch_done(id, Err(shard_ui::launch::Failure::from_error(&e)));
        ctl.model.borrow().launches.phase(id)
    };
    assert!(ctl.model.borrow_mut().launches.begin(id));
    for a in &mut list {
        a.active = a.id == "a2";
    }
    acc.set_accounts(Ok(list));
    let phase = expired();
    let note = ctl.launch_failure(id);
    assert_eq!(phase, Phase::Idle, "with Pruebas_01: «{}»", note.detail);
    assert!(ui.get_toast_error() && toast(&ui).contains("session expired"));

    // The next one plays with the new account: its note stays.
    assert!(ctl.model.borrow_mut().launches.begin(id));
    assert_eq!(expired(), Phase::Error);
}

/// Minecraft Services answered and did not accept the link: it is not a lost connection.
fn a_rejected_skin_link_is_not_a_lost_connection() {
    let a = app("en");
    a.ui.set_route(Route::Skins);
    settle();
    let st = a.ui.global::<SkinsState>();
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    settle();
    click(&by_label(&a.ui, "URL")[0]);
    click(&by_id(&a.ui, "url")[0]);
    type_text(&a.ui, "https://x.y/page.html");
    click(&by_id(&a.ui, "apply")[0]);
    assert!(st.get_busy());
    a.skins.changed(
        "a1",
        a.skins.apply_turn(),
        false,
        Err(Failure::new(
            "en",
            &lcore::Error::HttpStatus {
                status: 400,
                url: "https://api.minecraftservices.com/minecraft/profile/skins".into(),
            },
        )),
    );
    settle();
    assert!(a.ui.get_toast_error() && !st.get_busy());
    assert_ne!(toast(&a.ui), shard_ui::i18n::text("en", "errNetwork"));
}

/// Changing only the model sends no image: the notice is not about a PNG.
fn a_rejected_model_does_not_blame_the_png() {
    let a = app("en");
    a.ui.set_route(Route::Skins);
    settle();
    let st = a.ui.global::<SkinsState>();
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    settle();
    let error = lcore::Error::HttpStatus {
        status: 400,
        url: "https://api.minecraftservices.com/minecraft/profile/skins".into(),
    };
    let rejected = || {
        click(&by_id(&a.ui, "apply")[0]);
        assert!(st.get_busy());
        let f = Failure::new("en", &error);
        a.skins.changed("a1", a.skins.apply_turn(), false, Err(f));
        settle();
        toast(&a.ui)
    };
    let png = shard_ui::i18n::text("en", "skinsInvalidPng");
    click(&by_label(&a.ui, "Classic")[0]);
    assert_ne!(rejected(), png);
    // With a link there is an image, and it does say so.
    click(&by_label(&a.ui, "URL")[0]);
    click(&by_id(&a.ui, "url")[0]);
    type_text(&a.ui, "https://x.y/page.html");
    assert_eq!(rejected(), png);
}

/// «Vuelve a iniciar sesión», says Skins. Once it is done, it reads the profile again.
fn signing_in_again_takes_the_expired_session_away() {
    let a = app("es");
    a.ui.set_route(Route::Skins);
    a.skins.set_profile(
        "a1",
        a.skins.profile_seq(),
        Err(Failure {
            kind: "auth_session_expired".into(),
            cause: None,
            message: "La sesión ha caducado".into(),
            detail: String::new(),
        }),
    );
    settle();
    assert!(!by_label(&a.ui, "La sesión ha caducado").is_empty());

    a.ui.global::<AccountsState>().invoke_add_microsoft();
    assert_eq!(a.rec.take(), ["login 1"]);
    a.acc.login_done(1, "a1", "NadiaK");
    // The same account comes back, active as it was.
    a.acc.set_accounts(Ok(fixtures::sample_accounts()));
    settle();
    let asked = a.rec.take();
    assert!(asked.contains(&"profile a1".to_owned()), "asked {asked:?}");
    assert!(by_label(&a.ui, "La sesión ha caducado").is_empty());
}

/// Applying a skin takes a while: what is typed meanwhile for the next one stays.
fn what_is_typed_while_a_skin_is_applied_stays() {
    let a = app("es");
    a.ui.set_route(Route::Skins);
    a.skins
        .set_profile("a1", a.skins.profile_seq(), Ok(fixtures::sample_profile()));
    settle();
    let st = a.ui.global::<SkinsState>();
    click(&by_label(&a.ui, "URL")[0]);
    click(&by_id(&a.ui, "url")[0]);
    type_text(&a.ui, "https://x.y/a.png");
    click(&by_id(&a.ui, "apply")[0]);
    assert!(st.get_busy());
    click(&by_id(&a.ui, "url")[0]);
    type_text(&a.ui, "?b");
    let typed = st.get_url();
    let model = !st.get_slim();
    st.invoke_slim_changed(model);
    a.skins.changed(
        "a1",
        a.skins.apply_turn(),
        false,
        Ok(fixtures::sample_profile()),
    );
    settle();
    assert_eq!((st.get_url(), st.get_slim()), (typed, model));
    // What was applied is not left there to be applied again.
    click(&by_id(&a.ui, "apply")[0]);
    a.skins.changed(
        "a1",
        a.skins.apply_turn(),
        false,
        Ok(fixtures::sample_profile()),
    );
    settle();
    assert_eq!(st.get_url(), "");
}

/// The tile that takes the cape off is written in the language of the page, also after changing it.
fn the_cape_tiles_follow_the_language() {
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    let rec = Recorder::default();
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    let skins = Skins::new(&ui, ctl.clone(), acc.clone(), Box::new(rec));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    let mut profile = fixtures::sample_profile();
    profile.capes[0].alias = None;
    skins.set_profile("a1", skins.profile_seq(), Ok(profile));
    ui.set_route(Route::Skins);
    ui.show().unwrap();
    settle();
    let written = |lang: &str| {
        ["skinsNoCape", "skinsCape"]
            .map(|k| !by_label(&ui, &shard_ui::i18n::text(lang, k)).is_empty())
    };
    assert_eq!((written("es"), written("en")), ([true; 2], [false; 2]));
    ctl.set_language("en");
    settle();
    assert_eq!((written("en"), written("es")), ([true; 2], [false; 2]));
    // The error of the page, too.
    let offline = Failure::new("en", &lcore::Error::Offline { url: "x".into() });
    skins.set_profile("a1", skins.profile_seq(), Err(offline));
    ctl.set_language("es");
    assert_eq!(
        ui.global::<SkinsState>().get_error_message(),
        shard_ui::i18n::text("es", "errOffline")
    );
}

/// A face that could not be downloaded is asked for again the next time the accounts are read.
fn a_failed_face_is_asked_for_again() {
    let a = app("en");
    let read = || {
        let mut list = fixtures::sample_accounts();
        list[0].skin_url = Some("https://textures.example/a1".into());
        a.acc.set_accounts(Ok(list));
        a.rec.take()
    };
    let asked = ["face https://textures.example/a1"];
    assert_eq!(read(), asked);
    assert!(read().is_empty(), "it is already on its way");
    a.acc.face_loaded("https://textures.example/a1", None);
    assert_eq!(read(), asked);
    a.acc
        .face_loaded("https://textures.example/a1", Some(vec![255; 8 * 8 * 4]));
    assert!(read().is_empty(), "it is already here");
}

#[test]
fn cuentas_y_skins() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    panel_cambia_de_cuenta_y_quita_con_confirmacion();
    a_failed_face_is_asked_for_again();
    una_lista_larga_se_ve_cortada_y_con_la_activa();
    cuenta_antigua_visible_sin_activacion();
    alta_offline_valida_el_nombre();
    campo_con_etiqueta_se_desplaza_hasta_el_cursor();
    login_de_microsoft_con_codigo_y_caducidad();
    skins_cambiar_modelo_capa_y_restablecer();
    skins_resultados_viejos_y_reintentos();
    a_rejected_skin_link_is_not_a_lost_connection();
    a_rejected_model_does_not_blame_the_png();
    skins_sin_cuenta_y_offline();
    an_account_takes_the_no_account_note_away();
    a_failed_reading_keeps_the_known_accounts();
    signing_in_again_takes_the_expired_note_away();
    signing_in_again_takes_the_expired_session_away();
    what_is_typed_while_a_skin_is_applied_stays();
    the_cape_tiles_follow_the_language();
    el_escenario_es_neutro();
    choosing_another_account_takes_the_expired_note_away();
    an_expired_answer_after_choosing_another_account_leaves_no_note();
}
