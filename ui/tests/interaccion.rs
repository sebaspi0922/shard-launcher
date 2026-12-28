//! Interaction tests: real clicks and keyboard (window events) on the UI with the sample
//! data, and assertions on the state of Rust and of the UI, not on pixels.
//!
//! A single `#[test]` because Slint's test backend starts once per process; each case uses
//! a new window.

mod comun;
use comun::{
    by_id, by_label, click_y_settle as click, double_click_at, edges, mixta, settle, shared_point,
    teclado, type_text,
};

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use i_slint_backend_testing::testing_backend::mock_elapsed_time;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use lcore::events::{Event, LogStream, ProgressUnit};
use lcore::settings::CloseBehavior;
use shard_ui::Chrome;
use shard_ui::controller::{Actions, Controller};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;
use shard_ui::launch::Failure;
use shard_ui::notices::{CrashNotice, StoppedGame, UpdateView};
use shard_ui::prefs::UiPrefs;
use shard_ui::theme::Style;
use shard_ui::window::{Shell, scale_changed};
use shard_ui::{
    AccountsState, Backdrop, BackdropKind, ContentRow, ContentState, Fmt, HeroSun, HomeState,
    InstContentState, InstanceState, InstanceTab, InstancesState, LaunchPhase, LoadState,
    MainWindow, ModpackNotice, Notices, Palette, ProjectItem, Route, ScreenshotsState, ServerCard,
    ServersState, ShotItem, StopState, Theme, Tips, UpdatePhase, WorldItem, WorldsState, fixtures,
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, Model};

/// Actions recorded instead of going to the core.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<String>>>, Rc<Cell<bool>>); // `true` = the clipboard fails

impl Actions for Log {
    fn open_instance(&self, id: &str) {
        self.0.borrow_mut().push(format!("open {id}"));
    }
    fn play(&self, id: &str) {
        self.0.borrow_mut().push(format!("play {id}"));
    }
    fn new_instance(&self) {
        self.0.borrow_mut().push("new".into());
    }
    fn show_trash(&self) {
        self.0.borrow_mut().push("trash".into());
    }
    fn load_instances(&self) -> bool {
        self.0.borrow_mut().push("load".into());
        true
    }
    fn join_server(&self, id: &str, address: &str, account: Option<&str>) {
        self.0
            .borrow_mut()
            .push(format!("join {id} {address} {account:?}"));
    }
    fn diagnose(&self, id: &str) {
        self.0.borrow_mut().push(format!("diagnose {id}"));
    }
    fn game_froze(&self, game: &StoppedGame) {
        self.0
            .borrow_mut()
            .push(format!("froze {} {}", game.instance_id, game.started_at));
    }
    fn show_logs(&self, id: &str) {
        self.0.borrow_mut().push(format!("logs {id}"));
    }
    fn install_update(&self) {
        self.0.borrow_mut().push("install".into());
    }
    fn restart_update(&self, path: &std::path::Path) {
        self.0
            .borrow_mut()
            .push(format!("restart {}", path.display()));
    }
    fn open_url(&self, url: &str) {
        self.0.borrow_mut().push(format!("url {url}"));
    }
    fn copy_text(&self, text: &str) -> bool {
        self.0.borrow_mut().push(format!("copy {text}"));
        !self.1.get()
    }
}

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    log: Log,
}

fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let log = Log::default();
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(log.clone()));
    ctl.set_instances(fixtures::sample_instances());
    // Estas pruebas son de Instancias (la app arranca en Inicio).
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    settle();
    App { ui, ctl, log }
}

fn visible_names(ui: &MainWindow) -> Vec<String> {
    let items = ui.global::<InstancesState>().get_items();
    (0..items.row_count())
        .map(|i| items.row_data(i).unwrap().name.to_string())
        .collect()
}

fn buscar_filtra_y_borrar_restaura() {
    let a = app("es");
    click(&by_id(&a.ui, "search")[0]);
    type_text(&a.ui, "sur");
    assert_eq!(a.ctl.model.borrow().query, "sur");
    assert_eq!(visible_names(&a.ui), ["Survival con amigos"]);
    assert_eq!(by_id(&a.ui, "card").len(), 1);
    // The counter still counts all of them.
    assert_eq!(a.ui.global::<InstancesState>().get_total(), 5);

    // Acentos y varias palabras (nombre + loader).
    click(&by_label(&a.ui, "Limpiar"));
    type_text(&a.ui, "técnico neoforge");
    assert_eq!(visible_names(&a.ui), ["Skyblock técnico"]);

    click(&by_label(&a.ui, "Limpiar"));
    assert_eq!(a.ctl.model.borrow().query, "");
    assert_eq!(visible_names(&a.ui).len(), 5);

    type_text(&a.ui, "zzz");
    assert!(visible_names(&a.ui).is_empty());
    assert_eq!(by_id(&a.ui, "no-results").len(), 1);
}

/// The counter says how many are in view, and the empty search is left with its button, which
/// clears only the text and puts the cursor back in the search box.
fn la_biblioteca_dice_cuantas_y_como_salir() {
    let a = app("es");
    let label = |id: &str| {
        by_id(&a.ui, id)[0]
            .accessible_label()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(label("txt-count"), "5 instancias");
    click(&by_id(&a.ui, "search")[0]);
    type_text(&a.ui, "sur");
    assert_eq!(label("txt-count"), "1 de 5");
    click(&by_label(&a.ui, "Limpiar"));
    type_text(&a.ui, "zzz");
    assert_eq!(label("txt-count"), "0 de 5");
    assert_eq!(label("no-results"), "Nada coincide con «zzz»");
    assert_eq!(label("empty-action"), "Borrar búsqueda");
    // With the keyboard: a click would leave the focus in the field, while here the button that
    // holds it goes away.
    teclado::tab_hasta(&a.ui, 40, |f| f.id == "empty-action").expect("Tab llega al botón");
    teclado::enter(&a.ui);
    assert_eq!(a.ctl.model.borrow().query, "");
    assert_eq!(by_id(&a.ui, "card").len(), 5);
    assert_eq!(
        teclado::focused(&a.ui).map(|f| f.id).as_deref(),
        Some("search")
    );
    type_text(&a.ui, "sur");
    assert_eq!(a.ctl.model.borrow().query, "sur");

    // With an edition chip on, it says which one and keeps it.
    click(&by_label(&a.ui, "Limpiar"));
    a.ctl.set_instances(mixta());
    let st = a.ui.global::<InstancesState>();
    st.invoke_edition_changed("bedrock".into());
    settle();
    type_text(&a.ui, "zzz");
    assert_eq!(label("no-results"), "Nada de Bedrock coincide con «zzz»");
    click(&by_id(&a.ui, "empty-action")[0]);
    assert_eq!(a.ctl.model.borrow().query, "");
    assert_eq!(st.get_edition(), "bedrock");
    assert_eq!(label("txt-count"), "1 de 5");
}

/// Without instances there is one «Nueva instancia» and nothing to search, but the trash stays;
/// a failed read can be asked again.
fn biblioteca_vacia_y_con_error() {
    let a = app("es");
    a.ctl.set_instances(vec![]);
    settle();
    for id in ["search", "view-toggle", "new"] {
        assert!(by_id(&a.ui, id).is_empty(), "{id} without instances");
    }
    let new = ElementHandle::find_by_accessible_label(&a.ui, "Nueva instancia")
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .count();
    assert_eq!(new, 1);
    click(&by_id(&a.ui, "trash")[0]);
    assert_eq!(a.log.0.borrow().last().unwrap(), "trash");

    a.ctl
        .set_failed("No se pudo leer".into(), "io: denied".into());
    settle();
    for id in ["search", "view-toggle", "empty"] {
        assert!(by_id(&a.ui, id).is_empty(), "{id} after a failed read");
    }
    click(&by_id(&a.ui, "retry")[0]);
    assert_eq!(a.log.0.borrow().last().unwrap(), "load");
    let st = a.ui.global::<InstancesState>();
    assert_eq!(st.get_state(), LoadState::Loading);
    assert_eq!(by_id(&a.ui, "loading").len(), 1);
    assert!(by_id(&a.ui, "error").is_empty());
    a.ctl.set_instances(fixtures::sample_instances());
    settle();
    assert_eq!(by_id(&a.ui, "card").len(), 5);
    assert_eq!(by_id(&a.ui, "search").len(), 1);
}

/// Without a core (`NoCore` in `main.rs`) nobody reads the list again: the error that explains why
/// must not give way to a wait without end.
fn retrying_without_a_core_keeps_the_error() {
    let ui = MainWindow::new().unwrap();
    ui.set_animate_background(false);
    let now = Box::new(|| fixtures::NOW);
    let ctl = Controller::new(&ui, "en", now, Box::new(comun::NoActions));
    ctl.set_failed("Disk error".into(), "io: denied".into());
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    settle();
    assert_eq!(by_id(&ui, "error").len(), 1);
    // If it cannot be tried again, the button may not be there at all.
    for retry in by_id(&ui, "retry") {
        click(&retry);
    }
    assert!(by_id(&ui, "loading").is_empty(), "it waits for nobody");
    assert_eq!(by_id(&ui, "error").len(), 1);
}

/// The key `k` pressed `n` times in a row. Arrow keys are used to go to the start or the
/// end of the text: Home and End do not move the cursor on macOS (there they scroll the
/// page, as in the system).
fn key_times(ui: &MainWindow, k: Key, n: usize) {
    let t: slint::SharedString = k.into();
    for _ in 0..n {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t.clone() });
    }
    settle();
}

/// The TextInput inside the TextField (no accessible role: it is looked up by id).
fn text_input(field: &ElementHandle) -> ElementHandle {
    field
        .query_descendants()
        .match_id("TextField::input")
        .find_first()
        .expect("TextInput del campo")
}

/// Right edge of the part of the field where the text is visible: before the ✕ (48) if
/// there is text, or before the margin (14) if not.
fn text_area_right(field: &ElementHandle, clearable: bool) -> f32 {
    field.absolute_position().x + field.size().width - if clearable { 48.0 } else { 14.0 }
}

// A text longer than the search box scrolls so that its end (and the cursor) is visible
// before the ✕; when going back to the start it returns to its place and Limpiar leaves it
// as it was.
fn buscador_se_desplaza_hasta_el_cursor() {
    let a = app("es");
    let field = by_id(&a.ui, "search").into_iter().next().unwrap();
    click(&field);
    let input = text_input(&field);
    let x0 = input.absolute_position().x;
    let long = "una búsqueda larguísima que no cabe en el buscador de instancias";
    type_text(&a.ui, long);
    assert_eq!(a.ctl.model.borrow().query, long);
    let right = text_area_right(&field, true);
    // The TextInput grows with the text and shifts to the left…
    assert!(
        input.size().width > field.size().width,
        "ancho {}",
        input.size().width
    );
    assert!(
        input.absolute_position().x < x0 - 10.0,
        "x {} vs {x0}",
        input.absolute_position().x
    );
    // …until its end (with the cursor) is in view, before the ✕.
    let end = input.absolute_position().x + input.size().width;
    assert!(
        end <= right + 0.5 && end > right - 4.0,
        "final {end}, visible hasta {right}"
    );

    // Click on the left edge of what is visible: the cursor lands in the middle of the text,
    // not at the start (the click respects the scrolling).
    let p = slint::LogicalPosition::new(
        x0 + 2.0,
        field.absolute_position().y + field.size().height / 2.0,
    );
    a.ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: p,
        button: PointerEventButton::Left,
    });
    a.ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: p,
        button: PointerEventButton::Left,
    });
    settle();
    assert!(
        input.absolute_position().x < x0 - 10.0,
        "un clic dentro no debe mover el texto"
    );
    type_text(&a.ui, "#");
    let q = a.ctl.model.borrow().query.clone();
    let at = q.find('#').unwrap();
    assert!(at > 10 && at < long.len() - 10, "«#» en {at}: {q}");

    // At the start of the text: it returns to its place.
    key_times(&a.ui, Key::LeftArrow, q.chars().count());
    assert_eq!(input.absolute_position().x, x0);
    // At the end: the end is in view again.
    key_times(&a.ui, Key::RightArrow, q.chars().count());
    let end = input.absolute_position().x + input.size().width;
    assert!(
        end <= right + 0.5 && end > right - 4.0,
        "final {end}, visible hasta {right}"
    );

    // Clear: the field goes back to its place and its width.
    click(&by_label(&a.ui, "Limpiar"));
    assert_eq!(a.ctl.model.borrow().query, "");
    assert_eq!(input.absolute_position().x, x0);
    assert!(
        input.absolute_position().x + input.size().width <= text_area_right(&field, false) + 0.5
    );
    // A click on the empty field still gives it focus.
    comun::teclado::quitar_foco(&a.ui);
    type_text(&a.ui, "x");
    assert_eq!(a.ctl.model.borrow().query, "", "sin foco no se escribe");
    click(&field);
    type_text(&a.ui, "sur");
    assert_eq!(a.ctl.model.borrow().query, "sur");
    assert_eq!(input.absolute_position().x, x0);
}

fn cambiar_a_lista_y_jugar() {
    let a = app("es");
    assert_eq!(by_id(&a.ui, "card").len(), 5);
    click(&by_label(&a.ui, "Lista"));
    assert!(!a.ctl.model.borrow().grid);
    assert!(!a.ui.global::<InstancesState>().get_grid());
    assert_eq!(by_id(&a.ui, "card").len(), 0);
    assert_eq!(by_id(&a.ui, "row").len(), 5);

    // A long label grows into the last session: the button keeps its right edge, and the played
    // column neither moves nor ends up under it.
    let edge = right(&by_id(&a.ui, "row-play")[0]);
    let column = by_id(&a.ui, "row-played")[0].absolute_position().x;
    a.ctl.set_phase(
        "survival-amigos",
        Phase::Downloading {
            done: 1834,
            total: 3920,
        },
    );
    settle();
    let play = &by_id(&a.ui, "row-play")[0];
    assert_eq!(
        play.accessible_label().as_deref(),
        Some("Descargando · 47 %")
    );
    assert_eq!(right(play), edge);
    let played = &by_id(&a.ui, "row-played")[0];
    assert_eq!(played.absolute_position().x, column);
    assert!(
        right(played) <= play.absolute_position().x,
        "the played column ends at {} and the button starts at {}",
        right(played),
        play.absolute_position().x
    );
    a.ctl.set_phase("survival-amigos", Phase::Idle);
    settle();

    // First row = the most recent play.
    click(&by_id(&a.ui, "row-play")[0]);
    assert_eq!(*a.log.0.borrow(), ["play survival-amigos"]);

    // Abrir la fila.
    click(&by_id(&a.ui, "row")[1]);
    assert_eq!(a.log.0.borrow().last().unwrap(), "open vanilla-puro");

    click(&by_label(&a.ui, "Cuadrícula"));
    assert!(a.ctl.model.borrow().grid);
    assert_eq!(by_id(&a.ui, "card").len(), 5);
}

fn botones_de_la_cabecera() {
    let a = app("es");
    click(&by_id(&a.ui, "new")[0]);
    click(&by_id(&a.ui, "trash")[0]);
    assert_eq!(*a.log.0.borrow(), ["new", "trash"]);
}

fn partida_en_marcha_en_tarjeta_y_titulo() {
    let a = app("es");
    a.ctl.set_phase("create-aeronautica", Phase::Running);
    settle();
    let act = a.ui.get_activity();
    assert!(act.present);
    assert_eq!(act.name, "Create: Aeronáutica");
    assert_eq!(by_id(&a.ui, "pill").len(), 1);
    assert!(by_id(&a.ui, "activity-idle").is_empty());
    // The card of a running instance offers to stop it.
    // Orden «recientes»: Survival, Vanilla, Create…
    let play = &by_id(&a.ui, "card-play")[2];
    assert_eq!(play.accessible_label().as_deref(), Some("Parar"));
    assert_eq!(play.accessible_enabled(), Some(true));
    a.ctl.set_phase("create-aeronautica", Phase::Idle);
    settle();
    assert!(!a.ui.get_activity().present);
    assert!(by_id(&a.ui, "pill").is_empty());
    assert_eq!(by_id(&a.ui, "activity-idle").len(), 1);
}

/// Title bar pill: the spinner or the dot and both texts sit on the pill's middle line, with
/// the same space on the left and on the right, in every phase.
fn pildora_centrada_en_cada_estado() {
    use i_slint_backend_testing::{AccessibleRole, ElementRoot};
    let a = app("es");
    let rect = |e: &ElementHandle| {
        let (p, s) = (e.absolute_position(), e.size());
        (p.x, p.y, s.width, s.height)
    };
    for phase in [
        Phase::Preparing,
        Phase::Downloading {
            done: 1834,
            total: 3920,
        },
        Phase::Starting,
        Phase::Running,
    ] {
        a.ctl.set_phase("create-aeronautica", phase);
        settle();
        let (px, py, pw, ph) = rect(&by_id(&a.ui, "pill")[0]);
        let inside = |e: &ElementHandle| {
            let (x, y, w, h) = rect(e);
            w > 0.0 && x >= px && x + w <= px + pw && y >= py && y + h <= py + ph
        };
        let content: Vec<_> =
            a.ui.root_element()
                .query_descendants()
                .match_predicate(move |e| {
                    matches!(
                        e.accessible_role(),
                        Some(AccessibleRole::Text | AccessibleRole::ProgressIndicator)
                    )
                })
                .find_all()
                .into_iter()
                .filter(|e| inside(e))
                .collect();
        let texts = content
            .iter()
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Text))
            .count();
        // Name and state; running, the name, «Parar» and «Registros».
        let expected = if phase == Phase::Running { 3 } else { 2 };
        assert_eq!(texts, expected, "{phase:?}");
        if phase != Phase::Running {
            assert_eq!(content.len(), 3, "{phase:?}: con el spinner");
        }
        let middle = py + ph / 2.0;
        for e in &content {
            let (_, y, _, h) = rect(e);
            assert!(
                (y + h / 2.0 - middle).abs() <= 1.0,
                "{phase:?}: {:?} {:?} centrado en {y}+{h}/2, la píldora en {middle}",
                e.accessible_role(),
                e.accessible_label()
            );
        }
        let left = content.iter().map(|e| rect(e).0).fold(f32::MAX, f32::min);
        let right = content
            .iter()
            .map(|e| {
                let (x, _, w, _) = rect(e);
                x + w
            })
            .fold(f32::MIN, f32::max);
        if phase != Phase::Running {
            assert!(
                ((left - px) - (px + pw - right)).abs() <= 1.0,
                "{phase:?}: {} a la izquierda, {} a la derecha",
                left - px,
                px + pw - right
            );
        }
    }
    a.ctl.set_phase("create-aeronautica", Phase::Idle);
    settle();
}

fn estados_de_carga_error_y_vacio() {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(
        &ui,
        "en",
        Box::new(|| fixtures::NOW),
        Box::new(Log::default()),
    );
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    settle();
    assert_eq!(
        ui.global::<InstancesState>().get_state(),
        LoadState::Loading
    );
    assert_eq!(by_id(&ui, "loading").len(), 1);

    ctl.set_failed("Disk error".into(), "io: denied".into());
    settle();
    assert_eq!(ui.global::<InstancesState>().get_state(), LoadState::Failed);
    assert_eq!(
        by_id(&ui, "error")[0].accessible_label().as_deref(),
        Some("Disk error")
    );

    ctl.set_instances(vec![]);
    settle();
    assert_eq!(by_id(&ui, "empty").len(), 1);
    // In English.
    assert_eq!(
        by_id(&ui, "txt-count")[0].accessible_label().as_deref(),
        Some("No instances")
    );
}

fn navegar_por_el_rail() {
    let a = app("en");
    click(&by_label(&a.ui, "Home"));
    assert_eq!(a.ui.get_route(), Route::Home);
    assert!(by_id(&a.ui, "search").is_empty());
    click(&by_label(&a.ui, "Instances"));
    assert_eq!(a.ui.get_route(), Route::Instances);
    assert_eq!(by_id(&a.ui, "card").len(), 5);
}

fn cerrar_pregunta_y_recuerda() {
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("SHARD_TRAY", "1") };
    let a = app("es");
    let shell = Shell::new(&a.ui, CloseBehavior::Ask, None);
    click(&by_label(&a.ui, "Cerrar"));
    assert!(a.ui.get_close_dialog_open());
    click(&by_label(&a.ui, "Cancelar"));
    assert!(!a.ui.get_close_dialog_open());
    assert!(a.ui.window().is_visible());

    // «Recordar» + «Dejar en segundo plano»: it hides and the next time it no longer asks.
    click(&by_label(&a.ui, "Cerrar"));
    click(&by_label(&a.ui, "Recordar mi elección"));
    click(&by_label(&a.ui, "Dejar en segundo plano"));
    assert!(!a.ui.get_close_dialog_open());
    assert!(!a.ui.window().is_visible());
    a.ui.show().unwrap();
    settle();
    click(&by_label(&a.ui, "Cerrar"));
    assert!(!a.ui.get_close_dialog_open());
    assert!(!a.ui.window().is_visible());
    drop(shell);
}

fn sin_bandeja_minimiza_en_vez_de_ocultar() {
    // SAFETY: a single test thread.
    unsafe { std::env::set_var("SHARD_TRAY", "0") };
    let a = app("es");
    let shell = Shell::new(&a.ui, CloseBehavior::Tray, None);
    click(&by_label(&a.ui, "Cerrar"));
    assert!(
        a.ui.window().is_visible(),
        "sin bandeja la ventana no puede quedar oculta"
    );
    assert!(a.ui.window().is_minimized());
    drop(shell);
}

/// Playing from the library, in cards or in a list: if the game does not open, it says why there.
fn a_failed_launch_in_the_library_says_why() {
    use i_slint_backend_testing::ElementRoot;
    for (list, button) in [(false, "card-play"), (true, "row-play")] {
        let a = app("es");
        if list {
            click(&by_label(&a.ui, "Lista"));
        }
        settle();
        click(&by_id(&a.ui, button)[0]);
        assert_eq!(*a.log.0.borrow(), ["play survival-amigos"]);
        a.ctl.launch_done(
            "survival-amigos",
            Err(Failure::Launch {
                kind: "java_required".into(),
                cause: None,
                message: "hace falta Java 21".into(),
            }),
        );
        settle();
        let told = |text: &str| text.contains("Falta la versión de Java");
        let toast = a.ui.get_toast_shown() && told(&a.ui.get_toast_message());
        let on_page =
            a.ui.root_element()
                .query_descendants()
                .match_predicate(move |e| e.accessible_label().is_some_and(|l| told(&l)))
                .find_first()
                .is_some();
        assert!(toast || on_page, "{button}: the reason is nowhere");
    }
}

/// Joining from Home with an instance that is not in sight: if the game does not open, it says so.
fn a_failed_join_is_told_on_home() {
    let a = home_app("es");
    let mut servers = fixtures::sample_servers();
    servers[0].instance_id = Some("quilt-pruebas".into());
    a.ctl.set_servers(servers);
    settle();
    let name = "Pruebas de shaders";
    assert!(!labels(&a.ui, "recent").iter().any(|r| r == name));
    click(&by_id(&a.ui, "server-join")[0]);
    assert_eq!(
        *a.log.0.borrow(),
        ["join quilt-pruebas mc.amigos.example None"]
    );
    a.ctl.launch_done(
        "quilt-pruebas",
        Err(Failure::Launch {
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
    let toast = a.ui.get_toast_shown() && told(&a.ui.get_toast_message());
    let on_page =
        a.ui.root_element()
            .query_descendants()
            .match_predicate(move |e| e.accessible_label().is_some_and(|l| told(&l)))
            .find_first()
            .is_some();
    assert!(toast || on_page, "the join failed and Home says nothing");
}

/// Inicio with the sample data.
fn home_app(lang: &str) -> App {
    let a = app(lang);
    a.ctl.set_account(Some(fixtures::ACTIVE_ACCOUNT));
    a.ctl.set_servers(fixtures::sample_servers());
    a.ctl.set_statuses(fixtures::sample_statuses());
    click(&by_label(
        &a.ui,
        if lang == "es" { "Inicio" } else { "Home" },
    ));
    a
}

fn hero_id(ui: &MainWindow) -> String {
    ui.global::<HomeState>().get_hero().id.to_string()
}

fn hero_phase(ui: &MainWindow) -> LaunchPhase {
    ui.global::<HomeState>().get_hero().launch.phase
}

fn inicio_y_cambiar_instancia() {
    let a = home_app("es");
    settle();
    assert_eq!(a.ui.get_route(), Route::Home);
    // The large card is the last play; the recent ones are the next three.
    assert_eq!(hero_id(&a.ui), "survival-amigos");
    assert_eq!(
        labels(&a.ui, "hero-meta"),
        ["1.21.4 · Fabric · 86 h jugadas · última partida hace 2 horas"]
    );
    assert_eq!(
        labels(&a.ui, "recent-line"),
        [
            "1.21.4 · Vanilla · ayer",
            "1.20.1 · Forge · hace 3 días",
            "1.21.1 · NeoForge · hace 2 meses"
        ]
    );
    let recent: Vec<String> = by_id(&a.ui, "recent")
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect();
    assert_eq!(
        recent,
        ["Vanilla puro", "Create: Aeronáutica", "Skyblock técnico"]
    );
    click(&by_id(&a.ui, "hero-picker-btn")[0]);
    // Menu with all of them, in «recientes» order.
    let items = by_id(&a.ui, "picker-item");
    assert_eq!(items.len(), 5);
    click(&items[3]);
    assert_eq!(hero_id(&a.ui), "skyblock-tecnico");
    assert_eq!(
        labels(&a.ui, "hero-meta"),
        ["1.21.1 · NeoForge · 19 h jugadas · última partida hace 2 meses"]
    );
    let recent: Vec<String> = by_id(&a.ui, "recent")
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect();
    assert_eq!(
        recent,
        ["Survival con amigos", "Vanilla puro", "Create: Aeronáutica"]
    );
    a.ui.global::<HomeState>()
        .invoke_select("quilt-pruebas".into());
    settle();
    assert_eq!(
        labels(&a.ui, "hero-meta"),
        ["1.21.5 · Quilt · Sin jugar todavía"]
    );
    let fmt = a.ui.global::<Fmt>();
    assert_eq!(fmt.invoke_played(59), "");
    assert_eq!(fmt.invoke_played(120), "2 min jugados");
    assert_eq!(fmt.invoke_played(3600), "1 h jugada");
    // In the middle of a line it does not start with a capital.
    assert_eq!(fmt.invoke_last_played(5), "última partida ahora mismo");
    // «Ver todas» lleva a Instancias.
    click(&by_label(&a.ui, "Ver todas"));
    assert_eq!(a.ui.get_route(), Route::Instances);
}

/// On startup, the window goes through intermediate sizes and the hero reports each one:
/// the landscape is painted only once, at the last size.
fn paisaje_del_hero_una_vez_por_rafaga() {
    let a = home_app("es");
    settle();
    let hs = a.ui.global::<HomeState>();
    let before = a.ctl.landscapes_painted();
    for (w, h) in [(656.0, 479.0), (656.0, 317.0), (936.0, 472.0)] {
        hs.invoke_hero_size(w, h);
    }
    settle();
    assert_eq!(a.ctl.landscapes_painted(), before + 1);
    // The one shown is the one for the last size (it comes from the cache: it is not repainted).
    assert!(hs.get_hero_art() == a.ctl.landscape(&hero_id(&a.ui), 18.0, 936.0, 472.0));
    assert_eq!(a.ctl.landscapes_painted(), before + 1);
}

/// The same with the header of an instance's detail.
fn paisaje_del_detalle_una_vez_por_rafaga() {
    let a = app("es");
    let _detail = InstanceDetail::new(
        &a.ui,
        a.ctl.clone(),
        Box::new(fixtures::Recorder::default()),
    );
    a.ctl.open_instance("survival-amigos", None);
    settle();
    let st = a.ui.global::<InstanceState>();
    let before = a.ctl.landscapes_painted();
    for (w, h) in [(700.0, 151.0), (900.0, 151.0), (1100.0, 163.0)] {
        st.invoke_art_size(w, h);
    }
    settle();
    assert_eq!(a.ctl.landscapes_painted(), before + 1);
    assert!(st.get_art() == a.ctl.landscape("survival-amigos", 16.0, 1100.0, 163.0));
    assert_eq!(a.ctl.landscapes_painted(), before + 1);
}

/// The icon of an instance is a square of its landscape, painted once per size. It is not one of
/// the landscapes that `landscapes_painted` counts.
fn icono_con_el_paisaje() {
    let a = app("es");
    let before = a.ctl.landscapes_painted();
    let icon = a.ctl.instance_icon("a", 40.0);
    assert_eq!((icon.size().width, icon.size().height), (40, 40));
    let st = a.ui.global::<InstancesState>();
    assert!(st.invoke_icon_art("a".into(), 40.0) == icon);
    assert!(a.ctl.instance_icon("b", 40.0) != icon);
    assert_eq!(a.ctl.landscapes_painted(), before);
    // A cover is painted at the size it asks for, and not stretched to it.
    let cover = st.invoke_art("a".into(), 273.0, 120.0);
    assert_eq!((cover.size().width, cover.size().height), (273, 120));
}

fn jugar_con_progreso_hasta_en_juego() {
    let a = home_app("es");
    // «Jugar» is always as wide, and nothing next to it moves.
    let row = || {
        settle();
        let play = &by_id(&a.ui, "hero-play-btn")[0];
        let picker = &by_id(&a.ui, "hero-picker-btn")[0];
        (play.size().width, picker.absolute_position().x)
    };
    let at_rest = row();
    assert_eq!(at_rest.0, 240.0);
    click(&by_id(&a.ui, "hero-play-btn")[0]);
    assert_eq!(row(), at_rest, "preparing");
    assert_eq!(*a.log.0.borrow(), ["play survival-amigos"]);
    assert_eq!(hero_phase(&a.ui), LaunchPhase::Preparing);
    // Second click: it is already launching, it is not requested again.
    click(&by_id(&a.ui, "hero-play-btn")[0]);
    assert_eq!(a.log.0.borrow().len(), 1);
    // Downloads from the core (Progress / TaskFinished).
    a.ctl.on_event(&Event::Progress {
        task_id: 7,
        owner: None,
        stage: "assets".into(),
        done: 1834,
        total: 3920,
        unit: ProgressUnit::Files,
    });
    settle();
    let hero = a.ui.global::<HomeState>().get_hero();
    assert_eq!(
        (hero.launch.phase, hero.launch.done, hero.launch.total),
        (LaunchPhase::Downloading, 1834, 3920)
    );
    assert_eq!(labels(&a.ui, "hero-play-btn"), ["Descargando · 47 %"]);
    assert_eq!(row(), at_rest, "downloading");
    // Next to the hero the title bar does not repeat how much; from another screen it says it.
    assert_eq!(labels(&a.ui, "pill"), ["Survival con amigos Descargando…"]);
    a.ui.set_route(Route::Instances);
    settle();
    assert_eq!(
        labels(&a.ui, "pill"),
        ["Survival con amigos Descargando · 47 %"]
    );
    a.ui.set_route(Route::Home);
    settle();
    a.ctl.on_event(&Event::TaskFinished {
        task_id: 7,
        ok: true,
        message: None,
    });
    assert_eq!(hero_phase(&a.ui), LaunchPhase::Preparing);
    // The process starts and the game says it has already opened its window.
    a.ctl.launch_done("survival-amigos", Ok(3));
    assert_eq!(hero_phase(&a.ui), LaunchPhase::Starting);
    a.ctl.on_event(&Event::GameLog {
        game_id: 3,
        stream: LogStream::Stdout,
        line: "[Sound Library Loader/INFO]: Sound engine started".into(),
    });
    settle();
    assert_eq!(hero_phase(&a.ui), LaunchPhase::Running);
    let act = a.ui.get_activity();
    assert_eq!(
        (act.instance_id.as_str(), act.phase),
        ("survival-amigos", LaunchPhase::Running)
    );
    assert_eq!(row(), at_rest, "running");
    // While it is open the line does not talk of the game before.
    assert_eq!(
        labels(&a.ui, "hero-meta"),
        ["1.21.4 · Fabric · 86 h jugadas · En juego"]
    );
    // Normal exit: back to «Jugar» and no notice.
    a.ctl.on_event(&Event::GameExited {
        game_id: 3,
        instance_id: "survival-amigos".into(),
        code: Some(0),
        seconds_played: 60,
    });
    settle();
    assert_eq!(hero_phase(&a.ui), LaunchPhase::Idle);
    assert!(!a.ui.global::<Notices>().get_crash_shown());
}

fn iniciando_pasa_a_en_juego_a_los_20_s() {
    let a = home_app("es");
    a.ctl.play("vanilla-puro");
    a.ctl.launch_done("vanilla-puro", Ok(4));
    let phase = |a: &App| a.ctl.model.borrow().phase("vanilla-puro");
    assert_eq!(phase(&a), Phase::Starting);
    shard_ui::backend::install(a.ctl.clone());
    i_slint_backend_testing::testing_backend::mock_elapsed_time(19_000);
    slint::platform::update_timers_and_animations();
    assert_eq!(phase(&a), Phase::Starting);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1_500);
    slint::platform::update_timers_and_animations();
    assert_eq!(phase(&a), Phase::Running);
}

fn fallo_al_lanzar_y_cerrar_el_aviso() {
    let a = home_app("es");
    click(&by_id(&a.ui, "hero-play-btn")[0]);
    a.ctl.launch_done(
        "survival-amigos",
        Err(Failure::Launch {
            kind: "java_required".into(),
            cause: None,
            message: "hace falta Java 21".into(),
        }),
    );
    settle();
    let f = a.ui.global::<HomeState>().get_hero_failure();
    assert_eq!(f.title, "No se pudo iniciar");
    assert_eq!(
        f.detail,
        "Falta la versión de Java que necesita esta instancia."
    );
    assert_eq!(f.tech, "java_required: hace falta Java 21");
    assert_eq!(by_id(&a.ui, "hero-failure").len(), 1);
    assert_eq!(
        by_id(&a.ui, "hero-play-btn")[0]
            .accessible_label()
            .as_deref(),
        Some("Reintentar")
    );
    click(&inside(&by_id(&a.ui, "hero-failure")[0], "Cerrar"));
    assert!(by_id(&a.ui, "hero-failure").is_empty());
    assert_eq!(hero_phase(&a.ui), LaunchPhase::Idle);
    // With a cause, the text is the cause's and the detail carries it.
    click(&by_id(&a.ui, "hero-play-btn")[0]);
    a.ctl.launch_done(
        "survival-amigos",
        Err(Failure::Launch {
            kind: "network".into(),
            cause: Some("dns".into()),
            message: "dns error".into(),
        }),
    );
    settle();
    let f = a.ui.global::<HomeState>().get_hero_failure();
    assert_eq!(
        f.detail,
        "No se encontró el servidor. Comprueba que tienes conexión a internet."
    );
    assert_eq!(f.tech, "network/dns: dns error");
}

/// Servers has no note for a failed launch: Join says why in a toast. Home has the note.
fn a_failed_join_says_why_in_servers() {
    let a = home_app("en");
    for (route, toast) in [(Route::Home, false), (Route::Servers, true)] {
        a.ui.set_route(route);
        a.ctl.join("s1");
        a.ctl.launch_done(
            "survival-amigos",
            Err(Failure::Launch {
                kind: "game_already_running".into(),
                cause: None,
                message: String::new(),
            }),
        );
        settle();
        assert_eq!(a.ui.get_toast_shown(), toast, "{route:?}");
    }
    assert!(a.ui.get_toast_error());
    assert_eq!(
        a.ui.get_toast_message(),
        "Couldn’t launch “Survival con amigos”. A game is already running. Turn on “Allow multiple games” in Settings to open another."
    );
}

/// Where the hero and what is always in it are: position and size.
fn sitio_del_hero(ui: &MainWindow) -> [[f32; 4]; 4] {
    ["hero", "txt-hero-name", "hero-play-btn", "hero-picker-btn"].map(|id| {
        let e = &by_id(ui, id)[0];
        let (p, s) = (e.absolute_position(), e.size());
        [p.x, p.y, s.width, s.height]
    })
}

/// A failed launch leaves its note over the sky: nothing that was in the hero moves, not even with
/// the technical text, which only shows when asked for.
fn el_fallo_no_mueve_el_hero() {
    for (w, h) in [(1280.0, 800.0), (960.0, 600.0)] {
        let a = home_app("es");
        resize_physical(&a.ui, w, h);
        let at_rest = sitio_del_hero(&a.ui);
        let still = |when: &str| {
            assert_eq!(sitio_del_hero(&a.ui), at_rest, "{w} × {h}, {when}");
        };
        a.ctl.set_failure(
            "survival-amigos",
            Failure::Launch {
                kind: "java_required".into(),
                cause: None,
                message: "hace falta Java 21".into(),
            },
        );
        settle();
        still("with the note");
        let note = &by_id(&a.ui, "hero-failure")[0];
        let name = &by_id(&a.ui, "txt-hero-name")[0];
        assert!(
            bottom(note) <= name.absolute_position().y,
            "{w} × {h}: over the name"
        );
        assert!(by_id(&a.ui, "failure-tech").is_empty());
        // The game never opened: there is nothing for the Doctor to read, nor logs.
        assert!(by_id(&a.ui, "failure-diagnose").is_empty());
        assert!(by_id(&a.ui, "failure-logs").is_empty());
        assert_eq!(labels(&a.ui, "failure-details"), ["Detalles"]);
        click(&by_id(&a.ui, "failure-details")[0]);
        assert_eq!(
            labels(&a.ui, "failure-tech"),
            ["java_required: hace falta Java 21"]
        );
        assert_eq!(labels(&a.ui, "failure-details"), ["Ocultar detalles"]);
        still("with its details");
        click(&inside(&by_id(&a.ui, "hero-failure")[0], "Cerrar"));
        assert!(by_id(&a.ui, "hero-failure").is_empty());
        still("closed");
    }
}

/// The same place for the unverified download, which shows while it launches.
fn el_aviso_de_descarga_no_mueve_el_hero() {
    let a = home_app("es");
    let at_rest = sitio_del_hero(&a.ui);
    let hs = a.ui.global::<HomeState>();
    let mut h = hs.get_hero();
    h.launch.notice = "No se pudo verificar lib-1.jar: Maven no publica su SHA-1.".into();
    hs.set_hero(h);
    settle();
    assert_eq!(by_id(&a.ui, "hero-notice").len(), 1);
    assert_eq!(sitio_del_hero(&a.ui), at_rest);
}

/// Another instance that failed with the very same error starts with its details closed.
fn el_mismo_fallo_en_otra_instancia_llega_cerrado() {
    let a = home_app("es");
    let hs = a.ui.global::<HomeState>();
    for id in ["survival-amigos", "vanilla-puro"] {
        a.ctl.set_failure(
            id,
            Failure::Launch {
                kind: "java_required".into(),
                cause: None,
                message: "hace falta Java 21".into(),
            },
        );
    }
    settle();
    let first = hs.get_hero_failure();
    click(&by_id(&a.ui, "failure-details")[0]);
    assert_eq!(by_id(&a.ui, "failure-tech").len(), 1);
    hs.invoke_select("vanilla-puro".into());
    settle();
    assert_eq!(hs.get_hero().id, "vanilla-puro");
    assert_eq!(hs.get_hero_failure(), first);
    assert!(by_id(&a.ui, "failure-tech").is_empty());
    assert_eq!(labels(&a.ui, "failure-details"), ["Detalles"]);
}

/// In a low hero the sun can be under the note, which would cut it: it fades, as it does under the
/// name.
fn el_sol_se_apaga_bajo_el_aviso() {
    let a = home_app("es");
    let hs = a.ui.global::<HomeState>();
    // The note starts 32 px from the corner; the fade reaches above it.
    hs.set_hero_sun(HeroSun {
        x: 300.0,
        y: 60.0,
        half: 40.0,
        sky: slint::Color::from_rgb_u8(255, 0, 255),
    });
    let blue_above = || {
        settle();
        let p = by_id(&a.ui, "hero")[0].absolute_position();
        let shot = a.ui.window().take_snapshot().unwrap();
        let (x, y) = ((p.x + 300.0) as usize, (p.y + 20.0) as usize);
        shot.as_slice()[y * shot.width() as usize + x].b
    };
    let clear = blue_above();
    let mut h = hs.get_hero();
    h.launch.notice = "No se pudo verificar lib-1.jar: Maven no publica su SHA-1.".into();
    hs.set_hero(h);
    let faded = blue_above();
    assert!(faded > clear.saturating_add(40), "{clear} → {faded}");
}

/// After a crash the note and the strip offer the Doctor only where it can read something: not in
/// Bedrock. The path of the report is one of the details.
fn cierre_segun_la_edicion() {
    for (id, edition, doctor) in [
        ("survival-amigos", "bedrock", 0),
        ("skyblock-tecnico", "horizon", 1),
        ("create-aeronautica", "java", 1),
    ] {
        let a = home_app("es");
        a.ctl.set_instances(mixta());
        a.ui.global::<HomeState>().invoke_select(id.into());
        settle();
        assert_eq!(a.ui.global::<HomeState>().get_hero().edition, edition);
        a.ctl.on_event(&Event::GameCrashed {
            game_id: 21,
            instance_id: id.into(),
            crash_report: Some("/x/crash.txt".into()),
            signal: None,
        });
        a.ctl.on_event(&Event::GameExited {
            game_id: 21,
            instance_id: id.into(),
            code: Some(1),
            seconds_played: 5,
        });
        settle();
        let count = |what: &str| by_id(&a.ui, what).len();
        assert_eq!(count("hero-failure"), 1, "{edition}");
        assert_eq!(count("failure-diagnose"), doctor, "{edition}");
        assert_eq!(count("failure-logs"), 1, "{edition}");
        assert_eq!(count("failure-details"), 1, "{edition}");
        assert_eq!(count("crash-diagnose"), doctor, "{edition}, the strip");
        assert_eq!(count("crash-logs"), 1, "{edition}, the strip");
        let f = a.ui.global::<HomeState>().get_hero_failure();
        assert_eq!(f.detail, "El juego terminó con el código 1.", "{edition}");
        assert!(f.tech.contains("/x/crash.txt"), "{edition}: {}", f.tech);
        assert_eq!(
            a.ctl.launch_failure(id).can_diagnose,
            doctor == 1,
            "{edition}, on its page"
        );
        click(&by_id(&a.ui, "failure-logs")[0]);
        assert_eq!(a.log.0.borrow().last().unwrap(), &format!("logs {id}"));
    }
}

fn aviso_de_cierre_inesperado() {
    let a = home_app("es");
    a.ctl.on_event(&Event::GameStarted {
        game_id: 9,
        instance_id: "create-aeronautica".into(),
        pid: None,
    });
    a.ctl.on_event(&Event::GameExited {
        game_id: 9,
        instance_id: "create-aeronautica".into(),
        code: Some(1),
        seconds_played: 5,
    });
    settle();
    let n = a.ui.global::<Notices>();
    assert!(n.get_crash_shown());
    assert_eq!(n.get_crash_line(), "Create: Aeronáutica · código 1");
    click(&by_id(&a.ui, "crash-diagnose")[0]);
    assert!(!n.get_crash_shown());
    assert!(by_id(&a.ui, "crash-banner").is_empty());
    assert_eq!(
        a.log.0.borrow().last().unwrap(),
        "diagnose create-aeronautica"
    );
    // Another session that closes badly: «Ver registros».
    a.ctl.on_event(&Event::GameCrashed {
        game_id: 10,
        instance_id: "vanilla-puro".into(),
        crash_report: None,
        signal: None,
    });
    settle();
    assert!(n.get_crash_shown());
    click(&by_id(&a.ui, "crash-logs")[0]);
    assert_eq!(a.log.0.borrow().last().unwrap(), "logs vanilla-puro");
}

/// The event that says that the game `game_id` started, and the one that says that Stop closed it.
fn game_events(game_id: u64, id: &str) -> [Event; 2] {
    [
        Event::GameStarted {
            game_id,
            instance_id: id.into(),
            pid: Some(1),
        },
        Event::GameExited {
            game_id,
            instance_id: id.into(),
            code: None,
            seconds_played: 60,
        },
    ]
}

/// «¿Se congeló?» after Stop: in its strip, without a dialog, with its name for a screen reader.
/// It is answered once, and it goes away by itself, when it is closed or when the player plays
/// again.
fn a_stopped_game_may_have_frozen() {
    let (id, name) = ("create-aeronautica", "Create: Aeronáutica");
    let ask = |a: &App, started_at| {
        a.ctl.ask_froze(StoppedGame {
            instance_id: id.into(),
            started_at,
        });
        settle();
    };
    let there = |a: &App| !by_id(&a.ui, "stopped-banner").is_empty();
    for (lang, title, question) in [
        ("es", "El juego se cerró", "¿Se congeló?"),
        ("en", "The game closed", "Did it freeze?"),
    ] {
        let a = home_app(lang);
        resize_physical(&a.ui, 1280.0, 720.0);
        let froze = || by_id(&a.ui, "stopped-froze")[0].clone();
        let answers = || {
            let log = a.log.0.borrow();
            log.iter().filter(|l| l.starts_with("froze ")).count()
        };
        assert!(!there(&a), "{lang}");

        ask(&a, 5);
        let strip = by_id(&a.ui, "stopped-banner")[0].clone();
        assert_eq!(strip.accessible_label().as_deref(), Some(title));
        assert_eq!(a.ui.global::<Notices>().get_stopped_line(), name);
        assert_eq!(froze().accessible_label().as_deref(), Some(question));
        assert_eq!(froze().accessible_role(), Some(AccessibleRole::Button));
        assert!(by_id(&a.ui, "dialog").is_empty(), "{lang}");
        click(&froze());
        assert_eq!(a.log.0.borrow().last().unwrap(), &format!("froze {id} 5"));
        assert!(!there(&a) && answers() == 1, "{lang}: once per game");
        // Nothing of the same game brings it back.
        a.ctl.refresh();
        mock_elapsed_time(60_000);
        settle();
        assert!(!there(&a) && answers() == 1, "{lang}");

        ask(&a, 6);
        let strip = by_id(&a.ui, "stopped-banner")[0].clone();
        click(&inside(
            &strip,
            if lang == "es" { "Cerrar" } else { "Close" },
        ));
        assert!(!there(&a) && answers() == 1, "{lang}: closed is no answer");

        // By itself, unless the keyboard is on it.
        ask(&a, 7);
        mock_elapsed_time(28_000);
        assert!(there(&a), "{lang}: too soon");
        mock_elapsed_time(3_000);
        settle();
        assert!(!there(&a), "{lang}: it stays");
        ask(&a, 8);
        let reached = (0..80).any(|_| {
            teclado::tab(&a.ui);
            teclado::focused(&a.ui).is_some_and(|f| f.id == "stopped-froze")
        });
        assert!(reached, "{lang}: Tab does not reach it");
        mock_elapsed_time(60_000);
        settle();
        assert!(there(&a), "{lang}: it goes away under the keyboard");
        teclado::enter(&a.ui);
        assert_eq!(a.log.0.borrow().last().unwrap(), &format!("froze {id} 8"));
        assert!(!there(&a) && answers() == 2, "{lang}");
    }

    // The answer of Stop may come before or after the event that says that the game ended.
    for stop_first in [true, false] {
        let a = home_app("es");
        let [_, exited] = game_events(20, id);
        a.ctl.restore_game(id, 20);
        a.ctl.ask_stop(id);
        a.ctl.accept_stop();
        if stop_first {
            a.ctl.stop_done(id, Ok(true));
            ask(&a, 9);
            a.ctl.on_event(&exited);
        } else {
            a.ctl.on_event(&exited);
            a.ctl.stop_done(id, Ok(true));
            ask(&a, 9);
        }
        settle();
        assert!(there(&a), "stop first: {stop_first}");

        // The next game takes it away, and with it the answer.
        a.ctl.on_event(&game_events(21, id)[0]);
        settle();
        assert!(!there(&a), "stop first: {stop_first}");
        // Too late: the game that it is about is not the last one any more.
        ask(&a, 9);
        assert!(!there(&a), "stop first: {stop_first}");
    }

    // Play takes it away at once, another instance does not, and a deleted one does.
    let a = home_app("es");
    ask(&a, 10);
    a.ctl.on_event(&game_events(30, "vanilla-puro")[0]);
    settle();
    assert!(there(&a), "the game of another instance");
    a.ctl.play(id);
    settle();
    assert!(!there(&a), "Play");
    let a = home_app("es");
    ask(&a, 11);
    a.ctl.instance_deleted(id);
    settle();
    assert!(!there(&a), "deleted");

    // There is one strip for how a game closed, and it is for the last one: the question covers an
    // earlier crash while it lasts, and a new crash ends it.
    let a = home_app("es");
    let crash = |a: &App| !by_id(&a.ui, "crash-banner").is_empty();
    let crashes = |a: &App, game_id| {
        a.ctl.on_event(&Event::GameCrashed {
            game_id,
            instance_id: "vanilla-puro".into(),
            crash_report: None,
            signal: None,
        });
        settle();
    };
    crashes(&a, 40);
    assert!(crash(&a));
    ask(&a, 12);
    assert!(there(&a) && !crash(&a));
    mock_elapsed_time(31_000);
    settle();
    assert!(!there(&a) && crash(&a));
    ask(&a, 13);
    crashes(&a, 41);
    assert!(!there(&a) && crash(&a));
    click(&inside(&by_id(&a.ui, "crash-banner")[0], "Cerrar"));
    assert!(!there(&a) && !crash(&a), "it came back");

    // Each game has its own time, also with the same name.
    let a = home_app("es");
    ask(&a, 14);
    mock_elapsed_time(20_000);
    ask(&a, 15);
    mock_elapsed_time(20_000);
    settle();
    assert!(there(&a), "the time of the game before");
    mock_elapsed_time(11_000);
    settle();
    assert!(!there(&a));
}

/// A game that dies from a signal (SIGSEGV from the driver, OOM killer): the notice and the
/// card say which one, even without an exit code. Only Unix knows the names; outside Unix
/// the bare number is shown.
fn cierre_por_senal() {
    let senal = if cfg!(unix) { "SIGSEGV (11)" } else { "11" };
    for (lang, aviso, detalle) in [
        (
            "es",
            format!("Survival con amigos · señal {senal}"),
            format!("El juego se cerró por la señal {senal}."),
        ),
        (
            "en",
            format!("Survival con amigos · signal {senal}"),
            format!("The game was closed by signal {senal}."),
        ),
    ] {
        let a = home_app(lang);
        a.ctl.on_event(&Event::GameStarted {
            game_id: 12,
            instance_id: "survival-amigos".into(),
            pid: None,
        });
        a.ctl.on_event(&Event::GameCrashed {
            game_id: 12,
            instance_id: "survival-amigos".into(),
            crash_report: None,
            signal: Some(11),
        });
        a.ctl.on_event(&Event::GameExited {
            game_id: 12,
            instance_id: "survival-amigos".into(),
            code: None,
            seconds_played: 5,
        });
        settle();
        let n = a.ui.global::<Notices>();
        assert!(n.get_crash_shown(), "{lang}");
        assert_eq!(n.get_crash_line(), aviso);
        assert_eq!(
            a.ui.global::<HomeState>().get_hero_failure().detail,
            detalle
        );
    }
}

fn aviso_de_version_nueva() {
    let a = home_app("es");
    let update = UpdateView {
        notes: Some("Novedades:\n- Actualizador integrado\n- Bandeja".into()),
        ..fixtures::sample_update()
    };
    a.ctl.update_checked(Some(update), false);
    settle();
    let n = a.ui.global::<Notices>();
    assert!(n.get_update_shown());
    // The package revision (`.r40`) says nothing to the user.
    assert_eq!(n.get_update_version(), "0.2.0");
    assert_eq!(
        n.get_update_status(),
        "Novedades:\n- Actualizador integrado\n- Bandeja"
    );
    // The strip has one line.
    assert_eq!(
        n.get_update_line(),
        "Novedades: - Actualizador integrado - Bandeja"
    );
    click(&by_id(&a.ui, "update-install")[0]);
    assert_eq!(a.log.0.borrow().last().unwrap(), "install");
    assert_eq!(n.get_update_phase(), UpdatePhase::Installing);
    a.ctl.update_installed(Ok("/tmp/Shard.AppImage".into()));
    settle();
    assert_eq!(n.get_update_phase(), UpdatePhase::Ready);
    // Restarting quits: with a modpack installing it says to wait instead.
    let content = a.ui.global::<ContentState>();
    content.set_modpack_running("Pack".into());
    click(&by_label(&a.ui, "Reiniciar"));
    assert_eq!(a.log.0.borrow().last().unwrap(), "install");
    assert_eq!(
        a.ui.get_toast_message(),
        "«Pack» se está instalando. Reinicia cuando termine."
    );
    assert!(a.ui.get_toast_error(), "nothing was restarted: no check");
    content.set_modpack_running("".into());
    let import = a.ui.global::<shard_ui::FirstRunState>();
    import.set_import_phase(1);
    click(&by_label(&a.ui, "Reiniciar"));
    assert_eq!(a.log.0.borrow().last().unwrap(), "install");
    assert_eq!(
        a.ui.get_toast_message(),
        "Se están importando instancias. Reinicia cuando termine."
    );
    import.set_import_phase(2);
    click(&by_label(&a.ui, "Reiniciar"));
    assert_eq!(
        a.log.0.borrow().last().unwrap(),
        "restart /tmp/Shard.AppImage"
    );
    click(&by_label(&a.ui, "Novedades"));
    assert_eq!(
        a.log.0.borrow().last().unwrap(),
        "url https://shardlauncher.com/novedades"
    );
    // A dismissed notice does not come back with the same version on an automatic check.
    click(&inside(&by_id(&a.ui, "update-banner")[0], "Cerrar"));
    assert!(!n.get_update_shown());
    assert!(by_id(&a.ui, "update-banner").is_empty());
    a.ctl.update_checked(Some(fixtures::sample_update()), false);
    assert!(!n.get_update_shown());
}

/// Installed with the `.deb`, the app does not offer to replace itself: it links the new file and
/// says how to install it, in the strip and in Ajustes.
fn the_deb_notice_says_how_to_update() {
    let command = "sudo apt install ./Shard-0.2.2-linux-x86_64.deb";
    for (lang, hint, download) in [
        (
            "es",
            "Descárgala y, en la carpeta donde quede, ejecuta: ",
            "Descargar",
        ),
        (
            "en",
            "Download it and, in the folder where it is, run: ",
            "Download",
        ),
    ] {
        let a = home_app(lang);
        a.ctl.update_checked(Some(fixtures::deb_update()), false);
        settle();
        let n = a.ui.global::<Notices>();
        assert!(n.get_update_shown());
        assert_eq!(n.get_update_status(), format!("{hint}{command}"));
        assert_eq!(n.get_update_line(), hint.trim_end());
        assert_eq!(labels(&a.ui, "notice-command"), [command]);
        assert!(by_id(&a.ui, "update-install").is_empty(), "{lang}");
        // Not even if something asks for it.
        n.invoke_update_install();
        assert_eq!(n.get_update_phase(), UpdatePhase::Available);
        assert!(!a.log.0.borrow().iter().any(|l| l == "install"), "{lang}");
        click(&inside(&by_id(&a.ui, "update-banner")[0], download));
        assert_eq!(
            a.log.0.borrow().last().unwrap(),
            "url https://example.invalid/Shard-0.2.2-linux-x86_64.deb"
        );
    }
}

/// «Copiar» puts on the clipboard the command that is on screen, says so only if it did, and is
/// not there when the notice says something else.
fn the_deb_notice_copies_its_command() {
    for (lang, name, copied, failed) in [
        (
            "es",
            "Copiar comando",
            "Copiado",
            "No se pudo copiar el comando.",
        ),
        (
            "en",
            "Copy command",
            "Copied",
            "The command couldn't be copied.",
        ),
    ] {
        let a = home_app(lang);
        a.ctl.update_checked(Some(fixtures::deb_update()), false);
        settle();
        let strip = by_id(&a.ui, "update-banner").remove(0);
        // What is on screen, not the property.
        let command = labels(&a.ui, "notice-command").remove(0);
        assert_eq!(command, "sudo apt install ./Shard-0.2.2-linux-x86_64.deb");
        let button = inside(&strip, name);
        assert_eq!(button.accessible_role(), Some(AccessibleRole::Button));

        click(&button);
        assert_eq!(*a.log.0.borrow().last().unwrap(), format!("copy {command}"));
        assert!(a.ui.get_toast_shown());
        assert_eq!(a.ui.get_toast_message(), copied);
        assert!(!a.ui.get_toast_error());

        a.log.1.set(true);
        a.log.0.borrow_mut().clear();
        // What a screen reader presses.
        button.invoke_accessible_default_action();
        settle();
        assert_eq!(*a.log.0.borrow(), [format!("copy {command}")]);
        assert_eq!(a.ui.get_toast_message(), failed);
        assert!(a.ui.get_toast_error());

        // A search that fails puts its error where the command was.
        a.ctl.update_check_failed(
            shard_ui::errors::Failure {
                kind: "network".into(),
                cause: None,
                message: "sin red".into(),
                detail: "network: x".into(),
            },
            true,
        );
        settle();
        assert!(by_id(&a.ui, "notice-command").is_empty(), "{lang}");
        assert!(by_id(&a.ui, "update-copy").is_empty(), "{lang}");
    }
}

/// The other packages have no command to copy: their notices stay as they were.
fn only_the_deb_notice_has_a_copy_button() {
    use lcore::update::{Artifact, Package, UpdateInfo};
    let a = home_app("es");
    for package in [
        Package::Deb,
        Package::AppImage {
            path: "/home/ana/Shard.AppImage".into(),
        },
        Package::Archive,
        Package::WindowsInstaller,
        Package::MacApp,
        Package::Flatpak,
        Package::Arch,
        Package::Unpackaged,
    ] {
        let info = UpdateInfo {
            version: "0.2.2".into(),
            current: "0.2.1".into(),
            pub_date: None,
            notes: None,
            notes_url: Some("https://shardlauncher.com/novedades".into()),
            package,
            artifact: Some(Artifact {
                url: "https://example.invalid/Shard".into(),
                size: 1,
                sha256: String::new(),
                signature: String::new(),
            }),
        };
        a.ctl.update_checked(Some(UpdateView::from(&info)), true);
        settle();
        let strip = by_id(&a.ui, "update-banner").remove(0);
        let buttons: Vec<_> = strip
            .query_descendants()
            .match_accessible_role(AccessibleRole::Button)
            .find_all()
            .iter()
            .map(|b| b.accessible_label().unwrap().to_string())
            .collect();
        let want: &[&str] = match info.package {
            Package::Deb => &["Descargar", "Copiar comando", "Novedades", "Cerrar"],
            Package::AppImage { .. } => &["Actualizar", "Novedades", "Cerrar"],
            _ => &["Descargar", "Novedades", "Cerrar"],
        };
        assert_eq!(buttons, want, "{:?}", info.package);
    }
}

/// The `.deb` notice at 1280 × 720 and in the smallest window: the command is whole and no
/// button covers it, another one or the edge.
fn the_deb_notice_fits() {
    for (lang, buttons) in [
        ("es", ["Descargar", "Copiar comando", "Novedades", "Cerrar"]),
        ("en", ["Download", "Copy command", "What’s new", "Close"]),
    ] {
        let a = home_app(lang);
        a.ctl.update_checked(Some(fixtures::deb_update()), false);
        settle();
        let whole = by_id(&a.ui, "notice-command")[0].size().width;
        // Physical: the last one is 960 × 600 logical, the smallest window.
        for (w, h) in [(1280.0, 800.0), (1280.0, 720.0), (768.0, 480.0)] {
            a.ui.window().dispatch_event(WindowEvent::PointerExited);
            resize_physical(&a.ui, w, h);
            let at = format!("{lang} {w} × {h}");
            let strip = by_id(&a.ui, "update-banner").remove(0);
            let line = inside(&strip, &a.ui.global::<Notices>().get_update_line());
            let command = by_id(&a.ui, "notice-command").remove(0);
            let width = command.size().width;
            assert!((width - whole).abs() < 1.0, "{at}: {width} of {whole}");
            assert!(bottom(&line) <= command.absolute_position().y + 0.5, "{at}");
            assert!(bottom(&command) <= bottom(&strip), "{at}");
            let mut end = right(&line).max(right(&command));
            for b in buttons {
                let b = inside(&strip, b);
                let from = b.absolute_position().x;
                assert!(from >= end - 0.5, "{at}: {end} over {from}");
                assert!(b.absolute_position().y >= strip.absolute_position().y);
                assert!(bottom(&b) <= bottom(&strip) + 0.5, "{at}");
                end = right(&b);
            }
            assert!(end <= right(&strip), "{at}: {end}");
            // The first line has a tooltip if it is cut.
            point_at(&a.ui, &line);
            settle();
            slint::platform::update_timers_and_animations();
            assert!(!a.ui.global::<Tips>().get_shown(), "{at}: the text is cut");
        }
    }
}

/// The notices have their own room: strips of 52 px under the page, the crash on top, right of
/// the rail. They cover neither «Jugar» nor the toast.
fn los_avisos_ocupan_su_sitio() {
    for lang in ["es", "en"] {
        let a = home_app(lang);
        a.ctl.show_crash(CrashNotice {
            game_id: 2,
            instance_id: "create-aeronautica".into(),
            code: Some(1),
            crash_report: None,
            signal: None,
        });
        a.ctl.update_checked(Some(fixtures::sample_update()), false);
        a.ui.set_toast_message("Copiado".into());
        a.ui.set_toast_shown(true);
        // Physical: 1280 × 800, 1200 × 750 and 960 × 600 logical, the smallest window.
        for (w, h) in [(1280.0, 800.0), (960.0, 600.0), (768.0, 480.0)] {
            resize_physical(&a.ui, w, h);
            let at = format!("{lang} {w} × {h}");
            let sf = a.ui.window().scale_factor();
            let (w, h) = (w / sf, h / sf);
            let near = |got: f32, want: f32, what: &str| {
                assert!((got - want).abs() < 0.5, "{at}, {what}: {got}, want {want}");
            };
            let rail = right(&by_id(&a.ui, "rail")[0]);
            let (crash, update) = (
                &by_id(&a.ui, "crash-banner")[0],
                &by_id(&a.ui, "update-banner")[0],
            );
            near(
                update.absolute_position().y,
                bottom(crash),
                "one on the other",
            );
            near(bottom(update), h, "the bottom");
            for strip in [crash, update] {
                near(strip.size().height, 52.0, "height");
                near(strip.absolute_position().x, rail, "left");
                near(right(strip), w, "right");
                let close = inside(strip, if lang == "es" { "Cerrar" } else { "Close" });
                assert!(right(&close) <= w, "{at}: the close button is outside");
            }
            let top = crash.absolute_position().y;
            let play = bottom(&by_id(&a.ui, "hero-play-btn")[0]);
            assert!(play <= top, "{at}: «Jugar» ends at {play}, strips at {top}");
            near(bottom(&by_id(&a.ui, "toast")[0]), top - 24.0, "the toast");
        }
    }
}

/// A notice that has gone from the screen is not read on every page as if it were happening now.
fn an_old_toast_is_not_said() {
    let a = home_app("es");
    let said = || {
        ElementHandle::find_by_accessible_label(&a.ui, "Copiado")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Text))
            .count()
    };
    a.ctl.toast("Copiado", false);
    settle();
    assert!(said() > 0 && by_id(&a.ui, "toast").len() == 1);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(4_000);
    settle();
    assert_eq!(said(), 0);
}

/// Home with the crash and another notice docked, at 960 × 600 and in the smallest window: the
/// button to press is always in view, and with an account and a game that opens nothing scrolls.
fn inicio_cabe_con_dos_avisos() {
    // Physical: 1200 × 750 and 960 × 600 logical.
    for (w, h) in [(960.0, 600.0), (768.0, 480.0)] {
        let a = home_app("es");
        a.ctl.show_crash(CrashNotice {
            game_id: 2,
            instance_id: "quilt-pruebas".into(),
            code: Some(1),
            crash_report: None,
            signal: None,
        });
        a.ctl.update_checked(Some(fixtures::sample_update()), false);
        resize_physical(&a.ui, w, h);
        let top = by_id(&a.ui, "crash-banner")[0].absolute_position().y;
        let seen = |id: &str, count: usize, when: &str| {
            settle();
            let all = by_id(&a.ui, id);
            assert_eq!(all.len(), count, "{w} × {h}, {when}: {id}");
            for e in &all {
                let (y, end) = (e.absolute_position().y, bottom(e));
                assert!(
                    y >= 44.0 && end <= top + 0.5,
                    "{w} × {h}, {when}: {id} from {y} to {end}, the notices at {top}"
                );
            }
        };
        let id = "survival-amigos";
        for phase in [
            Phase::Idle,
            Phase::Preparing,
            Phase::Downloading { done: 1, total: 2 },
            Phase::Starting,
            Phase::Running,
        ] {
            let when = format!("{phase:?}");
            a.ctl.set_phase(id, phase);
            seen("hero-play-btn", 1, &when);
            seen("recent", 3, &when);
            seen("server-row", 3, &when);
        }
        a.ctl.set_phase("vanilla-puro", Phase::Running);
        a.ctl.set_phase("create-aeronautica", Phase::Running);
        seen("mini-play", 3, "three games");

        a.ctl.set_failure(
            id,
            Failure::Launch {
                kind: "java_required".into(),
                cause: None,
                message: "hace falta Java 21".into(),
            },
        );
        seen("hero-play-btn", 1, "failed");
        seen("hero-failure", 1, "failed");
        a.ctl.set_phase(id, Phase::Idle);

        a.ctl.set_account(None);
        seen("hero-add-account", 1, "without an account");
        // The hero is taller now and may push the lists down: the wheel still reaches them.
        let wheel = |delta_y| {
            a.ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(600.0, 200.0),
                delta_x: 0.0,
                delta_y,
            });
        };
        wheel(-9000.0);
        seen("recent", 3, "without an account, at the end");
        seen("server-row", 3, "without an account, at the end");
        wheel(9000.0);
        a.ctl.set_account(Some(fixtures::ACTIVE_ACCOUNT));

        a.ctl.set_servers(vec![]);
        seen("recent", 3, "without servers");
        seen("servers", 1, "without servers");
        a.ctl.set_servers(fixtures::sample_servers());

        let n = a.ui.global::<Notices>();
        n.set_modpack(ModpackNotice::Installing);
        n.set_modpack_title("Instalando «Fabulously Optimized»".into());
        assert_eq!(by_id(&a.ui, "modpack-banner").len(), 1);
        seen("hero-play-btn", 1, "a modpack");

        a.ctl.set_instances(vec![]);
        seen("empty-action", 1, "without instances");
    }
}

/// The modpack strip takes the place of the new version one, under the crash: two at most.
fn la_franja_del_modpack() {
    let a = home_app("es");
    a.ctl.show_crash(CrashNotice {
        game_id: 2,
        instance_id: "create-aeronautica".into(),
        code: Some(1),
        crash_report: None,
        signal: None,
    });
    a.ctl.update_checked(Some(fixtures::sample_update()), false);
    let n = a.ui.global::<Notices>();
    let line = "Descargando archivos · 187 de 212";
    n.set_modpack_line(line.into());
    n.set_modpack_progress(0.88);
    n.set_modpack_has_warnings(true);
    for (w, h) in [(1280.0, 800.0), (960.0, 600.0), (768.0, 480.0)] {
        resize_physical(&a.ui, w, h);
        let sf = a.ui.window().scale_factor();
        let (w, h) = (w / sf, h / sf);
        for (state, buttons) in [
            (ModpackNotice::Installing, vec!["Ver progreso"]),
            (
                ModpackNotice::Ready,
                vec!["Abrir instancia", "Ver avisos", "Cerrar"],
            ),
            (
                ModpackNotice::Failed,
                vec!["Reintentar", "Detalles", "Cerrar"],
            ),
        ] {
            let at = format!("{state:?} {w} × {h}");
            n.set_modpack(state);
            n.set_modpack_title("Instalando «Fabulously Optimized»".into());
            settle();
            assert!(by_id(&a.ui, "update-banner").is_empty(), "{at}");
            let crash = &by_id(&a.ui, "crash-banner")[0];
            let strip = &by_id(&a.ui, "modpack-banner")[0];
            let top = strip.absolute_position().y;
            assert!((top - bottom(crash)).abs() < 0.5, "{at}: {top}");
            assert!((strip.size().height - 52.0).abs() < 0.5, "{at}");
            assert!((bottom(strip) - h).abs() < 0.5, "{at}: {}", bottom(strip));
            for b in &buttons {
                let b = inside(strip, b);
                assert!(
                    right(&b) <= w && bottom(&b) <= h,
                    "{at}: {} × {}",
                    right(&b),
                    bottom(&b)
                );
            }
            let closes = strip
                .query_descendants()
                .match_predicate(|e| e.accessible_label().as_deref() == Some("Cerrar"))
                .find_all()
                .len();
            assert_eq!(closes, usize::from(buttons.contains(&"Cerrar")), "{at}");
        }
    }

    // A long name is the one that is cut, and it is whole in its tooltip.
    let long = "Instalando «Un modpack con un nombre larguísimo que no cabe en su franja»";
    n.set_modpack(ModpackNotice::Installing);
    n.set_modpack_title(long.into());
    settle();
    let strip = &by_id(&a.ui, "modpack-banner")[0];
    let (title, count) = (inside(strip, long), inside(strip, line));
    assert!(count.size().width >= 180.0, "{:?}", count.size());
    assert!(right(&title) <= count.absolute_position().x);
    point_at(&a.ui, &title);
    settle();
    slint::platform::update_timers_and_animations();
    let tooltip = by_id(&a.ui, "tooltip").remove(0);
    assert_eq!(tooltip.accessible_label().unwrap(), long);

    // With the reason of a failure cut too, the tooltip has both.
    let reason = shard_ui::i18n::text("es", "errNetConnect");
    n.set_modpack(ModpackNotice::Failed);
    n.set_modpack_title("No se pudo instalar «Fabulously Optimized»".into());
    n.set_modpack_line(reason.as_str().into());
    a.ui.window().dispatch_event(WindowEvent::PointerExited);
    settle();
    let strip = &by_id(&a.ui, "modpack-banner")[0];
    point_at(
        &a.ui,
        &inside(strip, "No se pudo instalar «Fabulously Optimized»"),
    );
    settle();
    slint::platform::update_timers_and_animations();
    let tooltip = by_id(&a.ui, "tooltip").remove(0);
    assert_eq!(
        tooltip.accessible_label().unwrap(),
        format!("No se pudo instalar «Fabulously Optimized» · {reason}")
    );

    n.set_modpack(ModpackNotice::None);
    settle();
    assert_eq!(by_id(&a.ui, "update-banner").len(), 1);
}

/// At the bottom of the window a tooltip goes above what it explains, not over it.
fn los_globos_no_tapan_su_aviso() {
    let a = home_app("es");
    a.ctl.show_crash(CrashNotice {
        game_id: 2,
        instance_id: "create-aeronautica".into(),
        code: Some(1),
        crash_report: None,
        signal: None,
    });
    let update = UpdateView {
        notes: Some("Una lista de novedades que no cabe en la franja. ".repeat(6)),
        ..fixtures::sample_update()
    };
    a.ctl.update_checked(Some(update), false);
    settle();
    let strip = |id: &str| by_id(&a.ui, id).remove(0);
    let title = inside(&strip("update-banner"), "Shard 0.2.0 disponible");
    for (what, on, tip) in [
        (
            "close, on top",
            inside(&strip("crash-banner"), "Cerrar"),
            "Cerrar",
        ),
        (
            "close, at the bottom",
            inside(&strip("update-banner"), "Cerrar"),
            "Cerrar",
        ),
        ("the notes", title, "Una lista"),
    ] {
        point_at(&a.ui, &on);
        settle();
        slint::platform::update_timers_and_animations();
        let tooltip = by_id(&a.ui, "tooltip").remove(0);
        let text = tooltip.accessible_label().unwrap();
        assert!(text.starts_with(tip), "{what}: «{text}»");
        let (top, end) = (tooltip.absolute_position().y, bottom(&tooltip));
        assert!(
            end <= on.absolute_position().y || top >= bottom(&on),
            "{what}: the tooltip, {top} to {end}, covers it"
        );
        assert!(top >= 8.0 && end <= 792.0, "{what}: {top} to {end}");
    }
}

/// Element with that label inside another.
fn inside(parent: &ElementHandle, label: &str) -> ElementHandle {
    let want = label.to_owned();
    parent
        .query_descendants()
        .match_predicate(move |e| e.accessible_label().as_deref() == Some(want.as_str()))
        .find_first()
        .unwrap_or_else(|| panic!("no hay «{label}» dentro"))
}

fn entrar_a_un_servidor() {
    let a = home_app("en");
    let servers = a.ui.global::<HomeState>().get_servers();
    assert_eq!(servers.row_count(), 3);
    assert_eq!(servers.row_data(1).unwrap().status, "31.8K / 200K · 118 ms");
    assert_eq!(
        servers.row_data(0).unwrap().tooltip,
        "Join with Survival con amigos"
    );
    click(&by_id(&a.ui, "server-join")[0]);
    assert_eq!(
        *a.log.0.borrow(),
        ["join survival-amigos mc.amigos.example None"]
    );
    // While launching: the button stays busy.
    assert!(
        a.ui.global::<HomeState>()
            .get_servers()
            .row_data(0)
            .unwrap()
            .busy
    );
    // Without instances you cannot enter.
    a.ctl.set_instances(vec![]);
    settle();
    assert!(
        !a.ui
            .global::<HomeState>()
            .get_servers()
            .row_data(0)
            .unwrap()
            .can_join
    );
}

fn jugar_visible_en_ventanas_bajas() {
    let a = home_app("es");
    // Approximate usable area with a 40 px bar, and minimum size.
    for (width, height) in [(1280., 680.), (1366., 728.), (960., 600.)] {
        resize_physical(&a.ui, width, height);
        let play = &by_id(&a.ui, "hero-play-btn")[0];
        let bottom =
            (play.absolute_position().y + play.size().height) * a.ui.window().scale_factor();
        assert!(
            bottom <= height,
            "Jugar queda fuera a {width} × {height}: {bottom}"
        );
    }
}

/// Without an account, one line under «Jugar» says so and opens the panel. Not while the
/// accounts are being read, nor in Bedrock, which does not use them.
fn sin_cuenta_una_linea() {
    let a = home_app("es");
    let shown = || !by_id(&a.ui, "hero-add-account").is_empty();
    assert!(!shown(), "with an account");
    a.ctl.set_account(None);
    settle();
    assert!(shown());
    let acc = a.ui.global::<AccountsState>();
    acc.set_loading(true);
    settle();
    assert!(!shown(), "still reading the accounts");
    acc.set_loading(false);
    settle();
    assert!(!acc.get_panel_open());
    click(&by_id(&a.ui, "hero-add-account")[0]);
    assert!(acc.get_panel_open());
    assert_eq!(a.ui.get_route(), Route::Home);
    acc.set_panel_open(false);

    a.ctl.set_instances(mixta());
    settle();
    assert_eq!(a.ui.global::<HomeState>().get_hero().edition, "bedrock");
    assert!(!shown(), "with a Bedrock one");
    a.ui.global::<HomeState>()
        .invoke_select("skyblock-tecnico".into());
    settle();
    assert_eq!(a.ui.global::<HomeState>().get_hero().edition, "horizon");
    assert!(shown(), "with a Horizon one");
}

/// Bedrock and Horizon are played from the big card and from the recent ones, and their line says
/// the edition first.
fn jugar_bedrock_y_horizon_desde_inicio() {
    let a = home_app("es");
    a.ctl.set_instances(mixta());
    let hs = a.ui.global::<HomeState>();
    hs.invoke_select("vanilla-puro".into());
    settle();
    assert_eq!(
        labels(&a.ui, "recent"),
        [
            "Survival con amigos",
            "Create: Aeronáutica",
            "Skyblock técnico"
        ]
    );
    assert_eq!(
        labels(&a.ui, "recent-line"),
        [
            "BedrockOnLinux · hace 2 horas",
            "1.20.1 · Forge · hace 3 días",
            "26.3 · nightly 2026-12-13 · hace 2 meses"
        ]
    );
    for edition in ["Bedrock", "Java", "Horizon"] {
        let row = by_id(&a.ui, "recent-list")[0].clone();
        inside(&row, edition);
    }
    for (row, id, line) in [
        (
            0,
            "survival-amigos",
            "BedrockOnLinux · 86 h jugadas · última partida hace 2 horas",
        ),
        (
            2,
            "skyblock-tecnico",
            "26.3 · nightly 2026-12-13 · 19 h jugadas · última partida hace 2 meses",
        ),
    ] {
        click(&by_id(&a.ui, "mini-play")[row]);
        assert_eq!(a.log.0.borrow().last().unwrap(), &format!("play {id}"));
        a.ctl.set_phase(id, Phase::Idle);
        hs.invoke_select(id.into());
        settle();
        assert_eq!(labels(&a.ui, "hero-meta"), [line]);
        click(&by_id(&a.ui, "hero-play-btn")[0]);
        assert_eq!(a.log.0.borrow().last().unwrap(), &format!("play {id}"));
        a.ctl.set_phase(id, Phase::Idle);
        hs.invoke_select("vanilla-puro".into());
        settle();
    }
    assert_eq!(a.log.0.borrow().len(), 4);
}

/// A recent says on its line what its instance is doing, and its button what pressing it does.
fn las_recientes_dicen_que_hacen() {
    let a = home_app("es");
    let shows = |line: &str, button: &str| {
        settle();
        assert_eq!(
            labels(&a.ui, "recent-line")[0],
            format!("1.21.4 · Vanilla · {line}")
        );
        assert_eq!(labels(&a.ui, "mini-play")[0], button);
    };
    let id = "vanilla-puro";
    shows("ayer", "Jugar");
    a.ctl.set_phase(id, Phase::Preparing);
    shows("Preparando…", "Preparando…");
    assert_eq!(
        by_id(&a.ui, "mini-play")[0].accessible_enabled(),
        Some(false)
    );
    a.ctl.set_phase(
        id,
        Phase::Downloading {
            done: 1834,
            total: 3920,
        },
    );
    shows("Descargando · 47 %", "Descargando · 47 %");
    // Without a known total there is no number to give.
    a.ctl
        .set_phase(id, Phase::Downloading { done: 7, total: 0 });
    shows("Descargando…", "Descargando…");
    a.ctl.set_phase(id, Phase::Running);
    shows("En juego", "Parar");
    a.ctl.ask_stop(id);
    a.ctl.accept_stop();
    shows("Parando…", "Parando…");
    // A game that did open and closed on its own is not one that could not start.
    a.ctl.set_failure(
        id,
        Failure::Crash {
            code: Some(1),
            crash_report: None,
            signal: None,
        },
    );
    shows("El juego se cerró con un error", "Reintentar");
    a.ctl.set_failure(
        id,
        Failure::Launch {
            kind: "java_required".into(),
            cause: None,
            message: "hace falta Java 21".into(),
        },
    );
    shows("No se pudo iniciar", "Reintentar");
    click(&by_id(&a.ui, "mini-play")[0]);
    assert_eq!(a.log.0.borrow().last().unwrap(), "play vanilla-puro");
}

/// A game always has its row, to see it and to stop it, even if its instance is not one of the
/// three last played: `last_played` is only written when the game closes.
fn una_partida_siempre_tiene_su_fila() {
    let a = home_app("es");
    let (vanilla, create) = ("Vanilla puro", "Create: Aeronáutica");
    assert_eq!(
        labels(&a.ui, "recent"),
        [vanilla, create, "Skyblock técnico"]
    );
    a.ctl.set_phase("quilt-pruebas", Phase::Running);
    a.ctl.set_phase("survival-amigos", Phase::Running);
    settle();
    let quilt = "Pruebas de shaders";
    assert_eq!(labels(&a.ui, "recent"), [vanilla, create, quilt]);
    assert_eq!(labels(&a.ui, "recent-line")[2], "1.21.5 · Quilt · En juego");
    click(&by_id(&a.ui, "mini-play")[2]);
    assert_eq!(a.ui.global::<StopState>().get_id(), "quilt-pruebas");
    a.ctl.set_phase("quilt-pruebas", Phase::Idle);
    settle();
    assert_eq!(labels(&a.ui, "recent")[2], "Skyblock técnico");
}

/// The bubble of a row's button leaves the button of the next row in sight.
fn el_globo_de_una_reciente_no_tapa_otro_boton() {
    let a = home_app("es");
    let buttons = by_id(&a.ui, "mini-play");
    point_at(&a.ui, &buttons[0]);
    settle();
    slint::platform::update_timers_and_animations();
    let tooltip = by_id(&a.ui, "tooltip").remove(0);
    assert_eq!(tooltip.accessible_label().unwrap(), "Jugar");
    assert!(right(&tooltip) <= buttons[0].absolute_position().x);
    assert!(bottom(&tooltip) <= buttons[1].absolute_position().y);
}

fn sin_cuenta_ni_instancias() {
    let a = home_app("en");
    a.ctl.set_account(None);
    a.ctl.set_instances(vec![]);
    settle();
    // The new frame reports its size at the end of that turn: its art comes in the next one.
    settle();
    assert_eq!(by_id(&a.ui, "no-instances").len(), 1);
    assert!(by_id(&a.ui, "hero").is_empty() && by_id(&a.ui, "recent-list").is_empty());
    // The art of the empty Home does not come from the instance that was there.
    let art = a.ui.global::<HomeState>().get_hero_art();
    let size = by_id(&a.ui, "no-instances")[0].size();
    assert!(art == a.ctl.landscape("shard-170", 18.0, size.width, size.height));
    // The servers stay, in the place of the recent ones and without a button: there is nothing to
    // join with, and one line says it once.
    let servers = &by_id(&a.ui, "servers")[0];
    assert_eq!(servers.absolute_position().x, 76.0 + 24.0);
    inside(servers, "Hypixel");
    assert!(by_id(&a.ui, "server-join").is_empty());
    let said = ElementHandle::find_by_accessible_label(&a.ui, "Create an instance to join")
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Text));
    assert_eq!(said.count(), 1);
    click(&by_label(&a.ui, "New instance"));
    assert_eq!(a.log.0.borrow().last().unwrap(), "new");
    // Without servers either, only that.
    a.ctl.set_servers(vec![]);
    settle();
    assert!(by_id(&a.ui, "servers").is_empty());
    // The first instance brings its own art back.
    a.ctl.set_instances(fixtures::sample_instances());
    settle();
    settle();
    let size = by_id(&a.ui, "hero")[0].size();
    assert!(
        a.ui.global::<HomeState>().get_hero_art()
            == a.ctl
                .landscape(&hero_id(&a.ui), 18.0, size.width, size.height)
    );
    assert_eq!(by_id(&a.ui, "servers").len(), 1, "to add the first one");
}

/// The accessible labels of the elements with that id.
fn labels(ui: &MainWindow, id: &str) -> Vec<String> {
    by_id(ui, id)
        .iter()
        .map(|e| e.accessible_label().unwrap_or_default().to_string())
        .collect()
}

/// Moves the pointer to the centre of an element.
fn point_at(ui: &MainWindow, e: &ElementHandle) {
    let (p, s) = (e.absolute_position(), e.size());
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0),
    });
}

fn tooltip_del_rail_tras_la_espera() {
    let a = home_app("es");
    // Narrow rail (icons only): the name is in the tooltip.
    resize_physical(&a.ui, 768.0, 480.0);
    point_at(&a.ui, &by_label(&a.ui, "Explorar"));
    i_slint_backend_testing::testing_backend::mock_elapsed_time(100);
    assert!(!a.ui.global::<Tips>().get_shown(), "Material espera 350 ms");
    i_slint_backend_testing::testing_backend::mock_elapsed_time(400);
    slint::platform::update_timers_and_animations();
    assert!(a.ui.global::<Tips>().get_shown());
    assert_eq!(a.ui.global::<Tips>().get_text(), "Explorar");
    // The empty gap between Skins and Ajustes.
    a.ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(30.0, 420.0),
    });
    settle();
    assert!(!a.ui.global::<Tips>().get_shown());
}

/// A rail entry offers its tooltip only when its name is hidden or cut: none here, so the
/// twelve names are whole.
fn el_rail_lleva_nombres_que_caben() {
    // Inicio goes last: `home_app` leaves the pointer on it, and without a hover change the
    // check would prove nothing.
    for (lang, names) in [
        (
            "es",
            [
                "Instancias",
                "Explorar",
                "Servidores",
                "Skins",
                "Ajustes",
                "Inicio",
            ],
        ),
        (
            "en",
            [
                "Instances",
                "Explore",
                "Servers",
                "Skins",
                "Settings",
                "Home",
            ],
        ),
    ] {
        let a = home_app(lang);
        for name in names {
            point_at(&a.ui, &by_label(&a.ui, name));
            settle();
            let tips = a.ui.global::<Tips>();
            assert!(!tips.get_shown(), "«{name}» no se lee entero en el raíl");
        }
        // The entry already says its name: the visible text is not read again.
        let twice = ElementHandle::find_by_accessible_label(&a.ui, names[4])
            .any(|e| e.accessible_role() == Some(AccessibleRole::Text));
        assert!(!twice, "«{}» sale dos veces", names[4]);
    }
}

fn el_rail_cabe_en_600_de_alto() {
    let a = home_app("es");
    // 1200 × 600 logical (names) and 960 × 600 (only icons), with Shard's frame and with the
    // native one of macOS, which pushes the entries down.
    for (w, rail_width, native) in [
        (960.0, 76.0, false),
        (768.0, 60.0, false),
        (960.0, 76.0, true),
        (768.0, 60.0, true),
    ] {
        a.ui.global::<Chrome>().set_native(native);
        resize_physical(&a.ui, w, 480.0);
        let rail = by_id(&a.ui, "rail")[0].size();
        assert!((rail.height - 600.0).abs() < 0.01, "alto {}", rail.height);
        assert_eq!(rail.width, rail_width);
        for name in [
            "Inicio",
            "Instancias",
            "Explorar",
            "Servidores",
            "Skins",
            "Ajustes",
        ] {
            let s = by_label(&a.ui, name).size();
            assert_eq!((s.width, s.height), (rail_width, 60.0), "{name}");
        }
        let skins = bottom(&by_label(&a.ui, "Skins"));
        let settings = by_label(&a.ui, "Ajustes").absolute_position().y;
        assert!(skins + 8.0 <= settings, "Skins {skins}, Ajustes {settings}");
        let avatar = ElementHandle::find_by_accessible_label(&a.ui, "NadiaK")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .expect("avatar del raíl");
        assert!(bottom(&avatar) <= 600.0, "avatar hasta {}", bottom(&avatar));
    }
}

/// The window grows with the pointer still on the rail: the name comes into view and its
/// tooltip leaves.
fn el_globo_del_rail_se_va_al_crecer_la_ventana() {
    let a = home_app("es");
    resize_physical(&a.ui, 768.0, 480.0);
    point_at(&a.ui, &by_label(&a.ui, "Ajustes"));
    settle();
    let tips = a.ui.global::<Tips>();
    assert_eq!(tips.get_text(), "Ajustes");
    assert!(tips.get_shown());
    resize_physical(&a.ui, 1280.0, 800.0);
    assert!(!tips.get_shown());
}

/// Leaving an entry without a tooltip does not cancel the avatar's.
fn el_globo_del_avatar_sale_al_venir_de_ajustes() {
    let a = home_app("es");
    point_at(&a.ui, &by_label(&a.ui, "Ajustes"));
    settle();
    point_at(&a.ui, &by_label(&a.ui, "NadiaK"));
    settle();
    let tips = a.ui.global::<Tips>();
    assert!(tips.get_shown());
    assert_eq!(tips.get_text(), "NadiaK");
}

fn estilos_y_escala_de_ui() {
    let a = home_app("es");
    assert!(!a.ui.global::<Theme>().get_card_border(), "Shard");
    a.ctl.set_prefs(UiPrefs {
        style: Style::Aurora,
        ..Default::default()
    });
    settle();
    let pal = a.ui.global::<Palette>();
    // «aurora» accent: jade tones (AccentSet.fromSeed).
    assert_ne!(pal.get_accent(), slint::Color::from_rgb_u8(255, 255, 255));
    assert_eq!(a.ui.global::<Backdrop>().get_kind(), BackdropKind::Image);
    assert_eq!(a.ui.global::<Theme>().get_radius_card(), 12.0);
    assert!(a.ui.global::<Theme>().get_card_border());
    a.ctl.set_prefs(UiPrefs {
        style: Style::Graphite,
        ..Default::default()
    });
    assert_eq!(
        a.ui.global::<Backdrop>().get_kind(),
        BackdropKind::Atmosphere
    );
    assert_eq!(pal.get_accent(), slint::Color::from_rgb_u8(255, 255, 255));
    // Window at the minimum (960 × 600): the UI scales to 0.8 (1200 × 750 logical).
    resize_physical(&a.ui, 960.0, 600.0);
    assert_eq!(a.ui.global::<Theme>().get_ui_scale(), 0.8);
    assert!((a.ui.window().scale_factor() - 0.8).abs() < 1e-4);
    // The rail measures the window's logical height.
    assert_eq!(by_id(&a.ui, "rail")[0].size().height, 750.0);
    // Larger than the design: up to 1.5.
    resize_physical(&a.ui, 1920.0, 1200.0);
    assert_eq!(a.ui.global::<Theme>().get_ui_scale(), 1.5);
    resize_physical(&a.ui, 1280.0, 800.0);
    assert_eq!(a.ui.global::<Theme>().get_ui_scale(), 1.0);
    assert!((a.ui.window().scale_factor() - 1.0).abs() < 1e-4);
}

/// 1366 × 768 at 200 % (or 150 %): the minimum window has to fit. The UI shrinks down to a
/// total scale of 0.8, as at 100 %.
fn cabe_en_1366x768_con_escala_alta() {
    let a = home_app("es");
    for system in [2.0, 1.5] {
        a.ui.window()
            .dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: system,
            });
        // Minimum window: 960 × 600 logical is 768 × 480 physical.
        resize_physical(&a.ui, 768.0, 480.0);
        let sf = a.ui.window().scale_factor();
        assert!((sf - 0.8).abs() < 1e-4, "a {system}: escala total {sf}");
        let height = by_id(&a.ui, "rail")[0].size().height;
        assert!(
            (height - 600.0).abs() < 0.01,
            "a {system}: alto lógico {height}"
        );
        // Maximized, without the taskbar: «Jugar» is visible.
        resize_physical(&a.ui, 1366.0, 728.0);
        let sf = a.ui.window().scale_factor();
        let play = &by_id(&a.ui, "hero-play-btn")[0];
        let bottom = (play.absolute_position().y + play.size().height) * sf;
        assert!(bottom <= 728.0, "a {system}: Jugar queda fuera ({bottom})");
    }
    a.ui.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
    resize_physical(&a.ui, 1280.0, 800.0);
}

/// The desktop scale changes with the window open (X11): a frame painted before the new size
/// arrives fits in the window and is at its final scale, and the same scale announced again
/// changes nothing.
fn la_escala_cambia_con_la_ventana_abierta() {
    let a = home_app("es");
    let window = a.ui.window();
    window.set_size(slint::PhysicalSize::new(1120, 640));
    settle();
    for system in [1.25, 1.0, 2.0] {
        for notice in ["primera", "repetida"] {
            scale_changed(window, system);
            let sf = window.scale_factor();
            assert!((sf - 0.8).abs() < 1e-4, "a {system}, {notice}: total {sf}");
            // Panics if the window does not fit in its own buffer.
            window.take_snapshot().unwrap();
            settle();
        }
    }
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
    resize_physical(&a.ui, 1280.0, 800.0);
}

/// Bottom edge of an element, in logical pixels.
fn bottom(e: &ElementHandle) -> f32 {
    e.absolute_position().y + e.size().height
}

/// Right edge of an element, in logical pixels.
fn right(e: &ElementHandle) -> f32 {
    e.absolute_position().x + e.size().width
}

fn se_adapta_al_ancho_de_la_ventana() {
    let a = home_app("es");
    // Design size: 76 rail, and the recent ones two thirds of the page next to the servers.
    resize_physical(&a.ui, 1280.0, 800.0);
    assert_eq!(by_id(&a.ui, "rail")[0].size().width, 76.0);
    let hero = by_id(&a.ui, "hero")[0].size();
    assert_eq!(hero.width, 1140.0);
    assert!(hero.height >= 380.0, "hero {} px high", hero.height);
    let fits = |at: &str| {
        let servers = &by_id(&a.ui, "servers")[0];
        let recent = by_id(&a.ui, "recent");
        assert_eq!(recent.len(), 3, "{at}");
        for r in &recent {
            assert!(r.size().width >= 440.0, "{at}: {} px", r.size().width);
            assert!(right(r) <= servers.absolute_position().x, "{at}");
        }
        assert_eq!(
            recent[0].absolute_position().y,
            by_id(&a.ui, "server-row")[0].absolute_position().y,
            "{at}"
        );
    };
    fits("1280 × 800");

    // Minimum window (960 × 600 logical): the rail gives up space.
    resize_physical(&a.ui, 768.0, 480.0);
    assert_eq!(by_id(&a.ui, "rail")[0].size().width, 60.0);
    fits("960 × 600");

    // Ultrawide (2293 × 960 logical): the section does not exceed 1600 and is centered.
    resize_physical(&a.ui, 3440.0, 1440.0);
    // The title bar reaches the right edge of the window.
    let width = right(&by_id(&a.ui, "titlebar")[0]);
    let hero = &by_id(&a.ui, "hero")[0];
    let (left, end) = (hero.absolute_position().x, right(hero));
    assert!(end - left <= 1600.0, "la sección mide {}", end - left);
    assert!(
        ((left - 76.0) - (width - end)).abs() < 1.0,
        "no está centrada: {left} … {end} de {width}"
    );

    // Instance list: two columns on ultrawide, one at the design size.
    click(&by_label(&a.ui, "Instancias"));
    a.ui.global::<InstancesState>().set_grid(false);
    settle();
    let rows = by_id(&a.ui, "row");
    assert_eq!(rows[0].absolute_position().y, rows[1].absolute_position().y);
    assert!(rows[1].absolute_position().x >= right(&rows[0]));
    assert_eq!(by_id(&a.ui, "instances-list").len(), 2);
    resize_physical(&a.ui, 1280.0, 800.0);
    let rows = by_id(&a.ui, "row");
    // One panel holds them all, one row right under the other.
    let panel = by_id(&a.ui, "instances-list");
    assert_eq!(panel.len(), 1);
    assert_eq!(panel[0].size().height, 5.0 * 56.0);
    assert_eq!(rows[0].size().height, 56.0);
    assert_eq!(
        rows[1].absolute_position().y - rows[0].absolute_position().y,
        56.0
    );
}

/// Shard stays open for two days: Home and Instances say how long ago it was played now, not when
/// they were last painted.
fn last_played_is_up_to_date_when_a_page_opens() {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let now = Rc::new(Cell::new(fixtures::NOW));
    let clock = now.clone();
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(move || clock.get()),
        Box::new(Log::default()),
    );
    ctl.set_instances(fixtures::sample_instances());
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    settle();
    assert_eq!(
        labels(&ui, "card-line")[0],
        "1.21.4 · Fabric · hace 2 horas"
    );

    now.set(fixtures::NOW + 48 * 3600);
    click(&by_label(&ui, "Inicio"));
    assert_eq!(
        labels(&ui, "hero-meta"),
        ["1.21.4 · Fabric · 86 h jugadas · última partida hace 2 días"]
    );
    now.set(fixtures::NOW + 72 * 3600);
    click(&by_label(&ui, "Instancias"));
    assert_eq!(labels(&ui, "card-line")[0], "1.21.4 · Fabric · hace 3 días");
}

/// Resize as winit sends it: physical size converted with the window's current scale (the
/// test backend would use scale 1).
fn resize_physical(ui: &MainWindow, w: f32, h: f32) {
    let sf = ui.window().scale_factor();
    ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(w / sf, h / sf),
    });
    settle();
}

/// The library at 1280 × 720 and a point that a card, out of its button, shares with an element
/// of the page it opens.
fn card_over(id: &str, wanted: impl Fn(&ElementHandle) -> bool) -> (App, (f32, f32)) {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let detail = InstanceDetail::new(
        &a.ui,
        a.ctl.clone(),
        Box::new(fixtures::Recorder::default()),
    );
    settle();
    let cards: Vec<_> = by_id(&a.ui, "card").iter().map(edges).collect();
    let play: Vec<_> = by_id(&a.ui, "card-play").iter().map(edges).collect();
    click(&by_id(&a.ui, "card")[0]);
    let point = by_id(&a.ui, id)
        .iter()
        .filter(|e| wanted(e))
        .find_map(|e| {
            let under = |c: &[f32; 4]| shared_point(*c, edges(e));
            let free = |p: &(f32, f32)| {
                let here = [p.0 - 3.0, p.1 - 3.0, p.0 + 3.0, p.1 + 3.0];
                !play.iter().any(|b| shared_point(*b, here).is_some())
            };
            cards.iter().filter_map(under).find(free)
        })
        .unwrap_or_else(|| panic!("no card over «{id}»"));
    detail.close();
    settle();
    assert_eq!(by_id(&a.ui, "card").len(), cards.len());
    a.log.0.borrow_mut().clear();
    (a, point)
}

/// A double click on a card opens its instance, like a click: the second one does not choose the
/// tab that appears under the pointer.
fn a_double_click_on_a_card_does_not_change_the_tab() {
    let other = |e: &ElementHandle| e.accessible_item_selected() == Some(false);
    let (a, point) = card_over("tab", other);
    double_click_at(&a.ui, point);
    let st = a.ui.global::<InstanceState>();
    assert_ne!(st.get_id(), "", "the instance opens");
    assert_eq!(st.get_tab(), InstanceTab::Settings);
}

/// Nor does it start the game of the instance it opens.
fn a_double_click_on_a_card_does_not_play() {
    let (a, point) = card_over("header-play", |_| true);
    double_click_at(&a.ui, point);
    assert_ne!(a.ui.global::<InstanceState>().get_id(), "", "it opens");
    let asked = a.log.0.borrow().clone();
    assert!(
        asked.is_empty(),
        "the second click asked for this: {asked:?}"
    );
}

/// A double click in «Cambiar instancia» chooses one, like a click: the second one does not open
/// the recent instance that was behind the menu.
fn a_double_click_in_the_picker_stays_on_home() {
    let a = home_app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let _detail = InstanceDetail::new(
        &a.ui,
        a.ctl.clone(),
        Box::new(fixtures::Recorder::default()),
    );
    settle();
    let recent: Vec<_> = by_id(&a.ui, "recent").iter().map(edges).collect();
    click(&by_id(&a.ui, "hero-picker-btn")[0]);
    // The places inside a popup are relative to it, and it opens 6 px under its button.
    let button = edges(&by_id(&a.ui, "hero-picker-btn")[0]);
    let (x, y) = (button[0], button[3] + 6.0);
    let point = by_id(&a.ui, "picker-item")
        .iter()
        .map(edges)
        .map(|b| [b[0] + x, b[1] + y, b[2] + x, b[3] + y])
        .find_map(|b| recent.iter().find_map(|r| shared_point(b, *r)))
        .expect("an entry of the menu over a recent instance");
    double_click_at(&a.ui, point);
    assert_ne!(hero_id(&a.ui), "survival-amigos", "the first click chooses");
    assert_eq!(
        a.ui.get_route(),
        Route::Home,
        "the second click leaves Home"
    );
}

/// Once the menu closes, a quick click on a recent instance that was under it, away from the entry
/// chosen, opens it.
fn a_quick_click_on_a_recent_after_the_picker_opens_it() {
    let a = home_app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let _detail = InstanceDetail::new(
        &a.ui,
        a.ctl.clone(),
        Box::new(fixtures::Recorder::default()),
    );
    settle();
    click(&by_id(&a.ui, "hero-picker-btn")[0]);
    let button = edges(&by_id(&a.ui, "hero-picker-btn")[0]);
    let (x, y) = (button[0], button[3] + 6.0);
    let entries: Vec<_> = by_id(&a.ui, "picker-item").iter().map(edges).collect();
    let menu = [x, y, x + entries[0][2], y + entries[4][3]];
    let entry = (
        x + entries[1][0] + 60.0,
        y + (entries[1][1] + entries[1][3]) / 2.0,
    );
    comun::click_at(&a.ui, entry);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(350);
    assert_ne!(hero_id(&a.ui), "survival-amigos", "the entry is chosen");
    let recent = by_id(&a.ui, "recent")
        .iter()
        .map(edges)
        .rev()
        .find_map(|r| shared_point(menu, r))
        .expect("a recent instance under the menu");
    let away = (recent.0 - entry.0).hypot(recent.1 - entry.1);
    assert!(away > 60.0, "not the same place: {away}");
    comun::click_at(&a.ui, recent);
    settle();
    assert_ne!(
        a.ui.get_route(),
        Route::Home,
        "the click, {away} px away, was lost"
    );
}

/// Only the second click of a double click is ignored: one that goes to a tab right after opening
/// the instance chooses it, although the card or the row was there too.
fn a_quick_click_on_a_tab_after_opening_chooses_it() {
    for grid in [true, false] {
        let a = app("es");
        a.ui.window()
            .set_size(slint::LogicalSize::new(1280.0, 720.0));
        let _detail = InstanceDetail::new(
            &a.ui,
            a.ctl.clone(),
            Box::new(fixtures::Recorder::default()),
        );
        settle();
        if !grid {
            click(&by_label(&a.ui, "Lista"));
        }
        let item = edges(&by_id(&a.ui, if grid { "card" } else { "row" })[0]);
        // The name: at the bottom of the card, at the left of the row.
        let name = if grid {
            (item[0] + 40.0, item[3] - 20.0)
        } else {
            (item[0] + 80.0, (item[1] + item[3]) / 2.0)
        };
        comun::click_at(&a.ui, name);
        i_slint_backend_testing::testing_backend::mock_elapsed_time(350);
        let st = a.ui.global::<InstanceState>();
        assert_ne!(st.get_id(), "", "the instance opens");
        assert_eq!(st.get_tab(), InstanceTab::Settings);
        // The last tab, of the ones not open, whose middle was over the card or the row.
        let tab = by_id(&a.ui, "tab")
            .iter()
            .filter(|e| e.accessible_item_selected() == Some(false))
            .map(edges)
            .map(|b| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0))
            .rfind(|p| p.0 > item[0] && p.0 < item[2] && p.1 > item[1] && p.1 < item[3])
            .expect("a tab over the card");
        let away = (tab.0 - name.0).hypot(tab.1 - name.1);
        assert!(away > 60.0, "not the same place: {away}");
        comun::click_at(&a.ui, tab);
        settle();
        assert_ne!(
            st.get_tab(),
            InstanceTab::Settings,
            "the click on the tab, {away} px away, was lost (cards: {grid})"
        );
    }
}

/// The software renderer of Slint 1.19.0 closed the app with a rounded clip past 32,767 physical
/// pixels, even out of view: lists of hundreds of rows with an image open and scroll.
fn a_long_list_with_images_opens_and_scrolls() {
    const ROWS: usize = 1200;
    fn rows<T: Clone + 'static>(row: T) -> slint::ModelRc<T> {
        slint::ModelRc::new(slint::VecModel::from(vec![row; ROWS]))
    }
    let a = app("es");
    let picture = slint::Image::from_rgba8(slint::SharedPixelBuffer::new(40, 40));
    let scroll = |list: &str| {
        for delta_y in [0.0, -1.0e6] {
            a.ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(640.0, 600.0),
                delta_x: 0.0,
                delta_y,
            });
            settle();
            // Panics if a picture is too far away.
            let shot = a.ui.window().take_snapshot().unwrap();
            assert_eq!(shot.width(), 1280, "{list}");
        }
    };

    let library = a.ui.global::<InstancesState>();
    let instance = library.get_items().row_data(0).unwrap();
    library.set_items(rows(instance.clone()));
    for grid in [true, false] {
        library.set_grid(grid);
        scroll("instances");
    }

    a.ui.set_route(Route::Content);
    let explore = a.ui.global::<ContentState>();
    explore.set_items(rows(ProjectItem {
        has_icon: true,
        icon: picture.clone(),
        ..Default::default()
    }));
    scroll("Explore");

    a.ui.set_route(Route::Servers);
    let servers = a.ui.global::<ServersState>();
    servers.set_loaded(true);
    servers.set_items(rows(ServerCard {
        icon: picture.clone(),
        ..Default::default()
    }));
    scroll("servers");

    let _detail = InstanceDetail::new(
        &a.ui,
        a.ctl.clone(),
        Box::new(fixtures::Recorder::default()),
    );
    a.ctl
        .open_instance("survival-amigos", Some(InstanceTab::Content));
    let content = a.ui.global::<InstContentState>();
    content.set_load(LoadState::Ready);
    content.set_any(true);
    content.set_rows(rows(ContentRow {
        has_icon: true,
        icon: picture.clone(),
        ..Default::default()
    }));
    scroll("content");

    a.ctl
        .open_instance("survival-amigos", Some(InstanceTab::Worlds));
    a.ui.global::<WorldsState>().set_items(rows(WorldItem {
        icon: picture.clone(),
        ..Default::default()
    }));
    scroll("worlds");

    a.ctl
        .open_instance("survival-amigos", Some(InstanceTab::Screenshots));
    a.ui.global::<ScreenshotsState>().set_items(rows(ShotItem {
        image: picture,
        ..Default::default()
    }));
    scroll("screenshots");
}

/// The menu that chooses an instance has a rounded picture in each row too.
fn a_long_menu_with_images_opens() {
    let a = app("es");
    let option = shard_ui::SelectOption {
        value: "x".into(),
        label: "Instance".into(),
        subtitle: "1.21.4 · Fabric".into(),
        lead_image: slint::Image::from_rgba8(slint::SharedPixelBuffer::new(40, 40)),
    };
    let options = slint::ModelRc::new(slint::VecModel::from(vec![option; 1200]));
    a.ui.global::<shard_ui::SelectMenu>().invoke_show(
        1,
        options,
        "".into(),
        100.0,
        900.0,
        90.0,
        300.0,
        48.0,
    );
    settle();
    // Panics if a picture is too far away.
    a.ui.window().take_snapshot().unwrap();
}

/// The system can maximize and restore the window without Shard's button (Win+Up, Win+Down, a
/// menu of the window manager): the button says what the window is.
fn maximize_button_follows_the_system() {
    let a = app("es");
    let shell = Shell::new(&a.ui, CloseBehavior::Ask, None);
    shell.pause_background(&a.ctl.appearance);
    let by_the_system = |maximized: bool, width: u32, height: u32| {
        a.ui.window().set_maximized(maximized);
        a.ui.window()
            .set_size(slint::PhysicalSize::new(width, height));
        settle();
    };

    click(&by_label(&a.ui, "Maximizar"));
    by_the_system(true, 1920, 1080);
    by_label(&a.ui, "Restaurar");
    by_the_system(false, 1280, 720);
    assert!(
        !a.ui.get_is_maximized(),
        "the system restored the window and Shard still takes it for maximized"
    );
    by_label(&a.ui, "Maximizar");

    by_the_system(true, 1920, 1080);
    assert!(
        a.ui.get_is_maximized(),
        "the system maximized the window and Shard did not notice"
    );
    by_label(&a.ui, "Restaurar");
    drop(shell);
}

/// The system takes the mouse to resize from an edge, and the release never reaches the window
/// (X11): the next click still acts.
fn first_click_after_resizing_from_an_edge() {
    let a = app("es");
    let shell = Shell::new(&a.ui, CloseBehavior::Ask, None);
    let position = slint::LogicalPosition::new(1278.0, 400.0);
    a.ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    a.ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    settle();
    click(&by_label(&a.ui, "Servidores"));
    assert_eq!(
        a.ui.get_route(),
        Route::Servers,
        "the click after the resize was lost"
    );
    drop(shell);
}

#[test]
fn interacciones() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    buscar_filtra_y_borrar_restaura();
    la_biblioteca_dice_cuantas_y_como_salir();
    biblioteca_vacia_y_con_error();
    retrying_without_a_core_keeps_the_error();
    buscador_se_desplaza_hasta_el_cursor();
    cambiar_a_lista_y_jugar();
    botones_de_la_cabecera();
    partida_en_marcha_en_tarjeta_y_titulo();
    pildora_centrada_en_cada_estado();
    estados_de_carga_error_y_vacio();
    navegar_por_el_rail();
    cerrar_pregunta_y_recuerda();
    maximize_button_follows_the_system();
    first_click_after_resizing_from_an_edge();
    sin_bandeja_minimiza_en_vez_de_ocultar();
    inicio_y_cambiar_instancia();
    paisaje_del_hero_una_vez_por_rafaga();
    paisaje_del_detalle_una_vez_por_rafaga();
    icono_con_el_paisaje();
    jugar_con_progreso_hasta_en_juego();
    iniciando_pasa_a_en_juego_a_los_20_s();
    fallo_al_lanzar_y_cerrar_el_aviso();
    a_failed_launch_in_the_library_says_why();
    a_failed_join_says_why_in_servers();
    el_fallo_no_mueve_el_hero();
    el_aviso_de_descarga_no_mueve_el_hero();
    el_mismo_fallo_en_otra_instancia_llega_cerrado();
    el_sol_se_apaga_bajo_el_aviso();
    cierre_segun_la_edicion();
    aviso_de_cierre_inesperado();
    a_stopped_game_may_have_frozen();
    cierre_por_senal();
    aviso_de_version_nueva();
    the_deb_notice_says_how_to_update();
    the_deb_notice_copies_its_command();
    only_the_deb_notice_has_a_copy_button();
    the_deb_notice_fits();
    los_avisos_ocupan_su_sitio();
    an_old_toast_is_not_said();
    inicio_cabe_con_dos_avisos();
    la_franja_del_modpack();
    los_globos_no_tapan_su_aviso();
    entrar_a_un_servidor();
    a_double_click_on_a_card_does_not_change_the_tab();
    a_double_click_on_a_card_does_not_play();
    a_double_click_in_the_picker_stays_on_home();
    a_quick_click_on_a_recent_after_the_picker_opens_it();
    a_failed_join_is_told_on_home();
    jugar_visible_en_ventanas_bajas();
    sin_cuenta_una_linea();
    jugar_bedrock_y_horizon_desde_inicio();
    las_recientes_dicen_que_hacen();
    una_partida_siempre_tiene_su_fila();
    el_globo_de_una_reciente_no_tapa_otro_boton();
    sin_cuenta_ni_instancias();
    tooltip_del_rail_tras_la_espera();
    el_rail_lleva_nombres_que_caben();
    el_rail_cabe_en_600_de_alto();
    el_globo_del_rail_se_va_al_crecer_la_ventana();
    el_globo_del_avatar_sale_al_venir_de_ajustes();
    estilos_y_escala_de_ui();
    cabe_en_1366x768_con_escala_alta();
    la_escala_cambia_con_la_ventana_abierta();
    se_adapta_al_ancho_de_la_ventana();
    a_quick_click_on_a_tab_after_opening_chooses_it();
    a_long_list_with_images_opens_and_scrolls();
    a_long_menu_with_images_opens();
    last_played_is_up_to_date_when_a_page_opens();
}
